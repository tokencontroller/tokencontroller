//! The usage endpoints over HTTP: the token entries endpoint, CSV import and the
//! OpenTelemetry receiver.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use prost::Message as _;
use serde::{Deserialize, Serialize};
use tokencontroller_core::extension::{TelemetryBatch, TelemetrySignal};
use utoipa::ToSchema;

use super::csv_import::{self, RowProblem};
use super::entry::{CheckedTokenEntry, NewTokenEntry};
use super::entry_body;
use super::otlp::{self, DecodeError, Encoding, Signal};
use super::received::{self, Arrival, Endpoint};
use super::store::{self, StoredEntry, Telemetry, TelemetryOutcome};
use crate::AppState;
use crate::error::{ApiError, ErrorBody};
use crate::sign_in::{Caller, Credential, CredentialKind, Member};

/// The most token entries one call may send.
pub const MAX_ENTRIES_PER_CALL: usize = 1_000;

/// The largest request body the usage endpoints take, before decompression. OTLP
/// bodies are also limited after it, to [`otlp::MAX_BODY_BYTES`].
pub const MAX_REQUEST_BYTES: usize = otlp::MAX_BODY_BYTES;

/// One token entry, or a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum TokenEntries {
    One(Box<NewTokenEntry>),
    Many(Vec<NewTokenEntry>),
}

/// What storing gave: one result per token entry sent, in the same shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(untagged)]
pub enum StoredEntries {
    One(StoredEntry),
    Many(Vec<StoredEntry>),
}

/// Report token entries: one message or session record, or a list. The
/// person of every message is the token's creator, or you when signed in.
/// Send the counts by kind as `tokens`, or paste the `usage` object of an
/// Anthropic or `OpenAI` response as it came, with `usage_format` and the
/// provider's `response_id`. What arrived is stored first as a received
/// record, without content text unless the organization keeps it. Each
/// entry becomes message events; a message sent again with the same session
/// id and message id, or the same `response_id`, is the same record, and an
/// entry with a `local_id` seen before adds nothing. The answer carries each
/// entry's cost, label and the tags that are no value on record.
#[utoipa::path(
    post,
    path = "/token-entries",
    tag = "token entries",
    request_body = TokenEntries,
    responses(
        (status = CREATED, body = StoredEntries),
        (status = BAD_REQUEST, description = "The body is not JSON, or a token entry breaks the schema; the message names the field. No message was made; a body that is JSON is kept as a received record", body = ErrorBody),
        (status = UNSUPPORTED_MEDIA_TYPE, description = "The request has no Content-Type: application/json header", body = ErrorBody),
        (status = TOO_MANY_REQUESTS, description = "The organization reached its daily limit of messages or received bytes; no message was made", body = ErrorBody),
    ),
)]
pub(super) async fn create_token_entries(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    caller.require_credential(&[CredentialKind::Service, CredentialKind::Session])?;
    if caller.credential.kind() == CredentialKind::Session && caller.person_removed {
        return Err(ApiError::Unauthorized);
    }
    if !is_json(headers.get(CONTENT_TYPE)) {
        return Ok(unsupported_media_type(
            "send the token entries as JSON with the header Content-Type: application/json",
        ));
    }
    let body: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|error| ApiError::BadRequest(format!("the body is not valid JSON: {error}")))?;
    let person = caller.person()?;
    let received = receive_entries(&state, caller.organization_id, &person, body).await?;
    let (one, entries) =
        entry_body::read(received.stripped).map_err(|error| ApiError::BadRequest(error.0))?;
    if entries.len() > MAX_ENTRIES_PER_CALL {
        return Err(ApiError::BadRequest(format!(
            "send at most {MAX_ENTRIES_PER_CALL} token entries per call"
        )));
    }
    let mut checked = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        checked.push(entry.check().map_err(|error| {
            ApiError::BadRequest(if one {
                error.0
            } else {
                format!("token entry {index} (counting from 0): {error}")
            })
        })?);
    }
    refuse_unknown_kinds(&state, caller.organization_id, &checked, one).await?;
    let mut bodies = store::store_received_entries(
        &state,
        caller.organization_id,
        &person,
        checked,
        Some(&received.id),
    )
    .await?;
    let answer = match (one, bodies.pop()) {
        (true, Some(body)) => StoredEntries::One(body),
        (_, last) => {
            bodies.extend(last);
            StoredEntries::Many(bodies)
        }
    };
    Ok((StatusCode::CREATED, Json(answer)).into_response())
}

/// Refuses a token kind that Token Controller does not read and that no
/// row of the organization's price table has, such as a typo like
/// `outptu`: counted under a name nothing prices, it would leave the cost
/// short without a word (ADR 0041). The log is read only when an entry
/// names a kind outside [`TokenKind::KNOWN`](tokencontroller_core::TokenKind::KNOWN).
async fn refuse_unknown_kinds(
    state: &AppState,
    organization_id: uuid::Uuid,
    entries: &[CheckedTokenEntry],
    one: bool,
) -> Result<(), ApiError> {
    let named: Vec<(
        usize,
        std::collections::BTreeSet<tokencontroller_core::TokenKind>,
    )> = entries
        .iter()
        .map(CheckedTokenEntry::other_kinds)
        .enumerate()
        .filter(|(_, kinds)| !kinds.is_empty())
        .collect();
    if named.is_empty() {
        return Ok(());
    }
    let log = crate::events::Log::load(state, organization_id).await?;
    let priced: std::collections::BTreeSet<&tokencontroller_core::TokenKind> = log
        .events
        .iter()
        .filter_map(|event| match &event.record {
            tokencontroller_core::Record::PriceRow(row) => Some(&row.kind),
            _ => None,
        })
        .collect();
    for (index, kinds) in named {
        if let Some(kind) = kinds.iter().find(|kind| !priced.contains(kind)) {
            let message = unknown_kind(kind);
            return Err(ApiError::BadRequest(if one {
                message
            } else {
                format!("token entry {index} (counting from 0): {message}")
            }));
        }
    }
    Ok(())
}

/// What to tell a sender who counted tokens under a kind nothing prices.
fn unknown_kind(kind: &tokencontroller_core::TokenKind) -> String {
    let known: Vec<String> = tokencontroller_core::TokenKind::KNOWN
        .iter()
        .map(ToString::to_string)
        .collect();
    format!(
        "tokens.{kind} is not a token kind Token Controller prices: use {}, or add a row for {kind} to your price table first",
        known.join(", ")
    )
}

/// Whether a `Content-Type` header names JSON, such as `application/json`
/// or `application/json; charset=utf-8`.
fn is_json(header: Option<&axum::http::HeaderValue>) -> bool {
    header
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|media| media.trim().to_ascii_lowercase())
        .is_some_and(|media| media == "application/json" || media.ends_with("+json"))
}

/// A `415` with the error shape every other error has.
fn unsupported_media_type(message: &str) -> Response {
    (
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        Json(ErrorBody {
            error: "unsupported_media_type",
            message: message.to_owned(),
        }),
    )
        .into_response()
}

/// A received record of token entries, stored, and the entries without
/// content text, ready to read.
struct ReceivedEntries {
    id: String,
    stripped: serde_json::Value,
}

/// Removes the signals and session facts whose name holds content text
/// from each token entry in a body, and answers how many it removed.
fn remove_content_text(body: &mut serde_json::Value) -> usize {
    let entries: Vec<&mut serde_json::Value> = match body {
        serde_json::Value::Array(entries) => entries.iter_mut().collect(),
        entry => vec![entry],
    };
    let mut removed = 0_usize;
    for entry in entries {
        for part in ["signals", "facts"] {
            if let Some(fields) = entry
                .get_mut(part)
                .and_then(serde_json::Value::as_object_mut)
            {
                let before = fields.len();
                fields.retain(|name, _| !otlp::is_content_text_name(name));
                removed = removed.saturating_add(before.saturating_sub(fields.len()));
            }
        }
    }
    removed
}

/// Stores a token entries body as it arrived, before anything else: with
/// content text unless the organization keeps it.
async fn receive_entries(
    state: &AppState,
    organization_id: uuid::Uuid,
    person: &tokencontroller_core::TagValue,
    body: serde_json::Value,
) -> Result<ReceivedEntries, ApiError> {
    let raw = serde_json::to_vec(&body).map_err(|error| ApiError::Internal(error.into()))?;
    received::check_bytes(state, organization_id, raw.len()).await?;
    let keep = received::keeps_content_text(&state.db, organization_id).await?;
    let mut stripped = body;
    let removed = remove_content_text(&mut stripped);
    let stored = if keep || removed == 0 {
        raw.clone()
    } else {
        serde_json::to_vec(&stripped).map_err(|error| ApiError::Internal(error.into()))?
    };
    let id = received::store(
        &state.db,
        organization_id,
        &Arrival {
            endpoint: Endpoint::TokenEntries,
            received_by: Some(person.as_str()),
            content_type: "application/json",
            body: &stored,
            bytes: raw.len(),
            content_kept: keep,
            person_pinned: false,
            through_gateway: false,
        },
    )
    .await?;
    Ok(ReceivedEntries { id, stripped })
}

/// What a CSV file holds, before anything is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CsvPreview {
    /// Rows that can be imported.
    pub ready: usize,
    /// The rows that cannot, with what is wrong in each.
    pub problems: Vec<RowProblem>,
}

/// What a CSV import saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CsvImported {
    pub token_entries: Vec<StoredEntry>,
}

fn read_csv(body: &Bytes) -> Result<Vec<csv_import::Row>, ApiError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| ApiError::BadRequest("the file is not UTF-8 text".to_owned()))?;
    csv_import::parse(text).map_err(|error| ApiError::BadRequest(error.to_string()))
}

fn problems(rows: &[csv_import::Row]) -> Vec<RowProblem> {
    rows.iter()
        .filter_map(|row| {
            row.result.as_ref().err().map(|problem| RowProblem {
                line: row.line,
                problem: problem.clone(),
            })
        })
        .collect()
}

/// Read a CSV file of token entries and show what it holds, with the
/// problem in each row that cannot be read. Saves nothing.
#[utoipa::path(
    post,
    path = "/token-entries/csv/preview",
    tag = "token entries",
    request_body(content = String, content_type = "text/csv"),
    responses(
        (status = OK, body = CsvPreview),
        (status = BAD_REQUEST, description = "The file as a whole cannot be read", body = ErrorBody),
    ),
)]
pub(super) async fn preview_csv(
    _member: Member,
    body: Bytes,
) -> Result<Json<CsvPreview>, ApiError> {
    let rows = read_csv(&body)?;
    let problems = problems(&rows);
    Ok(Json(CsvPreview {
        ready: rows.len().saturating_sub(problems.len()),
        problems,
    }))
}

/// Import a CSV file of token entries as your own messages. Every row must
/// be readable; otherwise nothing is saved.
#[utoipa::path(
    post,
    path = "/token-entries/csv",
    tag = "token entries",
    request_body(content = String, content_type = "text/csv"),
    responses(
        (status = CREATED, body = CsvImported),
        (status = BAD_REQUEST, description = "A row cannot be read; nothing was saved", body = ErrorBody),
        (status = TOO_MANY_REQUESTS, description = "The organization reached its daily limit of messages or received bytes; no message was made", body = ErrorBody),
    ),
)]
pub(super) async fn import_csv(
    State(state): State<AppState>,
    member: Member,
    body: Bytes,
) -> Result<(StatusCode, Json<CsvImported>), ApiError> {
    member.require_credential(&[CredentialKind::Session])?;
    let rows = read_csv(&body)?;
    if let Some(first) = problems(&rows).first() {
        return Err(ApiError::BadRequest(format!(
            "line {}: {}; nothing was saved",
            first.line, first.problem
        )));
    }
    let checked: Vec<CheckedTokenEntry> =
        rows.into_iter().filter_map(|row| row.result.ok()).collect();
    refuse_unknown_kinds(&state, member.organization_id, &checked, true).await?;
    let person = member.person()?;
    received::check_bytes(&state, member.organization_id, body.len()).await?;
    // A `signals.<name>` column may hold content text: it is left out of
    // the record unless the organization keeps it.
    let keep = received::keeps_content_text(&state.db, member.organization_id).await?;
    let stripped = if keep {
        None
    } else {
        let text = std::str::from_utf8(&body)
            .map_err(|_| ApiError::BadRequest("the file is not UTF-8 text".to_owned()))?;
        csv_import::without_content_text(text)
            .map_err(|error| ApiError::BadRequest(error.to_string()))?
    };
    let id = received::store(
        &state.db,
        member.organization_id,
        &Arrival {
            endpoint: Endpoint::TokenEntriesCsv,
            received_by: Some(person.as_str()),
            content_type: "text/csv",
            body: stripped.as_ref().map_or(&body[..], String::as_bytes),
            bytes: body.len(),
            content_kept: keep,
            person_pinned: false,
            through_gateway: false,
        },
    )
    .await?;
    let token_entries =
        store::store_received_entries(&state, member.organization_id, &person, checked, Some(&id))
            .await?;
    Ok((StatusCode::CREATED, Json(CsvImported { token_entries })))
}

fn decode_failure(error: &DecodeError) -> Response {
    let (status, code) = match error {
        DecodeError::UnsupportedContentType(_) | DecodeError::UnsupportedContentEncoding(_) => {
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type")
        }
        DecodeError::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        DecodeError::Gzip(_) | DecodeError::Protobuf(_) | DecodeError::Json(_) => {
            (StatusCode::BAD_REQUEST, "bad_request")
        }
    };
    (
        status,
        Json(ErrorBody {
            error: code,
            message: error.to_string(),
        }),
    )
        .into_response()
}

/// Reads an export into messages and activities, and gives the body to
/// store when content text had to be removed from it, as protobuf.
fn read_export(
    raw: &[u8],
    encoding: Encoding,
    signal: Signal,
    keep: bool,
) -> Result<(otlp::Extracted, Option<Vec<u8>>), otlp::DecodeError> {
    match signal {
        Signal::Logs => otlp::decode_logs(raw, encoding).map(|mut request| {
            let extracted = otlp::extract_from_logs(&request);
            let stored =
                (!keep && otlp::strip_logs(&mut request) > 0).then(|| request.encode_to_vec());
            (extracted, stored)
        }),
        Signal::Traces => otlp::decode_traces(raw, encoding).map(|mut request| {
            let extracted = otlp::extract_from_traces(&request);
            let stored =
                (!keep && otlp::strip_traces(&mut request) > 0).then(|| request.encode_to_vec());
            (extracted, stored)
        }),
        Signal::Metrics => otlp::decode_metrics(raw, encoding).map(|mut request| {
            let extracted = otlp::extract_from_metrics(&request);
            let stored =
                (!keep && otlp::strip_metrics(&mut request) > 0).then(|| request.encode_to_vec());
            (extracted, stored)
        }),
    }
}

/// Whether the caller's organization token was made for one person, whose
/// every message it then is.
/// How an organization token names people: `(pins_person, gateway)`.
/// Other credentials do neither.
async fn token_trust(state: &AppState, caller: &Caller) -> Result<(bool, bool), ApiError> {
    let Credential::Organization { token_id } = caller.credential else {
        return Ok((false, false));
    };
    Ok(sqlx::query!(
        "SELECT pins_person, gateway FROM api_tokens WHERE id = $1",
        token_id
    )
    .fetch_optional(&state.db)
    .await?
    .map_or((false, false), |row| (row.pins_person, row.gateway)))
}

/// One OTLP export: checks the organization token, hands the batch to the
/// extension, drops prompt text and stores each model call.
async fn receive(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    body: &[u8],
    signal: Signal,
) -> Result<Response, ApiError> {
    caller.require_credential(&[CredentialKind::Organization])?;
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let decoded = Encoding::from_content_type(header(CONTENT_TYPE)).and_then(|encoding| {
        otlp::decompress(header(CONTENT_ENCODING), body).map(|raw| (encoding, raw))
    });
    let (encoding, raw) = match decoded {
        Ok(decoded) => decoded,
        Err(error) => return Ok(decode_failure(&error)),
    };
    let organization_id = caller.organization_id.to_string();
    state.extension.forward_telemetry(&TelemetryBatch {
        organization_id: &organization_id,
        signal: match signal {
            Signal::Logs => TelemetrySignal::Logs,
            Signal::Traces => TelemetrySignal::Traces,
            Signal::Metrics => TelemetrySignal::Metrics,
        },
        content_type: encoding.content_type(),
        body: &raw,
    });
    received::check_bytes(state, caller.organization_id, raw.len()).await?;
    let keep = received::keeps_content_text(&state.db, caller.organization_id).await?;
    let read = read_export(&raw, encoding, signal, keep);
    let (extracted, stripped) = match read {
        Ok(read) => read,
        Err(error) => return Ok(decode_failure(&error)),
    };
    // Collection is holy: what arrived is stored before anything is read
    // into the log, without content text unless the organization keeps it.
    let (content_type, body) = match &stripped {
        Some(stripped) => (Encoding::Protobuf.content_type(), stripped.as_slice()),
        None => (encoding.content_type(), raw.as_slice()),
    };
    let person = caller.person()?;
    let (pinned, gateway) = token_trust(state, caller).await?;
    let id = received::store(
        &state.db,
        caller.organization_id,
        &Arrival {
            endpoint: match signal {
                Signal::Logs => Endpoint::OtlpLogs,
                Signal::Traces => Endpoint::OtlpTraces,
                Signal::Metrics => Endpoint::OtlpMetrics,
            },
            received_by: Some(person.as_str()),
            content_type,
            body,
            bytes: raw.len(),
            content_kept: keep,
            person_pinned: pinned,
            through_gateway: gateway,
        },
    )
    .await?;
    let outcome = if extracted.messages.is_empty() && extracted.activities.is_empty() {
        TelemetryOutcome::default()
    } else {
        store::store_received_telemetry(
            state,
            caller.organization_id,
            Telemetry {
                messages: extracted.messages,
                activities: extracted.activities,
                received: Some(id),
                reread: false,
                pinned: pinned.then(|| person.to_string()),
                gateway,
            },
        )
        .await?
    };
    tracing::debug!(
        new = outcome.new_messages,
        known = outcome.known_messages,
        activities = outcome.new_activities,
        content_removed = extracted.content_removed,
        "telemetry received"
    );
    // Only prompts and responses ask something of the sender: tool and
    // system text is removed the same way, but no agent setting stops it,
    // so a sender with prompt logging off gets no warning for it.
    let removed = extracted.conversation_removed;
    let message = if removed == 0 || keep {
        String::new()
    } else {
        format!(
            "{removed} records carried prompts or responses, which were removed on arrival; the rest was counted. Turn off prompt logging in the agent's telemetry settings to send none."
        )
    };
    let rejected = 0;
    let (content_type, answer) = otlp::encode_response(signal, rejected, &message, encoding);
    Ok(([(CONTENT_TYPE, content_type)], answer).into_response())
}

/// OTLP logs: one model call per event, for Claude Code, Codex CLI, Gemini
/// CLI and Cursor. Takes the organization token.
#[utoipa::path(
    post,
    path = "/ingest/otlp/v1/logs",
    tag = "telemetry",
    request_body(content = Vec<u8>, content_type = "application/x-protobuf", description = "An OTLP ExportLogsServiceRequest, as protobuf or JSON, optionally gzip-compressed"),
    responses(
        (status = OK, description = "An OTLP ExportLogsServiceResponse"),
        (status = BAD_REQUEST, body = ErrorBody),
        (status = PAYLOAD_TOO_LARGE, body = ErrorBody),
        (status = UNSUPPORTED_MEDIA_TYPE, body = ErrorBody),
        (status = TOO_MANY_REQUESTS, description = "The organization reached its daily limit of messages or received bytes; no message was made", body = ErrorBody),
    ),
)]
pub(super) async fn otlp_logs(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    receive(&state, &caller, &headers, &body, Signal::Logs).await
}

/// OTLP traces: one model call per chat span, for Copilot CLI. Takes the
/// organization token.
#[utoipa::path(
    post,
    path = "/ingest/otlp/v1/traces",
    tag = "telemetry",
    request_body(content = Vec<u8>, content_type = "application/x-protobuf", description = "An OTLP ExportTraceServiceRequest, as protobuf or JSON, optionally gzip-compressed"),
    responses(
        (status = OK, description = "An OTLP ExportTraceServiceResponse"),
        (status = BAD_REQUEST, body = ErrorBody),
        (status = PAYLOAD_TOO_LARGE, body = ErrorBody),
        (status = UNSUPPORTED_MEDIA_TYPE, body = ErrorBody),
        (status = TOO_MANY_REQUESTS, description = "The organization reached its daily limit of messages or received bytes; no message was made", body = ErrorBody),
    ),
)]
pub(super) async fn otlp_traces(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    receive(&state, &caller, &headers, &body, Signal::Traces).await
}

/// OTLP metrics: accepted and not counted, because the events already count
/// every model call. Takes the organization token.
#[utoipa::path(
    post,
    path = "/ingest/otlp/v1/metrics",
    tag = "telemetry",
    request_body(content = Vec<u8>, content_type = "application/x-protobuf", description = "An OTLP ExportMetricsServiceRequest, as protobuf or JSON, optionally gzip-compressed"),
    responses(
        (status = OK, description = "An OTLP ExportMetricsServiceResponse"),
        (status = BAD_REQUEST, body = ErrorBody),
        (status = PAYLOAD_TOO_LARGE, body = ErrorBody),
        (status = UNSUPPORTED_MEDIA_TYPE, body = ErrorBody),
    ),
)]
pub(super) async fn otlp_metrics(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    receive(&state, &caller, &headers, &body, Signal::Metrics).await
}
