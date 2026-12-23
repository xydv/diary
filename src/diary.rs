use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset, NaiveDate};
use chrono_tz::Tz;

use crate::git::RawCommit;

const ENTRY_PREFIX: &str = "&:";

#[derive(Debug, Clone)]
pub struct DiaryEntry {
    pub hash: String,
    pub timestamp: DateTime<FixedOffset>,
    pub message: String,
}

/// Filter commits to diary entries, convert timestamps to `timezone`,
/// group by local calendar date, and sort chronologically within each date.
pub fn build_diary(
    commits: Vec<RawCommit>,
    timezone: Tz,
) -> Result<BTreeMap<NaiveDate, Vec<DiaryEntry>>> {
    let mut grouped: BTreeMap<NaiveDate, Vec<DiaryEntry>> = BTreeMap::new();

    for commit in commits {
        let Some(message) = extract_message(&commit.subject, &commit.body) else {
            continue;
        };

        let timestamp =
            DateTime::parse_from_rfc3339(&commit.author_timestamp).with_context(|| {
                format!(
                    "invalid author timestamp '{}' in commit {}",
                    commit.author_timestamp, commit.hash
                )
            })?;

        let local_date = timestamp.with_timezone(&timezone).date_naive();
        grouped.entry(local_date).or_default().push(DiaryEntry {
            hash: commit.hash,
            timestamp,
            message,
        });
    }

    for entries in grouped.values_mut() {
        entries.sort_by(|a, b| {
            a.timestamp
                .to_utc()
                .cmp(&b.timestamp.to_utc())
                .then_with(|| a.hash.cmp(&b.hash))
        });
    }

    Ok(grouped)
}

fn extract_message(subject: &str, body: &str) -> Option<String> {
    let raw_subject = subject.strip_prefix(ENTRY_PREFIX)?;
    let cleaned_subject = raw_subject.replace("\r\n", "\n");
    let cleaned_subject = cleaned_subject.trim();

    let normalized_body = body.replace("\r\n", "\n");
    let cleaned_body = normalized_body.trim_matches(['\n', '\r']).trim_end();

    let message = match (cleaned_subject.is_empty(), cleaned_body.is_empty()) {
        (true, true) => return None,
        (false, true) => cleaned_subject.to_owned(),
        (true, false) => cleaned_body.to_owned(),
        (false, false) => format!("{cleaned_subject}\n\n{cleaned_body}"),
    };

    Some(message.to_lowercase())
}

pub fn url_path(date: NaiveDate) -> String {
    date.format("%y/%m/%d").to_string()
}

pub fn url_href(date: NaiveDate) -> String {
    format!("/{}", url_path(date))
}

pub fn display_date(date: NaiveDate) -> String {
    date.format("%A, %-d %B %Y").to_string().to_lowercase()
}

pub fn archive_month_label(date: NaiveDate) -> String {
    date.format("%B %Y").to_string().to_lowercase()
}

pub fn archive_day_label(date: NaiveDate) -> String {
    date.format("%-d %B").to_string().to_lowercase()
}

pub fn entry_time(timestamp: DateTime<FixedOffset>, timezone: Tz) -> String {
    timestamp
        .with_timezone(&timezone)
        .format("%H:%M")
        .to_string()
}
