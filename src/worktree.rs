use crate::{
    fencing::{FencingError, compute_input_digest},
    spec::{ClauseOrigin, SpecSnapshot},
    store::{AttemptRecord, ExternalStore, StoreError, UnitRecord, UnitStatus},
};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum WorktreeError {
    #[error(transparent)]
    Io(#[from] io::Error), // 作業フォルダ作成やファイルコピー時のI/Oエラー
    #[error(transparent)]
    Store(#[from] StoreError), // 外部状態ストアの読み書き・ロック失敗
    #[error(transparent)]
    Fencing(#[from] FencingError), // 前提一致や担当権チェックの失敗
    #[error("{0}")]
    Invalid(String), // 未コミット変更が残っている・不正なタスク状態などの操作拒否
    #[error("git failed: {0}")]
    Git(String), // 裏で呼び出したgitコマンドの失敗メッセージ
}

fn git(repo: &Path, args: &[&str]) -> Result<Vec<u8>, WorktreeError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(WorktreeError::Git(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    Ok(output.stdout)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub fn prepare_attempt_worktree(
    repo_root: &Path,
    state_root: &Path,
    project_id: &str,
    unit_id: &str,
    attempt_id: &str,
    base_ref: &str,
) -> Result<PathBuf, WorktreeError> {
    if ![project_id, unit_id, attempt_id]
        .iter()
        .all(|id| valid_id(id))
    {
        return Err(WorktreeError::Invalid("invalid worktree ID".into()));
    }
    let parent = state_root.join(project_id).join("wt");
    fs::create_dir_all(&parent)?;
    let parent = fs::canonicalize(parent)?;
    #[cfg(windows)]
    let parent = PathBuf::from(
        parent
            .to_string_lossy()
            .strip_prefix(r"\\?\")
            .unwrap_or(&parent.to_string_lossy())
            .to_owned(),
    );
    let path = parent.join(format!("{unit_id}-{attempt_id}"));
    let branch = format!("yamata/{unit_id}-{attempt_id}");
    git(
        repo_root,
        &[
            "worktree",
            "add",
            "-B",
            &branch,
            path.to_str()
                .ok_or_else(|| WorktreeError::Invalid("non-UTF-8 worktree path".into()))?,
            base_ref,
        ],
    )?;
    Ok(path)
}
fn shell_word(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:-".contains(&b))
    {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}
pub fn write_unit_handover_md(
    wt_path: &Path,
    spec: &SpecSnapshot,
    unit: &UnitRecord,
    attempt: &AttemptRecord,
    last_note: Option<&str>,
) -> Result<PathBuf, WorktreeError> {
    let mut text = format!(
        "# Unit handover\n\nUnit ID: {}\n\nAttempt ID: {}\n\nBase Commit: {}\n\nInput Digest: {}\n",
        unit.unit_id, attempt.attempt_id, unit.base_commit, attempt.input_digest
    );
    if let Some(note) = last_note {
        text.push_str(&format!("\nLast note: {note}\n"));
    }
    text.push_str("\n## Assigned clauses\n");
    let mut writes = BTreeSet::new();
    let mut protected = BTreeSet::new();
    let mut checks = BTreeSet::new();
    for id in &unit.assigned_clauses {
        let clause = spec
            .clauses
            .get(id)
            .ok_or_else(|| WorktreeError::Invalid(format!("missing clause {id}")))?;
        let marker = if clause.origin == ClauseOrigin::Assumption {
            " [ASK/Assumption]"
        } else {
            ""
        };
        text.push_str(&format!(
            "\n### {}{}\n\n{}\n\nOrigin: {:?}\n",
            id, marker, clause.statement, clause.origin
        ));
        for example in &clause.expected.examples {
            text.push_str(&format!(
                "\nExample: {}\n\nInput: {}\n\nExpected: {}\n",
                example.case, example.input, example.expected
            ));
        }
        writes.extend(clause.authorization.write.iter());
        checks.extend(clause.verification.required_checks.iter());
    }
    for id in &checks {
        let check = spec
            .checks
            .get(*id)
            .ok_or_else(|| WorktreeError::Invalid(format!("missing check {id}")))?;
        protected.extend(check.protected_inputs.iter());
    }
    text.push_str("\n## Allowed write paths\n");
    for path in writes {
        text.push_str(&format!("- {path}\n"));
    }
    text.push_str("\n## Protected/forbidden paths\n\nOnly the allowed write paths above may be changed. Protected inputs:\n");
    for path in protected {
        text.push_str(&format!("- {path}\n"));
    }
    text.push_str("\n## Verification commands\n");
    for id in checks {
        let check = &spec.checks[id];
        text.push_str(&format!(
            "\n```sh\n{}\n```\n",
            check
                .command
                .iter()
                .map(|s| shell_word(s))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    text.push_str("\n## Offline emergency completion\n\nFinish the changes in this worktree and run the verification commands above. Review `git status` and `git diff`, then stage only authorized files with `git add <paths>` and commit with `git commit`. In the main repository, check out the intended integration branch and run `git merge <this-worktree-branch>`; resolve conflicts and rerun verification. Use `git branch --show-current` here to find the branch name. Do not add UNIT.md to the commit.\n");
    let path = wt_path.join("UNIT.md");
    fs::write(&path, text)?;
    Ok(path)
}
pub fn glob_matches(pattern: &str, rel_posix: &str) -> bool {
    let pat = pattern.trim().replace('\\', "/");
    let pat = pat.trim_start_matches("./");
    if pat.is_empty() {
        return false;
    }
    fn match_tokens(p: &[&str], s: &[&str]) -> bool {
        if p.is_empty() {
            return s.is_empty();
        }
        if p[0] == "**" {
            return match_tokens(&p[1..], s) || (!s.is_empty() && match_tokens(p, &s[1..]));
        }
        if s.is_empty() {
            return false;
        }
        if seg_match(p[0].as_bytes(), s[0].as_bytes()) {
            match_tokens(&p[1..], &s[1..])
        } else {
            false
        }
    }
    fn seg_match(p: &[u8], s: &[u8]) -> bool {
        if p.is_empty() {
            return s.is_empty();
        }
        match p[0] {
            b'*' => seg_match(&p[1..], s) || (!s.is_empty() && seg_match(p, &s[1..])),
            b'?' => !s.is_empty() && seg_match(&p[1..], &s[1..]),
            c => !s.is_empty() && c == s[0] && seg_match(&p[1..], &s[1..]),
        }
    }
    let p_segs: Vec<&str> = pat.split('/').filter(|x| !x.is_empty()).collect();
    let s_segs: Vec<&str> = rel_posix.split('/').filter(|x| !x.is_empty()).collect();
    match_tokens(&p_segs, &s_segs) || rel_posix == pat || rel_posix.starts_with(&format!("{pat}/"))
}

pub(crate) fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn carry_over_walk(
    base_old: &Path,
    cur_old: &Path,
    base_new: &Path,
    allow_globs: &[String],
    protected_globs: &[String],
) {
    let Ok(entries) = fs::read_dir(cur_old) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == ".git" || name == ".yamata" || name == "UNIT.md" {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) {
            continue;
        }
        if meta.is_dir() {
            carry_over_walk(base_old, &path, base_new, allow_globs, protected_globs);
        } else if meta.is_file() {
            let Ok(rel) = path.strip_prefix(base_old) else {
                continue;
            };
            let rel_posix = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            let allowed = allow_globs.iter().any(|g| glob_matches(g, &rel_posix));
            let protected = protected_globs.iter().any(|g| glob_matches(g, &rel_posix));
            if allowed && !protected {
                let dest = base_new.join(rel);
                if let Some(parent) = dest.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::copy(&path, &dest);
            }
        }
    }
}

fn carry_over(
    old: &Path,
    new: &Path,
    spec: &SpecSnapshot,
    unit: &UnitRecord,
) -> Result<(), WorktreeError> {
    if !old.exists() {
        return Ok(());
    }
    let mut allow_globs = Vec::new();
    let mut protected_globs = vec![".yamata/**".to_string()];
    for id in &unit.assigned_clauses {
        let clause = spec
            .clauses
            .get(id)
            .ok_or_else(|| WorktreeError::Invalid(format!("missing clause {id}")))?;
        allow_globs.extend(clause.authorization.write.iter().cloned());
        for chk_id in &clause.verification.required_checks {
            if let Some(chk) = spec.checks.get(chk_id) {
                protected_globs.extend(chk.protected_inputs.iter().cloned());
            }
        }
    }
    carry_over_walk(old, old, new, &allow_globs, &protected_globs);
    Ok(())
}
pub fn takeover_unit(
    repo_root: &Path,
    state_root: &Path,
    spec: &SpecSnapshot,
    store: &ExternalStore,
    unit_id: &str,
    worker_stopped: bool,
    last_note: Option<&str>,
) -> Result<(PathBuf, PathBuf), WorktreeError> {
    let state = store.load_state()?;
    let unit = state
        .units
        .get(unit_id)
        .ok_or_else(|| WorktreeError::Invalid(format!("unknown unit {unit_id}")))?
        .clone();
    let old = unit
        .active_attempt_id
        .as_ref()
        .and_then(|id| state.attempts.get(id))
        .cloned();
    if old
        .as_ref()
        .is_some_and(|attempt| attempt.executor == "human")
    {
        return Err(WorktreeError::Invalid(format!(
            "{unit_id} は人間が作業中です。先に yamata release {unit_id} を実行してください"
        )));
    }
    let digest = compute_input_digest(spec, &state, &unit)?;
    let revoked = store.commit_mutation(state.seq, |state| {
        let unit = state.units.get_mut(unit_id).unwrap();
        unit.active_lease_nonce = None;
        unit.active_attempt_id = None;
        if let Some(old) = &old {
            if let Some(attempt) = state.attempts.get_mut(&old.attempt_id) {
                attempt.quarantined = true;
            }
            if !state.cleanup_pending.contains(&old.worktree_path) {
                state.cleanup_pending.push(old.worktree_path.clone());
            }
        }
    })?;
    let attempt_id = format!("human-{}", revoked.seq);
    let path = prepare_attempt_worktree(
        repo_root,
        state_root,
        &spec.project.project_id,
        unit_id,
        &attempt_id,
        unit.resume_commit.as_deref().unwrap_or(&unit.base_commit),
    )?;
    if let Some(old) = &old {
        carry_over(Path::new(&old.worktree_path), &path, spec, &unit)?;
    }
    let attempt = AttemptRecord {
        attempt_id: attempt_id.clone(),
        unit_id: unit_id.into(),
        executor: "human".into(),
        worktree_path: path.to_string_lossy().into_owned(),
        lease_nonce: uuid::Uuid::new_v4().to_string(),
        input_digest: digest,
        artifact_digest: None,
        quarantined: false,
    };
    let handover = write_unit_handover_md(&path, spec, &unit, &attempt, last_note)?;
    store.commit_mutation(revoked.seq, |state| {
        let unit = state.units.get_mut(unit_id).unwrap();
        unit.active_attempt_id = Some(attempt_id.clone());
        unit.active_lease_nonce = Some(attempt.lease_nonce.clone());
        unit.status = UnitStatus::Running;
        state.attempts.insert(attempt_id, attempt);
    })?;
    if worker_stopped {
        if let Some(old) = old {
            if git(
                repo_root,
                &["worktree", "remove", "--force", &old.worktree_path],
            )
            .is_ok()
            {
                store.mutate_state(|state| {
                    state
                        .cleanup_pending
                        .retain(|path| path != &old.worktree_path)
                })?;
            }
        }
    }
    Ok((path, handover))
}

pub fn release_unit(store: &ExternalStore, unit_id: &str) -> Result<String, WorktreeError> {
    let state = store.load_state()?;
    let unit = state
        .units
        .get(unit_id)
        .ok_or_else(|| WorktreeError::Invalid(format!("ユニット {unit_id} が見つかりません")))?;
    let attempt = unit
        .active_attempt_id
        .as_ref()
        .and_then(|id| state.attempts.get(id))
        .filter(|attempt| {
            unit.status == UnitStatus::Running
                && attempt.executor == "human"
                && attempt.unit_id == unit_id
                && unit.active_attempt_id.as_ref() == Some(&attempt.attempt_id)
                && unit.active_lease_nonce.as_ref() == Some(&attempt.lease_nonce)
                && !attempt.quarantined
        })
        .ok_or_else(|| {
            WorktreeError::Invalid(format!("{unit_id} に有効な人間の引き継ぎがありません"))
        })?;
    let path = Path::new(&attempt.worktree_path);
    let top = git(path, &["rev-parse", "--show-toplevel"])?;
    let top = String::from_utf8(top).map_err(|_| {
        WorktreeError::Invalid("作業ディレクトリのパスが UTF-8 ではありません".into())
    })?;
    if fs::canonicalize(path)? != fs::canonicalize(top.trim_end_matches(['\r', '\n']))? {
        return Err(WorktreeError::Invalid(format!(
            "{} が Git Worktree のルートではありません",
            path.display()
        )));
    }
    let branch = git(path, &["symbolic-ref", "--quiet", "HEAD"]).map_err(|_| {
        WorktreeError::Invalid(format!(
            "{} で作業コミットをブランチに保存してから、解除を再実行してください",
            path.display()
        ))
    })?;
    if !branch.starts_with(b"refs/heads/") {
        return Err(WorktreeError::Invalid(format!(
            "{} で作業コミットをブランチに保存してください",
            path.display()
        )));
    }
    let commit = git(path, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let commit = String::from_utf8_lossy(&commit).trim().to_owned();
    let status = git(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?;
    if !status.is_empty() && status != b"?? UNIT.md\0" {
        return Err(WorktreeError::Invalid(format!(
            "{} に未コミットの変更があります。git status で確認し、引き継ぐファイルを git add と git commit で保存してから、解除を再実行してください",
            path.display()
        )));
    }
    let previous = unit.resume_commit.as_deref().unwrap_or(&unit.base_commit);
    git(
        path,
        &["merge-base", "--is-ancestor", "--", previous, &commit],
    )
    .map_err(|_| {
        WorktreeError::Invalid(format!(
            "{} の作業コミットに前回の開始コミット {previous} が含まれていません",
            path.display()
        ))
    })?;

    store.commit_mutation(state.seq, |state| {
        let unit = state.units.get_mut(unit_id).unwrap();
        unit.active_attempt_id = None;
        unit.active_lease_nonce = None;
        unit.status = UnitStatus::Ready;
        unit.resume_commit = Some(commit.clone());
        state
            .attempts
            .get_mut(&attempt.attempt_id)
            .unwrap()
            .quarantined = true;
    })?;
    Ok(commit)
}
