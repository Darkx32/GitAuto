use core::fmt;
use std::borrow::Cow;

use inquire::{Select, Text};
use owo_colors::OwoColorize;

use crate::{
    core::git::{
        controller,
        see::{BranchInfo, list_local_branches},
    },
    ui::{confirm, format_relative_time},
};

enum BranchChoice {
    Branch(BranchInfo),
    CreateNew,
}

impl fmt::Display for BranchChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BranchChoice::Branch(b) => {
                let marker = if b.is_head { "*" } else { " " };
                let display_name: Cow<'_, str> = if b.is_default {
                    Cow::Owned(format!("{} [default]", b.name))
                } else {
                    Cow::Borrowed(b.name.as_str())
                };
                let age = if b.last_commit_time > 0 {
                    format_relative_time(b.last_commit_time)
                } else {
                    "-".to_string()
                };
                write!(
                    f,
                    "{} {:<24} {} {} ({})",
                    marker, display_name, b.last_commit_short, b.last_commit_summary, age
                )
            }
            BranchChoice::CreateNew => write!(f, "+ Create new branch"),
        }
    }
}

pub fn render() -> color_eyre::Result<()> {
    let branches = list_local_branches()?;

    let mut choices: Vec<BranchChoice> = branches.into_iter().map(BranchChoice::Branch).collect();
    choices.push(BranchChoice::CreateNew);

    let selected = Select::new("Select a branch (type to filter, Esc to exit):", choices)
        .prompt_skippable()?;
    let Some(choice) = selected else {
        return Ok(());
    };

    match choice {
        BranchChoice::CreateNew => {
            let name = Text::new("New branch name:").prompt()?;
            let trimmed = name.trim();
            if trimmed.is_empty() {
                println!("{}", "Branch name cannot be empty.".red());
                return Ok(());
            }
            controller::create_checkout(trimmed.to_string())?;
        }
        BranchChoice::Branch(branch) => {
            let mut actions = Vec::new();
            if !branch.is_head {
                actions.push("Switch (checkout)");
            }
            actions.push("Rename");
            if !branch.is_head && !branch.is_default {
                actions.push("Delete");
            }
            actions.push("Cancel");

            let action = Select::new(&format!("Branch '{}':", branch.name), actions).prompt()?;

            match action {
                "Switch (checkout)" => {
                    controller::switch_branch(&branch.name)?;
                    println!(
                        "{}",
                        format!("Switched to branch '{}'.", branch.name).green()
                    );
                }
                "Rename" => {
                    let new_name = Text::new("New branch name:")
                        .with_initial_value(&branch.name)
                        .prompt()?;
                    let trimmed = new_name.trim();
                    if trimmed.is_empty() || trimmed == branch.name {
                        println!("{}", "Rename cancelled.".yellow());
                        return Ok(());
                    }
                    controller::rename_branch(&branch.name, trimmed)?;
                    println!(
                        "{}",
                        format!("Renamed '{}' -> '{}'.", branch.name, trimmed).green()
                    );
                }
                "Delete" => {
                    if confirm(&format!("Delete local branch '{}'?", branch.name))? {
                        controller::delete_branch(&branch.name)?;
                        println!("{}", format!("Deleted branch '{}'.", branch.name).green());
                    }
                }
                _ => {}
            }
        }
    }

    Ok(())
}
