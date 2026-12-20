use core::fmt;

use inquire::{MultiSelect, Select, Text};
use owo_colors::OwoColorize;

use crate::core::{git, model};

enum CommitMethods {
    Custom,
    Generated
}

enum CommitTypes {
    Feature,
    Refactor,
    Docs,
    Style,
    Fix,
    Performance,
    Test,
    Chore
}

pub fn render() -> color_eyre::Result<()> {
    if !git::check::check_if_repo_has_changes()? {
        println!("{}", "Actual directory don't have any change files".bold().red());
    }

    let commit_methods_options = vec![
        CommitMethods::Custom, CommitMethods::Generated
    ];

    let commit_types_options = vec![
        CommitTypes::Feature,
        CommitTypes::Refactor,
        CommitTypes::Docs,
        CommitTypes::Chore,
        CommitTypes::Style,
        CommitTypes::Fix,
        CommitTypes::Performance,
        CommitTypes::Test
    ];

    let commit_method = Select::new("What's method to commit message?", commit_methods_options)
        .prompt()?;

    let branch_name = if git::see::is_on_default_branch()? {
        let actual_branch = git::see::get_actual_branch()?;
        println!(
            "{}",
            format!("You are on the default branch ('{}').", actual_branch).yellow()
        );
        let create_checkout = crate::ui::confirm("Do you want create a new branch?")?;

        if create_checkout {
            Text::new("What's a branch name?")
                .with_help_message(actual_branch.as_str())
                .prompt()?
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let add_all = crate::ui::confirm("Add all files to commit?")?;


    let all_files_untracked = git::controller::get_all_files_untracked()?;
    let choosed_files = if !add_all {
        let choosed_files = 
            MultiSelect::new("Choose files to auto track", all_files_untracked)
            .prompt()?;

        choosed_files
    } else {
        all_files_untracked
    };

    if choosed_files.is_empty() {
        println!("{}", "You have to select at least one to generate auto commit.".red());
        return Ok(());
    }

    match commit_method {
        CommitMethods::Custom => {
            let commit_type = Select::new("What's type of your commit?", commit_types_options)
                .prompt()?;

            let msg = Text::new("Commit message:")
                .prompt()?;

            let commit_msg = format!("{}: {}", commit_type, msg);

            if !branch_name.is_empty() {
                git::controller::create_checkout(branch_name)?;
            }
            git::controller::add(&choosed_files)?;
            let result = git::controller::commit(commit_msg, add_all.into())?;
            println!("{}", result.green());
        }
        CommitMethods::Generated => {
            let groups = git::controller::group_files_for_commits(choosed_files);

            let split_commits = if groups.len() > 1 {
                println!(
                    "\n{}",
                    format!("Detected {} change groups:", groups.len())
                        .blue()
                        .bold()
                );
                for (i, group) in groups.iter().enumerate() {
                    println!(
                        "  {}. {} ({} file(s))",
                        i + 1,
                        group.label.cyan(),
                        group.files.len()
                    );
                }
                crate::ui::confirm("Split into multiple commits (one per group)?")?
            } else {
                false
            };

            if split_commits {
                let messages = model::controller::run_batch(&groups)?;

                if !branch_name.is_empty() {
                    git::controller::create_checkout(branch_name)?;
                }

                for (group, generated) in groups.into_iter().zip(messages) {
                    println!(
                        "\n{} ({} file(s)):",
                        format!("[{}]", group.label).blue().bold(),
                        group.files.len()
                    );
                    for file in &group.files {
                        println!("  - {}", file);
                    }
                    println!("  {} {}", "Suggested:".cyan(), generated);

                    if !crate::ui::confirm(&format!("Commit group '{}'?", group.label))? {
                        println!("{}", format!("Skipped group '{}'.", group.label).yellow());
                        continue;
                    }

                    let commit_msg = Text::new("Commit message (generated):")
                        .with_initial_value(&generated)
                        .prompt()?;

                    git::controller::add(&group.files)?;
                    let result = git::controller::commit(commit_msg, Some(false))?;
                    println!("{}", result.green());
                }
            } else {
                let (generated, all_files) = if groups.len() == 1 {
                    let msg = model::controller::run_batch(&groups)?
                        .pop()
                        .unwrap_or_default();
                    let files: Vec<String> = groups.into_iter().flat_map(|g| g.files).collect();
                    (msg, files)
                } else {
                    let files: Vec<String> = groups.into_iter().flat_map(|g| g.files).collect();
                    let msg = model::controller::run(Some(&files))?;
                    (msg, files)
                };

                let commit_msg = Text::new("Commit message(generated):")
                    .with_initial_value(&generated)
                    .prompt()?;

                if !branch_name.is_empty() {
                    git::controller::create_checkout(branch_name)?;
                }
                git::controller::add(&all_files)?;
                let result = git::controller::commit(commit_msg, add_all.into())?;
                println!("{}", result.green());
            }
        }
    }

    Ok(())
}

pub fn render_amend() -> color_eyre::Result<()> {
    let new_msg = Text::new("Type you new message commit:")
        .with_help_message(format!("Your old commit is '{}'", git::see::get_last_commit()?).as_str())
        .prompt()?;

    match git::controller::amend_last_commit(new_msg) {
        Ok(_) => {
            println!("{}", "New commit msg has been amend.".green())
        }, 
        Err(_) => {
            println!("{}", "Error to amend new msg!".red())
        }
    }

    Ok(())
}

impl fmt::Display for CommitMethods {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommitMethods::Custom => write!(f, "Custom"),
            CommitMethods::Generated => write!(f, "Generated")
        }
    }
}

impl fmt::Display for CommitTypes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommitTypes::Feature => write!(f, "feat"),
            CommitTypes::Refactor => write!(f, "refactor"),
            CommitTypes::Docs => write!(f, "docs"),
            CommitTypes::Style => write!(f, "style"),
            CommitTypes::Fix => write!(f, "fix"),
            CommitTypes::Performance => write!(f, "perf"),
            CommitTypes::Test => write!(f, "test"),
            CommitTypes::Chore => write!(f, "chore")
        }
    }
}