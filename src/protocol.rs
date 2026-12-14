use crate::{
    spec::{CheckPolicy, Clause, SpecSnapshot},
    store::UnitRecord,
    worktree::{glob_matches, is_reparse_or_symlink},
};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use thiserror::Error;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum StdioRequest {
    NeedContext { fragments: Vec<ContextFragment> }, // 外部AIからの「指定ファイルの特定行を読ませてほしい」という要求
    NeedVerification { // 外部AIからの「指定テストを実行して結果だけ教えてほしい」という要求
        check_id: String, // 実行したい登録済み自動テスト設定のID（任意のシェルコマンドは不可）
        candidate_patch: String, // テスト時に仮適用して試したい変更パッチ差分
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContextFragment {
    pub path: String, // 読み取りを要求するファイルの相対パス（/区切り、..や予約名は不可）
    pub start_line: u32, // 読み取る開始行番号（1以上）
    pub end_line: u32, // 読み取る終了行番号（start_line以上）
}

#[derive(Debug, Error)]
pub enum RequestError {
    #[error("担当 Clause {0} が仕様に登録されていません")]
    MissingClause(String), // タスクに割り当てた仕様IDが仕様書に見つからないエラー
    #[error("NeedContext のファイルまたは行範囲が無効です")]
    InvalidFragment, // 空要求・不正なパス・開始行>終了行などの形式エラー
    #[error("ファイルの参照は許可されていません")]
    ContextDenied, // 読み取り＋外部送信の両権限がないファイルや外部リンク参照の拒否
    #[error("チェックはこのユニットに許可されていません")]
    CheckDenied, // 担当仕様に許可されていないテストIDの実行拒否
    #[error(transparent)]
    Io(#[from] io::Error), // 対象ファイルの存在確認や実パス解決時のI/Oエラー
}

fn assigned_clauses<'spec>(
    spec: &'spec SpecSnapshot,
    unit: &UnitRecord,
) -> Result<Vec<&'spec Clause>, RequestError> {
    unit.assigned_clauses.iter().map(|id| {
        spec.clauses.get(id).ok_or_else(|| RequestError::MissingClause(id.clone()))
    }).collect()
}

/// Checks authorization and the current filesystem layout for the whole request.
/// A caller that reads later must enforce containment when opening the files.
pub fn authorize_context(
    spec: &SpecSnapshot,
    unit: &UnitRecord,
    root: &Path,
    fragments: &[ContextFragment],
) -> Result<(), RequestError> {
    if fragments.is_empty() {
        return Err(RequestError::InvalidFragment);
    }
    let clauses = assigned_clauses(spec, unit)?;
    let metadata = fs::symlink_metadata(root)?;
    if is_reparse_or_symlink(&metadata) || !metadata.is_dir() {
        return Err(RequestError::ContextDenied);
    }
    let root = fs::canonicalize(root)?;
    for fragment in fragments {
        let path = fragment.path.as_str();
        if fragment.start_line == 0 || fragment.end_line < fragment.start_line
            || !path.split('/').all(valid_component)
        {
            return Err(RequestError::InvalidFragment);
        }
        let permitted = clauses.iter().any(|clause| {
            clause.authorization.read.iter().any(|pattern| glob_matches(pattern, path))
                && clause.authorization.export.iter().any(|pattern| glob_matches(pattern, path))
        });
        if !permitted {
            return Err(RequestError::ContextDenied);
        }
        let mut candidate = root.clone();
        let mut components = path.split('/').peekable();
        while let Some(component) = components.next() {
            candidate.push(component);
            let metadata = fs::symlink_metadata(&candidate)?;
            let expected_type = if components.peek().is_some() { metadata.is_dir() } else { metadata.is_file() };
            if is_reparse_or_symlink(&metadata) || !expected_type {
                return Err(RequestError::ContextDenied);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.is_file() && metadata.nlink() != 1 {
                    return Err(RequestError::ContextDenied);
                }
            }
        }
        let canonical = fs::canonicalize(candidate)?;
        if canonical.strip_prefix(&root).ok() != Some(Path::new(path)) {
            return Err(RequestError::ContextDenied);
        }
    }
    Ok(())
}

fn valid_component(component: &str) -> bool {
    if component.is_empty() || component.ends_with([' ', '.'])
        || component.eq_ignore_ascii_case(".git")
        || component.chars().any(|character| character.is_control() || "\\:<>\"|?*".contains(character))
    {
        return false;
    }
    let stem = component.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|number| matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

pub fn authorize_check<'spec>(
    spec: &'spec SpecSnapshot,
    unit: &UnitRecord,
    check_id: &str,
) -> Result<&'spec CheckPolicy, RequestError> {
    let clauses = assigned_clauses(spec, unit)?;
    let allowed = clauses.iter().any(|clause| {
        clause.verification.required_checks.iter().any(|id| id == check_id)
    });
    spec.checks.get(check_id).filter(|policy| allowed && policy.check_id == check_id)
        .ok_or(RequestError::CheckDenied)
}
