// The fixtures follow each agent harness's own telemetry reference:
// - `Claude Code`: https://code.claude.com/docs/en/monitoring-usage (events,
//   standard attributes, service information, traces)
// - Codex CLI: https://developers.openai.com/codex/config-advanced and
//   codex-rs/otel/src/events/session_telemetry.rs in github.com/openai/codex
// - Gemini CLI: docs/cli/telemetry.md and packages/core/src/telemetry/types.ts
//   in github.com/google-gemini/gemini-cli
// - Copilot CLI: https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference#opentelemetry-monitoring
// - Cursor: https://cursor.com/docs/enterprise/opentelemetry-export/wire
// - OTLP/HTTP and its JSON encoding: https://opentelemetry.io/docs/specs/otlp/

use std::collections::BTreeMap;
use std::error::Error;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;
use opentelemetry_proto::tonic::collector::logs::v1::{
    ExportLogsServiceRequest, ExportLogsServiceResponse,
};
use opentelemetry_proto::tonic::collector::metrics::v1::{
    ExportMetricsServiceRequest, ExportMetricsServiceResponse,
};
use opentelemetry_proto::tonic::collector::trace::v1::{
    ExportTraceServiceRequest, ExportTraceServiceResponse,
};
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use opentelemetry_proto::tonic::common::v1::{
    AnyValue, ArrayValue, InstrumentationScope, KeyValue, KeyValueList,
};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::metrics::v1::number_data_point::Value as Number;
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message as _;
use time::macros::datetime;
use tokencontroller_core::{Currency, Money};

use super::*;
use crate::ingest::model::{PersonId, TelemetryHarness, TelemetryMessage, TokenCounts};

/// Person ids as an agent sends them, in the order they are looked up.
fn ids(pairs: &[(&str, &str)]) -> Vec<PersonId> {
    pairs
        .iter()
        .map(|(attribute, value)| PersonId::new(attribute, value))
        .collect()
}

const CLAUDE_CODE_LOGS: &str = include_str!("../../../tests/fixtures/otlp/claude_code_logs.json");
const CODEX_CLI_LOGS: &str = include_str!("../../../tests/fixtures/otlp/codex_cli_logs.json");
const COPILOT_CLI_TRACES: &str =
    include_str!("../../../tests/fixtures/otlp/copilot_cli_traces.json");
const CLAUDE_CODE_METRICS: &str =
    include_str!("../../../tests/fixtures/otlp/claude_code_metrics.json");

// Builders for protobuf requests, from the generated structs.

fn any(value: Value) -> AnyValue {
    AnyValue { value: Some(value) }
}

fn attribute(key: &str, value: Value) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: Some(any(value)),
        key_strindex: 0,
    }
}

fn text(key: &str, value: &str) -> KeyValue {
    attribute(key, Value::StringValue(value.to_owned()))
}

fn int(key: &str, value: i64) -> KeyValue {
    attribute(key, Value::IntValue(value))
}

fn log(time_unix_nano: u64, body: &str, attributes: Vec<KeyValue>) -> LogRecord {
    LogRecord {
        time_unix_nano,
        observed_time_unix_nano: time_unix_nano,
        severity_number: 9,
        body: Some(any(Value::StringValue(body.to_owned()))),
        attributes,
        ..LogRecord::default()
    }
}

fn logs_request(
    resource: Vec<KeyValue>,
    scope: &str,
    log_records: Vec<LogRecord>,
) -> ExportLogsServiceRequest {
    ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(Resource {
                attributes: resource,
                ..Resource::default()
            }),
            scope_logs: vec![ScopeLogs {
                scope: Some(InstrumentationScope {
                    name: scope.to_owned(),
                    ..InstrumentationScope::default()
                }),
                log_records,
                schema_url: String::new(),
            }],
            schema_url: String::new(),
        }],
    }
}

fn span(name: &str, end_time_unix_nano: u64, attributes: Vec<KeyValue>) -> Span {
    Span {
        trace_id: vec![
            0x4b, 0xf9, 0x2f, 0x35, 0x77, 0xb3, 0x4d, 0xa6, 0xa3, 0xce, 0x92, 0x9d, 0x0e, 0x0e,
            0x47, 0x36,
        ],
        span_id: vec![0x00, 0xf0, 0x67, 0xaa, 0x0b, 0xa9, 0x02, 0xb7],
        name: name.to_owned(),
        kind: 3,
        start_time_unix_nano: 1_791_205_500_000_000_000,
        end_time_unix_nano,
        attributes,
        ..Span::default()
    }
}

fn traces_request(
    resource: Vec<KeyValue>,
    scope: &str,
    spans: Vec<Span>,
) -> ExportTraceServiceRequest {
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: resource,
                ..Resource::default()
            }),
            scope_spans: vec![ScopeSpans {
                scope: Some(InstrumentationScope {
                    name: scope.to_owned(),
                    ..InstrumentationScope::default()
                }),
                spans,
                schema_url: String::new(),
            }],
            schema_url: String::new(),
        }],
    }
}

/// Sends a request through protobuf and back, as the endpoint receives it.
fn through_protobuf_logs(
    request: &ExportLogsServiceRequest,
) -> Result<ExportLogsServiceRequest, Box<dyn Error>> {
    Ok(decode_logs(&request.encode_to_vec(), Encoding::Protobuf)?)
}

fn through_protobuf_traces(
    request: &ExportTraceServiceRequest,
) -> Result<ExportTraceServiceRequest, Box<dyn Error>> {
    Ok(decode_traces(&request.encode_to_vec(), Encoding::Protobuf)?)
}

fn gzip(body: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(body)?;
    Ok(encoder.finish()?)
}

fn tags(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn usd(nanos: i64) -> Money {
    Money::from_nanos(nanos, Currency::USD)
}

// The wire.

#[test]
fn content_types_pick_the_encoding() {
    for (header, expected) in [
        (None, Encoding::Protobuf),
        (Some(""), Encoding::Protobuf),
        (Some("application/x-protobuf"), Encoding::Protobuf),
        (Some("Application/X-Protobuf"), Encoding::Protobuf),
        (Some("application/json"), Encoding::Json),
        (Some("application/json; charset=utf-8"), Encoding::Json),
        (Some(" APPLICATION/JSON ;charset=UTF-8"), Encoding::Json),
    ] {
        assert_eq!(
            Encoding::from_content_type(header).unwrap(),
            expected,
            "{header:?}"
        );
    }
    assert_eq!(Encoding::Protobuf.content_type(), "application/x-protobuf");
    assert_eq!(Encoding::Json.content_type(), "application/json");
}

#[test]
fn other_content_types_are_refused() {
    for header in [
        "text/plain",
        "application/grpc",
        "application/protobuf; x=1",
        "application/jsonl",
    ] {
        let error = Encoding::from_content_type(Some(header)).unwrap_err();
        assert!(
            matches!(&error, DecodeError::UnsupportedContentType(named) if named == header),
            "{header}: {error}"
        );
    }
}

#[test]
fn bodies_pass_through_or_are_inflated() {
    let body = CODEX_CLI_LOGS.as_bytes();
    for encoding in [None, Some(""), Some("identity"), Some("IDENTITY")] {
        assert_eq!(decompress(encoding, body).unwrap(), body);
    }
    let compressed = gzip(body).unwrap();
    for encoding in ["gzip", "GZIP", " gzip ", "x-gzip"] {
        assert_eq!(decompress(Some(encoding), &compressed).unwrap(), body);
    }
    // Two gzip members one after the other are one body.
    let mut two_members = gzip(b"{\"resourceLogs\":").unwrap();
    two_members.extend(gzip(b"[]}").unwrap());
    assert_eq!(
        decompress(Some("gzip"), &two_members).unwrap(),
        b"{\"resourceLogs\":[]}"
    );
}

#[test]
fn other_encodings_and_broken_gzip_are_refused() {
    for encoding in ["deflate", "br", "zstd", "gzip, identity"] {
        let error = decompress(Some(encoding), b"{}").unwrap_err();
        assert!(
            matches!(error, DecodeError::UnsupportedContentEncoding(_)),
            "{encoding}"
        );
    }
    let error = decompress(Some("gzip"), b"not gzip at all").unwrap_err();
    assert!(matches!(error, DecodeError::Gzip(_)), "{error}");
}

#[test]
fn bodies_over_the_limit_are_refused() {
    let at_limit = vec![b' '; MAX_BODY_BYTES];
    assert_eq!(decompress(None, &at_limit).unwrap().len(), MAX_BODY_BYTES);
    let over = vec![b' '; MAX_BODY_BYTES.checked_add(1).unwrap()];
    assert!(matches!(
        decompress(None, &over),
        Err(DecodeError::TooLarge)
    ));

    // A small body that inflates past the limit stops at the limit.
    let bomb = gzip(&[0_u8; 4096]).unwrap();
    assert!(bomb.len() < 100);
    assert!(matches!(
        wire_limit(Some("gzip"), &bomb, 4095),
        Err(DecodeError::TooLarge)
    ));
    assert_eq!(wire_limit(Some("gzip"), &bomb, 4096).unwrap().len(), 4096);
    assert!(matches!(
        wire_limit(None, &[0; 11], 10),
        Err(DecodeError::TooLarge)
    ));
}

fn wire_limit(encoding: Option<&str>, body: &[u8], limit: usize) -> Result<Vec<u8>, DecodeError> {
    wire::decompress_up_to(encoding, body, limit)
}

#[test]
fn every_signal_decodes_from_json_and_protobuf() {
    let logs = decode_logs(CLAUDE_CODE_LOGS.as_bytes(), Encoding::Json).unwrap();
    assert_eq!(logs.resource_logs[0].scope_logs[0].log_records.len(), 7);
    assert_eq!(
        decode_logs(&logs.encode_to_vec(), Encoding::Protobuf).unwrap(),
        logs
    );

    let traces = decode_traces(COPILOT_CLI_TRACES.as_bytes(), Encoding::Json).unwrap();
    let first = &traces.resource_spans[0].scope_spans[0].spans[0];
    assert_eq!(
        hex::encode(&first.trace_id),
        "4bf92f3577b34da6a3ce929d0e0e4736"
    );
    assert_eq!(hex::encode(&first.span_id), "00f067aa0ba902b7");
    assert_eq!(first.kind, 3);
    assert_eq!(first.end_time_unix_nano, 1_791_205_507_777_000_000);
    assert_eq!(
        decode_traces(&traces.encode_to_vec(), Encoding::Protobuf).unwrap(),
        traces
    );

    let metrics = decode_metrics(CLAUDE_CODE_METRICS.as_bytes(), Encoding::Json).unwrap();
    let names: Vec<&str> = metrics.resource_metrics[0].scope_metrics[0]
        .metrics
        .iter()
        .map(|metric| metric.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "claude_code.token.usage",
            "claude_code.cost.usage",
            "claude_code.session.count"
        ]
    );
    assert_eq!(
        decode_metrics(&metrics.encode_to_vec(), Encoding::Protobuf).unwrap(),
        metrics
    );
    assert_eq!(
        decode_metrics(b"", Encoding::Protobuf).unwrap(),
        ExportMetricsServiceRequest::default()
    );
}

#[test]
fn broken_bodies_are_named() {
    assert!(matches!(
        decode_logs(b"\xff\xff\xff", Encoding::Protobuf),
        Err(DecodeError::Protobuf(_))
    ));
    assert!(matches!(
        decode_traces(b"{\"resourceSpans\":", Encoding::Json),
        Err(DecodeError::Json(_))
    ));
    assert!(matches!(
        decode_metrics(b"\"metrics\"", Encoding::Json),
        Err(DecodeError::Json(_))
    ));
    // A protobuf body sent as JSON is refused, not misread.
    let protobuf = decode_logs(CODEX_CLI_LOGS.as_bytes(), Encoding::Json)
        .unwrap()
        .encode_to_vec();
    assert!(matches!(
        decode_logs(&protobuf, Encoding::Json),
        Err(DecodeError::Json(_))
    ));
}

#[test]
fn collector_json_that_the_generated_types_refuse_is_repaired() {
    let body = r#"{"resourceLogs":[{"scopeLogs":[{"logRecords":[{"attributes":[
        {"key":"empty.list","value":{"arrayValue":{}}},
        {"key":"empty.map","value":{"kvlistValue":{}}},
        {"key":"ratio","value":{"doubleValue":"0.25"}},
        {"key":"broken","value":{"doubleValue":"NaN"}},
        {"key":"nested","value":{"arrayValue":{"values":[{"kvlistValue":{}}]}}}
    ]}]}]}]}"#;
    let request = decode_logs(body.as_bytes(), Encoding::Json).unwrap();
    let values: Vec<Option<Value>> = request.resource_logs[0].scope_logs[0].log_records[0]
        .attributes
        .iter()
        .map(|attribute| attribute.value.clone().and_then(|value| value.value))
        .collect();
    assert_eq!(
        values,
        [
            Some(Value::ArrayValue(ArrayValue { values: Vec::new() })),
            Some(Value::KvlistValue(KeyValueList { values: Vec::new() })),
            Some(Value::DoubleValue(0.25)),
            None,
            Some(Value::ArrayValue(ArrayValue {
                values: vec![AnyValue {
                    value: Some(Value::KvlistValue(KeyValueList { values: Vec::new() }))
                }]
            })),
        ]
    );
    // A body that is still wrong after the repair keeps its first error.
    let error = decode_logs(br#"{"resourceLogs":[{"scopeLogs":[{"logRecords":[{"attributes":[{"key":"a","value":{"arrayValue":{}}}],"timeUnixNano":"soon"}]}]}]}"#, Encoding::Json).unwrap_err();
    assert!(
        error.to_string().contains("missing field `values`"),
        "{error}"
    );
}

#[test]
fn responses_report_partial_success_only_when_rejecting() {
    let (content_type, body) = encode_response(Signal::Logs, 0, "", Encoding::Protobuf);
    assert_eq!(content_type, "application/x-protobuf");
    assert_eq!(
        ExportLogsServiceResponse::decode(body.as_slice())
            .unwrap()
            .partial_success,
        None
    );

    let (_, body) = encode_response(
        Signal::Logs,
        3,
        "3 events carried prompt text",
        Encoding::Protobuf,
    );
    let partial = ExportLogsServiceResponse::decode(body.as_slice())
        .unwrap()
        .partial_success
        .unwrap();
    assert_eq!(
        (partial.rejected_log_records, partial.error_message.as_str()),
        (3, "3 events carried prompt text")
    );

    let (_, body) = encode_response(Signal::Traces, 2, "dropped", Encoding::Protobuf);
    let partial = ExportTraceServiceResponse::decode(body.as_slice())
        .unwrap()
        .partial_success
        .unwrap();
    assert_eq!(
        (partial.rejected_spans, partial.error_message.as_str()),
        (2, "dropped")
    );

    let (_, body) = encode_response(Signal::Metrics, 1, "bad", Encoding::Protobuf);
    let partial = ExportMetricsServiceResponse::decode(body.as_slice())
        .unwrap()
        .partial_success
        .unwrap();
    assert_eq!(partial.rejected_data_points, 1);

    for signal in [Signal::Logs, Signal::Traces, Signal::Metrics] {
        let (content_type, body) = encode_response(signal, 0, "", Encoding::Json);
        assert_eq!(
            (content_type, body.as_slice()),
            ("application/json", b"{}".as_slice())
        );
        let (_, body) = encode_response(signal, -1, "", Encoding::Protobuf);
        assert!(body.is_empty());
    }
    // A message with nothing rejected is a warning.
    let (_, body) = encode_response(Signal::Logs, 0, "text removed", Encoding::Json);
    assert_eq!(
        body,
        br#"{"partialSuccess":{"errorMessage":"text removed","rejectedLogRecords":0}}"#
    );
    let (_, body) = encode_response(Signal::Traces, 0, "text removed", Encoding::Protobuf);
    let partial = ExportTraceServiceResponse::decode(body.as_slice())
        .unwrap()
        .partial_success
        .unwrap();
    assert_eq!(
        (partial.rejected_spans, partial.error_message.as_str()),
        (0, "text removed")
    );
    let (_, body) = encode_response(
        Signal::Logs,
        3,
        "3 events carried prompt text",
        Encoding::Json,
    );
    let decoded: ExportLogsServiceResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(decoded.partial_success.unwrap().rejected_log_records, 3);
    let (_, body) = encode_response(Signal::Traces, 2, "", Encoding::Json);
    assert_eq!(body, br#"{"partialSuccess":{"rejectedSpans":2}}"#);
    let (_, body) = encode_response(Signal::Metrics, 5, "no", Encoding::Json);
    assert_eq!(
        body,
        br#"{"partialSuccess":{"errorMessage":"no","rejectedDataPoints":5}}"#
    );
}

// Claude Code.

fn claude_code_sonnet_call() -> TelemetryMessage {
    TelemetryMessage {
        harness: TelemetryHarness::ClaudeCode,
        provider: None,
        session_id: "6d1f7a2e-3b4c-4d5e-8f90-1a2b3c4d5e6f".to_owned(),
        message_id: "req_011CXa8bnL9xkqW5tHzP3mYe".to_owned(),
        model: "claude-sonnet-5".to_owned(),
        occurred_at: datetime!(2026-10-05 09:14:03.512 UTC),
        tokens: TokenCounts::common(1204, 1873, 3170, 48211),
        reported_cost: Some(usd(42_391_500)),
        person_ids: ids(&[
            ("user.email", "Ana.Silva@Acme.example"),
            ("user.account_uuid", "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d"),
            ("user.account_id", "user_01BWBeN28kQ7fYxR4tLmZ9pS"),
            (
                "user.id",
                "4b8f0a7c2e1d93f65a0c7e2b9d41f8a3c6e05b17d29f84a6c3e1b0d7f5a29c84",
            ),
        ]),
        repository: Some("acme/storefront".to_owned()),
        attributes: tags(&[
            ("client_request_id", "7c9e6679-7425-40de-944b-e07fc1f90ae7"),
            ("department", "engineering"),
            ("duration_ms", "8123"),
            ("effort", "high"),
            ("host.arch", "arm64"),
            ("organization.id", "0b2c4e6a-8d1f-4a3b-9c5e-7f1a3b5d7e9c"),
            ("os.type", "darwin"),
            ("os.version", "25.0.0"),
            ("prompt.id", "9a7c5e3b-1d2f-4e6a-8b0c-2d4f6a8c0e1b"),
            ("query_source", "repl_main_thread"),
            ("service.name", "claude-code"),
            ("service.version", "2.1.290"),
            ("speed", "normal"),
            ("team", "web"),
            ("terminal.type", "vscode"),
            ("vcs.owner.name", "acme"),
            ("vcs.provider.name", "github"),
            ("vcs.repository.name", "storefront"),
        ]),
    }
}

fn claude_code_haiku_call() -> TelemetryMessage {
    TelemetryMessage {
        harness: TelemetryHarness::ClaudeCode,
        provider: None,
        session_id: "6d1f7a2e-3b4c-4d5e-8f90-1a2b3c4d5e6f".to_owned(),
        message_id: "otel:9461e8185ede62e0ea197cfe723b1d02".to_owned(),
        model: "claude-haiku-4-5".to_owned(),
        occurred_at: datetime!(2026-10-05 09:14:05.020 UTC),
        tokens: TokenCounts::common(312, 96, 0, 0),
        reported_cost: Some(usd(792_000)),
        person_ids: ids(&[
            ("user.email", "Ana.Silva@Acme.example"),
            ("user.account_uuid", "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d"),
            (
                "user.id",
                "4b8f0a7c2e1d93f65a0c7e2b9d41f8a3c6e05b17d29f84a6c3e1b0d7f5a29c84",
            ),
        ]),
        repository: None,
        attributes: tags(&[
            ("department", "engineering"),
            ("duration_ms", "1450"),
            ("host.arch", "arm64"),
            ("os.type", "darwin"),
            ("os.version", "25.0.0"),
            ("service.name", "claude-code"),
            ("service.version", "2.1.290"),
            ("team", "web"),
        ]),
    }
}

/// The kinds of the activities read, in order.
fn kinds(extracted: &Extracted) -> Vec<&str> {
    extracted
        .activities
        .iter()
        .map(|activity| activity.kind.as_str())
        .collect()
}

#[test]
fn claude_code_api_requests_become_messages() {
    let request = decode_logs(CLAUDE_CODE_LOGS.as_bytes(), Encoding::Json).unwrap();
    let extracted = extract_from_logs(&request);
    assert_eq!(
        extracted.messages,
        [claude_code_sonnet_call(), claude_code_haiku_call()]
    );
    // A user prompt with its text and a tool result with its parameters.
    assert_eq!(extracted.content_removed, 2);
    // Every other event is an activity, read without its content text.
    assert_eq!(
        kinds(&extracted),
        [
            "claude_code.user_prompt",
            "claude_code.user_prompt",
            "claude_code.tool_decision",
            "claude_code.tool_result",
            "claude_code.assistant_response"
        ]
    );
    assert_eq!(extracted.ignored, 0);
    assert_eq!(
        extract_from_logs(&through_protobuf_logs(&request).unwrap()),
        extracted
    );
}

#[test]
fn claude_code_from_the_desktop_app_and_without_session_ids() {
    let resource = vec![text("service.name", "claude-code-desktop")];
    let call = |attributes: Vec<KeyValue>| {
        let mut all = vec![
            text("event.name", "api_request"),
            text("model", "claude-opus-5"),
            text("input_tokens", "10"),
            text("output_tokens", "20"),
            int("cost_usd_micros", 1_250),
        ];
        all.extend(attributes);
        log(1_791_191_643_512_000_000, "claude_code.api_request", all)
    };
    // OTEL_METRICS_INCLUDE_SESSION_ID=false leaves the prompt ID, and a
    // trace context leaves the trace ID.
    let mut traced = call(vec![]);
    traced.trace_id = vec![0xab; 16];
    let request = logs_request(
        resource,
        "com.anthropic.claude_code.events",
        vec![
            call(vec![text("prompt.id", "p-1"), text("request_id", "req_1")]),
            traced,
            call(vec![]),
        ],
    );
    let extracted = extract_from_logs(&through_protobuf_logs(&request).unwrap());
    let found: Vec<(&str, &str, Option<Money>)> = extracted
        .messages
        .iter()
        .map(|message| {
            (
                message.session_id.as_str(),
                message.message_id.as_str(),
                message.reported_cost,
            )
        })
        .collect();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0], ("p-1", "req_1", Some(usd(1_250_000))));
    assert_eq!(found[1].0, "abababababababababababababababab");
    assert!(found[1].1.starts_with("otel:"));
    assert_eq!(
        extracted.messages[0].tokens,
        TokenCounts::common(10, 20, 0, 0)
    );
    assert_eq!(
        extracted.messages[0].attributes,
        tags(&[("service.name", "claude-code-desktop")])
    );
    // No session, prompt or trace ID: nothing to join it to. It stays in
    // the received record and becomes no activity either.
    assert_eq!((extracted.content_removed, extracted.ignored), (0, 1));
    assert!(extracted.activities.is_empty());
}

// Codex CLI.

fn codex_cli_calls() -> [TelemetryMessage; 2] {
    let resource = [
        ("env", "prod"),
        ("host.name", "builder-07"),
        ("service.name", "codex_cli_rs"),
        ("service.version", "0.130.0"),
    ];
    let mut first = resource.to_vec();
    first.extend([
        ("app.version", "0.130.0"),
        ("auth_mode", "Chatgpt"),
        ("originator", "codex_cli_rs"),
        ("slug", "gpt-5-codex"),
        ("terminal.type", "iTerm.app/3.6.2"),
        ("ttft_ms", "740"),
    ]);
    let email = ("user.email", "Dev.Lee@Acme.example");
    let message = |message_id: &str,
                   occurred_at,
                   tokens,
                   attributes: &[(&str, &str)],
                   person_ids: &[(&str, &str)]| TelemetryMessage {
        harness: TelemetryHarness::CodexCli,
        provider: None,
        session_id: "019a1b2c-3d4e-7f60-8a9b-0c1d2e3f4a5b".to_owned(),
        message_id: message_id.to_owned(),
        model: "gpt-5-codex".to_owned(),
        occurred_at,
        tokens,
        reported_cost: None,
        person_ids: ids(person_ids),
        repository: Some("acme/payments-api".to_owned()),
        attributes: tags(attributes),
    };
    [
        message(
            "otel:14e75c2e78e64804ccbaa3cabd9643e4",
            datetime!(2026-10-05 10:02:11.348 UTC),
            TokenCounts::common(3000, 950, 0, 15000),
            &first,
            &[
                email,
                ("user.account_id", "8d2e4f6a-0b1c-4d3e-9f5a-7b9c1d3e5f7a"),
            ],
        ),
        message(
            "otel:b495861eba362a45069666d4c9c7b607",
            datetime!(2026-10-05 10:02:19.901 UTC),
            TokenCounts::common(1290, 312, 0, 17920),
            &resource,
            &[email],
        ),
    ]
}

#[test]
fn codex_cli_completed_responses_become_messages() {
    let request = decode_logs(CODEX_CLI_LOGS.as_bytes(), Encoding::Json).unwrap();
    let extracted = extract_from_logs(&request);
    assert_eq!(extracted.messages, codex_cli_calls());
    // A tool result always carries its arguments and output.
    assert_eq!(extracted.content_removed, 1);
    // Stream events and a failed completion are ignored; the tool result
    // and the prompt are activities.
    assert_eq!(
        kinds(&extracted),
        ["codex.tool_result", "codex.user_prompt"]
    );
    assert_eq!(extracted.ignored, 2);
}

#[test]
fn codex_cli_input_counts_include_cache_reads_and_writes() {
    let request = logs_request(
        vec![text("service.name", "codex-tui")],
        "codex_otel",
        vec![LogRecord {
            attributes: vec![
                text("event.name", "codex.sse_event"),
                text("event.kind", "response.completed"),
                text("input_token_count", "5000"),
                text("output_token_count", "70"),
                int("cached_token_count", 3000),
                int("cache_write_token_count", 1000),
                text("event.timestamp", "2026-10-05T10:02:11.348Z"),
                text("conversation.id", "c-1"),
                text("model", "gpt-5"),
            ],
            observed_time_unix_nano: 1_791_194_531_349_000_000,
            ..LogRecord::default()
        }],
    );
    let extracted = extract_from_logs(&through_protobuf_logs(&request).unwrap());
    let message = &extracted.messages[0];
    assert_eq!(message.tokens, TokenCounts::common(1000, 70, 1000, 3000));
    assert_eq!(message.occurred_at, datetime!(2026-10-05 10:02:11.348 UTC));
    assert_eq!(message.attributes, tags(&[("service.name", "codex-tui")]));
}

// Gemini CLI.

fn gemini_cli_request() -> ExportLogsServiceRequest {
    let common = || {
        vec![
            text("session.id", "c0ffee00-1111-4222-8333-444455556666"),
            text("installation.id", "1d2c3b4a-5e6f-4a7b-8c9d-0e1f2a3b4c5d"),
            attribute("interactive", Value::BoolValue(true)),
            text("user.email", "Kim.Park@Acme.example"),
            text("auth_type", "oauth-personal"),
        ]
    };
    let mut response = common();
    response.extend([
        text("event.name", "gemini_cli.api_response"),
        text("event.timestamp", "2026-10-05T11:30:00.250Z"),
        text("model", "gemini-2.5-pro"),
        int("duration_ms", 2310),
        int("input_token_count", 9000),
        int("output_token_count", 420),
        int("cached_content_token_count", 6000),
        int("thoughts_token_count", 380),
        int("tool_token_count", 0),
        int("total_token_count", 9800),
        text("prompt_id", "c0ffee00-1111-4222-8333-444455556666########3"),
        int("status_code", 200),
        attribute(
            "finish_reasons",
            Value::ArrayValue(ArrayValue {
                values: vec![AnyValue {
                    value: Some(Value::StringValue("STOP".to_owned())),
                }],
            }),
        ),
        int("http.status_code", 200),
    ]);
    let mut details = common();
    details.extend([
        text("event.name", "gen_ai.client.inference.operation.details"),
        text("gen_ai.response.id", "resp-77"),
        text("gen_ai.request.model", "gemini-2.5-pro"),
        int("gen_ai.usage.input_tokens", 9000),
        int("gen_ai.usage.output_tokens", 420),
    ]);
    let mut tool_call = common();
    tool_call.extend([
        text("event.name", "gemini_cli.tool_call"),
        text("function_name", "read_file"),
        text("function_args", "{\"absolute_path\":\"/src/app.ts\"}"),
    ]);
    let mut prompt = common();
    prompt.extend([
        text("event.name", "gemini_cli.user_prompt"),
        int("prompt_length", 25),
    ]);
    let mut api_request = common();
    api_request.extend([
        text("event.name", "gemini_cli.api_request"),
        text("model", "gemini-2.5-pro"),
        text(
            "request_text",
            "[{\"role\":\"user\",\"parts\":[{\"text\":\"Fix the build\"}]}]",
        ),
    ]);
    let time = 1_791_199_800_250_000_000;
    logs_request(
        vec![
            text("service.name", "gemini-cli"),
            text("service.version", "0.34.0"),
            text("team", "data"),
        ],
        "gemini-cli",
        vec![
            log(
                time,
                "API response from gemini-2.5-pro. Status: 200. Duration: 2310ms.",
                response,
            ),
            log(
                time,
                "GenAI operation details from gemini-2.5-pro. Status: 200. Duration: 2310ms.",
                details,
            ),
            log(
                time,
                "Tool call: read_file. Decision: auto_accept. Success: true. Duration: 3ms.",
                tool_call,
            ),
            log(time, "User prompt. Length: 25.", prompt),
            log(time, "API request to gemini-2.5-pro.", api_request),
        ],
    )
}

#[test]
fn gemini_cli_api_responses_become_messages() {
    let extracted = extract_from_logs(&through_protobuf_logs(&gemini_cli_request()).unwrap());
    let expected = TelemetryMessage {
        harness: TelemetryHarness::GeminiCli,
        provider: Some("google".to_owned()),
        session_id: "c0ffee00-1111-4222-8333-444455556666".to_owned(),
        message_id: "otel:a7887ce1eb84fb99468e9c5dc6b2304c".to_owned(),
        model: "gemini-2.5-pro".to_owned(),
        occurred_at: datetime!(2026-10-05 11:30:00.250 UTC),
        // The prompt includes the cached content; thoughts are output.
        tokens: TokenCounts::common(3000, 800, 0, 6000),
        reported_cost: None,
        person_ids: ids(&[("user.email", "Kim.Park@Acme.example")]),
        repository: None,
        attributes: tags(&[
            ("auth_type", "oauth-personal"),
            ("duration_ms", "2310"),
            ("http.status_code", "200"),
            ("installation.id", "1d2c3b4a-5e6f-4a7b-8c9d-0e1f2a3b4c5d"),
            ("interactive", "true"),
            ("prompt_id", "c0ffee00-1111-4222-8333-444455556666########3"),
            ("service.name", "gemini-cli"),
            ("service.version", "0.34.0"),
            ("status_code", "200"),
            ("team", "data"),
        ]),
    };
    assert_eq!(extracted.messages, [expected]);
    // The tool call's arguments and the request text.
    assert_eq!(extracted.content_removed, 2);
    // The tool call, the request, the repeated GenAI details of the same
    // call and the prompt length are activities.
    assert_eq!(
        kinds(&extracted),
        [
            "gen_ai.client.inference.operation.details",
            "gemini_cli.tool_call",
            "gemini_cli.user_prompt",
            "gemini_cli.api_request"
        ]
    );
    assert_eq!(extracted.ignored, 0);
}

#[test]
fn gemini_cli_with_prompt_logging_on_keeps_its_counts() {
    // Gemini CLI logs prompts unless `logPrompts` is false: the response
    // event then carries the response text.
    let mut request = gemini_cli_request();
    let records = &mut request.resource_logs[0].scope_logs[0].log_records;
    records[0]
        .attributes
        .push(text("response_text", "Fixed the build."));
    records[1]
        .attributes
        .push(text("gen_ai.output.messages", "[{\"role\":\"model\"}]"));
    let extracted = extract_from_logs(&through_protobuf_logs(&request).unwrap());
    let plain = extract_from_logs(&through_protobuf_logs(&gemini_cli_request()).unwrap());
    // The same message as without the text, and no text in its attributes.
    assert_eq!(extracted.messages, plain.messages);
    // The response, the tool call, the request text and the GenAI details.
    assert_eq!(extracted.content_removed, 4);
    assert_eq!(extracted.activities, plain.activities);
    assert!(
        extracted
            .activities
            .iter()
            .all(|activity| !activity.attributes.contains_key("gen_ai.output.messages"))
    );
}

// Copilot CLI.

fn copilot_cli_calls() -> [TelemetryMessage; 2] {
    let message = |message_id: &str, model: &str, occurred_at, tokens, extra: &[(&str, &str)]| {
        let mut attributes = vec![
            ("service.name", "github-copilot"),
            ("service.version", "1.0.34"),
            ("team", "platform"),
        ];
        attributes.extend_from_slice(extra);
        TelemetryMessage {
            harness: TelemetryHarness::CopilotCli,
            // Copilot's calls go to GitHub, with or without a provider name.
            provider: Some("github".to_owned()),
            session_id: "5f0c2a8e-91d4-4b6a-a3e7-2c8d0f4b6a19".to_owned(),
            message_id: message_id.to_owned(),
            model: model.to_owned(),
            occurred_at,
            tokens,
            reported_cost: None,
            person_ids: ids(&[("user.email", "Sam.Ortiz@Acme.example")]),
            repository: None,
            attributes: tags(&attributes),
        }
    };
    [
        message(
            "msg_01Hc7TqgKz3nWb5YxPr2VdLm",
            "claude-sonnet-5-20260901",
            datetime!(2026-10-05 13:05:07.777 UTC),
            TokenCounts::common(410, 1408, 3900, 48000),
            &[
                ("gen_ai.provider.name", "github"),
                ("gen_ai.request.stream", "true"),
                ("gen_ai.response.time_to_first_chunk", "1.84"),
                ("github.copilot.cost", "1"),
                ("github.copilot.initiator", "agent"),
                ("github.copilot.nano_aiu", "2710000000"),
                ("github.copilot.turn_id", "turn-3"),
                ("server.address", "api.githubcopilot.com"),
                ("server.port", "443"),
            ],
        ),
        message(
            "otel:dc279ba35342a57cf4b9b94937d64c88",
            "claude-sonnet-5",
            datetime!(2026-10-05 13:05:11.250 UTC),
            TokenCounts::common(1200, 340, 0, 0),
            &[],
        ),
    ]
}

#[test]
fn copilot_cli_chat_spans_become_messages() {
    let request = decode_traces(COPILOT_CLI_TRACES.as_bytes(), Encoding::Json).unwrap();
    let extracted = extract_from_traces(&request);
    let [first, second] = copilot_cli_calls();
    // The chat span with its input messages counts without them.
    let summarize = TelemetryMessage {
        message_id: "otel:c48d506110bf2edffa3a4aca0456f1af".to_owned(),
        model: "gpt-5-mini".to_owned(),
        occurred_at: datetime!(2026-10-05 13:05:13 UTC),
        tokens: TokenCounts::common(900, 40, 0, 0),
        ..second.clone()
    };
    assert_eq!(extracted.messages, [first, second, summarize]);
    // The chat span's input messages, and the agent span, whose compaction
    // event carries a summary.
    assert_eq!(extracted.content_removed, 2);
    // The tool span and the agent span are activities.
    assert_eq!(kinds(&extracted), ["execute_tool readFile", "invoke_agent"]);
    assert_eq!(extracted.ignored, 0);
    assert_eq!(
        extract_from_traces(&through_protobuf_traces(&request).unwrap()),
        extracted
    );
}

#[test]
fn copilot_cli_cache_counts_follow_the_genai_conventions() {
    let chat = |attributes: Vec<KeyValue>| {
        let mut all = vec![
            text("gen_ai.operation.name", "chat"),
            text("gen_ai.request.model", "gpt-5"),
            text("gen_ai.conversation.id", "s-1"),
        ];
        all.extend(attributes);
        span("chat gpt-5", 1_791_205_507_777_000_000, all)
    };
    let request = traces_request(
        vec![text("service.name", "my-renamed-copilot")],
        "github.copilot",
        vec![
            chat(vec![
                int("gen_ai.usage.input_tokens", 1000),
                int("gen_ai.usage.output_tokens", 5),
                int("gen_ai.usage.cache_read.input_tokens", 600),
                int("gen_ai.usage.cache_write.input_tokens", 300),
            ]),
            // Cache counts above the input count were counted apart.
            chat(vec![
                int("gen_ai.usage.input_tokens", 12),
                int("gen_ai.usage.output_tokens", 5),
                int("gen_ai.usage.cache_read.input_tokens", 40_000),
            ]),
            span(
                "invoke_agent",
                1_791_205_507_777_000_000,
                vec![text("gen_ai.operation.name", "invoke_agent")],
            ),
        ],
    );
    let extracted = extract_from_traces(&through_protobuf_traces(&request).unwrap());
    let tokens: Vec<TokenCounts> = extracted
        .messages
        .iter()
        .map(|message| message.tokens.clone())
        .collect();
    assert_eq!(
        tokens,
        [
            TokenCounts::common(100, 5, 300, 600),
            TokenCounts::common(12, 5, 0, 40_000),
        ]
    );
    assert_eq!(kinds(&extracted), ["invoke_agent"]);
    assert_eq!(extracted.ignored, 0);
}

// Cursor.

const CURSOR_TIME: u64 = 1_791_204_330_125_000_000;

fn cursor_api_request(
    event_id: &str,
    conversation: Option<&str>,
    model: Option<&str>,
    [input, output, cache_read, cache_creation]: [i64; 4],
) -> LogRecord {
    let mut attributes = vec![
        text("cursor.event.id", event_id),
        text("cursor.source_event.id", "src_91ab"),
        int("cursor.api.request.input_tokens", input),
        int("cursor.api.request.output_tokens", output),
        int("cursor.api.request.cache_read_tokens", cache_read),
        int("cursor.api.request.cache_creation_tokens", cache_creation),
    ];
    attributes.extend(conversation.map(|id| text("cursor.conversation.id", id)));
    attributes.extend(model.map(|name| text("cursor.model.name", name)));
    cursor_event("cursor.api.request", "api_request", attributes)
}

fn cursor_event(event_name: &str, body: &str, attributes: Vec<KeyValue>) -> LogRecord {
    LogRecord {
        event_name: event_name.to_owned(),
        ..log(CURSOR_TIME, body, attributes)
    }
}

fn cursor_request() -> ExportLogsServiceRequest {
    let desktop = vec![
        text("service.name", "cursor"),
        text("service.version", "1.9.2"),
        int("cursor.team.id", 48_213),
        text("cursor.surface", "desktop"),
        text("cursor.entrypoint", "desktop"),
        int("cursor.user.id", 77_120),
        text("cursor.user.account_id", "user_2Wm8Qd7Lk3"),
        text("cursor.user.email", "Lena.Fischer@Acme.example"),
    ];
    let mut first = cursor_api_request(
        "customer-telemetry:v1:7f3a9c21",
        Some("b2f6c1de-7a90-4e1f-8c3b-5d2e9a0f7c41"),
        Some("claude-sonnet-5"),
        [2400, 610, 30_500, 1800],
    );
    first.attributes.extend([
        text("cursor.usage_event.id", "ue_01J9ZK"),
        attribute("cursor.api.billable", Value::BoolValue(true)),
    ]);
    let mut logs = logs_request(
        desktop,
        "cursor.telemetry",
        vec![
            first,
            cursor_event(
                "cursor.api.correction",
                "api_correction_not_billed_errored",
                vec![
                    text("cursor.event.id", "e-2"),
                    text("cursor.usage_event.id", "ue_01J9ZK"),
                    text("cursor.api.correction.kind", "not_billed_errored"),
                ],
            ),
            cursor_event(
                "cursor.conversation.user_message",
                "Why does the checkout test fail?",
                vec![
                    text("cursor.event.id", "e-3"),
                    text(
                        "cursor.conversation.id",
                        "b2f6c1de-7a90-4e1f-8c3b-5d2e9a0f7c41",
                    ),
                ],
            ),
            cursor_event(
                "cursor.skill.activated",
                "skill_activated",
                vec![
                    text("cursor.event.id", "e-4"),
                    text("cursor.skill.name", "pdf"),
                ],
            ),
            // No conversation: nothing to join it to.
            cursor_api_request(
                "customer-telemetry:v1:0000",
                None,
                Some("gpt-5"),
                [1, 1, 0, 0],
            ),
        ],
    );
    let bugbot = logs_request(
        vec![
            text("service.name", "cursor"),
            int("cursor.team.id", 48_213),
            text("cursor.surface", "bugbot"),
        ],
        "cursor.telemetry",
        vec![cursor_api_request(
            "customer-telemetry:v1:5e1f",
            Some("bc-5e1f0a2b"),
            None,
            [5000, 200, 0, 0],
        )],
    );
    logs.resource_logs.extend(bugbot.resource_logs);
    logs
}

#[test]
fn cursor_api_requests_become_messages() {
    let extracted = extract_from_logs(&through_protobuf_logs(&cursor_request()).unwrap());
    let desktop = TelemetryMessage {
        harness: TelemetryHarness::Cursor,
        provider: None,
        session_id: "b2f6c1de-7a90-4e1f-8c3b-5d2e9a0f7c41".to_owned(),
        message_id: "customer-telemetry:v1:7f3a9c21".to_owned(),
        model: "claude-sonnet-5".to_owned(),
        occurred_at: datetime!(2026-10-05 12:45:30.125 UTC),
        tokens: TokenCounts::common(2400, 610, 1800, 30_500),
        reported_cost: None,
        person_ids: ids(&[
            ("cursor.user.email", "Lena.Fischer@Acme.example"),
            ("cursor.user.account_id", "user_2Wm8Qd7Lk3"),
        ]),
        repository: None,
        attributes: tags(&[
            ("cursor.api.billable", "true"),
            ("cursor.entrypoint", "desktop"),
            ("cursor.source_event.id", "src_91ab"),
            ("cursor.surface", "desktop"),
            ("cursor.team.id", "48213"),
            ("cursor.usage_event.id", "ue_01J9ZK"),
            ("cursor.user.id", "77120"),
            ("service.name", "cursor"),
            ("service.version", "1.9.2"),
        ]),
    };
    let bugbot = TelemetryMessage {
        harness: TelemetryHarness::Cursor,
        provider: None,
        session_id: "bc-5e1f0a2b".to_owned(),
        message_id: "customer-telemetry:v1:5e1f".to_owned(),
        model: "unknown".to_owned(),
        occurred_at: datetime!(2026-10-05 12:45:30.125 UTC),
        tokens: TokenCounts::common(5000, 200, 0, 0),
        reported_cost: None,
        person_ids: Vec::new(),
        repository: None,
        attributes: tags(&[
            ("cursor.source_event.id", "src_91ab"),
            ("cursor.surface", "bugbot"),
            ("cursor.team.id", "48213"),
            ("service.name", "cursor"),
        ]),
    };
    assert_eq!(extracted.messages, [desktop, bugbot]);
    // The user message, whose body is the prompt.
    assert_eq!(extracted.content_removed, 1);
    // The billing correction, the user message and the skill are
    // activities; the call without a conversation is ignored.
    assert_eq!(
        kinds(&extracted),
        [
            "cursor.api.correction",
            "cursor.conversation.user_message",
            "cursor.skill.activated"
        ]
    );
    assert_eq!(extracted.ignored, 1);
}

// Every harness at once.

#[test]
fn a_retried_export_gives_the_same_message_ids() {
    let first = extract_from_logs(&decode_logs(CODEX_CLI_LOGS.as_bytes(), Encoding::Json).unwrap());
    let compressed = gzip(CODEX_CLI_LOGS.as_bytes()).unwrap();
    let body = decompress(Some("gzip"), &compressed).unwrap();
    let retried = extract_from_logs(&decode_logs(&body, Encoding::Json).unwrap());
    assert_eq!(retried, first);
    let ids: Vec<&str> = first
        .messages
        .iter()
        .map(|message| message.message_id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "otel:14e75c2e78e64804ccbaa3cabd9643e4",
            "otel:b495861eba362a45069666d4c9c7b607"
        ]
    );

    // Any change to the call is another call.
    let mut changed = decode_logs(CODEX_CLI_LOGS.as_bytes(), Encoding::Json).unwrap();
    changed.resource_logs[0].scope_logs[0].log_records[0].attributes[3] =
        text("output_token_count", "951");
    let changed = extract_from_logs(&changed);
    assert_ne!(changed.messages[0].message_id, first.messages[0].message_id);
    assert_eq!(changed.messages[1].message_id, first.messages[1].message_id);
}

#[test]
fn a_mixed_batch_keeps_model_calls_and_activities_without_content_text() {
    let mut batch = decode_logs(CLAUDE_CODE_LOGS.as_bytes(), Encoding::Json).unwrap();
    batch.resource_logs.extend(
        decode_logs(CODEX_CLI_LOGS.as_bytes(), Encoding::Json)
            .unwrap()
            .resource_logs,
    );
    batch
        .resource_logs
        .extend(gemini_cli_request().resource_logs);
    batch.resource_logs.extend(cursor_request().resource_logs);
    // Telemetry from a service that is no agent harness.
    batch.resource_logs.extend(
        logs_request(
            vec![text("service.name", "checkout-api")],
            "io.opentelemetry",
            vec![log(1, "GET /cart", vec![int("http.status_code", 200)])],
        )
        .resource_logs,
    );
    // GenAI events with the message in the body, and a map body.
    let mut genai = log(
        1,
        "Fix the flaky test",
        vec![text("event.name", "gen_ai.user.message")],
    );
    genai.event_name = "gen_ai.user.message".to_owned();
    let mut choice = log(1, "", vec![]);
    choice.event_name = "gen_ai.choice".to_owned();
    choice.body = Some(any(Value::KvlistValue(KeyValueList {
        values: vec![int("index", 0), text("message", "Done.")],
    })));
    batch.resource_logs.extend(
        logs_request(
            vec![text("service.name", "claude-code")],
            "x",
            vec![genai, choice],
        )
        .resource_logs,
    );

    let body = gzip(&batch.encode_to_vec()).unwrap();
    let encoding = Encoding::from_content_type(Some("application/x-protobuf")).unwrap();
    let extracted = extract_from_logs(
        &decode_logs(&decompress(Some("gzip"), &body).unwrap(), encoding).unwrap(),
    );

    let harnesses: Vec<TelemetryHarness> = extracted
        .messages
        .iter()
        .map(|message| message.harness)
        .collect();
    assert_eq!(
        harnesses,
        [
            TelemetryHarness::ClaudeCode,
            TelemetryHarness::ClaudeCode,
            TelemetryHarness::CodexCli,
            TelemetryHarness::CodexCli,
            TelemetryHarness::GeminiCli,
            TelemetryHarness::Cursor,
            TelemetryHarness::Cursor,
        ]
    );
    // Two each from `Claude Code`, Gemini CLI and the GenAI events, one each
    // from Codex CLI and `Cursor`.
    assert_eq!(extracted.content_removed, 8);
    assert_eq!(extracted.activities.len(), 16);
    // Codex CLI's stream events and failed completion, and the request of
    // the other service.
    assert_eq!(extracted.ignored, 4);
}

#[test]
fn each_harness_has_one_door() {
    // `Claude Code` spans repeat its api_request events.
    let claude_span = traces_request(
        vec![text("service.name", "claude-code")],
        "com.anthropic.claude_code.tracing",
        vec![span(
            "claude_code.llm_request",
            2,
            vec![
                text("session.id", "s"),
                text("model", "m"),
                int("input_tokens", 1),
                int("output_tokens", 1),
            ],
        )],
    );
    assert_eq!(extract_from_traces(&claude_span).ignored, 1);
    // Copilot CLI sends no log events; a log shaped like a chat span is not one.
    let copilot_log = logs_request(
        vec![text("service.name", "github-copilot")],
        "github.copilot",
        vec![log(
            2,
            "",
            vec![
                text("gen_ai.operation.name", "chat"),
                text("gen_ai.conversation.id", "s"),
                int("gen_ai.usage.input_tokens", 1),
                int("gen_ai.usage.output_tokens", 1),
            ],
        )],
    );
    assert_eq!(extract_from_logs(&copilot_log).ignored, 1);
    // A span of an unknown service.
    let other = traces_request(
        vec![text("service.name", "storefront")],
        "x",
        vec![span("chat", 2, vec![text("gen_ai.operation.name", "chat")])],
    );
    assert_eq!(extract_from_traces(&other).ignored, 1);
    assert_eq!(
        extract_from_traces(&ExportTraceServiceRequest::default()),
        Extracted::default()
    );
}

#[test]
fn unreadable_token_counts_are_ignored() {
    let call = |input: Value| {
        log(
            1,
            "claude_code.api_request",
            vec![
                text("event.name", "api_request"),
                text("session.id", "s"),
                text("model", "m"),
                attribute("input_tokens", input),
                text("output_tokens", "1"),
            ],
        )
    };
    let request = logs_request(
        vec![],
        "x",
        vec![
            call(Value::StringValue("12.5".to_owned())),
            call(Value::StringValue("lots".to_owned())),
            call(Value::IntValue(-1)),
            call(Value::DoubleValue(7.5)),
            call(Value::BoolValue(true)),
            call(Value::DoubleValue(7.0)),
            call(Value::StringValue(" 8 ".to_owned())),
        ],
    );
    let extracted = extract_from_logs(&request);
    let inputs: Vec<u64> = extracted
        .messages
        .iter()
        .map(|message| message.tokens.get(&tokencontroller_core::TokenKind::INPUT))
        .collect();
    assert_eq!(inputs, [7, 8]);
    assert_eq!(extracted.ignored, 5);
}

fn list(values: Vec<Value>) -> Value {
    Value::ArrayValue(ArrayValue {
        values: values.into_iter().map(any).collect(),
    })
}

fn secret_map() -> Value {
    Value::KvlistValue(KeyValueList {
        values: vec![text("prompt", "secret")],
    })
}

#[test]
fn content_text_in_any_attribute_is_removed() {
    let dropped = |attributes: Vec<KeyValue>| {
        let record = log(1, "claude_code.api_request", attributes);
        extract_from_logs(&logs_request(vec![], "x", vec![record])).content_removed
    };
    for (attributes, expected) in [
        (vec![text("gen_ai.prompt.0.content", "hi")], 1),
        (vec![text("gen_ai.completion.0.content", "hi")], 1),
        (vec![text("gen_ai.prompt.variable.city", "Graz")], 1),
        (vec![attribute("metadata", secret_map())], 1),
        (vec![attribute("items", list(vec![secret_map()]))], 1),
        (
            vec![attribute(
                "gen_ai.input.messages",
                Value::BytesValue(b"[]".to_vec()),
            )],
            1,
        ),
        (
            vec![attribute(
                "tool_input",
                list(vec![Value::StringValue("ls".to_owned())]),
            )],
            1,
        ),
        // A template's name and version are no text.
        (
            vec![
                text("gen_ai.prompt.name", "analyze-code"),
                text("gen_ai.prompt.version", "2"),
            ],
            0,
        ),
        // Redacted, blank or not text at all.
        (
            vec![
                text("prompt", "<REDACTED>"),
                text("response", "[REDACTED]"),
                text("output", "  "),
            ],
            0,
        ),
        (
            vec![
                int("prompt", 3),
                attribute("content", Value::BoolValue(true)),
            ],
            0,
        ),
        (
            vec![attribute(
                "prompt",
                list(vec![Value::StringValue(String::new())]),
            )],
            0,
        ),
    ] {
        assert_eq!(dropped(attributes.clone()), expected, "{attributes:?}");
    }
    assert!(PROMPT_TEXT_ATTRIBUTES.contains(&"gen_ai.input.messages"));
}

#[test]
fn a_model_call_loses_only_what_carries_text() {
    let mut record = log(
        1,
        "claude_code.api_request",
        vec![
            text("event.name", "api_request"),
            text("session.id", "s"),
            text("model", "m"),
            int("input_tokens", 10),
            int("output_tokens", 20),
            text("prompt", "Fix the build"),
            attribute("metadata", secret_map()),
            text("team", "web"),
        ],
    );
    record.body = Some(any(list(vec![Value::StringValue("Hi".to_owned())])));
    let claude_code = || vec![text("service.name", "claude-code")];
    let extracted = extract_from_logs(&logs_request(claude_code(), "x", vec![record]));
    assert_eq!(extracted.content_removed, 1);
    assert_eq!(extracted.messages.len(), 1);
    let message = &extracted.messages[0];
    assert_eq!(
        (
            message.tokens.get(&tokencontroller_core::TokenKind::INPUT),
            message.tokens.get(&tokencontroller_core::TokenKind::OUTPUT)
        ),
        (10, 20)
    );
    assert_eq!(
        message.attributes,
        tags(&[("service.name", "claude-code"), ("team", "web")])
    );

    // A body that is the message text names nothing, so no call is read
    // from it.
    let mut named_by_text = log(
        1,
        "claude_code.api_request",
        vec![
            text("session.id", "s"),
            text("model", "m"),
            int("input_tokens", 10),
            int("output_tokens", 20),
        ],
    );
    named_by_text.event_name = "gen_ai.user.message".to_owned();
    let extracted = extract_from_logs(&logs_request(claude_code(), "x", vec![named_by_text]));
    assert_eq!(extracted.content_removed, 1);
    assert!(extracted.messages.is_empty());
    assert_eq!(kinds(&extracted), ["gen_ai.user.message"]);
    assert!(
        extracted.activities[0]
            .attributes
            .keys()
            .all(|name| !name.contains("prompt"))
    );
}

#[test]
fn a_body_with_text_is_removed() {
    let dropped = |body: Value, event_name: &str| {
        let mut record = log(1, "", vec![]);
        record.body = Some(any(body));
        record.event_name = event_name.to_owned();
        extract_from_logs(&logs_request(vec![], "x", vec![record])).content_removed
    };
    let words = |text: &str| Value::StringValue(text.to_owned());
    assert_eq!(
        dropped(words("Hello"), "cursor.conversation.assistant_message"),
        1
    );
    assert_eq!(dropped(words(""), "gen_ai.user.message"), 0);
    // Every agent harness labels its other events with a string body.
    assert_eq!(
        dropped(
            words("API response from gemini-2.5-pro."),
            "gemini_cli.api_response"
        ),
        0
    );
    assert_eq!(dropped(words("claude_code.user_prompt"), ""), 0);
    // A map, list or bytes body is a payload.
    assert_eq!(dropped(Value::BytesValue(vec![1]), "x"), 1);
    assert_eq!(dropped(secret_map(), "x"), 1);
    assert_eq!(dropped(list(vec![words("Hi")]), "x"), 1);
    let no_text = Value::KvlistValue(KeyValueList {
        values: vec![int("index", 0)],
    });
    assert_eq!(dropped(no_text, "x"), 0);
    assert_eq!(dropped(Value::IntValue(4), "x"), 0);
    assert!(PROMPT_TEXT_EVENTS.contains(&"cursor.conversation.user_message"));
}

/// The bodies real agent CLIs sent to the agent harness
/// (`scripts/agent-harness/run.py --record`), scrubbed of names and hosts:
/// each `*-logs-*.json` fixture holds at least one model call of the agent
/// harness its file name starts with, and each metrics fixture decodes.
#[test]
fn recorded_agent_bodies_read_as_their_agent_harness() {
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/otlp/recorded");
    let mut agents_seen = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("fixture without a name")
            .to_owned();
        let body = std::fs::read(&path).unwrap();
        // `<agent>-<version>-<signal>-<index>`, split from the right because
        // agent names carry dashes.
        let mut parts = name.rsplitn(4, '-');
        let _index = parts.next();
        let signal = parts.next().expect("fixture name without a signal");
        let _version = parts.next();
        let agent = parts.next().expect("fixture name without an agent");
        match signal {
            "metrics" => {
                decode_metrics(&body, Encoding::Json).unwrap();
            }
            "logs" => {
                let extracted = extract_from_logs(&decode_logs(&body, Encoding::Json).unwrap());
                assert!(!extracted.messages.is_empty(), "{name} holds no model call");
                for message in &extracted.messages {
                    assert_eq!(message.harness.name(), agent, "{name}");
                    assert!(!message.model.is_empty(), "{name}: a call without a model");
                    assert!(
                        !message.session_id.is_empty(),
                        "{name}: a call without a session"
                    );
                    assert!(
                        message.tokens.get(&tokencontroller_core::TokenKind::OUTPUT) > 0,
                        "{name}: a call without output tokens"
                    );
                }
                agents_seen.insert(agent.to_owned());
            }
            "traces" => {
                let extracted = extract_from_traces(&decode_traces(&body, Encoding::Json).unwrap());
                assert!(!extracted.messages.is_empty(), "{name} holds no model call");
                agents_seen.insert(agent.to_owned());
            }
            other => panic!("{name}: unknown signal {other}"),
        }
    }
    assert!(
        agents_seen.contains("claude-code"),
        "no recorded Claude Code body"
    );
    assert!(
        agents_seen.contains("codex-cli"),
        "no recorded Codex CLI body"
    );
}

// Content text in the received record, metrics and reported providers.

fn metrics_request(
    service_name: &str,
    metrics: Vec<opentelemetry_proto::tonic::metrics::v1::Metric>,
) -> ExportMetricsServiceRequest {
    use opentelemetry_proto::tonic::metrics::v1::{ResourceMetrics, ScopeMetrics};
    ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: Some(Resource {
                attributes: vec![text("service.name", service_name)],
                ..Default::default()
            }),
            scope_metrics: vec![ScopeMetrics {
                scope: None,
                metrics,
                schema_url: String::new(),
            }],
            schema_url: String::new(),
        }],
    }
}

fn counter(
    name: &str,
    value: opentelemetry_proto::tonic::metrics::v1::number_data_point::Value,
    attributes: Vec<KeyValue>,
) -> opentelemetry_proto::tonic::metrics::v1::Metric {
    use opentelemetry_proto::tonic::metrics::v1::{Metric, NumberDataPoint, Sum, metric::Data};
    Metric {
        name: name.to_owned(),
        data: Some(Data::Sum(Sum {
            data_points: vec![NumberDataPoint {
                attributes,
                time_unix_nano: 1_791_191_643_512_000_000,
                value: Some(value),
                ..Default::default()
            }],
            aggregation_temporality: 1,
            is_monotonic: true,
        })),
        ..Default::default()
    }
}

#[test]
fn counters_of_an_agent_become_activities() {
    let request = metrics_request(
        "claude-code",
        vec![
            counter(
                "claude_code.commit.count",
                Number::AsInt(2),
                vec![
                    text("session.id", "s-1"),
                    text("user.email", "Mara@Kestrel.example"),
                    text("organization.id", "6f1e2a3b"),
                ],
            ),
            counter(
                "claude_code.lines_of_code.count",
                Number::AsDouble(12.5),
                vec![],
            ),
            // Zero says nothing.
            counter("claude_code.pull_request.count", Number::AsInt(0), vec![]),
            counter("claude_code.session.count", Number::AsDouble(0.0), vec![]),
            // Model calls count these already.
            counter("claude_code.token.usage", Number::AsInt(900), vec![]),
            counter("claude_code.cost.usage", Number::AsDouble(0.4), vec![]),
        ],
    );
    let extracted = extract_from_metrics(&through_protobuf_metrics(&request).unwrap());
    assert_eq!(
        kinds(&extracted),
        [
            "claude_code.commit.count",
            "claude_code.lines_of_code.count"
        ]
    );
    assert_eq!(extracted.ignored, 4);
    let commits = &extracted.activities[0];
    assert_eq!(commits.harness, TelemetryHarness::ClaudeCode);
    assert_eq!(commits.session_id.as_deref(), Some("s-1"));
    assert_eq!(
        commits.person_ids,
        ids(&[("user.email", "Mara@Kestrel.example")])
    );
    assert_eq!(
        commits.attributes.get("value").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        commits
            .attributes
            .get("organization.id")
            .map(String::as_str),
        Some("6f1e2a3b")
    );
    assert_eq!(
        extracted.activities[1]
            .attributes
            .get("value")
            .map(String::as_str),
        Some("12.5")
    );
    // A service that is no agent gives no activity.
    let other = metrics_request(
        "checkout-api",
        vec![counter("http.requests", Number::AsInt(5), vec![])],
    );
    assert!(extract_from_metrics(&other).activities.is_empty());
}

fn through_protobuf_metrics(
    request: &ExportMetricsServiceRequest,
) -> Result<ExportMetricsServiceRequest, Box<dyn Error>> {
    Ok(decode_metrics(
        &request.encode_to_vec(),
        Encoding::Protobuf,
    )?)
}

#[test]
fn content_text_only_in_the_resource_still_counts_as_removed() {
    let mut request = logs_request(
        vec![
            text("service.name", "claude-code"),
            text("prompt", "secret"),
        ],
        "x",
        vec![log(
            1,
            "claude_code.tool_decision",
            vec![text("decision", "accept")],
        )],
    );
    assert_eq!(strip_logs(&mut request), 1);
    let resource = request.resource_logs[0].resource.as_ref().unwrap();
    assert_eq!(resource.attributes.len(), 1);
}

#[test]
fn the_received_record_loses_content_text_and_keeps_the_rest() {
    let mut request = logs_request(
        vec![
            text("service.name", "claude-code"),
            text("prompt", "secret"),
        ],
        "x",
        vec![
            log(
                1,
                "claude_code.user_prompt",
                vec![
                    text("event.name", "user_prompt"),
                    text("prompt", "Fix the build"),
                    int("prompt_length", 13),
                ],
            ),
            log(
                1,
                "claude_code.tool_decision",
                vec![text("decision", "accept")],
            ),
        ],
    );
    let mut genai = log(1, "Hello there", vec![]);
    genai.event_name = "gen_ai.user.message".to_owned();
    request.resource_logs[0].scope_logs[0]
        .log_records
        .push(genai);
    // The resource and two events lost something.
    assert_eq!(strip_logs(&mut request), 3);
    let records = &request.resource_logs[0].scope_logs[0].log_records;
    assert_eq!(
        records[0]
            .attributes
            .iter()
            .map(|attribute| attribute.key.as_str())
            .collect::<Vec<_>>(),
        ["event.name", "prompt_length"]
    );
    assert_eq!(records[1].attributes.len(), 1);
    assert!(records[2].body.is_none());
    let resource = request.resource_logs[0].resource.as_ref().unwrap();
    assert_eq!(resource.attributes.len(), 1);
    // Nothing is left to remove.
    assert_eq!(strip_logs(&mut request), 0);

    let mut traces = traces_request(
        vec![],
        "github.copilot",
        vec![
            span("chat", 1, vec![text("gen_ai.input.messages", "[hi]")]),
            span(
                "execute_tool",
                1,
                vec![text("gen_ai.tool.name", "readFile")],
            ),
        ],
    );
    traces.resource_spans[0].scope_spans[0].spans[1]
        .events
        .push(opentelemetry_proto::tonic::trace::v1::span::Event {
            name: "compaction".to_owned(),
            attributes: vec![text("gen_ai.output.messages", "summary")],
            ..Default::default()
        });
    assert_eq!(strip_traces(&mut traces), 2);
    let spans = &traces.resource_spans[0].scope_spans[0].spans;
    assert!(spans[0].attributes.is_empty());
    assert_eq!(spans[1].attributes.len(), 1);
    assert!(spans[1].events[0].attributes.is_empty());

    let mut metrics = metrics_request(
        "claude-code",
        vec![counter(
            "claude_code.commit.count",
            Number::AsInt(1),
            vec![text("prompt", "secret"), text("session.id", "s")],
        )],
    );
    assert_eq!(strip_metrics(&mut metrics), 1);
    assert_eq!(strip_metrics(&mut metrics), 0);
    assert!(is_content_text_name("gen_ai.prompt.0.content"));
    assert!(!is_content_text_name("organization.id"));
}

#[test]
fn the_provider_comes_from_the_route_the_agent_reports() {
    let call = |route: KeyValue| {
        let request = logs_request(
            vec![text("service.name", "claude-code")],
            "x",
            vec![log(
                1,
                "claude_code.api_request",
                vec![
                    text("session.id", "s"),
                    text("model", "claude-sonnet-5"),
                    int("input_tokens", 1),
                    int("output_tokens", 1),
                    route,
                ],
            )],
        );
        let extracted = extract_from_logs(&request);
        let message = extracted.messages[0].clone();
        (message.provider, message.attributes)
    };
    for (route, provider) in [
        ("firstParty", Some("anthropic")),
        ("bedrock", Some("aws_bedrock")),
        ("vertex", Some("gcp_vertex")),
        ("foundry", Some("azure_foundry")),
        ("gateway", None),
    ] {
        let (found, attributes) = call(text("anthropic.provider", route));
        assert_eq!(found.as_deref(), provider, "{route}");
        // The route stays a signal too.
        assert_eq!(
            attributes.get("anthropic.provider").map(String::as_str),
            Some(route)
        );
    }
    for (route, provider) in [
        ("gemini-api-key", Some("google")),
        ("oauth-personal", Some("google")),
        ("vertex-ai", Some("gcp_vertex")),
        ("cloud-shell", None),
    ] {
        assert_eq!(
            call(text("auth_type", route)).0.as_deref(),
            provider,
            "{route}"
        );
    }
    assert_eq!(
        call(text("gen_ai.provider.name", "openai")).0.as_deref(),
        Some("openai")
    );
    assert_eq!(call(text("gen_ai.provider.name", "acme")).0, None);
    // Nothing is guessed from the model's name.
    assert_eq!(call(text("team", "web")).0, None);
}

#[test]
fn copilot_calls_are_githubs_unless_they_go_to_another_server() {
    let call = |extra: Vec<KeyValue>| {
        let mut attributes = vec![
            text("gen_ai.operation.name", "chat"),
            text("gen_ai.request.model", "gpt-5.1-codex"),
            text("gen_ai.conversation.id", "s-1"),
            int("gen_ai.usage.input_tokens", 10),
            int("gen_ai.usage.output_tokens", 2),
        ];
        attributes.extend(extra);
        let request = traces_request(
            vec![text("service.name", "github-copilot")],
            "github.copilot",
            vec![span(
                "chat gpt-5.1-codex",
                1_791_205_507_777_000_000,
                attributes,
            )],
        );
        extract_from_traces(&request).messages[0].provider.clone()
    };
    let github = Some("github".to_owned());
    // The model's maker in the provider name does not bill the call.
    assert_eq!(call(vec![text("gen_ai.provider.name", "openai")]), github);
    assert_eq!(call(vec![]), github);
    for host in [
        "api.githubcopilot.com",
        "API.Business.GitHubCopilot.com",
        "githubcopilot.com",
        "copilot-api.octo.ghe.com",
    ] {
        assert_eq!(
            call(vec![
                text("gen_ai.provider.name", "openai"),
                text("server.address", host)
            ]),
            github,
            "{host}"
        );
    }
    // A key of your own: the server's provider bills it.
    assert_eq!(
        call(vec![
            text("gen_ai.provider.name", "openai"),
            text("server.address", "api.openai.com")
        ]),
        Some("openai".to_owned())
    );
    assert_eq!(
        call(vec![text("server.address", "notgithubcopilot.com")]),
        None
    );
}

// Claude Code's web search tool (ADR 0030), as Claude Code 2.1.340 logs it:
// the call that asks for the search, the side call that runs it with the
// subsystem `web_search_tool`, then the tool result.

const SEARCH_SESSION: &str = "6e0f3af0-f69d-499b-8ed0-11264389b03c";

fn search_call(time: u64, request_id: &str, model: &str, source: &str) -> LogRecord {
    log(
        time,
        "claude_code.api_request",
        vec![
            text("event.name", "api_request"),
            text("session.id", SEARCH_SESSION),
            text("user.email", "Ana.Silva@acme.example"),
            text("user.account_uuid", "ca725561-36bb-4bd6"),
            text("anthropic.provider", "firstParty"),
            text("model", model),
            int("input_tokens", 14448),
            int("output_tokens", 679),
            int("cache_read_tokens", 0),
            int("cache_creation_tokens", 0),
            int("cost_usd_micros", 11784),
            text("request_id", request_id),
            text("query_source", source),
        ],
    )
}

fn search_result(time: u64, tool_use_id: &str, success: &str) -> LogRecord {
    log(
        time,
        "claude_code.tool_result",
        vec![
            text("event.name", "tool_result"),
            text("session.id", SEARCH_SESSION),
            text("user.email", "Ana.Silva@acme.example"),
            text("user.account_uuid", "ca725561-36bb-4bd6"),
            text("anthropic.provider", "firstParty"),
            text("tool_name", "WebSearch"),
            text("tool_use_id", tool_use_id),
            text("success", success),
            text("duration_ms", "4770"),
            text("request_id", "req_parent"),
        ],
    )
}

fn claude_code_logs(log_records: Vec<LogRecord>) -> ExportLogsServiceRequest {
    logs_request(
        vec![text("service.name", "claude-code")],
        "com.anthropic.claude_code.events",
        log_records,
    )
}

#[test]
fn a_web_search_counts_one_search_at_the_side_calls_model() {
    let extracted = extract_from_logs(&claude_code_logs(vec![
        search_call(
            1_796_810_222_000_000_000,
            "req_parent",
            "claude-sonnet-5-5",
            "sdk",
        ),
        search_call(
            1_796_810_226_850_000_000,
            "req_side",
            "claude-haiku-5-5",
            "web_search_tool",
        ),
        search_result(1_796_810_226_862_000_000, "toolu_01XL", "true"),
    ]));
    assert_eq!(extracted.messages.len(), 3);
    let side = extracted.messages.get(1).unwrap();
    // The side call is a call of the session, priced by its tokens.
    assert_eq!(side.message_id, "req_side");
    assert_eq!(side.session_id, SEARCH_SESSION);
    assert_eq!(
        side.attributes.get("query_source").map(String::as_str),
        Some("web_search_tool")
    );
    let searches = extracted.messages.get(2).unwrap();
    assert_eq!(searches.message_id, "web_search:toolu_01XL");
    assert_eq!(searches.session_id, SEARCH_SESSION);
    assert_eq!(searches.model, "claude-haiku-5-5");
    assert_eq!(searches.provider.as_deref(), Some("anthropic"));
    assert_eq!(
        searches.tokens,
        TokenCounts::new().with(tokencontroller_core::TokenKind::WEB_SEARCH, 1)
    );
    assert_eq!(searches.reported_cost, None);
    assert_eq!(searches.occurred_at, datetime!(2026-12-09 09:57:06.862 UTC));
    assert_eq!(
        searches.person_ids,
        ids(&[
            ("user.email", "Ana.Silva@acme.example"),
            ("user.account_uuid", "ca725561-36bb-4bd6"),
        ])
    );
    assert_eq!(
        searches.attributes.get("tool_use_id").map(String::as_str),
        Some("toolu_01XL")
    );
    assert!(!searches.attributes.contains_key("user.account_uuid"));
    // The tool result stays an activity too.
    assert_eq!(kinds(&extracted), ["claude_code.tool_result"]);
    // A retried export gives the same message.
    assert_eq!(
        extract_from_logs(&claude_code_logs(vec![
            search_call(
                1_796_810_222_000_000_000,
                "req_parent",
                "claude-sonnet-5-5",
                "sdk"
            ),
            search_call(
                1_796_810_226_850_000_000,
                "req_side",
                "claude-haiku-5-5",
                "web_search_tool",
            ),
            search_result(1_796_810_226_862_000_000, "toolu_01XL", "true"),
        ])),
        extracted
    );
}

#[test]
fn a_web_search_without_its_side_call_takes_the_asking_calls_model_or_none() {
    let parent_only = extract_from_logs(&claude_code_logs(vec![
        search_call(
            1_796_810_222_000_000_000,
            "req_parent",
            "claude-sonnet-5-5",
            "sdk",
        ),
        // A side call after the result belongs to a later search.
        search_call(
            1_796_810_230_000_000_000,
            "req_later",
            "claude-haiku-5-5",
            "web_search_tool",
        ),
        search_result(1_796_810_226_862_000_000, "toolu_01XL", "true"),
    ]));
    assert_eq!(
        parent_only.messages.get(2).unwrap().model,
        "claude-sonnet-5-5"
    );

    // A side call of an earlier search, before this tool ran (4,770 ms
    // before its result), belongs to that search.
    let earlier_search = extract_from_logs(&claude_code_logs(vec![
        search_call(
            1_796_810_200_000_000_000,
            "req_earlier",
            "claude-haiku-4-5",
            "web_search_tool",
        ),
        search_call(
            1_796_810_222_000_000_000,
            "req_parent",
            "claude-sonnet-5-5",
            "sdk",
        ),
        search_result(1_796_810_226_862_000_000, "toolu_01XL", "true"),
    ]));
    assert_eq!(
        earlier_search.messages.get(2).unwrap().model,
        "claude-sonnet-5-5"
    );
    let earlier_without_parent = extract_from_logs(&claude_code_logs(vec![
        search_call(
            1_796_810_200_000_000_000,
            "req_earlier",
            "claude-haiku-4-5",
            "web_search_tool",
        ),
        search_result(1_796_810_226_862_000_000, "toolu_01XL", "true"),
    ]));
    assert_eq!(
        earlier_without_parent.messages.get(1).unwrap().model,
        "unknown"
    );

    let alone = extract_from_logs(&claude_code_logs(vec![search_result(
        1_796_810_226_862_000_000,
        "toolu_01XL",
        "true",
    )]));
    let searches = alone.messages.first().unwrap();
    assert_eq!(searches.model, "unknown");
    assert_eq!(searches.provider.as_deref(), Some("anthropic"));
    assert_eq!(searches.repository, None);
}

#[test]
fn a_failed_or_other_tool_result_counts_no_search() {
    let failed = extract_from_logs(&claude_code_logs(vec![search_result(
        1_796_810_226_862_000_000,
        "toolu_01XL",
        "false",
    )]));
    assert!(failed.messages.is_empty());
    let mut other = search_result(1_796_810_226_862_000_000, "toolu_01XL", "true");
    for attribute in &mut other.attributes {
        if attribute.key == "tool_name" {
            *attribute = text("tool_name", "WebFetch");
        }
    }
    assert!(
        extract_from_logs(&claude_code_logs(vec![other]))
            .messages
            .is_empty()
    );
    let mut no_id = search_result(1_796_810_226_862_000_000, " ", "true");
    no_id
        .attributes
        .retain(|attribute| attribute.key != "session.id");
    assert!(
        extract_from_logs(&claude_code_logs(vec![no_id]))
            .messages
            .is_empty()
    );
}
