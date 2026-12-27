//! Groupの所属と履歴はCoreと同じロックの下で更新する。
use super::*;

#[derive(Subcommand)]
pub(super) enum GroupCmd {
    /// 先行Groupは作成済みのものだけを指定できる。
    Create {
        title: String,
        #[arg(long, num_args=1..)]
        depends: Vec<String>,
    },
    List,
    Show {
        group: String,
    },
    /// 編集前のClauseを順序付きで登録する。
    Add {
        group: String,
        #[arg(required = true)]
        clauses: Vec<String>,
    },
    Remove {
        group: String,
        clause: String,
    },
}

impl Core {
    pub(super) fn integrate(&mut self, id: &str, accept: &str) -> Result<()> {
        self.select_group(id)?;
        let key = self.group_of(id).context("ungrouped clause")?.to_owned();
        let candidate = self.candidate(id)?;
        let tree = self.trees.put(&candidate)?;
        ensure!(
            matches!(&self.clause(id)?.status,Active{verified:Some(v),..} if v==accept)
                && self.ticket(id, &tree)? == accept,
            "verify again"
        );
        let g = self.state.groups.get_mut(&key).unwrap();
        g.steps.push((id.to_owned(), tree));
        g.verified = None;
        let revision = g.steps.len();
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
        let g = self.group(self.group_of(id).context("missing group")?)?;
        let mut before = &g.anchor;
        for (clause, after) in &g.steps {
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
            let g = self.group(key)?;
            if g.merged.is_none() {
                self.base = self.trees.get(g.head())?;
            }
        }
        Ok(())
    }
    pub(super) fn working_key(&self, id: &str) -> &str {
        self.group_of(id)
            .map(|k| self.state.groups[k].head())
            .unwrap_or(&self.state.base)
    }
    pub(super) fn group_of(&self, id: &str) -> Option<&str> {
        self.state
            .groups
            .iter()
            .find(|(_, g)| g.members.iter().any(|m| m == id))
            .map(|(key, _)| key.as_str())
    }
    pub(super) fn group(&self, key: &str) -> Result<&ReviewGroup> {
        self.state.groups.get(key).context("unknown group")
    }
    pub(super) fn group_cmd(mut self, cmd: GroupCmd) -> Result<()> {
        use GroupCmd::*;
        let key = match cmd {
            Create { title, depends } => {
                ensure!(!title.trim().is_empty(), "empty group title");
                for dep in &depends {
                    self.group(dep)?;
                }
                let id = fresh(self.state.groups.keys());
                self.state.groups.insert(
                    id.clone(),
                    ReviewGroup {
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
            Show { group } => return output(self.group(&group)?),
            Add { group, clauses } => {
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
            Remove { group, clause } => {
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
                    .retain(|m| m != &clause);
                group
            }
        };
        self.state.groups.get_mut(&key).unwrap().verified = None;
        self.save()?;
        if self.json {
            output(json!({"ok":true,"group":key}))?
        }
        Ok(())
    }
}
