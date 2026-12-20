use core::fmt;

use inquire::{Select, Text};
use owo_colors::OwoColorize;

use crate::{
    core::git::{
        controller,
        see::{CommitSummary, get_commit_diff, get_commit_log},
    },
    ui::format_relative_time,
};

struct CommitOption {
    summary: CommitSummary,
}

impl fmt::Display for CommitOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let c = &self.summary;
        let refs_str = if c.refs.is_empty() {
            String::new()
        } else {
            format!(" ({})", c.refs.join(", "))
        };
        write!(
            f,
            "* {}{} {} [{} - {}]",
            c.short_id,
            refs_str,
            c.summary,
            format_relative_time(c.timestamp),
            c.author
        )
    }
}

pub fn render(limit: usize) -> color_eyre::Result<()> {
    let commits = get_commit_log(limit)?;
    if commits.is_empty() {
        println!("{}", "No commits found in this repository.".yellow());
        return Ok(());
    }

    let options: Vec<CommitOption> = commits
        .into_iter()
        .map(|summary| CommitOption { summary })
        .collect();

    let selected = Select::new("Select a commit to inspect (Esc to exit):", options).prompt_skippable()?;
    let Some(chosen) = selected else {
        return Ok(());
    };

    let c = &chosen.summary;
    println!("\n{} {}", "Commit:".bold(), c.id.yellow());
    println!("{} {}", "Author:".bold(), c.author.cyan());
    println!("{} {}", "When:  ".bold(), format_relative_time(c.timestamp));
    println!("{} {}\n", "Title: ".bold(), c.summary.green().bold());

    let files = get_commit_diff(&c.id)?;
    println!("{} ({} file(s)):", "Changed files".bold(), files.len());
    for file in &files {
        println!(
            "  {}  {} {}",
            file.path,
            format!("+{}", file.additions).green(),
            format!("-{}", file.deletions).red()
        );
    }

    let action = Select::new(
        "Action:",
        vec!["View colored diff", "Create branch from this commit", "Exit"],
    )
    .prompt()?;

    match action {
        "View colored diff" => {
            for file in &files {
                println!(
                    "\n{} {} ({} {})",
                    "---".dimmed(),
                    file.path.cyan().bold(),
                    format!("+{}", file.additions).green(),
                    format!("-{}", file.deletions).red()
                );
                for line in &file.changes {
                    if line.starts_with('+') {
                        println!("{}", line.green());
                    } else if line.starts_with('-') {
                        println!("{}", line.red());
                    } else {
                        println!("{}", line.dimmed());
                    }
                }
            }
        }
        "Create branch from this commit" => {
            let branch_name = Text::new("New branch name:").prompt()?;
            let trimmed = branch_name.trim();
            if trimmed.is_empty() {
                println!("{}", "Branch name cannot be empty.".red());
                return Ok(());
            }
            controller::create_branch_from_commit(trimmed, &c.id)?;
            println!(
                "{}",
                format!("Created and switched to branch '{}' at {}.", trimmed, c.short_id).green()
            );
        }
        _ => {}
    }

    Ok(())
}
