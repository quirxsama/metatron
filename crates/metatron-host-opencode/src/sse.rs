//! Event stream.
//!
//! `GET /api/event` is the stream that actually works on the probed host: the
//! SDK's per-session durable endpoint is `404`, and the experimental log never
//! replayed stored events (probe §6). The global stream is **volatile** and
//! **at-least-once**:
//!
//! * Delivery duplicates were observed, so events are deduplicated by `id`.
//! * Events are not isolated per session, so they are filtered by
//!   `data.sessionID`.
//! * Every event carries `durable.seq`, exposed for ordering but never trusted
//!   as gap-free, because nothing replays the gaps.
//!
//! A malformed frame is a hard stop **for our own session**: framing or schema
//! desync means later frames cannot be trusted, so the iterator yields one
//! [`HostError::MalformedEvent`] and ends. It never panics.
//!
//! Attribution happens before strict decoding. The stream is multiplexed, so a
//! frame that is valid JSON, carries another `data.sessionID`, and has a shape
//! this client does not model is skipped rather than allowed to abort the
//! stream. A frame that cannot be attributed to this session at all (no string
//! `data.sessionID`) is also skipped: it is not ours to fail on. A frame that is
//! not JSON at all cannot be attributed to any session, so it is a hard error.
//!
//! # Cancellation
//!
//! There is no per-read deadline. [`EventStream::next`] blocks until the host
//! sends a frame or closes the connection, and the stream cannot cancel itself.
//! Drive it on a dedicated worker thread and drop it from its owner to stop it;
//! a stalled host blocks that worker until the socket closes. When `R: Send` the
//! stream is `Send`, so moving it to that thread is allowed (probe §5: the
//! global stream exists precisely so a client can consume it independently of
//! request/response calls).

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};

use serde_json::Value;

use crate::error::HostError;
use crate::types::{ExecutionOutcome, ReportedCost, SessionId, TokenUsage, fingerprint};
use crate::wire::{WireEventEnvelope, WireTokens};

/// Cap on one SSE line, in bytes. A longer line is refused before the buffer
/// grows past it.
pub const MAX_EVENT_LINE_BYTES: usize = 512 * 1024;

/// Cap on one SSE event (all of its `data` lines), in bytes.
pub const MAX_EVENT_BYTES: usize = 2 * 1024 * 1024;

/// How many recent event ids are remembered for duplicate suppression.
///
/// Bounded on purpose: the stream can run for days. Observed duplicates arrived
/// as adjacent pairs, so a window is sufficient and cannot grow without limit.
pub const DEDUPE_WINDOW: usize = 1024;

/// A typed view of one event.
#[derive(Clone, Debug, PartialEq)]
pub enum EventKind {
    ExecutionStarted,
    /// Terminal: the turn succeeded.
    ExecutionSucceeded,
    /// Terminal: the turn failed.
    ExecutionFailed,
    /// Terminal: the turn was interrupted. `reason` was `"user"` when the probe
    /// interrupted by hand.
    ExecutionInterrupted {
        reason: Option<String>,
    },
    /// Cumulative session usage. Token counters are trustworthy, the cost is
    /// advisory (probe §6).
    UsageUpdated {
        tokens: Option<TokenUsage>,
        cost: ReportedCost,
    },
    /// Any event this client does not model. `raw` is the event's `data`
    /// payload so nothing is lost.
    Unknown {
        kind: String,
        raw: Value,
    },
}

impl EventKind {
    /// The terminal outcome this event reports, if any.
    ///
    /// `session.idle` is not in this set because it does not exist on this host
    /// version; the three `session.execution.*` kinds are the terminal signal.
    pub fn outcome(&self) -> Option<ExecutionOutcome> {
        match self {
            Self::ExecutionSucceeded => Some(ExecutionOutcome::Succeeded),
            Self::ExecutionFailed => Some(ExecutionOutcome::Failed),
            Self::ExecutionInterrupted { .. } => Some(ExecutionOutcome::Interrupted),
            Self::ExecutionStarted | Self::UsageUpdated { .. } | Self::Unknown { .. } => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        self.outcome().is_some()
    }
}

/// One event delivered by the host.
#[derive(Clone, Debug, PartialEq)]
pub struct HostEvent {
    /// Deduplication key. At-least-once delivery means one `id` can arrive more
    /// than once.
    pub id: String,
    /// Host timestamp as reported. The probe did not pin the unit, so compare
    /// timestamps; do not interpret them.
    pub created: Option<i64>,
    /// The session this event belongs to, from `data.sessionID`.
    pub session_id: Option<String>,
    /// `durable.seq`. Ordering hint only: it is never gap-free.
    pub seq: Option<u64>,
    pub kind: EventKind,
}

impl HostEvent {
    pub fn outcome(&self) -> Option<ExecutionOutcome> {
        self.kind.outcome()
    }
}

/// Filtered, deduplicated iterator over one SSE stream.
///
/// `EventStream<R>` is `Send` whenever `R` is, so it can be moved to the worker
/// thread that drives it. See the module docs for the absence of a read
/// deadline and the cancellation rule.
pub struct EventStream<R> {
    reader: BufReader<R>,
    session: SessionId,
    seen: SeenIds,
    duplicates: u64,
    failed: bool,
    finished: bool,
}

impl<R: Read> EventStream<R> {
    pub(crate) fn new(reader: R, session: SessionId) -> Self {
        Self {
            reader: BufReader::new(reader),
            session,
            seen: SeenIds::default(),
            duplicates: 0,
            failed: false,
            finished: false,
        }
    }

    pub fn session(&self) -> &SessionId {
        &self.session
    }

    /// How many delivered frames were dropped as duplicates since the stream
    /// started. Best-effort: the dedupe window is bounded (see
    /// [`DEDUPE_WINDOW`]), so a far-apart duplicate is not counted here.
    pub fn duplicates_suppressed(&self) -> u64 {
        self.duplicates
    }

    /// Read one SSE block and return its data payload, or `None` at end of
    /// stream.
    fn read_block(&mut self) -> Result<Option<Vec<u8>>, HostError> {
        let mut data = Vec::new();
        let mut saw_data = false;
        let mut line = Vec::new();
        loop {
            match read_line(&mut self.reader, &mut line)? {
                Line::End => return Ok(if saw_data { Some(data) } else { None }),
                Line::Read => {}
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.is_empty() {
                if saw_data {
                    return Ok(Some(data));
                }
                continue;
            }
            if line[0] == b':' {
                // Comment / keepalive.
                continue;
            }
            let Some(colon) = line.iter().position(|&byte| byte == b':') else {
                continue;
            };
            if line[..colon] != *b"data" {
                continue;
            }
            let mut value = &line[colon + 1..];
            if value.first() == Some(&b' ') {
                value = &value[1..];
            }
            let needed = data.len() + usize::from(saw_data) + value.len();
            if needed > MAX_EVENT_BYTES {
                return Err(HostError::Oversized {
                    what: "sse event",
                    limit: MAX_EVENT_BYTES,
                });
            }
            if saw_data {
                data.push(b'\n');
            }
            data.extend_from_slice(value);
            saw_data = true;
        }
    }
}

impl<R: Read> Iterator for EventStream<R> {
    type Item = Result<HostEvent, HostError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.finished {
            return None;
        }
        loop {
            let block = match self.read_block() {
                Ok(Some(block)) => block,
                Ok(None) => {
                    self.finished = true;
                    return None;
                }
                Err(err) => {
                    self.failed = true;
                    return Some(Err(err));
                }
            };
            match decode(&block, self.session.as_str()) {
                Ok(Some(event)) => {
                    if self.seen.insert(&event.id) {
                        return Some(Ok(event));
                    }
                    self.duplicates = self.duplicates.saturating_add(1);
                }
                Ok(None) => {}
                Err(err) => {
                    self.failed = true;
                    return Some(Err(err));
                }
            }
        }
    }
}

/// Parse an SSE stream from any reader, filtered to one session.
///
/// Used with a live host through [`crate::OpenCodeHost::stream`] and with any
/// other `Read` in tests.
pub fn stream_session<R: Read>(reader: R, session: &SessionId) -> EventStream<R> {
    EventStream::new(reader, session.clone())
}

fn decode(bytes: &[u8], session: &str) -> Result<Option<HostEvent>, HostError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|err| HostError::malformed(format!("frame is not JSON: {err}")))?;
    // Attribute first, decode second: a foreign frame with a shape we do not
    // model must not abort a multiplexed stream. A frame with no string
    // session id is not attributable to this session, so it is skipped.
    let attributed = value
        .get("data")
        .and_then(|data| data.get("sessionID"))
        .and_then(Value::as_str);
    if attributed != Some(session) {
        return Ok(None);
    }
    let envelope: WireEventEnvelope = serde_json::from_value(value)
        .map_err(|err| HostError::malformed(format!("frame is not a valid event: {err}")))?;
    let session_id = Some(session.to_owned());
    let created = envelope.created_millis();
    let seq = envelope.seq();
    let kind = match envelope.kind.as_str() {
        "session.execution.started" => EventKind::ExecutionStarted,
        "session.execution.succeeded" => EventKind::ExecutionSucceeded,
        "session.execution.failed" => EventKind::ExecutionFailed,
        "session.execution.interrupted" => {
            let reason = envelope
                .payload()
                .get("reason")
                .and_then(Value::as_str)
                .or(envelope.reason.as_deref())
                .map(str::to_owned);
            EventKind::ExecutionInterrupted { reason }
        }
        "session.usage.updated" => {
            let payload = envelope.payload();
            let tokens = payload
                .get("tokens")
                .filter(|tokens| tokens.is_object())
                .and_then(|tokens| serde_json::from_value::<WireTokens>(tokens.clone()).ok())
                .map(TokenUsage::from);
            let cost = ReportedCost::from_reported(payload.get("cost").and_then(Value::as_f64));
            EventKind::UsageUpdated { tokens, cost }
        }
        other => EventKind::Unknown {
            kind: other.to_owned(),
            raw: envelope.payload().clone(),
        },
    };
    Ok(Some(HostEvent {
        id: envelope.id,
        created,
        session_id,
        seq,
        kind,
    }))
}

/// Recent event-id fingerprints, bounded by [`DEDUPE_WINDOW`].
///
/// Best-effort duplicate suppression: the window covers the adjacent duplicate
/// pairs the probe observed, not retries arbitrarily far apart, and the stream is
/// multiplexed so an id can be evicted between deliveries. Consumers must still
/// settle idempotently. Only a 128-bit SHA-256 fingerprint is stored, so memory
/// is fixed per remembered event.
#[derive(Default)]
struct SeenIds {
    order: VecDeque<u128>,
    set: HashSet<u128>,
}

impl SeenIds {
    /// `true` if this id is new.
    fn insert(&mut self, id: &str) -> bool {
        let key = fingerprint(&[id]);
        if self.set.contains(&key) {
            return false;
        }
        if self.order.len() == DEDUPE_WINDOW
            && let Some(evicted) = self.order.pop_front()
        {
            self.set.remove(&evicted);
        }
        self.set.insert(key);
        self.order.push_back(key);
        true
    }
}

enum Line {
    Read,
    End,
}

/// Read one line, bounded by [`MAX_EVENT_LINE_BYTES`].
///
/// Only LF and CRLF terminators are recognised. A final unterminated line at
/// EOF is returned as a line.
fn read_line<R: Read>(reader: &mut BufReader<R>, out: &mut Vec<u8>) -> Result<Line, HostError> {
    out.clear();
    loop {
        let mut chunk = Vec::new();
        let mut newline = false;
        let consumed;
        {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                return Ok(if out.is_empty() {
                    Line::End
                } else {
                    Line::Read
                });
            }
            match buffer.iter().position(|&byte| byte == b'\n') {
                Some(position) => {
                    chunk.extend_from_slice(&buffer[..position]);
                    newline = true;
                    consumed = position + 1;
                }
                None => {
                    chunk.extend_from_slice(buffer);
                    consumed = buffer.len();
                }
            }
        }
        reader.consume(consumed);
        out.extend_from_slice(&chunk);
        if out.len() > MAX_EVENT_LINE_BYTES {
            return Err(HostError::Oversized {
                what: "sse line",
                limit: MAX_EVENT_LINE_BYTES,
            });
        }
        if newline {
            return Ok(Line::Read);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::json;

    use super::*;

    fn stream(events: &[Value]) -> EventStream<Cursor<Vec<u8>>> {
        let mut body = String::new();
        for event in events {
            body.push_str("data: ");
            body.push_str(&event.to_string());
            body.push_str("\n\n");
        }
        stream_session(Cursor::new(body.into_bytes()), &session())
    }

    fn session() -> SessionId {
        SessionId::parse("ses_test").unwrap()
    }

    fn event(id: &str, kind: &str, seq: u64) -> Value {
        json!({
            "id": id,
            "created": 1_700_000_000_000_i64,
            "type": kind,
            "location": {"directory": "/w"},
            "data": {"sessionID": "ses_test"},
            "durable": {"aggregateID": "ses_test", "seq": seq, "version": 1}
        })
    }

    fn collect(stream: EventStream<Cursor<Vec<u8>>>) -> Vec<HostEvent> {
        stream.map(|item| item.expect("event")).collect()
    }

    #[test]
    fn terminal_events_map_to_the_three_outcomes() {
        for (kind, expected) in [
            ("session.execution.succeeded", ExecutionOutcome::Succeeded),
            ("session.execution.failed", ExecutionOutcome::Failed),
            (
                "session.execution.interrupted",
                ExecutionOutcome::Interrupted,
            ),
        ] {
            let events = collect(stream(&[event("evt_1", kind, 3)]));
            assert_eq!(events.len(), 1, "{kind}");
            assert!(events[0].kind.is_terminal(), "{kind}");
            assert_eq!(events[0].outcome(), Some(expected), "{kind}");
            assert_eq!(events[0].seq, Some(3));
            assert_eq!(events[0].session_id.as_deref(), Some("ses_test"));
            assert_eq!(events[0].created, Some(1_700_000_000_000));
        }
    }

    #[test]
    fn interrupted_event_keeps_its_reason() {
        let interrupted = stream(&[json!({
            "id": "evt_2",
            "type": "session.execution.interrupted",
            "data": {"sessionID": "ses_test", "reason": "user"}
        })]);
        let events = collect(interrupted);
        assert_eq!(
            events[0].kind,
            EventKind::ExecutionInterrupted {
                reason: Some("user".to_owned())
            }
        );
        assert_eq!(events[0].id, "evt_2");
        assert_eq!(events[0].seq, None);
    }

    #[test]
    fn duplicate_ids_collapse_and_the_first_delivery_wins() {
        let mut duplicate = event("evt_dup", "session.execution.succeeded", 7);
        duplicate["type"] = json!("session.execution.failed");
        let mut stream = stream(&[
            event("evt_dup", "session.execution.succeeded", 7),
            event("evt_other", "session.execution.succeeded", 8),
            duplicate,
            event("evt_third", "session.execution.succeeded", 9),
        ]);
        let mut ids = Vec::new();
        for item in stream.by_ref() {
            ids.push(item.expect("event").id);
        }
        assert_eq!(ids, ["evt_dup", "evt_other", "evt_third"]);
        assert_eq!(stream.duplicates_suppressed(), 1);
    }

    #[test]
    fn unknown_event_types_pass_through_with_their_payload() {
        let events = collect(stream(&[json!({
            "id": "evt_unknown",
            "type": "session.future.thing",
            "data": {"sessionID": "ses_test", "detail": {"n": 1}},
            "extraEnvelopeField": "ignored"
        })]));
        assert_eq!(events.len(), 1);
        match &events[0].kind {
            EventKind::Unknown { kind, raw } => {
                assert_eq!(kind, "session.future.thing");
                assert_eq!(raw["detail"]["n"], 1);
                assert_eq!(raw["sessionID"], "ses_test");
            }
            other => panic!("expected Unknown, got {other:?}"),
        }
    }

    #[test]
    fn unknown_fields_in_known_events_do_not_fail() {
        let events = collect(stream(&[json!({
            "id": "evt_3",
            "type": "session.usage.updated",
            "data": {"sessionID": "ses_test", "tokens": {"input": 1, "output": 2, "reasoning": 3, "cache": {"read": 4, "write": 5}}, "cost": 0, "future": true},
            "durable": {"aggregateID": "ses_test", "seq": 4, "version": 1, "future": 2}
        })]));
        assert_eq!(
            events[0].kind,
            EventKind::UsageUpdated {
                tokens: Some(TokenUsage {
                    input: 1,
                    output: 2,
                    reasoning: 3,
                    cache_read: 4,
                    cache_write: 5,
                }),
                cost: ReportedCost::Advisory { amount: 0.0 },
            }
        );
    }

    #[test]
    fn a_malformed_frame_is_a_typed_error_that_ends_the_stream() {
        let body = String::from(
            "data: {\"id\":\"evt_1\",\"type\":\"session.execution.started\",\"data\":{\"sessionID\":\"ses_test\"}}\n\n\
             data: {not json}\n\n\
             data: {\"id\":\"evt_3\",\"type\":\"session.execution.succeeded\",\"data\":{\"sessionID\":\"ses_test\"}}\n\n",
        );
        let mut stream = stream_session(Cursor::new(body.into_bytes()), &session());
        assert!(matches!(
            stream.next(),
            Some(Ok(HostEvent {
                kind: EventKind::ExecutionStarted,
                ..
            }))
        ));
        let error = stream.next().expect("error").expect_err("typed error");
        assert!(
            matches!(error, HostError::MalformedEvent { .. }),
            "{error:?}"
        );
        assert!(!error.to_string().contains("not json"));
        assert!(
            stream.next().is_none(),
            "the stream must stop after a bad frame"
        );
    }

    #[test]
    fn a_malformed_foreign_frame_does_not_abort_the_stream() {
        // Valid JSON, foreign session, shape we do not model: skip it.
        let body = String::from(
            "data: {\"id\":\"evt_ours_1\",\"type\":\"session.execution.started\",\"data\":{\"sessionID\":\"ses_test\"}}\n\n\
             data: {\"id\":7,\"type\":[\"not-a-string\"],\"data\":{\"sessionID\":\"ses_elsewhere\"}}\n\n\
             data: {\"no\":\"session id here\"}\n\n\
             data: {\"id\":\"evt_ours_2\",\"type\":\"session.execution.succeeded\",\"data\":{\"sessionID\":\"ses_test\"}}\n\n",
        );
        let events = collect(stream_session(Cursor::new(body.into_bytes()), &session()));
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].outcome(), Some(ExecutionOutcome::Succeeded));
    }

    #[test]
    fn a_frame_for_our_session_with_the_wrong_shape_is_still_typed() {
        let body = String::from(
            "data: {\"id\": 7, \"type\": \"session.execution.succeeded\", \"data\": {\"sessionID\": \"ses_test\"}}\n\n",
        );
        let mut stream = stream_session(Cursor::new(body.into_bytes()), &session());
        let error = stream.next().expect("error").expect_err("typed error");
        assert!(
            matches!(error, HostError::MalformedEvent { .. }),
            "{error:?}"
        );
        assert!(stream.next().is_none());
    }

    #[test]
    fn the_stream_can_be_moved_to_a_worker_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<EventStream<Box<dyn Read + Send>>>();
        assert_send::<EventStream<Cursor<Vec<u8>>>>();
    }

    #[test]
    fn events_for_other_sessions_are_filtered_out() {
        let mut foreign = event("evt_foreign", "session.execution.succeeded", 1);
        foreign["data"]["sessionID"] = json!("ses_elsewhere");
        let events = collect(stream(&[foreign, event("evt_ours", "session.idle", 2)]));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, "evt_ours");
    }

    #[test]
    fn an_oversized_line_is_refused() {
        let mut body = b"data: ".to_vec();
        body.extend(std::iter::repeat_n(b'a', MAX_EVENT_LINE_BYTES));
        body.push(b'\n');
        let mut stream = stream_session(Cursor::new(body), &session());
        let error = stream.next().expect("error").expect_err("typed error");
        assert!(
            matches!(
                error,
                HostError::Oversized {
                    what: "sse line",
                    limit: MAX_EVENT_LINE_BYTES
                }
            ),
            "{error:?}"
        );
        assert!(stream.next().is_none());
    }

    #[test]
    fn an_oversized_event_is_refused() {
        let chunk = 500_000;
        let mut body = Vec::new();
        for _ in 0..5 {
            body.extend_from_slice(b"data: ");
            body.extend(std::iter::repeat_n(b'a', chunk));
            body.push(b'\n');
        }
        body.push(b'\n');
        assert!(chunk + 6 < MAX_EVENT_LINE_BYTES);
        assert!(5 * chunk > MAX_EVENT_BYTES);
        let mut stream = stream_session(Cursor::new(body), &session());
        let error = stream.next().expect("error").expect_err("typed error");
        assert!(
            matches!(
                error,
                HostError::Oversized {
                    what: "sse event",
                    limit: MAX_EVENT_BYTES
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn comments_crlf_and_empty_keepalives_are_tolerated() {
        let body = String::from(
            ": keepalive\r\n\r\n\
             data: {\"id\":\"evt_1\",\"type\":\"session.execution.succeeded\",\"data\":{\"sessionID\":\"ses_test\"}}\r\n\r\n\
             \r\n",
        );
        let events = collect(stream_session(Cursor::new(body.into_bytes()), &session()));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].outcome(), Some(ExecutionOutcome::Succeeded));
    }

    #[test]
    fn a_truncated_final_frame_at_eof_is_still_decoded() {
        let body = String::from(
            "data: {\"id\":\"evt_1\",\"type\":\"session.execution.failed\",\"data\":{\"sessionID\":\"ses_test\"}}",
        );
        let events = collect(stream_session(Cursor::new(body.into_bytes()), &session()));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].outcome(), Some(ExecutionOutcome::Failed));
    }
}
