use std::{collections::BTreeMap, path::Path};

use color_eyre::eyre::{Context, Ok};
use git2::{BranchType, DiffFormat, DiffOptions, Index, Oid, Repository, build::CheckoutBuilder};
use owo_colors::OwoColorize;

use crate::core::git::helper::{self, FileChange, get_git_data};

pub struct CommitGroup {
    pub label: String,
    pub files: Vec<String>,
}

fn classify_file_group(file: &str) -> String {
    let path = Path::new(file);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    if matches!(
        file_name,
        "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
    ) {
        return "deps".to_string();
    }

    if ext.eq_ignore_ascii_case("md") || file.starts_with("docs/") {
        return "docs".to_string();
    }

    if file.starts_with("prompts/") {
        return "prompts".to_string();
    }

    let components: Vec<&str> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();

    if components.len() >= 4 && components[0] == "src" && components[1] == "core" {
        return format!("{}/{}/{}", components[0], components[1], components[2]);
    }
    if components.len() >= 3 && components[0] == "src" {
        return format!("{}/{}", components[0], components[1]);
    }
    if components.len() >= 2 {
        return components[0].to_string();
    }

    "root".to_string()
}

pub fn group_files_for_commits(files: Vec<String>) -> Vec<CommitGroup> {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for file in files {
        let label = classify_file_group(&file);
        grouped.entry(label).or_default().push(file);
    }

    grouped
        .into_iter()
        .map(|(label, files)| CommitGroup { label, files })
        .collect()
}

pub fn commit(msg: String, is_add_all: Option<bool>) -> color_eyre::Result<String> {
    let git_data = get_git_data()?;
    let mut index = git_data.repo.index().context("Error to get git index")?;

    let final_add_all = is_add_all.unwrap_or(false);

    if final_add_all {
        add_all(&git_data.repo, &mut index).context("Error to add all")?;
    }

    let has_staged = helper::has_staged_changes(&git_data.repo)?;
    if !has_staged {
        return Ok("Enough staged files has founded.".into());
    }

    let tree_id = index.write_tree().context("Error to get tree id")?;
    let tree = git_data.repo.find_tree(tree_id).context("Error to get tree")?;

    let parent_commit = git_data.repo.head()?.peel_to_commit()?;
    let parent = vec![&parent_commit];

    let sign = git_data.repo.signature().context("Error to get user signature")?;
    git_data.repo.commit(Some("HEAD"), &sign, &sign, &msg, &tree, &parent)
        .context("Error to create commit")?;

    Ok("Commit has been commited.".into())
}

pub fn add_all(repo: &Repository, index: &mut Index) -> color_eyre::Result<()> {
    let add_cb = &mut |path: &Path, _matched_spec: &[u8]| -> i32 {
        let std::result::Result::Ok(status) = repo.status_file(path) else {
            println!(
                "{} {}",
                "Skipped (status unavailable):".yellow(),
                path.display()
            );
            return 1;
        };

        if status.contains(git2::Status::CONFLICTED) {
            println!("{} {}", "Conflicted (not staged):".red().bold(), path.display());
            return 1;
        }

        if status.contains(git2::Status::WT_NEW) {
            println!("{} {}", "New:".green(), path.display().green());
            0
        } else if status.contains(git2::Status::WT_RENAMED) {
            println!("{} {}", "Renamed:".cyan(), path.display().cyan());
            0
        } else if status.contains(git2::Status::WT_MODIFIED) {
            println!("{} {}", "Modified:".yellow(), path.display().yellow());
            0
        } else if status.contains(git2::Status::WT_TYPECHANGE) {
            println!("{} {}", "Typechange:".magenta(), path.display().magenta());
            0
        } else {
            1
        }
    };

    let update_cb = &mut |path: &Path, _matched_spec: &[u8]| -> i32 {
        let std::result::Result::Ok(status) = repo.status_file(path) else {
            return 1;
        };

        if status.contains(git2::Status::WT_DELETED) {
            println!("{} {}", "Deleted:".red(), path.display().red());
            0
        } else {
            1
        }
    };

    index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, Some(add_cb))?;
    index.update_all(["*"].iter(), Some(update_cb))?;
    index.write()?;

    Ok(())
}

pub fn add(files: &[String]) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let mut index = git_data.repo.index()?;
    let workdir = git_data.repo.workdir();

    for file in files {
        let rel_path = Path::new(file.as_str());
        let exists_on_disk = workdir.map(|w| w.join(rel_path).exists()).unwrap_or(true);
        if exists_on_disk {
            index.add_path(rel_path)?;
        } else {
            index.remove_path(rel_path)?;
        }
    }
    index.write()?;

    Ok(())
}

pub fn create_checkout(name: String) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let head = git_data.repo.head()?;
    let target_commit = head.peel_to_commit()?;

    git_data.repo.branch(&name, &target_commit, false)?;

    let ref_name = format!("refs/heads/{}", name);
    git_data.repo.set_head(&ref_name)?;

    let mut checkout_builder = CheckoutBuilder::new();
    checkout_builder.safe();
    git_data.repo.checkout_head(Some(&mut checkout_builder))?;

    let msg = format!("Checkout para a branch '{}' realizado!", name);
    println!("{}", msg.green());
    Ok(())
}

pub fn switch_branch(name: &str) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let ref_name = format!("refs/heads/{}", name);
    git_data
        .repo
        .set_head(&ref_name)
        .with_context(|| format!("Failed to set HEAD to branch '{}'", name))?;

    let mut checkout_builder = CheckoutBuilder::new();
    checkout_builder.safe();
    git_data
        .repo
        .checkout_head(Some(&mut checkout_builder))
        .with_context(|| format!("Failed to checkout branch '{}'", name))?;

    Ok(())
}

pub fn create_branch_from_commit(name: &str, oid_str: &str) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let oid = Oid::from_str(oid_str).context("Invalid commit OID")?;
    let commit = git_data.repo.find_commit(oid)?;
    git_data.repo.branch(name, &commit, false)?;

    let ref_name = format!("refs/heads/{}", name);
    git_data.repo.set_head(&ref_name)?;
    let mut checkout_builder = CheckoutBuilder::new();
    checkout_builder.safe();
    git_data.repo.checkout_head(Some(&mut checkout_builder))?;

    Ok(())
}

pub fn rename_branch(old_name: &str, new_name: &str) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let mut branch = git_data.repo.find_branch(old_name, BranchType::Local)?;
    branch.rename(new_name, false)?;
    Ok(())
}

pub fn delete_branch(name: &str) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let mut branch = git_data.repo.find_branch(name, BranchType::Local)?;
    branch.delete()?;
    Ok(())
}

pub fn amend_last_commit(new_msg: String) -> color_eyre::Result<()> {
    let git_data = get_git_data()?;
    let head = git_data.repo.head()?;
    let head_commit = head.peel_to_commit()?;

    let mut index = git_data.repo.index()?;
    index.write_tree()?;
    let tree_oid =index.write_tree()?;
    let tree = git_data.repo.find_tree(tree_oid)?;

    let sig = git_data.repo.signature()?;

    head_commit.amend(
        Some("HEAD"), 
        None, 
        Some(&sig), 
        None, 
        Some(&new_msg), 
        Some(&tree)
    )?;
    
    Ok(())
}

pub fn get_all_files_untracked() -> color_eyre::Result<Vec<String>> {
    let git_data = get_git_data()?;

    let all_files: color_eyre::Result<Vec<std::path::PathBuf>> = git_data.repo.statuses(None)?
        .iter()
        .filter(|e| e.status() != git2::Status::IGNORED)
        .map(|entry| {
            let path = entry
                .index_to_workdir().unwrap()
                .old_file()
                .path()
                .ok_or_else(|| git2::Error::from_str("Wrong path"))?
                .to_path_buf();

            Ok(path)
        }).collect();

    let all_files: Vec<String> = all_files?.iter().map(
        |f| helper::pathbuf_to_string(f)
    ).flatten().collect();

    Ok(all_files)
}

pub fn get_all_lines_changed(
    filter: Option<&[String]>,
) -> color_eyre::Result<Vec<FileChange>> {
    let git_data = get_git_data()?;
    let filter = filter.unwrap_or(&[]);

    let mut opts = DiffOptions::new();
    opts.context_lines(2)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);

    let head_tree = git_data
        .repo
        .head()
        .ok()
        .and_then(|h| h.peel_to_tree().ok());

    let diff = git_data
        .repo
        .diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))?;

    let mut files = Vec::<FileChange>::new();

    diff.print(DiffFormat::Patch, |delta, _hunk, line| {
        let old_path = delta.old_file().path();
        let new_path = delta.new_file().path();

        let matches_filter = |path: Option<&Path>| {
            filter.is_empty()
                || path
                    .and_then(|p| p.to_str())
                    .map(|p| filter.iter().any(|f| f == p))
                    .unwrap_or(false)
        };

        if !matches_filter(old_path) && !matches_filter(new_path) {
            return true;
        }

        let path = new_path
            .or(old_path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown".into());

        let status = format!("{:?}", delta.status());

        let index = files.iter().position(|f| f.path == path);

        let index = match index {
            Some(index) => index,
            None => {
                files.push(FileChange {
                    path,
                    status,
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

pub fn prepare_diff(files: &[FileChange], scope_hint: Option<&str>) -> String {
    const MAX_DIFF_CHARS: usize = 4500;
    const LOCK_FILES: &[&str] = &[
        "Cargo.lock",
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "poetry.lock",
        "Gemfile.lock",
        "composer.lock",
    ];

    let mut output = String::new();

    if let Some(scope) = scope_hint {
        output.push_str(&format!("SCOPE: {}\n\n", scope));
    }

    for file in files {
        let is_lockfile = Path::new(&file.path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|name| LOCK_FILES.contains(&name))
            .unwrap_or(false);

        let header = format!(
            "FILE: {}\nSTATUS: {}\nADDED: {}\nREMOVED: {}\n",
            file.path, file.status, file.additions, file.deletions
        );

        if output.len() + header.len() > MAX_DIFF_CHARS {
            output.push_str("...[diff truncated]\n");
            break;
        }
        output.push_str(&header);

        if is_lockfile {
            output.push_str("CHANGES: [lockfile omitted]\n\n");
            continue;
        }

        output.push_str("CHANGES:\n");
        for change in &file.changes {
            if output.len() + change.len() + 1 > MAX_DIFF_CHARS {
                output.push_str("...[truncated]\n");
                return output;
            }
            output.push_str(change);
            output.push('\n');
        }

        output.push('\n');
    }

    output
}