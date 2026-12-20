//! 関数本体の予約は構文木の一つのノードに対応する。
//! 予約した本体の間にある部分は元のファイルとバイト単位で一致する必要がある。
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::Range};
use tree_sitter::Parser;

/// ファイル全体または一つの関数本体を指定する編集範囲。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// プロジェクトのルートから見た対象ファイルの相対パス。
    pub file: String,
    /// 編集する関数名。未指定ならファイル全体を対象とする。
    pub function: Option<String>,
}

impl Scope {
    /// パスと任意の関数名を読み取り、編集範囲に変換する。
    pub fn parse(raw: &str) -> Result<Self> {
        let (path, function) = match raw.split_once('#') {
            Some((p, f)) => {
                ensure!(!f.is_empty(), "missing function");
                (p, Some(f.to_owned()))
            }
            None => (raw, None),
        };
        crate::files::valid_path(path)?;
        Ok(Self {
            file: path.into(),
            function,
        })
    }

    /// 同じファイルに対する二つの編集範囲が重なるかを判定する。
    pub fn conflicts(&self, other: &Self) -> bool {
        self.file.eq_ignore_ascii_case(&other.file)
            && (self.function.is_none()
                || other.function.is_none()
                || self.function == other.function)
    }
}

/// 構文木からトップレベル関数の名前と本体のバイト範囲を抽出する。
pub fn bodies(path: &str, src: &str) -> Result<BTreeMap<String, Range<usize>>> {
    let (lang, kind) = match path.rsplit('.').next() {
        Some("rs") => (tree_sitter_rust::LANGUAGE, "function_item"),
        Some("py") => (tree_sitter_python::LANGUAGE, "function_definition"),
        Some("js" | "mjs" | "cjs") => (tree_sitter_javascript::LANGUAGE, "function_declaration"),
        _ => bail!("unsupported syntax for {path}; reserve the whole file"),
    };
    let mut parser = Parser::new();
    parser.set_language(&lang.into())?;
    let tree = parser.parse(src, None).context("parser stopped")?;
    let root = tree.root_node();
    ensure!(!root.has_error(), "invalid syntax: {path}");
    let mut result = BTreeMap::new();
    let mut cursor = root.walk();
    for node in root.named_children(&mut cursor) {
        if node.kind() != kind {
            continue;
        }
        let name = &src[node
            .child_by_field_name("name")
            .context("unnamed function")?
            .byte_range()];
        let body = node
            .child_by_field_name("body")
            .context("missing body")?
            .byte_range();
        ensure!(
            !body.is_empty() && result.insert(name.into(), body).is_none(),
            "ambiguous function {name}"
        );
    }
    Ok(result)
}

// 指定された関数名の順に本体のバイト範囲を取得する。
fn ranges(path: &str, src: &str, names: &[&str]) -> Result<Vec<Range<usize>>> {
    let index = bodies(path, src)?;
    names
        .iter()
        .map(|name| {
            index
                .get(*name)
                .cloned()
                .with_context(|| format!("missing {path}#{name}"))
        })
        .collect()
}

// 置換位置がずれないように末尾側から関数本体を差し替える。
fn render(src: &str, spans: &[Range<usize>], values: &[&str]) -> String {
    let mut out = src.to_owned();
    let mut edits: Vec<_> = spans.iter().zip(values).collect();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    for (r, v) in edits {
        out.replace_range(r.clone(), v);
    }
    out
}

/// 各版で関数の位置を調べ直し、予約範囲外の変更と競合を拒否して本体だけを統合する。
pub fn integrate(
    path: &str,
    names: &[&str],
    old: &str,
    draft: &str,
    latest: &str,
) -> Result<String> {
    let before = ranges(path, old, names)?;
    let edited = ranges(path, draft, names)?;
    let current = ranges(path, latest, names)?;
    let mut values = Vec::new();
    for ((a, b), c) in before.iter().zip(&edited).zip(&current) {
        ensure!(
            old[a.clone()] == latest[c.clone()],
            "reserved body changed in Base"
        );
        values.push(&draft[b.clone()]);
    }
    ensure!(
        render(old, &before, &values) == draft,
        "outside scope: {path}"
    );
    let merged = render(latest, &current, &values);
    let after = ranges(path, &merged, names)?;
    for (span, value) in after.iter().zip(values) {
        ensure!(&merged[span.clone()] == value, "body boundaries shifted");
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    // 予約した関数本体だけが置換され、他の関数の変更が保たれることを確認する。
    #[test]
    fn body_only_replaces_exact_node() {
        for old in [
            "fn a(){one();}\nfn b(){two();}",
            "function a(){one();}\nfunction b(){two();}",
        ] {
            let file = if old.starts_with("fn") {
                "a.rs"
            } else {
                "a.js"
            };
            let draft = old.replace("one", "new_one");
            let latest = old.replace("two", "new_two");
            assert_eq!(
                integrate(file, &["a"], old, &draft, &latest).unwrap(),
                latest.replace("one", "new_one")
            );
            assert!(integrate(file, &["a"], old, &latest, old).is_err());
            assert!(integrate(file, &["a"], old, &draft, &draft).is_err());
        }
    }
    // 予約した関数間の変更と重複する関数名が拒否されることを確認する。
    #[test]
    fn disjoint_reservations_dont_grant_intervening_text() {
        let src = "fn a(){}\nconst K:i32=1;\nfn b(){}";
        assert!(integrate("a.rs", &["a", "b"], src, &src.replace('1', "2"), src).is_err());
        assert!(bodies("a.rs", "fn a(){}fn a(){}").is_err());
    }
}
