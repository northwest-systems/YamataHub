//! Groupの所属と履歴はCoreと同じロックの下で更新する。
use super::*;

#[derive(Subcommand)]
pub(super) enum GroupCmd {
    /// 作業を保持したまま未マージのGroupを閉じる。
    Close { group: String },
    /// 閉じたGroupで作業を再開する。
    Reopen { group: String },
    /// Group全体へのレビューコメントを追加する。
    Comment { group: String, body: String },
    /// 統合検証で発行されたチケットを承認する。
    Approve {
        group: String,
        #[arg(long)]
        accept: String,
    },
    /// 承認済みのGroupをBaseへ反映する。--accept で同時承認も可能。
    Merge {
        group: String,
        #[arg(long)]
        accept: Option<String>,
    },
    /// すべての統合済み変更を組み合わせて検査する。
    Verify { group: String },
    /// 統合差分または指定したClauseの差分を表示する。
    Diff {
        group: String,
        #[arg(long)]
        clause: Option<String>,
    },
    /// Groupの現在の統合版を新しい出力先に展開する。
    Export { group: String, dest: PathBuf },
    /// 最新Baseに各変更を順に再適用し、競合時は全体を取り消す。
    Rebase { group: String },
    /// 先行Groupは作成済みのものだけを指定できる。
    Create {
        #[arg(long, default_value = "")]
        description: String,
        title: String,
        #[arg(long, num_args=1..)]
        depends: Vec<String>,
    },
    /// 全Groupの所属と取り込み履歴を表示する。
    List,
    /// 指定したGroupの説明、所属、履歴を表示する。
    Show { group: String },
    /// 編集前のClauseを順序付きで登録する。
    Add {
        group: String,
        #[arg(required = true)]
        clauses: Vec<String>,
    },
    /// 待機中のClauseを削除せずにGroupから外す。
    Remove { group: String, clause: String },
}

impl State {
    /// 他のGroupの所属や存在しないClauseを暗黙に上書きしない。
    pub(super) fn validate_groups(&self) -> Result<()> {
        let mut assigned = BTreeSet::new();
        let mut revisions = BTreeSet::new();
        for (key, review_group) in &self.groups {
            valid_id(key)?;
            for dep in &review_group.depends {
                ensure!(
                    self.groups.contains_key(dep) && dep != key,
                    "invalid group dependency"
                );
            }
            let mut steps = BTreeSet::new();
            for (id, _) in &review_group.steps {
                ensure!(
                    review_group.members.contains(id) && steps.insert(id),
                    "invalid group step"
                );
            }
            for id in &review_group.members {
                ensure!(assigned.insert(id), "duplicate group member");
                let clause = self.clauses.get(id).context("missing group member")?;
                let valid = match clause.status {
                    Integrated => review_group.merged.is_none() && steps.contains(id),
                    Merged { revision } => {
                        review_group.merged == Some(revision) && steps.contains(id)
                    }
                    _ => review_group.merged.is_none() && !steps.contains(id),
                };
                ensure!(valid, "inconsistent group membership: {id}");
            }
            if let Some(rev) = review_group.merged {
                ensure!(
                    rev > 0
                        && revisions.insert(rev)
                        && self.history.iter().any(|entry| entry.revision == rev
                            && entry.clause.is_none()
                            && entry.tree == review_group.head()),
                    "invalid group revision"
                );
            }
        }
        Ok(())
    }
}

impl Core {
    pub(super) fn merge_group(&mut self, key: &str, accept: &str) -> Result<()> {
        ensure!(
            self.group(key)?.verified.as_deref() == Some(accept)
                && self.group_ticket(key)? == accept,
            "verify group again"
        );
        let review_group = self.state.groups.get_mut(key).unwrap();
        let revision = self.state.revision + 1;
        let tree = review_group.head().to_string();
        self.trees.get(&tree)?;
        for id in &review_group.members {
            self.state.clauses.get_mut(id).unwrap().status = Merged { revision };
        }
        review_group.merged = Some(revision);
        self.state.base = tree.clone();
        self.state.revision = revision;
        self.state.history.push(BaseEntry {
            revision,
            tree,
            clause: None,
        });
        self.invalidate();
        self.save()
    }
    pub(super) fn merged_group(&self, revision: u64) -> Option<(&String, &ReviewGroup)> {
        self.state
            .groups
            .iter()
            .find(|(_, review_group)| review_group.merged == Some(revision))
    }
    /// 検査中にロックを解放するため、再取得後にも同じ入力であることを確認する。
    fn group_ticket(&self, key: &str) -> Result<String> {
        let review_group = self.group(key)?;
        ensure!(!review_group.closed, "group closed");
        ensure!(review_group.merged.is_none(), "already merged");
        ensure!(
            review_group.anchor == self.state.base,
            "group base changed; rebase first"
        );
        ensure!(
            !review_group.steps.is_empty()
                && review_group.members.len() == review_group.steps.len(),
            "integrate all members first"
        );
        ensure!(review_group.head() != review_group.anchor, "no changes");
        for dep in &review_group.depends {
            ensure!(self.group(dep)?.merged.is_some(), "blocked by group {dep}");
        }
        let mut inputs = Vec::new();
        for id in &review_group.members {
            let clause = self.clause(id)?;
            ensure!(matches!(clause.status, Integrated), "not integrated: {id}");
            self.visible_scopes(&clause.scopes)?;
            self.ready(id, &clause.depends)?;
            for check in &clause.criteria_checks {
                ensure!(
                    self.state.checks.contains_key(check),
                    "unknown check: {check}"
                );
            }
            inputs.push(clause);
        }
        Ok(files::digest(&serde_json::to_vec(&(
            key,
            self.state.revision,
            &review_group.anchor,
            &review_group.steps,
            &review_group.members,
            inputs,
            &self.state.checks,
            &self.ignore.patterns,
            &self.state.hides,
        ))?))
    }
    pub(super) fn verify_group(mut self, key: &str) -> Result<Value> {
        let ticket = self.group_ticket(key)?;
        let review_group = self.group(key)?;
        let tree = self.trees.get(review_group.head())?;
        let mut checks = self.state.checks.clone();
        checks.retain(|_, check| {
            review_group
                .members
                .iter()
                .any(|id| check.matches(&self.state.clauses[id]))
        });
        let root = self.root.clone();
        let ignore = self.ignore.clone();
        let json = self.json;
        self.state.groups.get_mut(key).unwrap().approved = false;
        self.state.groups.get_mut(key).unwrap().verified = None;
        self.save()?;
        drop(self);
        let mut results = vec![];
        run_checks(&root, &tree, &checks, &ignore, json, &mut results)?;
        let (lock, state) = Core::locked_state(&root)?;
        let mut current = Core::load(root, lock, state)?;
        ensure!(
            current.group_ticket(key)? == ticket,
            "changed during verification"
        );
        current.state.groups.get_mut(key).unwrap().verified = Some(ticket.clone());
        current.save()?;
        Ok(json!({"ok":true,"ticket":ticket,"checks":results,"changes":current.changes(&tree)}))
    }
    pub(super) fn integrate(&mut self, id: &str, accept: &str) -> Result<()> {
        self.select_group(id)?;
        let key = self.group_of(id).context("ungrouped clause")?.to_owned();
        let candidate = self.candidate(id)?;
        let tree = self.trees.put(&candidate)?;
        ensure!(
            matches!(&self.clause(id)?.status,Active{verified:Some(verified_ticket),..} if verified_ticket==accept)
                && self.ticket(id, &tree)? == accept,
            "verify again"
        );
        let review_group = self.state.groups.get_mut(&key).unwrap();
        review_group.steps.push((id.to_owned(), tree));
        review_group.verified = None;
        let revision = review_group.steps.len();
        self.state.clauses.get_mut(id).unwrap().status = Integrated;
        self.save()?;
        if let Err(err) = fs::remove_dir_all(self.work(id)) {
            eprintln!("integrated, cleanup failed: {err}");
        }
        if self.json {
            output(json!({"ok":true,"group":key,"revision":revision}))?;
        }
        Ok(())
    }
    /// 合成済みのGroupでも元のClauseだけの差分を返す。
    pub(super) fn step_pair(&self, id: &str) -> Result<(Tree, Tree)> {
        let review_group = self.group(self.group_of(id).context("missing group")?)?;
        let mut before = &review_group.anchor;
        for (clause, after) in &review_group.steps {
            if clause == id {
                return Ok((self.trees.get(before)?, self.trees.get(after)?));
            }
            before = after;
        }
        anyhow::bail!("missing group step")
    }
    /// 永続化するBaseを動かさず、コマンド内の投影先だけを切り替える。
    pub(super) fn select_group(&mut self, id: &str) -> Result<()> {
        if let Some(key) = self.group_of(id) {
            let review_group = self.group(key)?;
            if review_group.merged.is_none() {
                self.base = self.trees.get(review_group.head())?;
            }
        }
        Ok(())
    }
    pub(super) fn working_key(&self, id: &str) -> &str {
        self.group_of(id)
            .map(|group_key| self.state.groups[group_key].head())
            .unwrap_or(&self.state.base)
    }
    pub(super) fn group_of(&self, id: &str) -> Option<&str> {
        self.state
            .groups
            .iter()
            .find(|(_, review_group)| review_group.members.iter().any(|member_id| member_id == id))
            .map(|(key, _)| key.as_str())
    }
    pub(super) fn group(&self, key: &str) -> Result<&ReviewGroup> {
        self.state.groups.get(key).context("unknown group")
    }
    pub(super) fn group_cmd(mut self, cmd: GroupCmd) -> Result<()> {
        use GroupCmd::*;
        let key = match cmd {
            /// 作業を保持したまま未マージのGroupを閉じる。
            Close { group } => {
                let review_group = self.group(&group)?;
                ensure!(review_group.merged.is_none(), "already merged");
                for id in &review_group.members {
                    ensure!(
                        !matches!(self.clause(id)?.status, Active { .. }),
                        "stack or integrate {id} first"
                    );
                }
                self.state.groups.get_mut(&group).unwrap().closed = true;
                group
            }
            /// 閉じたGroupで作業を再開する。
            Reopen { group } => {
                ensure!(self.group(&group)?.closed, "group is not closed");
                self.state.groups.get_mut(&group).unwrap().closed = false;
                group
            }
            /// 統合検証で発行されたチケットを承認する。
            Approve { group, accept } => {
                ensure!(
                    self.group(&group)?.verified.as_ref() == Some(&accept)
                        && self.group_ticket(&group)? == accept,
                    "verify group again"
                );
                self.state.groups.get_mut(&group).unwrap().approved = true;
                self.save()?;
                return output(json!({"ok":true,"group":group}));
            }
            /// 承認済みのGroupをBaseへ反映する。--accept で同時承認も可能。
            Merge { group, accept } => {
                let review_group = self.group(&group)?;
                let ticket = accept
                    .or_else(|| {
                        review_group
                            .approved
                            .then(|| review_group.verified.clone())
                            .flatten()
                    })
                    .context("approve group first")?;
                self.merge_group(&group, &ticket)?;
                return output(json!({"ok":true,"revision":self.state.revision}));
            }
            /// すべての統合済み変更を組み合わせて検査する。
            Verify { group } => return output(self.verify_group(&group)?),
            /// 統合差分または指定したClauseの差分を表示する。
            Diff { group, clause } => {
                let review_group = self.group(&group)?;
                let (before, after) = if let Some(id) = clause {
                    ensure!(review_group.members.contains(&id), "not a member");
                    self.step_pair(&id)?
                } else {
                    (
                        self.trees.get(&review_group.anchor)?,
                        self.trees.get(review_group.head())?,
                    )
                };
                self.base = before;
                return self.diff(&after);
            }
            /// Groupの現在の統合版を新しい出力先に展開する。
            Export { group, dest } => {
                self.base = self.trees.get(self.group(&group)?.head())?;
                return self.export(&dest);
            }
            Rebase { group } => {
                let mut review_group = self.group(&group)?.clone();
                ensure!(!review_group.closed, "group closed");
                ensure!(review_group.merged.is_none(), "already merged");
                for id in &review_group.members {
                    ensure!(
                        !matches!(self.clause(id)?.status, Active { .. }),
                        "stack or integrate {id} first"
                    );
                }
                let mut tree = self.base.clone();
                for (id, key) in &mut review_group.steps {
                    let (before, after) = self.step_pair(id)?;
                    tree = self.project(self.clause(id)?, &before, &after, &tree)?.0;
                    *key = self.trees.put(&tree)?;
                }
                review_group.anchor = self.state.base.clone();
                self.state.groups.insert(group.clone(), review_group);
                group
            }
            /// Group全体へのレビューコメントを追加する。
            Comment { group, body } => {
                ensure!(!body.trim().is_empty(), "empty comment");
                let review_group = self.state.groups.get_mut(&group).context("unknown group")?;
                let id = fresh(review_group.comments.iter().map(|comment| &comment.id));
                review_group.comments.push(ClauseComment {
                    id: id.clone(),
                    author: "user".into(),
                    body,
                });
                self.save()?;
                self.print_id(&id);
                return Ok(());
            }
            Create {
                title,
                depends,
                description,
            } => {
                ensure!(!title.trim().is_empty(), "empty group title");
                for dep in &depends {
                    self.group(dep)?;
                }
                let id = fresh(self.state.groups.keys());
                self.state.groups.insert(
                    id.clone(),
                    ReviewGroup {
                        closed: false,
                        description,
                        approved: false,
                        comments: vec![],
                        title,
                        depends,
                        anchor: self.state.base.clone(),
                        members: vec![],
                        steps: vec![],
                        verified: None,
                        merged: None,
                    },
                );
                self.save()?;
                self.print_id(&id);
                return Ok(());
            }
            List => return output(&self.state.groups),
            /// 指定したGroupの説明、所属、履歴を表示する。
            Show { group } => return output(self.group(&group)?),
            Add { group, clauses } => {
                ensure!(!self.group(&group)?.closed, "group closed");
                ensure!(self.group(&group)?.merged.is_none(), "group already merged");
                for id in clauses {
                    ensure!(self.group_of(&id).is_none(), "already grouped: {id}");
                    ensure!(
                        matches!(self.clause(&id)?.status, Stack),
                        "stack clause first: {id}"
                    );
                    self.state.groups.get_mut(&group).unwrap().members.push(id);
                }
                group
            }
            /// 待機中のClauseを削除せずにGroupから外す。
            Remove { group, clause } => {
                ensure!(!self.group(&group)?.closed, "group closed");
                ensure!(self.group_of(&clause) == Some(&group), "not a member");
                ensure!(
                    matches!(self.clause(&clause)?.status, Stack),
                    "stack clause first"
                );
                self.state
                    .groups
                    .get_mut(&group)
                    .unwrap()
                    .members
                    .retain(|member_id| member_id != &clause);
                group
            }
        };
        self.state.groups.get_mut(&key).unwrap().approved = false;
        self.state.groups.get_mut(&key).unwrap().verified = None;
        self.save()?;
        if self.json {
            output(json!({"ok":true,"group":key}))?
        }
        Ok(())
    }
}
