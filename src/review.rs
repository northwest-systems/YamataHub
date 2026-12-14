use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pr: String, // レビュー対象のPR名（例: PR-01）
    revision: String, // レビューした差分全体の内容ハッシュ値（小文字16進64桁、別差分への誤適用防止）
    decision: Decision, // PR全体に対する最終判定（approved: 承認済み / changes_requested: 差し戻し）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    items: Option<Vec<ReviewItem>>, // 小項目ごとの個別判定リスト（旧形式データ互換のためOption）
    comments: Vec<Comment>, // コードの各行に付けたレビューコメント一覧
}
#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Approved, // 承認済み: すべての小項目を承認してPR全体を通した判定
    ChangesRequested, // 差し戻し: 1件以上の修正が必要なため戻した判定
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReviewItem {
    title: String, // レビュー小項目の見出し名
    decision: ItemDecision, // この小項目の判定（approved: 承認済み / changes_requested: 差し戻し / pending: 未判定）
}
#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ItemDecision {
    Approved, // 承認済み: この小項目の変更内容を認めた状態
    ChangesRequested, // 差し戻し: この小項目に修正を求めた状態
    Pending, // 未判定: まだ承認も差し戻しも選んでいない状態
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Comment {
    file: String, // コメントを付けたファイルの相対パス
    line: u64, // コメントを付けた行番号（1始まり）
    side: Side, // 追加行（+）へのコメントか削除行（-）へのコメントか
    text: String, // レビュアが記入したコメント本文
}
#[derive(Deserialize, Serialize)]
enum Side {
    #[serde(rename = "+")]
    Added, // 追加行（+）: このPRで新しく増えた行へのコメント
    #[serde(rename = "-")]
    Removed, // 削除行（-）: このPRで消された元の行へのコメント
}

fn valid_pr(pr: &str) -> bool {
    !pr.is_empty()
        && pr.len() <= 100
        && pr.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}
fn directory(repo: &Path, state: &Path, pr: &str) -> Result<PathBuf, Box<dyn Error>> {
    if !valid_pr(pr) { return Err("不正なPR識別子です".into()); }
    let canonical = fs::canonicalize(repo)?;
    let repo_name = canonical.to_str().ok_or("リポジトリのパスを文字列として扱えません")?;
    let digest = hex::encode(Sha256::digest(repo_name.as_bytes()));
    Ok(state.join("reviews").join(digest).join(pr))
}
fn validate(review: &Review, require_items: bool) -> Result<(), Box<dyn Error>> {
    if !valid_pr(&review.pr) { return Err("不正なPR識別子です".into()); }
    if review.revision.len() != 64 || !review.revision.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        return Err("revision は小文字16進数64桁で指定してください".into());
    }
    if review.comments.iter().any(|comment| {
        comment.file.trim().is_empty() || comment.line == 0 || comment.text.trim().is_empty()
    }) {
        return Err("コメントのファイル、行番号、本文を確認してください".into());
    }
    match &review.items {
        None if require_items => return Err("項目別の判定が必要です".into()),
        Some(items) => {
            if items.is_empty() { return Err("項目別の判定が空です".into()); }
            let mut titles = std::collections::HashSet::new();
            for item in items {
                let title = item.title.trim();
                if title.is_empty() || !titles.insert(title) {
                    return Err("項目名の空欄または重複があります".into());
                }
            }
            let consistent = match review.decision {
                Decision::Approved => items.iter().all(|item| item.decision == ItemDecision::Approved),
                Decision::ChangesRequested => items.iter().any(|item| item.decision == ItemDecision::ChangesRequested),
            };
            if !consistent { return Err("全体と項目別の判定が一致しません".into()); }
        }
        None => {}
    }
    Ok(())
}
pub fn record(repo: &Path, state: &Path, input: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let review: Review = serde_json::from_slice(&fs::read(input)?)?;
    validate(&review, true)?;
    let folder = directory(repo, state, &review.pr)?;
    fs::create_dir_all(&folder)?;
    let id = uuid::Uuid::new_v4();
    let temp = folder.join(format!(".{id}.tmp"));
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ");
    let target = folder.join(format!("{timestamp}-{id}.json"));
    let result = (|| -> Result<(), Box<dyn Error>> {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(&review)?)?;
        file.sync_all()?;
        fs::hard_link(&temp, &target)?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp);
    result?;
    Ok(target)
}
pub fn show(repo: &Path, state: &Path, pr: &str) -> Result<Vec<Review>, Box<dyn Error>> {
    let folder = directory(repo, state, pr)?;
    if !folder.exists() { return Ok(Vec::new()); }
    let mut paths = fs::read_dir(folder)?
        .map(|entry| entry.map(|item| item.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "json"));
    paths.sort();
    paths.into_iter().map(|path| {
        let review: Review = serde_json::from_slice(&fs::read(path)?)?;
        validate(&review, false)?;
        Ok(review)
    }).collect()
}
