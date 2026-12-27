//! 保存済みツリーから要求された編集箇所だけの履歴を復元する。
use super::*;

impl Core {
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
