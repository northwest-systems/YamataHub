//! 編集区分ごとに予約、検査、統合、退避と復元の条件を定める。
//! 予約した本体の間にある部分は元のファイルとバイト単位で一致する必要がある。
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ops::Range};
use tree_sitter::Parser;

use crate::files::{self, Blob, Objects, Tree};
use ScopeKind::*;

/// 編集を許可する対象の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    /// UTF-8 文書全体。
    Doc,
    /// ソース中のコメントのみ。
    Comment,
    /// 既存のトップレベル関数本体。
    Fn,
    /// 登録済みテストを含むテストファイルまたはテスト関数。
    Test,
    /// バイナリを含む任意のファイル全体。
    File,
}
impl ScopeKind {
    /// コマンドの接頭辞を編集区分に変換する。
    pub fn from_prefix(prefix: &str) -> Result<Self> {
        Ok(match prefix {
            "doc" => Doc,
            "comment" => Comment,
            "fn" => Fn,
            "test" => Test,
            "file" => File,
            _ => bail!("unknown scope kind: {prefix}"),
        })
    }
    /// 区分の正規表記を返す。
    pub fn prefix(self) -> &'static str {
        match self {
            Doc => "doc",
            Comment => "comment",
            Fn => "fn",
            Test => "test",
            File => "file",
        }
    }
    /// ファイル単位の差分を退避時と復元時に同じ条件で検査する。
    fn verify_whole(
        self,
        path: &str,
        old: Option<&Blob>,
        new: Option<&Blob>,
        objects: &Objects,
    ) -> Result<()> {
        match self {
            Doc => {
                validate_document(path)?;
                if let Some(blob) = new {
                    ensure!(!blob.executable, "executable document: {path}");
                    ensure!(
                        !objects.text(blob)?.contains('\0'),
                        "binary document: {path}"
                    );
                }
            }
            Comment => {
                let before = old.context("missing original")?;
                let after = new.context("cannot remove scoped file")?;
                ensure!(
                    before.executable == after.executable,
                    "mode change outside scope"
                );
                verify_comments_only(path, &objects.text(before)?, &objects.text(after)?)?;
            }
            Test | File => {}
            Fn => bail!("fn scope requires #function"),
        }
        Ok(())
    }
}

/// ファイルと任意の要素名を指定する編集範囲。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// 許可する変更の種類。
    pub kind: ScopeKind,
    /// プロジェクトからの相対パス。
    pub file: String,
    /// 対象要素名。ファイル単位の場合は省略する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
}
impl std::fmt::Display for Scope {
    /// 省略せずに再入力できる形式で表示する。
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}:{}", self.kind.prefix(), self.file)?;
        if let Some(name) = &self.symbol {
            write!(out, "#{name}")?;
        }
        Ok(())
    }
}
impl Scope {
    /// 区分の省略時は要素名の有無で関数またはファイルと判断する。
    pub fn parse(raw: &str) -> Result<Self> {
        let (kind, rest) = match raw.split_once(':') {
            Some((prefix, rest)) => (ScopeKind::from_prefix(prefix)?, rest),
            None => (if raw.contains('#') { Fn } else { File }, raw),
        };
        ensure!(
            !rest.ends_with('/') || !rest.contains('#'),
            "directory scope forbids #symbol"
        );
        let (file, symbol) = rest
            .split_once('#')
            .map_or((rest, None), |(file, name)| (file, Some(name.into())));
        let scope = Self {
            kind,
            file: file.into(),
            symbol,
        };
        scope.validate_shape()?;
        Ok(scope)
    }
    /// 区分ごとにパス、拡張子、要素名の組み合わせを制限する。
    pub fn validate_shape(&self) -> Result<()> {
        if let Some(dir) = self.file.strip_suffix('/') {
            ensure!(self.symbol.is_none(), "directory scope forbids #symbol");
            ensure!(self.kind != Fn, "fn scope requires #function");
            return files::valid_path(dir);
        }
        files::valid_path(&self.file)?;
        if let Some(name) = &self.symbol {
            ensure!(!name.is_empty() && !name.contains('#'), "invalid symbol");
        }
        match self.kind {
            Doc | Comment | File => ensure!(
                self.symbol.is_none(),
                "{} scope forbids #symbol",
                self.kind.prefix()
            ),
            Fn => ensure!(self.symbol.is_some(), "fn scope requires #function"),
            Test => {}
        }
        match self.kind {
            Doc => validate_document(&self.file)?,
            Comment | Fn => {
                language(&self.file)?;
            }
            Test if self.symbol.is_some() => {
                language(&self.file)?;
            }
            Test | File => {}
        }
        Ok(())
    }
    /// 末尾の区切りでフォルダ指定を識別する。
    pub fn is_dir(&self) -> bool {
        self.file.ends_with('/')
    }
    /// 編集対象に実際のファイルが含まれるか調べる。
    pub fn matches_file(&self, path: &str) -> bool {
        if self.is_dir() {
            path.to_lowercase().starts_with(&self.file.to_lowercase())
        } else {
            self.file.eq_ignore_ascii_case(path)
        }
    }
    /// 別関数への回帰検査も同じファイルなら実行する。
    pub fn same_or_overlapping_file(&self, other: &Self) -> bool {
        self.conflicts(other)
            || self
                .file
                .trim_end_matches('/')
                .eq_ignore_ascii_case(other.file.trim_end_matches('/'))
    }
    /// 同一ファイル内の異なる関数だけは並行編集を許す。
    pub fn conflicts(&self, other: &Self) -> bool {
        let a = self.file.trim_end_matches('/').to_lowercase();
        let b = other.file.trim_end_matches('/').to_lowercase();
        if a != b {
            return a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"));
        }
        if self.is_dir() || other.is_dir() {
            return true;
        }
        let isolated = |s: &Scope| matches!(s.kind, Fn | Test) && s.symbol.is_some();
        !isolated(self) || !isolated(other) || self.symbol == other.symbol
    }
    /// 既存の構文や要素を必要とする予約を開始前に検査する。
    pub fn validate_base(&self, base: &Tree, objects: &Objects) -> Result<()> {
        self.validate_shape()?;
        if let Some(dir) = self.file.strip_suffix('/') {
            ensure!(
                !base.keys().any(|p| p.to_lowercase() == dir.to_lowercase()),
                "file exists at directory path"
            );
            if self.kind == Comment {
                let mut found = false;
                for (path, blob) in base {
                    if self.matches_file(path) && language(path).is_ok() {
                        syntax(path, &objects.text(blob)?)?;
                        found = true;
                    }
                }
                ensure!(found, "no supported source files");
            }
            return Ok(());
        }
        if self.kind == Comment || self.symbol.is_some() {
            let src = objects.text(base.get(&self.file).context("unknown file")?)?;
            if let Some(name) = &self.symbol {
                ensure!(
                    self.elements(&src)?.contains_key(name),
                    "unknown function {name}"
                );
            } else {
                syntax(&self.file, &src)?;
            }
        }
        Ok(())
    }
    /// 区分に対応する要素の位置を取得する。
    pub fn elements(&self, src: &str) -> Result<BTreeMap<String, Range<usize>>> {
        match self.kind {
            Fn | Test => bodies(&self.file, src),
            _ => bail!("unsupported symbol scope"),
        }
    }
    /// 復元対象と現在の編集許可が一致するか確認する。
    pub fn covers(&self, kind: ScopeKind, file: &str, symbol: Option<&str>) -> bool {
        self.matches_file(file)
            && ((self.kind == kind
                && (self.symbol.as_deref() == symbol
                    || self.kind == Test && self.symbol.is_none()))
                || self.kind == File && matches!(kind, Doc | Comment | Fn))
    }
}
/// 指定パス自身またはその配下かを大文字小文字を区別せず調べる。
pub fn path_matches_dir(dir_without_slash: &str, candidate: &str) -> bool {
    let dir = dir_without_slash.to_lowercase();
    let path = candidate.to_lowercase();
    path == dir || path.starts_with(&format!("{dir}/"))
}
/// 文書として編集できる拡張子に限定する。
fn validate_document(path: &str) -> Result<()> {
    ensure!(
        matches!(
            extension(path).as_str(),
            "md" | "markdown" | "txt" | "rst" | "adoc"
        ),
        "doc scope requires a document path"
    );
    Ok(())
}

/// 末尾のファイル名から小文字の拡張子を取り出す。
fn extension(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}
/// 対応する構文解析器と関数宣言のノード名を選ぶ。
fn language(path: &str) -> Result<(tree_sitter::Language, &'static str)> {
    let (lang, kind) = match extension(path).as_str() {
        "rs" => (tree_sitter_rust::LANGUAGE, "function_item"),
        "py" => (tree_sitter_python::LANGUAGE, "function_definition"),
        "js" | "mjs" | "cjs" => (tree_sitter_javascript::LANGUAGE, "function_declaration"),
        _ => bail!("unsupported syntax for {path}; reserve the whole file"),
    };
    Ok((lang.into(), kind))
}
/// 構文エラーのない木と関数宣言の種別を返す。
fn syntax(path: &str, src: &str) -> Result<(tree_sitter::Tree, &'static str)> {
    let (lang, kind) = language(path)?;
    let mut parser = Parser::new();
    parser.set_language(&lang)?;
    let tree = parser.parse(src, None).context("parser stopped")?;
    ensure!(!tree.root_node().has_error(), "invalid syntax: {path}");
    Ok((tree, kind))
}
/// コメントとして子孫ごと比較から除くノードを言語別に判定する。
fn is_comment_node(lang: &str, kind: &str) -> bool {
    match lang {
        "rs" => matches!(kind, "line_comment" | "block_comment" | "doc_comment"),
        "py" | "js" | "mjs" | "cjs" => kind == "comment",
        _ => false,
    }
}
/// コメント本文と順序だけを対象にし、行番号の変化は無視する。
pub(crate) fn comment_text<'source>(path: &str, src: &'source str) -> Result<Vec<&'source str>> {
    let (tree, _) = syntax(path, src)?;
    let lang = extension(path);
    let mut cursor = tree.walk();
    let mut comments = vec![];
    loop {
        let node = cursor.node();
        if is_comment_node(&lang, node.kind()) {
            comments.push(&src[node.byte_range()]);
        } else if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(comments);
            }
        }
    }
}
/// コメントを除いた子の順序、フィールド名、葉の原文を再帰的に比較する。
fn same_code(
    lang: &str,
    left: tree_sitter::Node,
    old: &str,
    right: tree_sitter::Node,
    new: &str,
) -> bool {
    if left.kind() != right.kind() {
        return false;
    }
    if left.child_count() == 0 && right.child_count() == 0 {
        return old[left.byte_range()] == new[right.byte_range()];
    }
    let mut lc = left.walk();
    let mut rc = right.walk();
    let mut a = left
        .children(&mut lc)
        .enumerate()
        .filter(|(_, n)| !is_comment_node(lang, n.kind()));
    let mut b = right
        .children(&mut rc)
        .enumerate()
        .filter(|(_, n)| !is_comment_node(lang, n.kind()));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some((i, x)), Some((j, y)))
                if left.field_name_for_child(i as u32) == right.field_name_for_child(j as u32)
                    && same_code(lang, x, old, y, new) => {}
            _ => return false,
        }
    }
}
/// 編集前後の構文を検査し、コメント以外の変更を拒否する。
pub fn verify_comments_only(path: &str, old: &str, new: &str) -> Result<()> {
    let (before, _) = syntax(path, old)?;
    let (after, _) = syntax(path, new)?;
    ensure!(
        same_code(
            &extension(path),
            before.root_node(),
            old,
            after.root_node(),
            new
        ),
        "non-comment changes outside comment scope: {path}"
    );
    Ok(())
}

/// トップレベル関数の本体を名前で索引付けする。
pub fn bodies(path: &str, src: &str) -> Result<BTreeMap<String, Range<usize>>> {
    let (tree, kind) = syntax(path, src)?;
    let root = tree.root_node();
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

use DraftChange::*;
/// 退避前後の内容を比較して復元するための差分。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum DraftChange {
    /// ファイル内の指定要素だけの変更。
    Symbol {
        /// 退避時の編集区分。
        kind: ScopeKind,
        /// 関数を含むファイルの相対パス。
        file: String,
        /// 編集した関数の名前。
        symbol: String,
        /// 作業開始時の関数本体。
        old_body: String,
        /// 退避時の関数本体。
        new_body: String,
    },
    /// ファイル全体の変更。
    Whole {
        /// 退避時の編集区分。
        kind: ScopeKind,
        /// 変更したファイルの相対パス。
        file: String,
        /// 作業開始時のファイル情報。追加時は空。
        old: Option<Blob>,
        /// 退避時のファイル情報。削除時は空。
        new: Option<Blob>,
    },
}

/// 同じパスの変更を最新のツリーに統合し、編集区分付きの退避差分を作る。
pub fn project_file(
    p: &str,
    scopes: &[&Scope],
    a: Option<&Blob>,
    b: Option<&Blob>,
    merged: &mut Tree,
    objects: &Objects,
    changes: &mut Vec<DraftChange>,
) -> Result<()> {
    if let Some(scope) = scopes.iter().find(|s| s.symbol.is_none()) {
        ensure!(a == merged.get(p), "both edited {p}");
        scope.kind.verify_whole(p, a, b, objects)?;
        changes.push(Whole {
            kind: scope.kind,
            file: p.to_owned(),
            old: a.cloned(),
            new: b.cloned(),
        });
        if let Some(blob) = b {
            merged.insert(p.to_owned(), blob.clone());
        } else {
            merged.remove(p);
        }
    } else {
        let names: Vec<_> = scopes.iter().filter_map(|s| s.symbol.as_deref()).collect();
        let old = a.context("missing original")?;
        let new = b.context("cannot remove scoped file")?;
        ensure!(
            old.executable == new.executable,
            "mode change outside scope"
        );
        let live = merged.get(p).context("file deleted")?;
        let before = objects.text(old)?;
        let after = objects.text(new)?;
        let result = integrate(p, &names, &before, &after, &objects.text(live)?)?;
        let left = scopes[0].elements(&before)?;
        let right = scopes[0].elements(&after)?;
        for scope in scopes {
            let name = scope.symbol.as_deref().context("missing symbol")?;
            let old_body = &before[left[name].clone()];
            let new_body = &after[right[name].clone()];
            if old_body != new_body {
                changes.push(Symbol {
                    kind: scope.kind,
                    file: p.to_owned(),
                    symbol: name.into(),
                    old_body: old_body.into(),
                    new_body: new_body.into(),
                });
            }
        }
        merged.insert(
            p.to_owned(),
            objects.put(result.as_bytes(), live.executable)?,
        );
    }
    Ok(())
}

/// 退避時の編集区分と現在の予約を照合し、競合のない差分だけを復元する。
pub fn apply_changes(
    scopes: &[Scope],
    current: &Tree,
    changes: &[DraftChange],
    objects: &Objects,
) -> Result<Tree> {
    restore_changes(scopes, current, changes, objects, false)
}

/// Adapt 時も対象と権限を確認し、全ファイルを検査し終えるまで作業コピーは変更しない。
pub fn restore_changes(
    scopes: &[Scope],
    current: &Tree,
    changes: &[DraftChange],
    objects: &Objects,
    adapt: bool,
) -> Result<Tree> {
    let mut next = current.clone();
    let mut groups = BTreeMap::new();
    for change in changes {
        match change {
            Whole {
                kind,
                file,
                old,
                new,
            } => {
                ensure!(
                    scopes.iter().any(|s| s.covers(*kind, file, None)),
                    "outside scope: {file}"
                );
                if adapt && current.get(file) != old.as_ref() {
                    let conflict = format!("draft conflict on {file}");
                    let original = old.as_ref().context(conflict.clone())?;
                    let live = current.get(file).context(conflict.clone())?;
                    let saved = new.as_ref().context(conflict.clone())?;
                    ensure!(
                        original.executable == live.executable
                            && original.executable == saved.executable,
                        "{conflict}: mode changed"
                    );
                    kind.verify_whole(file, Some(original), Some(saved), objects)?;
                    let combined = adapt_text(
                        &objects.text(original).context(conflict.clone())?,
                        &objects.text(live).context(conflict.clone())?,
                        &objects.text(saved).context(conflict.clone())?,
                    )
                    .with_context(|| conflict)?;
                    let merged = objects.put(combined.as_bytes(), live.executable)?;
                    kind.verify_whole(file, Some(live), Some(&merged), objects)?;
                    next.insert(file.clone(), merged);
                    continue;
                }
                ensure!(
                    current.get(file) == old.as_ref(),
                    "draft conflict on {file}"
                );
                kind.verify_whole(file, old.as_ref(), new.as_ref(), objects)?;
                if let Some(blob) = new {
                    next.insert(file.clone(), blob.clone());
                } else {
                    next.remove(file);
                }
            }
            Symbol {
                kind,
                file,
                symbol,
                old_body,
                new_body,
            } => {
                ensure!(
                    scopes.iter().any(|s| s.covers(*kind, file, Some(symbol))),
                    "outside scope: {file}#{symbol}"
                );
                groups
                    .entry(file)
                    .or_insert_with(Vec::new)
                    .push((symbol, old_body, new_body));
            }
        }
    }
    for (file, items) in groups {
        let conflict = format!("draft conflict on {file}#{}", items[0].0);
        let blob = current.get(file).context(conflict.clone())?;
        let mut src = objects.text(blob).context(conflict.clone())?;
        let spans = bodies(file, &src).context(conflict)?;
        let mut edits = vec![];
        for &(name, old, new) in &items {
            let span = spans
                .get(name)
                .with_context(|| format!("draft conflict on {file}#{name}"))?;
            ensure!(&src[span.clone()] == old, "draft conflict on {file}#{name}");
            edits.push((span, new));
        }
        edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        for (span, new) in edits {
            src.replace_range(span.clone(), new);
        }
        let after = bodies(file, &src)?;
        for (name, _, new) in items {
            ensure!(
                after
                    .get(name)
                    .is_some_and(|span| &src[span.clone()] == new),
                "body boundaries shifted"
            );
        }
        next.insert(file.clone(), objects.put(src.as_bytes(), blob.executable)?);
    }
    Ok(next)
}

/// 先行編集を残すため、両方の編集区間を共通の元ファイルの行番号で比較する。
/// 同じ場所への異なる挿入や、置換範囲内への挿入は順序を推測せず拒否する。
fn adapt_text(original: &str, current: &str, saved: &str) -> Result<String> {
    ensure!(
        ![original, current, saved]
            .iter()
            .any(|text| text.contains('\0')),
        "binary file"
    );
    let mut edits = Vec::new();
    for version in [current, saved] {
        let diff = similar::TextDiff::from_lines(original, version);
        for operation in diff.ops() {
            if operation.tag() != similar::DiffTag::Equal {
                let replacement = diff.new_slices()[operation.new_range()].concat();
                edits.push((operation.old_range(), replacement));
            }
        }
    }
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    edits.dedup();
    let lines: Vec<_> = original.split_inclusive('\n').collect();
    let mut result = String::new();
    let mut cursor = 0;
    let mut insertion = None;
    for (range, replacement) in edits {
        ensure!(
            range.start >= cursor && insertion != Some(range.start),
            "overlapping changes at line {}",
            range.start + 1
        );
        result.push_str(&lines[cursor..range.start].concat());
        result.push_str(&replacement);
        cursor = range.end;
        insertion = range.is_empty().then_some(range.start);
    }
    result.push_str(&lines[cursor..].concat());
    Ok(result)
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

    /// 全区分と旧省略形を正規化し、無効な形状は受け付けない。
    #[test]
    fn scope_syntax() {
        for raw in [
            "doc:README.MD",
            "comment:lib.rs",
            "fn:cart.py#subtotal",
            "test:test.py",
            "test:test.py#test_cart",
            "file:assets/logo.png",
            "doc:docs/",
            "comment:src/",
            "file:assets/",
            "test:tests/",
        ] {
            let scope = Scope::parse(raw).unwrap();
            assert_eq!(scope.to_string(), raw);
            let json = serde_json::to_string(&scope).unwrap();
            assert_eq!(serde_json::from_str::<Scope>(&json).unwrap(), scope);
        }
        assert_eq!(Scope::parse("app.py#a").unwrap().to_string(), "fn:app.py#a");
        assert_eq!(Scope::parse("app.py").unwrap().to_string(), "file:app.py");
        for (raw, msg) in [
            ("json:x", "unknown scope kind: json"),
            ("doc:cart.py", "doc scope requires a document path"),
            ("fn:app.py", "fn scope requires #function"),
            ("fn:src/", "fn scope requires #function"),
            ("test:tests/#x", "directory scope forbids #symbol"),
        ] {
            assert_eq!(Scope::parse(raw).unwrap_err().to_string(), msg);
        }
        for raw in [
            "doc:a.md#x",
            "file:x#y",
            "comment:a.rs#f",
            "comment:a.md",
            "fn:a.txt#f",
            "test:a.txt#f",
            "test:a.py#",
            "file:../x",
            "/",
            "src//",
        ] {
            assert!(Scope::parse(raw).is_err(), "{raw}");
        }
        let scope = Scope::parse("test:app.py#a").unwrap();
        assert!(!scope.conflicts(&Scope::parse("fn:APP.py#b").unwrap()));
        for raw in [
            "fn:APP.py#a",
            "comment:app.py",
            "test:app.py",
            "file:app.py/sub",
        ] {
            assert!(scope.conflicts(&Scope::parse(raw).unwrap()));
        }
    }

    /// Rust の文書コメントの親と内部ノードを実際の文法で確認する。
    #[test]
    fn rust_doc_nodes() {
        for (comment, kind) in [
            ("/// doc\n", "line_comment"),
            ("//! doc\n", "line_comment"),
            ("/** doc */", "block_comment"),
        ] {
            let (tree, _) = syntax("lib.rs", comment).unwrap();
            let node = tree.root_node().named_child(0).unwrap();
            assert_eq!(node.kind(), kind);
            assert!(
                node.named_children(&mut node.walk())
                    .any(|n| n.kind() == "doc_comment")
            );
        }
    }

    /// コメントの増減と書き換えを許し、匿名トークンやブロック構造の差も検出する。
    #[test]
    fn comments_only() {
        for (file, src, comments) in [
            (
                "lib.rs",
                "fn run(x:i32)->i32{x+1}",
                &[
                    "// old\n",
                    "/* old */",
                    "/// old\n",
                    "//! old\n",
                    "/** old */",
                ][..],
            ),
            ("app.py", "def run(x):\n    return x+1\n", &["# old\n"][..]),
            (
                "app.js",
                "function run(x){return x+1;}",
                &["// old\n", "/* old */", "/** old */"][..],
            ),
        ] {
            for comment in comments {
                let before = format!("{comment}{src}");
                let after = before.replace("old", "new");
                verify_comments_only(file, src, &before).unwrap();
                verify_comments_only(file, &before, &after).unwrap();
                verify_comments_only(file, &after, src).unwrap();
            }
            for changed in [
                src.replace('1', "2"),
                src.replace('+', "-"),
                src.replacen('x', "arg", 1),
                src.replace('x', "other"),
            ] {
                assert!(
                    verify_comments_only(file, src, &changed)
                        .unwrap_err()
                        .to_string()
                        .contains("non-comment changes")
                );
            }
        }
        for (file, before, after) in [
            ("app.py", "if ok:\n    a()\n    b()", "if ok:\n    a()\nb()"),
            ("app.py", "\"doc\"", "\"changed\""),
            (
                "lib.rs",
                "#[doc=\"one\"] fn a(){}",
                "#[doc=\"two\"] fn a(){}",
            ),
            ("app.mjs", "const value='x';", "const value='y';"),
            ("app.cjs", "function run(){}", "function run({"),
        ] {
            assert!(verify_comments_only(file, before, after).is_err());
        }
    }

    /// コメントが式の途中に入ってもフィールド対応を維持する。
    #[test]
    fn embedded_comments() {
        for (path, old, new) in [
            (
                "app.js",
                "const result = x + y;",
                "const result = /* 説明 */ x + y;",
            ),
            (
                "lib.rs",
                "fn run(){let n = 42;}",
                "fn run(){let n = /* 数 */ 42;}",
            ),
            ("app.py", "x = (1 + 2)", "x = (1 + # 説明\n 2)"),
        ] {
            verify_comments_only(path, old, new).unwrap();
        }
    }

    /// 退避元の制約は復元先のファイル全体が編集可能でも有効とする。
    #[test]
    fn draft_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let objects = Objects(dir.path().into());
        let original = objects.put(b"x = 1", false).unwrap();
        let base = Tree::from([("app.py".into(), original.clone())]);
        let scopes = [Scope::parse("file:app.py").unwrap()];
        for (kind, src, mode, msg) in [
            (Comment, "x = 2", false, "non-comment changes"),
            (Comment, "x = 1", true, "mode change"),
            (Test, "x = 1", false, "outside scope"),
        ] {
            let change = Whole {
                kind,
                file: "app.py".into(),
                old: Some(original.clone()),
                new: Some(objects.put(src.as_bytes(), mode).unwrap()),
            };
            assert!(
                apply_changes(&scopes, &base, &[change], &objects)
                    .unwrap_err()
                    .to_string()
                    .contains(msg)
            );
        }
        let doc = objects.put(b"text", true).unwrap();
        assert!(
            Doc.verify_whole("notes.md", None, Some(&doc), &objects)
                .is_err()
        );
        assert!(
            !Scope::parse("test:app.py#a")
                .unwrap()
                .covers(Test, "app.py", None)
        );
        assert!(
            Scope::parse("test:app.py")
                .unwrap()
                .covers(Test, "app.py", Some("a"))
        );
        assert!(!scopes[0].covers(Test, "app.py", Some("a")));
        assert!(scopes[0].covers(Fn, "app.py", Some("a")));
    }
}
