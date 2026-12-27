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
