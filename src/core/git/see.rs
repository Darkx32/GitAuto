use std::collections::HashMap;

use color_eyre::eyre::{Context, eyre};
use git2::{BranchType, DiffFormat, DiffOptions, Oid, Sort, Status, StatusOptions};

use crate::core::git::helper::{FileChange, get_git_data};

pub struct StatusEntry {
    pub path: String,
    pub label: &'static str,
    pub additions: usize,
    pub deletions: usize,
}

pub struct RepoStatus {
    pub branch: String,
    pub ahead: usize,
    pub behind: usize,
    pub staged: Vec<StatusEntry>,
    pub modified: Vec<StatusEntry>,
    pub deleted: Vec<StatusEntry>,
    pub untracked: Vec<StatusEntry>,
    pub conflicted: Vec<StatusEntry>,
}

impl RepoStatus {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty()
            && self.modified.is_empty()
            && self.deleted.is_empty()
            && self.untracked.is_empty()
            && self.conflicted.is_empty()
    }
}

pub struct CommitSummary {
    pub id: String,
    pub short_id: String,
    pub summary: String,
    pub author: String,
    pub timestamp: i64,
    pub refs: Vec<String>,
}

pub struct BranchInfo {
    pub name: String,
    pub is_head: bool,
    pub is_default: bool,
    pub last_commit_short: String,
    pub last_commit_summary: String,
    pub last_commit_time: i64,
}

fn resolve_default_branch(repo: &git2::Repository) -> Option<String> {
    if let Ok(reference) = repo.find_reference("refs/remotes/origin/HEAD") {
        if let Ok(Some(target)) = reference.symbolic_target() {
            if let Some(name) = target.strip_prefix("refs/remotes/origin/") {
                return Some(name.to_string());
            }
        }
    }

    if let Ok(config) = repo.config() {
        if let Ok(configured) = config.get_string("init.defaultBranch") {
            if repo.find_branch(&configured, BranchType::Local).is_ok() {
                return Some(configured);
            }
        }
    }

    for candidate in ["main", "master"] {
        if repo.find_branch(candidate, BranchType::Local).is_ok() {
            return Some(candidate.to_string());
        }
    }

    None
}

pub fn is_on_default_branch() -> color_eyre::Result<bool> {
    let git_data = get_git_data()?;
    let repo = &git_data.repo;

    let Some(default_branch) = resolve_default_branch(repo) else {
        return Ok(false);
    };

    let current = match repo.head() {
        Ok(head) if head.is_branch() => head.shorthand().ok().map(str::to_string),
        _ => None,
    };

    Ok(current.as_deref() == Some(default_branch.as_str()))
}

pub fn get_actual_branch() -> color_eyre::Result<String> {
    let git_data = get_git_data()?;
    let head = git_data.repo.head().context("Failed to read HEAD")?;

    Ok(head
        .shorthand()
        .map(str::to_string)
        .unwrap_or_else(|_| "HEAD".to_string()))
}

pub fn get_last_commit() -> color_eyre::Result<String> {
    let git_data = get_git_data()?;
    let head = git_data.repo.head().context("Failed to read HEAD")?;
    let commit = head.peel_to_commit()?;

    Ok(commit.message().unwrap_or("").to_string())
}

fn collect_diff_stats(diff: &git2::Diff<'_>) -> color_eyre::Result<HashMap<String, (usize, usize)>> {
    let mut stats: HashMap<String, (usize, usize)> = HashMap::new();

    diff.print(DiffFormat::Patch, |delta, _hunk, line| {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().into_owned());

        if let Some(path) = path {
            let entry = stats.entry(path).or_insert((0, 0));
            match line.origin() {
                '+' => entry.0 += 1,
                '-' => entry.1 += 1,
                _ => {}
            }
        }
        true
    })?;

    Ok(stats)
}

pub fn get_repo_status() -> color_eyre::Result<RepoStatus> {
    let git_data = get_git_data()?;
    let repo = &git_data.repo;

    let (branch, ahead, behind) = match repo.head() {
        Ok(head) => {
            let name = if head.is_branch() {
                head.shorthand().unwrap_or("HEAD").to_string()
            } else {
                "HEAD (detached)".to_string()
            };

            let (ahead, behind) = head
                .shorthand()
                .ok()
                .and_then(|b| repo.find_branch(b, BranchType::Local).ok())
                .and_then(|local| {
                    let local_oid = local.get().target()?;
                    let upstream = local.upstream().ok()?;
                    let upstream_oid = upstream.get().target()?;
                    repo.graph_ahead_behind(local_oid, upstream_oid).ok()
                })
                .unwrap_or((0, 0));

            (name, ahead, behind)
        }
        Err(_) => ("unborn".to_string(), 0, 0),
    };

    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let staged_diff = repo.diff_tree_to_index(head_tree.as_ref(), None, None)?;
    let staged_stats = collect_diff_stats(&staged_diff)?;

    let mut wd_opts = DiffOptions::new();
    wd_opts
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    let workdir_diff = repo.diff_index_to_workdir(None, Some(&mut wd_opts))?;
    let workdir_stats = collect_diff_stats(&workdir_diff)?;

    let mut status_opts = StatusOptions::new();
    status_opts
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true);

    let statuses = repo.statuses(Some(&mut status_opts))?;

    let mut staged = Vec::new();
    let mut modified = Vec::new();
    let mut deleted = Vec::new();
    let mut untracked = Vec::new();
    let mut conflicted = Vec::new();

    for entry in statuses.iter() {
        let s = entry.status();
        let Ok(path) = entry.path() else {
            continue;
        };

        if s.contains(Status::CONFLICTED) {
            conflicted.push(StatusEntry {
                path: path.to_string(),
                label: "conflicted",
                additions: 0,
                deletions: 0,
            });
            continue;
        }

        if s.intersects(
            Status::INDEX_NEW
                | Status::INDEX_MODIFIED
                | Status::INDEX_DELETED
                | Status::INDEX_RENAMED
                | Status::INDEX_TYPECHANGE,
        ) {
            let label = if s.contains(Status::INDEX_NEW) {
                "new"
            } else if s.contains(Status::INDEX_DELETED) {
                "deleted"
            } else if s.contains(Status::INDEX_RENAMED) {
                "renamed"
            } else if s.contains(Status::INDEX_TYPECHANGE) {
                "typechange"
            } else {
                "modified"
            };
            let (additions, deletions) = staged_stats.get(path).copied().unwrap_or((0, 0));
            staged.push(StatusEntry {
                path: path.to_string(),
                label,
                additions,
                deletions,
            });
        }

        if s.contains(Status::WT_NEW) {
            let (additions, deletions) = workdir_stats.get(path).copied().unwrap_or((0, 0));
            untracked.push(StatusEntry {
                path: path.to_string(),
                label: "untracked",
                additions,
                deletions,
            });
        } else if s.contains(Status::WT_DELETED) {
            let (additions, deletions) = workdir_stats.get(path).copied().unwrap_or((0, 0));
            deleted.push(StatusEntry {
                path: path.to_string(),
                label: "deleted",
                additions,
                deletions,
            });
        } else if s.intersects(Status::WT_MODIFIED | Status::WT_RENAMED | Status::WT_TYPECHANGE) {
            let label = if s.contains(Status::WT_RENAMED) {
                "renamed"
            } else if s.contains(Status::WT_TYPECHANGE) {
                "typechange"
            } else {
                "modified"
            };
            let (additions, deletions) = workdir_stats.get(path).copied().unwrap_or((0, 0));
            modified.push(StatusEntry {
                path: path.to_string(),
                label,
                additions,
                deletions,
            });
        }
    }

    Ok(RepoStatus {
        branch,
        ahead,
        behind,
        staged,
        modified,
        deleted,
        untracked,
        conflicted,
    })
}

pub fn get_commit_log(limit: usize) -> color_eyre::Result<Vec<CommitSummary>> {
    let git_data = get_git_data()?;
    let repo = &git_data.repo;

    let mut ref_map: HashMap<Oid, Vec<String>> = HashMap::new();
    if let Ok(references) = repo.references() {
        for reference in references.flatten() {
            let Ok(name) = reference.shorthand() else {
                continue;
            };
            if reference.is_remote() {
                continue;
            }
            let target_oid = reference
                .peel_to_commit()
                .ok()
                .map(|c| c.id())
                .or_else(|| reference.target());

            if let Some(oid) = target_oid {
                let label = if reference.is_tag() {
                    format!("tag: {}", name)
                } else {
                    name.to_string()
                };
                ref_map.entry(oid).or_default().push(label);
            }
        }
    }

    let mut revwalk = repo.revwalk()?;
    revwalk.push_head().context("Repository has no commits yet")?;
    revwalk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;

    let mut commits = Vec::new();
    for oid_res in revwalk.take(limit) {
        let oid = oid_res?;
        let commit = repo.find_commit(oid)?;
        let full_id = oid.to_string();
        let short_id = full_id.chars().take(7).collect();
        let summary = commit
            .summary()
            .ok()
            .flatten()
            .unwrap_or("(no message)")
            .to_string();
        let author = commit.author().name().unwrap_or("unknown").to_string();
        let timestamp = commit.time().seconds();
        let refs = ref_map.remove(&oid).unwrap_or_default();

        commits.push(CommitSummary {
            id: full_id,
            short_id,
            summary,
            author,
            timestamp,
            refs,
        });
    }

    Ok(commits)
}

pub fn get_commit_diff(oid_str: &str) -> color_eyre::Result<Vec<FileChange>> {
    let git_data = get_git_data()?;
    let repo = &git_data.repo;

    let oid = Oid::from_str(oid_str).map_err(|e| eyre!("Invalid commit id {}: {}", oid_str, e))?;
    let commit = repo.find_commit(oid)?;
    let commit_tree = commit.tree()?;
    let parent_tree = commit.parent(0).ok().and_then(|p| p.tree().ok());

    let mut opts = DiffOptions::new();
    opts.context_lines(2);

    let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&commit_tree), Some(&mut opts))?;
    let mut files = Vec::<FileChange>::new();

    diff.print(DiffFormat::Patch, |delta, _hunk, line| {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown".into());

        let status = format!("{:?}", delta.status());
        let is_binary = delta.old_file().is_binary() || delta.new_file().is_binary();
        let index = match files.iter().position(|f| f.path == path) {
            Some(i) => i,
            None => {
                files.push(FileChange {
                    path,
                    status,
                    is_binary,
                    additions: 0,
                    deletions: 0,
                    changes: Vec::new(),
                });
                files.len() - 1
            }
        };

        let file = &mut files[index];
        let content = String::from_utf8_lossy(line.content());
        match line.origin() {
            '+' => {
                file.additions += 1;
                file.changes.push(format!("+ {}", content.trim_end()));
            }
            '-' => {
                file.deletions += 1;
                file.changes.push(format!("- {}", content.trim_end()));
            }
            ' ' => {
                file.changes.push(format!("  {}", content.trim_end()));
            }
            _ => {}
        }

        true
    })?;

    Ok(files)
}

pub fn list_local_branches() -> color_eyre::Result<Vec<BranchInfo>> {
    let git_data = get_git_data()?;
    let repo = &git_data.repo;
    let default_branch = resolve_default_branch(repo);

    let mut branches = Vec::new();
    for branch_res in repo.branches(Some(BranchType::Local))? {
        let (branch, _) = branch_res?;
        let Some(name) = branch.name()? else {
            continue;
        };
        let is_head = branch.is_head();
        let is_default = default_branch.as_deref() == Some(name);

        let (last_commit_short, last_commit_summary, last_commit_time) = match branch
            .get()
            .peel_to_commit()
        {
            Ok(commit) => (
                commit.id().to_string().chars().take(7).collect(),
                commit
                    .summary()
                    .ok()
                    .flatten()
                    .unwrap_or("(no message)")
                    .to_string(),
                commit.time().seconds(),
            ),
            Err(_) => ("-------".to_string(), "(no commits)".to_string(), 0),
        };

        branches.push(BranchInfo {
            name: name.to_string(),
            is_head,
            is_default,
            last_commit_short,
            last_commit_summary,
            last_commit_time,
        });
    }

    branches.sort_by(|a, b| {
        b.is_head
            .cmp(&a.is_head)
            .then_with(|| b.last_commit_time.cmp(&a.last_commit_time))
    });

    Ok(branches)
}
