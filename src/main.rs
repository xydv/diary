mod diary;
mod generator;
mod git;

use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono_tz::Tz;
use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "git-diary",
    about = "Generate a minimal personal diary static site from Git commit messages using Zola"
)]
struct Cli {
    /// Path to the Git repository containing diary commits
    #[arg(long, env = "DIARY_REPO", default_value = ".")]
    repo: PathBuf,

    /// Output directory for the generated static site
    #[arg(long, env = "DIARY_OUTPUT", default_value = "dist")]
    output: PathBuf,

    /// IANA timezone used to group commits by local calendar date
    #[arg(long, env = "DIARY_TIMEZONE", default_value = "Asia/Kolkata")]
    timezone: String,

    /// Website title
    #[arg(long, env = "DIARY_TITLE", default_value = "my diary")]
    title: String,

    /// Canonical base URL passed to Zola
    #[arg(
        long,
        env = "DIARY_BASE_URL",
        default_value = "https://diary.aditya.stream"
    )]
    base_url: String,

    /// Path or name of the Zola executable
    #[arg(long, env = "DIARY_ZOLA_BIN", default_value = "zola")]
    zola_bin: PathBuf,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    let timezone: Tz = cli
        .timezone
        .parse()
        .with_context(|| format!("invalid IANA timezone: '{}'", cli.timezone))?;

    let commits = git::read_commits(&cli.repo)?;
    let grouped = diary::build_diary(commits, timezone)?;

    let config = generator::SiteConfig {
        project_root: PathBuf::from("."),
        output_dir: cli.output,
        site_title: cli.title.to_lowercase(),
        base_url: cli.base_url,
        zola_bin: cli.zola_bin,
    };

    let day_count = grouped.len();
    let entry_count: usize = grouped.values().map(Vec::len).sum();

    generator::build_site(&grouped, timezone, &config)?;

    println!(
        "generated diary site in '{}' ({} entries across {} days).",
        config.output_dir.display(),
        entry_count,
        day_count
    );

    Ok(())
}
