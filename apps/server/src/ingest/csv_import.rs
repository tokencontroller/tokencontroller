//! CSV import of token entries: one token entry per row, the columns named
//! after the fields of the token entry schema. Nested fields use a dot:
//! `tokens.input`, `tags.team`, `signals.branch`. `tc export --csv` writes
//! the same format.
//!
//! The import reads the whole file first and shows every row with its
//! problem, so nothing is saved until the person has seen what was read.

use std::collections::BTreeMap;

use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

use super::entry::{CheckedTokenEntry, Facts, NewTokenEntry, Signals, TokensInput};

/// The most rows one import may hold.
pub const MAX_ROWS: usize = 10_000;

/// Columns that are not tags, in the order `tc export --csv` writes them.
pub const COLUMNS: [&str; 22] = [
    "agent_harness",
    "agent_name",
    "model",
    "provider",
    "started_at",
    "ended_at",
    "tokens.input",
    "tokens.output",
    "tokens.cache_write",
    "tokens.cache_read",
    "reported_cost",
    "summary",
    "feature",
    "project",
    "session_id",
    "local_id",
    "signals.branch",
    "signals.working_directory",
    "signals.repository",
    "signals.pull_request",
    "signals.pull_request_title",
    "signals.subagent_type",
];

/// Why the file as a whole cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CsvError {
    #[error("the file is empty")]
    Empty,
    #[error("the file has no {0} column")]
    MissingColumn(&'static str),
    #[error(
        "column {0:?} is not a field of the token entry schema; tags, other token kinds and other signals go in columns named tags.<name>, tokens.<kind> and signals.<name>"
    )]
    UnknownColumn(String),
    #[error("column {0:?} appears twice")]
    DuplicateColumn(String),
    #[error("the file has more than {MAX_ROWS} rows; split it into several imports")]
    TooManyRows,
    #[error("the file cannot be read as CSV: {0}")]
    Unreadable(String),
}

/// One row as read, for the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The line in the file, counting the header as line 1.
    pub line: u64,
    pub result: Result<CheckedTokenEntry, String>,
}

/// What a preview shows per row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RowProblem {
    pub line: u64,
    pub problem: String,
}

const REQUIRED: [&str; 4] = ["agent_harness", "model", "started_at", "ended_at"];

/// Reads a CSV file of token entries. Comma or semicolon separated; a
/// leading byte order mark is skipped.
///
/// # Errors
///
/// A [`CsvError`] when the file as a whole cannot be read. Problems in
/// single rows are in each [`Row`] instead.
pub fn parse(text: &str) -> Result<Vec<Row>, CsvError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines().next().ok_or(CsvError::Empty)?;
    let separator = separator_of(text);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(separator)
        .flexible(false)
        .trim(csv::Trim::Headers)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = reader
        .headers()
        .map_err(|error| CsvError::Unreadable(error.to_string()))?
        .iter()
        .map(str::to_owned)
        .collect();
    check_headers(&headers)?;

    let mut rows = Vec::new();
    for record in reader.records() {
        if rows.len() >= MAX_ROWS {
            return Err(CsvError::TooManyRows);
        }
        let record = record.map_err(|error| CsvError::Unreadable(error.to_string()))?;
        let line = record.position().map_or(0, csv::Position::line);
        let cells: BTreeMap<&str, &str> = headers
            .iter()
            .map(String::as_str)
            .zip(record.iter().map(str::trim))
            .filter(|(_, value)| !value.is_empty())
            .collect();
        if cells.is_empty() {
            continue;
        }
        let result =
            entry_from_cells(&cells).and_then(|entry| entry.check().map_err(|error| error.0));
        rows.push(Row { line, result });
    }
    Ok(rows)
}

fn separator_of(text: &str) -> u8 {
    let first_line = text.lines().next().unwrap_or_default();
    if first_line.matches(';').count() > first_line.matches(',').count() {
        b';'
    } else {
        b','
    }
}

/// The file without its columns of content text (`signals.prompt` and the
/// like), as the received record keeps it when the organization keeps
/// none. `None` when no column holds content text.
///
/// # Errors
///
/// A [`CsvError`] when the file cannot be read.
pub fn without_content_text(text: &str) -> Result<Option<String>, CsvError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let separator = separator_of(text);
    let unreadable = |error: csv::Error| CsvError::Unreadable(error.to_string());
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(separator)
        .flexible(true)
        .has_headers(false)
        .from_reader(text.as_bytes());
    let mut records = reader.records();
    let Some(headers) = records.next().transpose().map_err(unreadable)? else {
        return Ok(None);
    };
    let keep: Vec<bool> = headers
        .iter()
        .map(|header| {
            !header
                .trim()
                .strip_prefix("signals.")
                .is_some_and(super::otlp::is_content_text_name)
        })
        .collect();
    if keep.iter().all(|kept| *kept) {
        return Ok(None);
    }
    let mut writer = csv::WriterBuilder::new()
        .delimiter(separator)
        .flexible(true)
        .from_writer(Vec::new());
    for record in std::iter::once(Ok(headers)).chain(records) {
        let record = record.map_err(unreadable)?;
        let kept = record
            .iter()
            .enumerate()
            .filter(|(index, _)| keep.get(*index).copied().unwrap_or(true));
        writer
            .write_record(kept.map(|(_, cell)| cell))
            .map_err(unreadable)?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|error| CsvError::Unreadable(error.to_string()))?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|error| CsvError::Unreadable(error.to_string()))
}

fn check_headers(headers: &[String]) -> Result<(), CsvError> {
    let mut seen = std::collections::BTreeSet::new();
    for header in headers {
        if !seen.insert(header.as_str()) {
            return Err(CsvError::DuplicateColumn(header.clone()));
        }
        // Tags, token kinds and signals beyond the named columns are open.
        let known = COLUMNS.contains(&header.as_str())
            || ["tags.", "tokens.", "signals."].iter().any(|prefix| {
                header
                    .strip_prefix(prefix)
                    .is_some_and(|name| !name.is_empty())
            });
        if !known {
            return Err(CsvError::UnknownColumn(header.clone()));
        }
    }
    for required in REQUIRED {
        if !seen.contains(required) {
            return Err(CsvError::MissingColumn(required));
        }
    }
    Ok(())
}

fn text(cells: &BTreeMap<&str, &str>, column: &str) -> Option<String> {
    cells.get(column).map(|value| (*value).to_owned())
}

fn required(cells: &BTreeMap<&str, &str>, column: &str) -> Result<String, String> {
    text(cells, column).ok_or_else(|| format!("{column} is empty"))
}

fn time(cells: &BTreeMap<&str, &str>, column: &str) -> Result<OffsetDateTime, String> {
    let value = required(cells, column)?;
    OffsetDateTime::parse(&value, &Rfc3339).map_err(|_| {
        format!("{column} {value:?} is not a date and time such as 2026-09-18T09:12:00Z")
    })
}

fn count(cells: &BTreeMap<&str, &str>, column: &str) -> Result<Option<u64>, String> {
    cells
        .get(column)
        .map(|value| {
            value
                .replace(['_', ' '], "")
                .parse()
                .map_err(|_| format!("{column} {value:?} is not a whole number of tokens"))
        })
        .transpose()
}

/// The token kinds in columns beyond the four named ones, such as
/// `tokens.cache_write_1h`.
fn other_kinds(cells: &BTreeMap<&str, &str>) -> Result<BTreeMap<String, u64>, String> {
    let mut kinds = BTreeMap::new();
    for column in cells.keys().filter(|column| !COLUMNS.contains(column)) {
        if let Some(kind) = column.strip_prefix("tokens.")
            && let Some(tokens) = count(cells, column)?
        {
            kinds.insert(kind.to_owned(), tokens);
        }
    }
    Ok(kinds)
}

fn entry_from_cells(cells: &BTreeMap<&str, &str>) -> Result<NewTokenEntry, String> {
    let reported_cost = cells
        .get("reported_cost")
        .map(|value| crate::events::json::Amount::Text(value.replace(',', ".")));
    let pull_request = match cells.get("signals.pull_request") {
        None => None,
        Some(value) => Some(
            value
                .trim_start_matches('#')
                .parse()
                .map_err(|_| format!("signals.pull_request {value:?} is not a number"))?,
        ),
    };
    let tags = cells
        .iter()
        .filter_map(|(column, value)| {
            column
                .strip_prefix("tags.")
                .map(|name| (name.to_owned(), (*value).to_owned()))
        })
        .collect();
    Ok(NewTokenEntry {
        agent_harness: required(cells, "agent_harness")?,
        agent_name: text(cells, "agent_name"),
        model: required(cells, "model")?,
        provider: text(cells, "provider"),
        started_at: time(cells, "started_at")?,
        ended_at: time(cells, "ended_at")?,
        tokens: Some(TokensInput {
            input: count(cells, "tokens.input")?,
            output: count(cells, "tokens.output")?,
            cache_write: count(cells, "tokens.cache_write")?,
            cache_read: count(cells, "tokens.cache_read")?,
            other: other_kinds(cells)?,
        }),
        usage: None,
        usage_format: None,
        response_id: None,
        reported_cost,
        summary: text(cells, "summary"),
        facts: Facts::default(),
        feature: text(cells, "feature"),
        project: text(cells, "project"),
        tags,
        signals: Signals {
            branch: text(cells, "signals.branch"),
            working_directory: text(cells, "signals.working_directory"),
            repository: text(cells, "signals.repository"),
            pull_request,
            pull_request_title: text(cells, "signals.pull_request_title"),
            subagent_type: text(cells, "signals.subagent_type"),
            keys: Vec::new(),
            config: BTreeMap::new(),
            other: cells
                .iter()
                .filter(|(column, _)| !COLUMNS.contains(column))
                .filter_map(|(column, value)| {
                    column.strip_prefix("signals.").map(|name| {
                        (
                            name.to_owned(),
                            serde_json::Value::String((*value).to_owned()),
                        )
                    })
                })
                .collect(),
        },
        session_id: text(cells, "session_id"),
        messages: Vec::new(),
        splits: Vec::new(),
        local_id: text(cells, "local_id"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_of_content_text_are_left_out_of_what_is_kept() {
        let file = "agent_harness;model;signals.prompt;signals.queue\nbot;m1;\"fix it; now\";eu\n";
        let kept = without_content_text(file).unwrap().unwrap();
        assert_eq!(kept, "agent_harness;model;signals.queue\nbot;m1;eu\n");
        assert_eq!(
            without_content_text("agent_harness,model\nbot,m1\n").unwrap(),
            None
        );
    }

    const FILE: &str = "\u{feff}agent_harness,model,started_at,ended_at,tokens.input,tokens.output,reported_cost,summary,feature,tags.team\n\
        claude-code,claude-sonnet-5,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z,1200,300,0.42,\"Fixed the cart, and tests\",KD-214,web\n\
        ,,,,,,,,,\n\
        codex-cli,gpt-5,2026-09-18T10:00:00Z,2026-09-18T09:00:00Z,10,1,,,,\n\
        codex-cli,gpt-5,yesterday,2026-09-18T11:00:00Z,10,1,,,,\n";

    #[test]
    fn rows_are_read_with_their_lines_and_problems() {
        let rows = parse(FILE).unwrap();
        assert_eq!(rows.len(), 3);

        let first = rows[0].result.as_ref().unwrap();
        assert_eq!(rows[0].line, 2);
        assert_eq!(
            first.entry.summary.as_deref(),
            Some("Fixed the cart, and tests")
        );
        assert_eq!(first.entry.tokens.as_ref().unwrap().input, Some(1200));
        assert_eq!(first.entry.tags["team"], "web");
        assert_eq!(first.tags["feature"], "KD-214");
        assert_eq!(first.reported_cost.unwrap().nanos(), 420_000_000);

        assert_eq!(rows[1].line, 4);
        assert_eq!(
            rows[1].result,
            Err("ended_at is before started_at".to_owned())
        );
        assert!(
            rows[2]
                .result
                .as_ref()
                .unwrap_err()
                .contains("started_at \"yesterday\"")
        );
    }

    #[test]
    fn semicolons_and_decimal_commas_work() {
        let file = "agent_harness;model;started_at;ended_at;tokens.input;reported_cost\n\
            claude-code;claude-sonnet-5;2026-09-18T09:12:00Z;2026-09-18T09:40:00Z;1 200;0,5\n";
        let rows = parse(file).unwrap();
        let entry = rows[0].result.as_ref().unwrap();
        assert_eq!(entry.entry.tokens.as_ref().unwrap().input, Some(1200));
        // A kind left out has no tokens.
        assert_eq!(
            entry.messages[0].tokens,
            Some(tokencontroller_core::TokenCounts::common(1200, 0, 0, 0))
        );
        assert_eq!(entry.reported_cost.unwrap().nanos(), 500_000_000);
    }

    #[test]
    fn the_header_must_name_schema_fields() {
        assert_eq!(parse(""), Err(CsvError::Empty));
        assert_eq!(
            parse("agent_harness,model,started_at\n"),
            Err(CsvError::MissingColumn("ended_at"))
        );
        assert_eq!(
            parse("agent_harness,model,started_at,ended_at,team\n"),
            Err(CsvError::UnknownColumn("team".to_owned()))
        );
        assert_eq!(
            parse("agent_harness,model,model,started_at,ended_at\n"),
            Err(CsvError::DuplicateColumn("model".to_owned()))
        );
    }

    #[test]
    fn every_column_tc_writes_is_read() {
        let header = COLUMNS.join(",");
        let row = "claude-code,review bot,claude-sonnet-5,anthropic,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z,1,2,3,4,0.1,did it,KD-1,storefront,s-9,claude-code:s-9,KD-1-fix,/src/shop,github.com/kestrel/storefront,#42,KD-1 refunds,review";
        let rows = parse(&format!("{header}\n{row}\n")).unwrap();
        let checked = rows[0].result.as_ref().unwrap();
        let entry = &checked.entry;
        assert_eq!(entry.agent_name.as_deref(), Some("review bot"));
        assert_eq!(
            checked.messages[0].tokens,
            Some(tokencontroller_core::TokenCounts::common(1, 2, 3, 4))
        );
        assert_eq!(entry.project.as_deref(), Some("storefront"));
        assert_eq!(entry.feature.as_deref(), Some("KD-1"));
        assert_eq!(entry.session_id.as_deref(), Some("s-9"));
        assert_eq!(entry.local_id.as_deref(), Some("claude-code:s-9"));
        assert_eq!(entry.signals.pull_request, Some(42));
        assert_eq!(
            entry.signals.pull_request_title.as_deref(),
            Some("KD-1 refunds")
        );
        assert_eq!(entry.signals.subagent_type.as_deref(), Some("review"));
        assert_eq!(
            entry.signals.repository.as_deref(),
            Some("github.com/kestrel/storefront")
        );
    }

    #[test]
    fn other_token_kinds_and_signals_have_columns_of_their_own() {
        let file = "agent_harness,model,started_at,ended_at,tokens.input,tokens.cache_write_1h,signals.organization.id\n\
                    claude-code,claude-sonnet-5,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z,10,4,6f1e2a3b\n";
        let rows = parse(file).unwrap();
        let checked = rows[0].result.as_ref().unwrap();
        let tokens = checked.messages[0].tokens.as_ref().unwrap();
        assert_eq!(tokens.get(&tokencontroller_core::TokenKind::INPUT), 10);
        assert_eq!(
            tokens.get(&tokencontroller_core::TokenKind::CACHE_WRITE_1H),
            4
        );
        assert_eq!(
            checked.entry.signals.other.get("organization.id"),
            Some(&serde_json::json!("6f1e2a3b"))
        );
        let broken = "agent_harness,model,started_at,ended_at,tokens.Thinking\n\
                      a,m,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z,3\n";
        let rows = parse(broken).unwrap();
        assert!(rows[0].result.as_ref().unwrap_err().contains("token kind"));
        for prefix in ["tokens.", "signals."] {
            assert_eq!(
                parse(&format!(
                    "agent_harness,model,started_at,ended_at,{prefix}\n"
                )),
                Err(CsvError::UnknownColumn(prefix.to_owned()))
            );
        }
    }

    #[test]
    fn a_file_with_too_many_rows_is_refused() {
        let mut file = String::from("agent_harness,model,started_at,ended_at\n");
        for _ in 0..=MAX_ROWS {
            file.push_str("a,m,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z\n");
        }
        assert_eq!(parse(&file), Err(CsvError::TooManyRows));
    }
}
