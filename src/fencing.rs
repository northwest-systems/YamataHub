use crate::{
    spec::{Clause, SpecSnapshot},
    store::{AttemptRecord, RuntimeState, UnitRecord, UnitStatus},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FencingError {
    #[error("missing assigned clause {0}")]
    MissingClause(String), // タスクに割り当てた仕様IDが仕様書に見つからないエラー
    #[error("missing spec file digest for {0}")]
    MissingSpecDigest(String), // 仕様ファイルの改変検知用ハッシュが欠けているエラー
    #[error("dependency {0} has no accepted artifact")]
    UnreadyDependency(String), // 前提となる先行タスクの承認済み成果物がまだないエラー
    #[error("unsupported worktree entry {0:?}")]
    UnsupportedEntry(PathBuf), // シンボリックリンクなど許可されていない特殊ファイルが見つかったエラー
    #[error("attempt does not hold the active lease")]
    StaleLease, // すでに担当権を失った古い試行からの提出を拒否するエラー
    #[error("input digest changed")]
    StaleInput, // 作業開始後に仕様や前提コードが変わったため古い結果を拒否するエラー
    #[error("artifact digest changed")]
    StaleArtifact, // テスト合格や承認のあとにファイルが書き換わったため拒否するエラー
    #[error("missing passing evidence for this attempt")]
    InvalidEvidence, // この試行・この成果物に対応するテスト合格記録がないエラー
    #[error("missing approval for clause {0}")]
    MissingApproval(String), // 人間レビューが必要な仕様項目に対する承認記録が足りないエラー
    #[error(transparent)]
    Io(#[from] io::Error), // 成果物ファイルの読み取りや走査に失敗したI/Oエラー
    #[error(transparent)]
    Json(#[from] serde_json::Error), // ハッシュ計算用データのJSON変換に失敗したエラー
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarrierStage {
    SubmissionReceive, // 確認段階1: 作業結果の提出を受け取るとき（担当権・前提一致を確認）
    GateStart, // 確認段階2: 自動テストを開始する直前
    GateEnd, // 確認段階3: 自動テストが終わって合格記録を確定するとき
    ReviewApprove, // 確認段階4: 人間がレビュー承認を確定するとき（テスト合格済みも確認）
    PreIntegrate, // 確認段階5: 本線へマージする直前（テスト合格＋必要な人間承認すべてを確認）
}

#[derive(Debug)]
pub struct EvidenceBinding {
    pub evidence_id: String, // 自動テスト合格記録のID
    pub unit_id: String, // テスト対象となった作業タスクのID
    pub attempt_id: String, // テストを実行した試行のID
    pub input_digest: String, // テスト実行時の仕様・前提ハッシュ値
    pub artifact_digest: String, // テスト実行時の成果物ファイル群のハッシュ値
    pub all_checks_passed: bool, // 必須テストがすべて合格したか（true: 全合格 / false: 不合格あり）
}

#[derive(Debug)]
pub struct ClauseApproval {
    pub clause_id: String, // 人間が承認した仕様項目のID
    pub input_digest: String, // 承認した時点の仕様・前提ハッシュ値
    pub artifact_digest: String, // 承認した時点の成果物ハッシュ値（後から編集されると無効になる）
    pub approved_by: String, // 承認を行ったレビュアの名前
}

#[derive(Serialize)]
struct InputBinding<'a> {
    project_id: &'a str, // 対象プロジェクトのID
    base_commit: &'a str, // 作業開始時の基準GitコミットID
    assigned_clauses: BTreeMap<&'a str, &'a str>, // 担当する各仕様IDとそのファイルハッシュ値の対応表
    dependency_artifacts: BTreeMap<&'a str, &'a str>, // 前提タスクIDとその承認済み成果物ハッシュ値の対応表
    required_checks: BTreeMap<&'a str, &'a str>, // 必須テスト設定IDとその設定ファイルハッシュ値の対応表
}

pub fn compute_input_digest(
    spec: &SpecSnapshot,
    state: &RuntimeState,
    unit: &UnitRecord,
) -> Result<String, FencingError> {
    let mut input = InputBinding {
        project_id: &spec.project.project_id,
        base_commit: &unit.base_commit,
        assigned_clauses: BTreeMap::new(),
        dependency_artifacts: BTreeMap::new(),
        required_checks: BTreeMap::new(),
    };
    for id in &unit.assigned_clauses {
        let clause = assigned_clause(spec, id)?;
        input
            .assigned_clauses
            .insert(id, spec_digest(spec, "clauses", id)?);
        for check in &clause.verification.required_checks {
            input
                .required_checks
                .insert(check, spec_digest(spec, "checks", check)?);
        }
    }
    for id in &unit.depends_on {
        let digest = state
            .units
            .get(id)
            .filter(|dep| {
                matches!(
                    dep.status,
                    UnitStatus::Accepted | UnitStatus::Integrating | UnitStatus::Integrated
                )
            })
            .and_then(|dep| dep.accepted_artifact_digest.as_deref())
            .ok_or_else(|| FencingError::UnreadyDependency(id.clone()))?;
        input.dependency_artifacts.insert(id, digest);
    }
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&input)?)))
}

fn assigned_clause<'a>(spec: &'a SpecSnapshot, id: &str) -> Result<&'a Clause, FencingError> {
    spec.clauses
        .get(id)
        .ok_or_else(|| FencingError::MissingClause(id.into()))
}

fn spec_digest<'a>(
    spec: &'a SpecSnapshot,
    folder: &str,
    id: &str,
) -> Result<&'a str, FencingError> {
    let path = format!(".yamata/{folder}/{id}.toml");
    spec.file_digests
        .get(&path)
        .map(String::as_str)
        .ok_or(FencingError::MissingSpecDigest(path))
}

pub fn compute_artifact_digest(worktree_root: &Path) -> Result<String, FencingError> {
    let mut files = BTreeMap::new();
    collect_files(worktree_root, "", &mut files)?;
    let mut digest = Sha256::new();
    for (relative, path) in files {
        let bytes = fs::read(path)?;
        // Lengths delimit the path and contents even when file bytes contain delimiters.
        digest.update((relative.len() as u64).to_be_bytes());
        digest.update(relative.as_bytes());
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    }
    Ok(hex::encode(digest.finalize()))
}

fn collect_files(
    path: &Path,
    relative: &str,
    files: &mut BTreeMap<String, PathBuf>,
) -> Result<(), FencingError> {
    let metadata = fs::symlink_metadata(path)?;
    let linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        linked || metadata.file_attributes() & 0x400 != 0
    };
    if linked {
        return Err(FencingError::UnsupportedEntry(path.into()));
    }
    if metadata.is_dir() {
        if !relative.is_empty() && path.file_name().is_some_and(|name| name == ".git") {
            return Ok(());
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| FencingError::UnsupportedEntry(entry.path()))?;
            let child = if relative.is_empty() {
                name.into()
            } else {
                format!("{relative}/{name}")
            };
            collect_files(&entry.path(), &child, files)?;
        }
    } else if metadata.is_file() && !relative.is_empty() {
        if relative != "UNIT.md" {
            files.insert(relative.into(), path.into());
        }
    } else {
        return Err(FencingError::UnsupportedEntry(path.into()));
    }
    Ok(())
}

pub fn validate_barrier(
    stage: BarrierStage,
    spec: &SpecSnapshot,
    unit: &UnitRecord,
    attempt: &AttemptRecord,
    live_input_digest: &str,
    live_artifact_digest: &str,
    evidence: Option<&EvidenceBinding>,
    approvals: &[ClauseApproval],
) -> Result<(), FencingError> {
    if unit.active_lease_nonce.as_deref() != Some(attempt.lease_nonce.as_str())
        || attempt.unit_id != unit.unit_id
    {
        return Err(FencingError::StaleLease);
    }
    if attempt.input_digest != live_input_digest {
        return Err(FencingError::StaleInput);
    }
    if !matches!(
        stage,
        BarrierStage::ReviewApprove | BarrierStage::PreIntegrate
    ) {
        return Ok(());
    }

    let evidence = evidence
        .filter(|binding| {
            binding.unit_id == unit.unit_id
                && binding.attempt_id == attempt.attempt_id
                && binding.all_checks_passed
        })
        .ok_or(FencingError::InvalidEvidence)?;
    if evidence.input_digest != live_input_digest {
        return Err(FencingError::StaleInput);
    }
    if evidence.artifact_digest != live_artifact_digest {
        return Err(FencingError::StaleArtifact);
    }
    for id in &unit.assigned_clauses {
        if !assigned_clause(spec, id)?.requires_human_review() {
            continue;
        }
        let mut matching = approvals
            .iter()
            .filter(|approval| &approval.clause_id == id)
            .peekable();
        if matching.peek().is_none() {
            return Err(FencingError::MissingApproval(id.clone()));
        }
        let mut current_input = matching
            .filter(|approval| approval.input_digest == live_input_digest)
            .peekable();
        if current_input.peek().is_none() {
            return Err(FencingError::StaleInput);
        }
        if !current_input.any(|approval| approval.artifact_digest == live_artifact_digest) {
            return Err(FencingError::StaleArtifact);
        }
    }
    Ok(())
}
