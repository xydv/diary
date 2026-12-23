use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone)]
pub struct RawCommit {
    pub hash: String,
    pub author_timestamp: String,
    pub subject: String,
    pub body: String,
}

/// Read all commits reachable from `HEAD` in a single `git log` invocation.
///
/// Returns an empty list if the repository is valid but has no commits yet.
pub fn read_commits(repo_path: &Path) -> Result<Vec<RawCommit>> {
    let head_check = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .with_context(|| {
            format!(
                "failed to execute git to inspect repository at '{}'",
                repo_path.display()
            )
        })?;

    if !head_check.status.success() {
        let stderr = String::from_utf8_lossy(&head_check.stderr);
        if stderr.contains("not a git repository") {
            bail!(
                "'{}' is not a Git repository: {}",
                repo_path.display(),
                stderr.trim()
            );
        }

        // Verify the directory is actually inside a Git work tree before assuming it is empty.
        let inside_check = Command::new("git")
            .arg("-C")
            .arg(repo_path)
            .args(["rev-parse", "--is-inside-work-tree"])
            .output()
            .with_context(|| {
                format!(
                    "failed to execute git to verify work tree at '{}'",
                    repo_path.display()
                )
            })?;

        if inside_check.status.success() {
            return Ok(Vec::new());
        }

        bail!(
            "failed to inspect Git repository at '{}': {}",
            repo_path.display(),
            stderr.trim()
        );
    }

    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["log", "-z", "--format=%H%x00%aI%x00%s%x00%b"])
        .output()
        .with_context(|| {
            format!(
                "failed to execute git log on repository at '{}'",
                repo_path.display()
            )
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "git log failed for '{}': {}",
            repo_path.display(),
            stderr.trim()
        );
    }

    parse_git_log(&output.stdout)
}

fn parse_git_log(bytes: &[u8]) -> Result<Vec<RawCommit>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }

    let mut fields: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();

    // `git log -z` terminates the final record with a null byte.
    if matches!(fields.last(), Some(last) if last.is_empty()) {
        fields.pop();
    }

    if !fields.len().is_multiple_of(4) {
        bail!(
            "unexpected git log output: expected multiple of 4 null-separated fields, got {}",
            fields.len()
        );
    }

    let mut commits = Vec::with_capacity(fields.len() / 4);
    for chunk in fields.chunks_exact(4) {
        let hash = String::from_utf8_lossy(chunk[0]).into_owned();
        let author_timestamp = String::from_utf8_lossy(chunk[1]).into_owned();
        let subject = String::from_utf8_lossy(chunk[2]).into_owned();
        let body = String::from_utf8_lossy(chunk[3]).into_owned();

        commits.push(RawCommit {
            hash,
            author_timestamp,
            subject,
            body,
        });
    }

    Ok(commits)
}
