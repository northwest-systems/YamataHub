//! 保存済みツリーから要求された編集箇所だけの履歴を復元する。
use super::*;

#[derive(Subcommand)]
pub(super) enum ScopeCmd {
    /// Groupを指定すると未マージの取り込みも含める。
    History {
        scope: String,
        #[arg(long)]
        group: Option<String>,
    },
}
impl Core {
    pub(super) fn scope_cmd(&self, cmd: ScopeCmd) -> Result<()> {
        let ScopeCmd::History { scope, group } = cmd;
        let s = Scope::parse(&scope)?;
        s.validate_shape()?;
        self.visible_scopes(std::slice::from_ref(&s))?;
        ensure!(
            !s.is_dir() || s.kind != ScopeKind::Comment,
            "specify one comment file"
        );
        let mut events = Vec::new();
        for entry in self.state.history.iter().skip(1) {
            if let Some((key, g)) = self.merged_group(entry.revision) {
                for (id, tree) in &g.steps {
                    events.push((Some(entry.revision), Some(key), Some(id), tree));
                }
            } else {
                events.push((
                    Some(entry.revision),
                    None,
                    entry.clause.as_ref(),
                    &entry.tree,
                ));
            }
        }
        if let Some(key) = &group {
            let g = self.state.groups.get(key).context("unknown group")?;
            if g.merged.is_none() {
                ensure!(g.anchor == self.state.base, "rebase group first");
                events.extend(
                    g.steps
                        .iter()
                        .map(|(id, tree)| (None, Some(key), Some(id), tree)),
                );
            }
        }
        let mut before = self.scope_digest(&s, &self.trees.get(&self.state.history[0].tree)?)?;
        let initial = before.clone();
        let mut rows = Vec::new();
        for (base, key, id, tree) in events {
            let after = self.scope_digest(&s, &self.trees.get(tree)?)?;
            if after != before {
                let revision = rows.len() + 1;
                rows.push(
                    json!({"revision":revision,"base_revision":base,"group":key,"clause":id,
                    "before":before,"after":after}),
                );
                before = after;
            }
        }
        output(
            json!({"scope":s.to_string(),"initial":initial,"revision":rows.len(),"history":rows}),
        )
    }
    fn scope_digest(&self, s: &Scope, tree: &Tree) -> Result<Option<String>> {
        if s.is_dir() {
            let subset: BTreeMap<_, _> = tree.iter().filter(|(p, _)| s.matches_file(p)).collect();
            return Ok(Some(files::digest(&serde_json::to_vec(&subset)?)));
        }
        let Some(blob) = tree.get(&s.file) else {
            return Ok(None);
        };
        if let Some(symbol) = &s.symbol {
            let src = self.objects.text(blob)?;
            let spans = s.elements(&src)?;
            return Ok(spans
                .get(symbol)
                .map(|span| files::digest(src[span.clone()].as_bytes())));
        }
        if s.kind == ScopeKind::Comment {
            let src = self.objects.text(blob)?;
            return Ok(Some(files::digest(&serde_json::to_vec(
                &scope::comment_text(&s.file, &src)?,
            )?)));
        }
        Ok(Some(files::digest(&serde_json::to_vec(blob)?)))
    }
}
