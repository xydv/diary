use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use chrono::{Datelike, NaiveDate};
use chrono_tz::Tz;
use tempfile::Builder;

use crate::diary::{self, DiaryEntry};

pub struct SiteConfig {
    pub project_root: PathBuf,
    pub output_dir: PathBuf,
    pub site_title: String,
    pub base_url: String,
    pub zola_bin: PathBuf,
}

/// Stage Zola input files in a temporary directory, run `zola build`,
/// flatten `YY/MM/DD/index.html` into `YY/MM/DD.html`, and atomically swap
/// the generated output into `config.output_dir`.
pub fn build_site(
    grouped: &BTreeMap<NaiveDate, Vec<DiaryEntry>>,
    timezone: Tz,
    config: &SiteConfig,
) -> Result<()> {
    let staging = Builder::new()
        .prefix("git-diary-zola-")
        .tempdir()
        .context("failed to create temporary Zola staging directory")?;

    prepare_staging_dir(staging.path(), grouped, timezone, config)?;

    let output_dir = resolve_output_dir(&config.output_dir)?;
    let output_parent = output_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(output_parent).with_context(|| {
        format!(
            "failed to create parent directory '{}'",
            output_parent.display()
        )
    })?;

    let tmp_output = Builder::new()
        .prefix(".git-diary-dist-")
        .tempdir_in(output_parent)
        .with_context(|| {
            format!(
                "failed to create temporary output directory in '{}'",
                output_parent.display()
            )
        })?;

    run_zola(staging.path(), tmp_output.path(), config)?;
    flatten_daily_pages(tmp_output.path())?;
    swap_output_dir(tmp_output.keep(), &output_dir, output_parent)?;

    Ok(())
}

fn prepare_staging_dir(
    staging_root: &Path,
    grouped: &BTreeMap<NaiveDate, Vec<DiaryEntry>>,
    timezone: Tz,
    config: &SiteConfig,
) -> Result<()> {
    write_staged_config(staging_root, config)?;

    let src_templates = config.project_root.join("templates");
    let dst_templates = staging_root.join("templates");
    copy_dir_recursive(&src_templates, &dst_templates).with_context(|| {
        format!(
            "failed to copy templates from '{}'",
            src_templates.display()
        )
    })?;

    let content_dir = staging_root.join("content");
    fs::create_dir_all(&content_dir)
        .with_context(|| format!("failed to create '{}'", content_dir.display()))?;

    write_index_page(&content_dir, grouped, config)?;
    write_day_pages(&content_dir, grouped, timezone, config)?;

    Ok(())
}

fn write_staged_config(staging_root: &Path, config: &SiteConfig) -> Result<()> {
    let config_path = config.project_root.join("config.toml");
    let raw = fs::read_to_string(&config_path)
        .with_context(|| format!("failed to read '{}'", config_path.display()))?;
    let mut table: toml::Table = raw
        .parse()
        .with_context(|| format!("failed to parse '{}'", config_path.display()))?;

    table.insert(
        "title".to_owned(),
        toml::Value::String(config.site_title.clone()),
    );
    table.insert(
        "base_url".to_owned(),
        toml::Value::String(config.base_url.clone()),
    );

    let serialized = toml::to_string(&table).context("failed to serialize staged config.toml")?;
    let dst = staging_root.join("config.toml");
    fs::write(&dst, serialized).with_context(|| format!("failed to write '{}'", dst.display()))?;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), &dst_path)?;
        }
    }
    Ok(())
}

fn write_index_page(
    content_dir: &Path,
    grouped: &BTreeMap<NaiveDate, Vec<DiaryEntry>>,
    config: &SiteConfig,
) -> Result<()> {
    let mut month_groups: BTreeMap<(i32, u32), Vec<NaiveDate>> = BTreeMap::new();
    for &date in grouped.keys() {
        month_groups
            .entry((date.year(), date.month()))
            .or_default()
            .push(date);
    }

    let mut out = String::new();
    writeln!(out, "+++")?;
    writeln!(out, "title = {}", toml_basic_string(&config.site_title))?;
    writeln!(out, "template = \"index.html\"")?;
    writeln!(out)?;
    writeln!(out, "[extra]")?;
    writeln!(
        out,
        "site_title = {}",
        toml_basic_string(&config.site_title)
    )?;

    if month_groups.is_empty() {
        writeln!(out, "months = []")?;
    } else {
        for dates in month_groups.into_values().rev() {
            let mut sorted_dates = dates;
            sorted_dates.sort_by(|a, b| b.cmp(a));
            let label = diary::archive_month_label(sorted_dates[0]);

            writeln!(out)?;
            writeln!(out, "[[extra.months]]")?;
            writeln!(out, "label = {}", toml_basic_string(&label))?;

            for date in sorted_dates {
                writeln!(out)?;
                writeln!(out, "[[extra.months.days]]")?;
                writeln!(out, "url = {}", toml_basic_string(&diary::url_href(date)))?;
                writeln!(
                    out,
                    "label = {}",
                    toml_basic_string(&diary::archive_day_label(date))
                )?;
            }
        }
    }

    writeln!(out, "+++")?;

    let path = content_dir.join("_index.md");
    fs::write(&path, out).with_context(|| format!("failed to write '{}'", path.display()))?;
    Ok(())
}

fn write_day_pages(
    content_dir: &Path,
    grouped: &BTreeMap<NaiveDate, Vec<DiaryEntry>>,
    timezone: Tz,
    config: &SiteConfig,
) -> Result<()> {
    let dates: Vec<NaiveDate> = grouped.keys().copied().collect();

    for (index, &date) in dates.iter().enumerate() {
        let display = diary::display_date(date);
        let url_path = diary::url_path(date);

        let mut out = String::new();
        writeln!(out, "+++")?;
        writeln!(out, "title = {}", toml_basic_string(&display))?;
        writeln!(out, "path = {}", toml_basic_string(&url_path))?;
        writeln!(out, "template = \"day.html\"")?;
        writeln!(out)?;
        writeln!(out, "[extra]")?;
        writeln!(
            out,
            "site_title = {}",
            toml_basic_string(&config.site_title)
        )?;
        writeln!(out, "display_date = {}", toml_basic_string(&display))?;

        if let Some(prev_idx) = index.checked_sub(1) {
            let prev_date = dates[prev_idx];
            writeln!(out)?;
            writeln!(out, "[extra.prev]")?;
            writeln!(
                out,
                "url = {}",
                toml_basic_string(&diary::url_href(prev_date))
            )?;
            writeln!(
                out,
                "label = {}",
                toml_basic_string(&diary::display_date(prev_date))
            )?;
        }

        if let Some(&next_date) = dates.get(index + 1) {
            writeln!(out)?;
            writeln!(out, "[extra.next]")?;
            writeln!(
                out,
                "url = {}",
                toml_basic_string(&diary::url_href(next_date))
            )?;
            writeln!(
                out,
                "label = {}",
                toml_basic_string(&diary::display_date(next_date))
            )?;
        }

        for entry in &grouped[&date] {
            let time = diary::entry_time(entry.timestamp, timezone);
            writeln!(out)?;
            writeln!(out, "[[extra.entries]]")?;
            writeln!(out, "time = {}", toml_basic_string(&time))?;
            writeln!(out, "message = {}", toml_basic_string(&entry.message))?;
        }

        writeln!(out, "+++")?;

        let path = content_dir.join(format!("{}.md", date.format("%Y-%m-%d")));
        fs::write(&path, out).with_context(|| format!("failed to write '{}'", path.display()))?;
    }

    Ok(())
}

/// Serialize a string as a single-line TOML basic string so embedded newlines
/// or `+++` lines can never terminate Zola's front matter delimiter early.
fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn resolve_output_dir(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()
            .context("failed to determine current working directory")?
            .join(path))
    }
}

fn run_zola(staging_root: &Path, output_dir: &Path, config: &SiteConfig) -> Result<()> {
    let output = Command::new(&config.zola_bin)
        .args(["build", "--root"])
        .arg(staging_root)
        .arg("--output-dir")
        .arg(output_dir)
        .arg("--base-url")
        .arg(&config.base_url)
        .arg("--force")
        .output()
        .map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                anyhow::anyhow!(
                    "Zola binary '{}' was not found. Install Zola or pass --zola-bin / DIARY_ZOLA_BIN.",
                    config.zola_bin.display()
                )
            } else {
                anyhow::anyhow!(
                    "failed to execute Zola binary '{}': {err}",
                    config.zola_bin.display()
                )
            }
        })?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "zola build failed (exit code {:?})\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            stdout.trim(),
            stderr.trim()
        );
    }

    Ok(())
}

/// Convert Zola's `YY/MM/DD/index.html` directories into flat `YY/MM/DD.html` files.
fn flatten_daily_pages(root: &Path) -> Result<()> {
    for year_entry in fs::read_dir(root)? {
        let year_entry = year_entry?;
        if !year_entry.file_type()?.is_dir() || !is_two_digits(&year_entry.file_name()) {
            continue;
        }
        for month_entry in fs::read_dir(year_entry.path())? {
            let month_entry = month_entry?;
            if !month_entry.file_type()?.is_dir() || !is_two_digits(&month_entry.file_name()) {
                continue;
            }
            for day_entry in fs::read_dir(month_entry.path())? {
                let day_entry = day_entry?;
                let day_name = day_entry.file_name();
                if !day_entry.file_type()?.is_dir() || !is_two_digits(&day_name) {
                    continue;
                }
                let index_file = day_entry.path().join("index.html");
                if !index_file.is_file() {
                    continue;
                }
                let flat_file = month_entry
                    .path()
                    .join(format!("{}.html", day_name.to_string_lossy()));
                fs::rename(&index_file, &flat_file).with_context(|| {
                    format!(
                        "failed to move '{}' to '{}'",
                        index_file.display(),
                        flat_file.display()
                    )
                })?;
                fs::remove_dir(day_entry.path()).with_context(|| {
                    format!(
                        "failed to remove empty directory '{}'",
                        day_entry.path().display()
                    )
                })?;
            }
        }
    }
    Ok(())
}

fn is_two_digits(name: &std::ffi::OsStr) -> bool {
    let Some(s) = name.to_str() else {
        return false;
    };
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit())
}

fn swap_output_dir(tmp_output: PathBuf, output_dir: &Path, output_parent: &Path) -> Result<()> {
    let backup = if output_dir.exists() {
        let backup_dir = Builder::new()
            .prefix(".git-diary-old-")
            .tempdir_in(output_parent)
            .context("failed to create backup directory for atomic output swap")?;
        let backup_path = backup_dir.keep();
        fs::remove_dir(&backup_path).ok();
        fs::rename(output_dir, &backup_path).with_context(|| {
            format!(
                "failed to move existing output '{}' aside",
                output_dir.display()
            )
        })?;
        Some(backup_path)
    } else {
        None
    };

    if let Err(err) = fs::rename(&tmp_output, output_dir) {
        if let Some(backup_path) = &backup {
            let _ = fs::rename(backup_path, output_dir);
        }
        let _ = fs::remove_dir_all(&tmp_output);
        return Err(err).with_context(|| {
            format!(
                "failed to move generated output into '{}'",
                output_dir.display()
            )
        });
    }

    if let Some(backup_path) = backup {
        let _ = fs::remove_dir_all(backup_path);
    }

    Ok(())
}
