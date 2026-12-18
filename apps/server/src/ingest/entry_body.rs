//! Reads a token entries body: one token entry or a list of them, with
//! every problem told in plain words that name the field, never in the
//! words of the code that reads it.

use serde_json::Value;

use super::entry::{EntryError, NewTokenEntry};
use super::usage;

/// Where a sender finds every field.
const SCHEMA_PAGE: &str = "https://docs.tokencontroller.com/reference/token-entry";

/// The entries of a body, and whether it was one entry rather than a list.
///
/// # Errors
///
/// An [`EntryError`] naming the entry, in a list, and the field that is
/// wrong.
pub fn read(body: Value) -> Result<(bool, Vec<NewTokenEntry>), EntryError> {
    match body {
        Value::Array(values) => {
            let mut entries = Vec::with_capacity(values.len());
            for (index, value) in values.into_iter().enumerate() {
                entries.push(one(value).map_err(|error| {
                    EntryError(format!("token entry {index} (counting from 0): {error}"))
                })?);
            }
            Ok((false, entries))
        }
        value @ Value::Object(_) => Ok((true, vec![one(value)?])),
        other => Err(EntryError(format!(
            "the body must be a token entry, a JSON object, or a list of them, not {}",
            kind_of(&other)
        ))),
    }
}

fn one(value: Value) -> Result<NewTokenEntry, EntryError> {
    let Value::Object(fields) = &value else {
        return Err(EntryError(format!(
            "a token entry must be a JSON object, not {}",
            kind_of(&value)
        )));
    };
    if let Some(Value::Object(tokens)) = fields.get("tokens")
        && let Some(name) = tokens
            .keys()
            .find(|name| usage::PROVIDER_FIELDS.contains(&name.as_str()))
    {
        return Err(EntryError(usage::provider_field_in_tokens(name)));
    }
    serde_path_to_error::deserialize(value).map_err(|error| {
        let path = error.path().to_string();
        EntryError(plain(&path, &error.into_inner().to_string()))
    })
}

/// What a JSON value is, in words.
fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// The text between the first pair of backticks in a reader's message.
fn quoted(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once('`')?;
    rest.split_once('`').map(|(name, _)| name)
}

/// The field a path names, with `.` for the entry itself.
fn joined(path: &str, name: &str) -> String {
    if path == "." || path.is_empty() {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

/// What a field must hold, by its name.
fn expected(path: &str) -> &'static str {
    let last = path.rsplit(['.', '[']).next().unwrap_or(path);
    match last {
        "started_at" | "ended_at" | "at" => {
            "a moment in RFC 3339, such as \"2026-03-18T09:00:00Z\""
        }
        "reported_cost" | "fraction" => "a number or a decimal string, such as \"0.031\"",
        "tags" | "signals" | "facts" | "tokens" | "config" | "usage" => "an object",
        "messages" | "splits" | "keys" | "message_ids" => "a list",
        "pull_request" | "turns" | "tool_calls" | "retries" | "duration_seconds" | "subagents"
        | "files_touched" => "a whole number of 0 or more",
        _ if path.starts_with("tokens.") || path.contains(".tokens.") => {
            "a whole number of tokens, 0 or more"
        }
        _ => "text",
    }
}

/// A reader's message told in plain words for the field at `path`.
fn plain(path: &str, message: &str) -> String {
    if message.starts_with("missing field") {
        let name = quoted(message).unwrap_or("a field");
        return format!("{} is missing", joined(path, name));
    }
    if message.starts_with("unknown field") {
        let name = quoted(message).unwrap_or("a field");
        let field = if path.ends_with(name) {
            path.to_owned()
        } else {
            joined(path, name)
        };
        return format!("{field} is not a field of a token entry; the fields are on {SCHEMA_PAGE}");
    }
    if path == "." || path.is_empty() {
        return format!("the token entry cannot be read; the fields are on {SCHEMA_PAGE}");
    }
    format!("{path} must be {}", expected(path))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry() -> Value {
        json!({
            "agent_harness": "support-desk",
            "model": "claude-sonnet-5",
            "started_at": "2026-03-18T09:12:00Z",
            "ended_at": "2026-03-18T09:14:10Z",
            "tokens": {"input": 4120, "output": 610}
        })
    }

    fn problem(body: Value) -> String {
        read(body).unwrap_err().0
    }

    /// No message may carry the words of the code that reads the body.
    fn plain_words(message: &str) {
        for word in [
            "enum",
            "struct",
            "variant",
            "u64",
            "i64",
            "Option",
            "TokenEntries",
            "serde",
            "invalid type",
        ] {
            assert!(!message.contains(word), "{message:?} says {word}");
        }
    }

    #[test]
    fn one_entry_or_a_list_is_read() {
        let (one, entries) = read(entry()).unwrap();
        assert!(one);
        assert_eq!(entries.len(), 1);
        let (one, entries) = read(json!([entry(), entry()])).unwrap();
        assert!(!one);
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn every_problem_names_its_field_in_plain_words() {
        let cases = [
            ("model", json!(null), "model must be text"),
            (
                "tokens",
                json!({"input": "many"}),
                "tokens.input must be a whole number of tokens",
            ),
            (
                "tokens",
                json!({"input": -1}),
                "tokens.input must be a whole number of tokens",
            ),
            (
                "started_at",
                json!("yesterday"),
                "started_at must be a moment in RFC 3339",
            ),
            (
                "reported_cost",
                json!(true),
                "reported_cost must be a number or a decimal string",
            ),
            ("tags", json!(["acme"]), "tags must be an object"),
            (
                "colour",
                json!("red"),
                "colour is not a field of a token entry",
            ),
            (
                "messages",
                json!([{"message_id": "m1"}]),
                "messages[0].at is missing",
            ),
        ];
        for (field, value, expected) in cases {
            let mut body = entry();
            body[field] = value;
            let message = problem(body);
            assert!(message.contains(expected), "{field}: {message}");
            plain_words(&message);
        }
        let mut missing = entry();
        missing.as_object_mut().unwrap().remove("model");
        assert_eq!(problem(missing), "model is missing");
    }

    #[test]
    fn a_list_names_the_entry_and_a_body_that_is_no_entry_says_so() {
        let mut broken = entry();
        broken["tokens"] = json!({"output": 1.5});
        let message = problem(json!([entry(), broken]));
        assert!(
            message.starts_with("token entry 1 (counting from 0): tokens.output"),
            "{message}"
        );
        plain_words(&message);
        assert!(problem(json!("hello")).contains("not a string"));
        assert!(
            problem(json!([1]))
                .contains("token entry 0 (counting from 0): a token entry must be a JSON object")
        );
    }

    #[test]
    fn a_providers_usage_object_in_tokens_points_to_usage() {
        let mut anthropic = entry();
        anthropic["tokens"] = json!({
            "input_tokens": 2048, "output_tokens": 503,
            "cache_creation": {"ephemeral_5m_input_tokens": 0}
        });
        let message = problem(anthropic);
        assert!(
            message.contains("is a field of a provider's usage object"),
            "{message}"
        );
        assert!(message.contains("usage_format"));
        plain_words(&message);
    }
}
