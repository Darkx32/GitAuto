use std::{io::ErrorKind, path::PathBuf, process::Command};

use color_eyre::eyre::eyre;
use owo_colors::OwoColorize;

fn resolve_updater_path() -> PathBuf {
    let binary_name = if cfg!(windows) {
        "GitAuto-update.exe"
    } else {
        "GitAuto-update"
    };

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(dir) = exe_path.parent() {
            let sibling = dir.join(binary_name);
            if sibling.is_file() {
                return sibling;
            }
        }
    }

    PathBuf::from(binary_name)
}

pub fn render() -> color_eyre::Result<()> {
    let updater = resolve_updater_path();
    println!("{}", "Checking for GitAuto updates...".cyan().bold());

    match Command::new(&updater).status() {
        Ok(status) if status.success() => {
            println!("{}", "Update check finished.".green());
            Ok(())
        }
        Ok(status) => Err(eyre!(
            "Updater exited with status: {}",
            status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "terminated by signal".to_string())
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            println!(
                "{}",
                "Updater binary (GitAuto-update) was not found.".yellow()
            );
            println!(
                "Auto-update is installed automatically by the official release installer: {}",
                "https://github.com/Darkx32/GitAuto/releases".blue()
            );
            Ok(())
        }
        Err(err) => Err(eyre!(
            "Failed to launch updater '{}': {}",
            updater.display(),
            err
        )),
    }
}
