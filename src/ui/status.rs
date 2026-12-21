use owo_colors::OwoColorize;

use crate::core::git::see::{StatusEntry, get_repo_status};

fn render_diff_bar(additions: usize, deletions: usize) -> String {
    let total = additions + deletions;
    if total == 0 {
        return String::new();
    }

    const MAX_BAR: usize = 10;
    let width = total.min(MAX_BAR);
    let plus_count = if additions == 0 {
        0
    } else if deletions == 0 {
        width
    } else {
        (additions * width / total).max(1).min(width - 1)
    };
    let minus_count = width.saturating_sub(plus_count);

    format!(
        "{}{}",
        "+".repeat(plus_count).green(),
        "-".repeat(minus_count).red()
    )
}

fn render_section(title: &str, entries: &[StatusEntry], color: &str) {
    if entries.is_empty() {
        return;
    }

    let header = format!("{} ({})", title, entries.len());
    match color {
        "green" => println!("\n{}", header.green().bold()),
        "yellow" => println!("\n{}", header.yellow().bold()),
        "red" => println!("\n{}", header.red().bold()),
        "cyan" => println!("\n{}", header.cyan().bold()),
        _ => println!("\n{}", header.magenta().bold()),
    }

    for entry in entries {
        let stats = if entry.additions > 0 || entry.deletions > 0 {
            format!(
                "  {} {}  {}",
                format!("+{}", entry.additions).green(),
                format!("-{}", entry.deletions).red(),
                render_diff_bar(entry.additions, entry.deletions)
            )
        } else {
            String::new()
        };

        println!(
            "  {:<10} {}{}",
            entry.label.dimmed(),
            entry.path,
            stats
        );
    }
}

pub fn render() -> color_eyre::Result<()> {
    let status = get_repo_status()?;

    let mut sync_badges = Vec::new();
    if status.ahead > 0 {
        sync_badges.push(format!("↑{}", status.ahead).green().to_string());
    }
    if status.behind > 0 {
        sync_badges.push(format!("↓{}", status.behind).yellow().to_string());
    }

    if sync_badges.is_empty() {
        println!("{} {}", "On branch".bold(), status.branch.cyan().bold());
    } else {
        println!(
            "{} {} [{}]",
            "On branch".bold(),
            status.branch.cyan().bold(),
            sync_badges.join(" ")
        );
    }

    if status.is_clean() {
        println!("\n{}", "Working tree clean.".green());
        return Ok(());
    }

    render_section("Conflicted", &status.conflicted, "magenta");
    render_section("Staged", &status.staged, "green");
    render_section("Modified", &status.modified, "yellow");
    render_section("Deleted", &status.deleted, "red");
    render_section("Untracked", &status.untracked, "cyan");

    Ok(())
}
