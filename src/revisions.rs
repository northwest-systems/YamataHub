//! 保存済みツリーから要求された編集箇所だけの履歴を復元する。
use super::*;

#[derive(Subcommand)]
pub(super) enum ScopeCmd {
    /// 指定した箇所の直前の版と比較する。
    Diff {
        scope: String,
        revision: usize,
        #[arg(long)]
        group: Option<String>,
    },
    /// Groupを指定すると未マージの取り込みも含める。
    History {
        scope: String,
        #[arg(long)]
        group: Option<String>,
    },
}
impl Core {
    pub(super) fn scope_cmd(&self, cmd: ScopeCmd) -> Result<()> {
        let (scope, group, wanted) = match cmd {
            ScopeCmd::History { scope, group } => (scope, group, None),
            ScopeCmd::Diff {
                scope,
                revision,
                group,
            } => (scope, group, Some(revision)),
        };
        let target_scope = Scope::parse(&scope)?;
        target_scope.validate_shape()?;
        self.visible_scopes(std::slice::from_ref(&target_scope))?;
        ensure!(
            !target_scope.is_dir() || target_scope.kind != ScopeKind::Comment,
            "specify one comment file"
        );
        let mut events = Vec::new();
        for entry in self.state.history.iter().skip(1) {
            if let Some((key, review_group)) = self.merged_group(entry.revision) {
                for (id, tree) in &review_group.steps {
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
            let review_group = self.state.groups.get(key).context("unknown group")?;
            if review_group.merged.is_none() {
                ensure!(review_group.anchor == self.state.base, "rebase group first");
                events.extend(
                    review_group
                        .steps
                        .iter()
                        .map(|(id, tree)| (None, Some(key), Some(id), tree)),
                );
            }
        }
        let mut prior = self.trees.get(&self.state.history[0].tree)?;
        let mut before = self.scope_digest(&target_scope, &prior)?;
        let initial = before.clone();
        let mut rows = Vec::new();
        for (base, key, id, tree) in events {
            let current = self.trees.get(tree)?;
            if !target_scope.is_dir()
                && prior.get(&target_scope.file) == current.get(&target_scope.file)
            {
                continue;
            }
            let after = self.scope_digest(&target_scope, &current)?;
            if after != before {
                let revision = rows.len() + 1;
                if wanted == Some(revision) {
                    ensure!(!target_scope.is_dir(), "specify previous_text single file");
                    let previous_text = self.scope_text(&target_scope, &prior)?;
                    let current_text = self.scope_text(&target_scope, &current)?;
                    if self.json {
                        return output(
                            json!({"scope":target_scope.to_string(),"revision":revision,"clause":id,"before":previous_text,"after":current_text}),
                        );
                    }
                    Self::unified(
                        &target_scope.to_string(),
                        previous_text.as_deref().unwrap_or_default(),
                        current_text.as_deref().unwrap_or_default(),
                    );
                    return Ok(());
                }
                rows.push(
                    json!({"revision":revision,"base_revision":base,"group":key,"clause":id,
                    "before":before,"after":after}),
                );
                before = after;
            }
            prior = current;
        }
        ensure!(wanted.is_none(), "unknown scope revision");
        output(
            json!({"scope":target_scope.to_string(),"initial":initial,"revision":rows.len(),"history":rows}),
        )
    }
    fn scope_text(&self, target_scope: &Scope, tree: &Tree) -> Result<Option<String>> {
        let Some(blob) = tree.get(&target_scope.file) else {
            return Ok(None);
        };
        let src = self.objects.text(blob)?;
        if let Some(symbol) = &target_scope.symbol {
            return Ok(target_scope
                .elements(&src)?
                .get(symbol)
                .map(|span| src[span.clone()].to_owned()));
        }
        if target_scope.kind == ScopeKind::Comment {
            return Ok(Some(
                scope::comment_text(&target_scope.file, &src)?.join("\n"),
            ));
        }
        Ok(Some(src))
    }
    fn scope_digest(&self, target_scope: &Scope, tree: &Tree) -> Result<Option<String>> {
        if target_scope.is_dir() {
            let subset: BTreeMap<_, _> = tree
                .iter()
                .filter(|(file_path, _)| target_scope.matches_file(file_path))
                .collect();
            return Ok(Some(files::digest(&serde_json::to_vec(&subset)?)));
        }
        let Some(blob) = tree.get(&target_scope.file) else {
            return Ok(None);
        };
        if let Some(symbol) = &target_scope.symbol {
            let src = self.objects.text(blob)?;
            let spans = target_scope.elements(&src)?;
            return Ok(spans
                .get(symbol)
                .map(|span| files::digest(src[span.clone()].as_bytes())));
        }
        if target_scope.kind == ScopeKind::Comment {
            let src = self.objects.text(blob)?;
            return Ok(Some(files::digest(&serde_json::to_vec(
                &scope::comment_text(&target_scope.file, &src)?,
            )?)));
        }
        Ok(Some(files::digest(&serde_json::to_vec(blob)?)))
    }
}
