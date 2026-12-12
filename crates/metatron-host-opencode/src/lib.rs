//! Blocking client for the OpenCode v2 HTTP surface.
//!
//! The contract encoded here comes from the live probe in
//! `docs/probes/opencode-sdk-1.19.3.md` (§5 and §6), not from the generated
//! TypeScript SDK. Where the SDK types and the running host disagree the probe
//! wins, and the disagreeing choice is cited at the site.
//!
//! # What this crate is
//!
//! * A synchronous client for one `opencode serve` instance reached over
//!   loopback HTTP with HTTP Basic credentials.
//! * A typed view of the small part of the host surface Metatron depends on:
//!   session creation, per-session model routing, prompt admission, interrupt,
//!   post-hoc session state, message history and the global event stream.
//!
//! # What this crate deliberately does not do
//!
//! * **No durable replay.** The documented durable log
//!   (`GET /api/experimental/session/{id}/log`) returned only `log.synced` in
//!   every probe call and never replayed stored events (probe §6), so this
//!   client does not implement it and does not promise resumable event
//!   delivery. Recovery is [`OpenCodeHost::state`] plus
//!   [`OpenCodeHost::messages`], which is what the host itself treats as truth.
//! * **No dollar accounting.** The reported session `cost` was `0` for a paid
//!   provider (probe §6). It is exposed as [`ReportedCost`], an advisory value,
//!   and there is intentionally no accessor that calls it actual spend. Token
//!   counters are exposed as reported.
//! * **No `session.idle`.** That event does not exist in this host version.
//!   Terminal state comes from the three `session.execution.*` events and from
//!   the session's `outcome` field.
//! * **No TLS, loopback only.** The crate builds `ureq` without default
//!   features and rejects non-`http://` base URLs, because the only supported
//!   deployment is a password-protected loopback host. The Basic credential is
//!   cleartext, so a non-loopback authority requires an explicit
//!   [`ConnectOptions::allow_non_loopback`] opt-in, and userinfo in the base URL
//!   is refused.
//!
//! # Bounds
//!
//! Every byte the host can send is capped: [`MAX_RESPONSE_BYTES`] per JSON
//! response, [`MAX_EVENT_LINE_BYTES`] per SSE line and [`MAX_EVENT_BYTES`] per
//! SSE event. Memory held by the duplicate filter is capped by
//! [`DEDUPE_WINDOW`].

//! # Live smoke example
//!
//! `examples/live_smoke.rs` drives one real turn against a running host. It
//! **spends a small amount of real model usage** on the configured provider; it
//! creates one session, sends one prompt and always deletes the session again.
//!
//! ```text
//! OPENCODE_SERVER_PASSWORD=... \
//!   cargo run --offline --example live_smoke -p metatron-host-opencode
//! ```
//!
//! `OPENCODE_SERVER_PASSWORD` is required (the launch log's
//! `server password <token>` line, or the value you set at launch). Optional:
//! `OPENCODE_URL` (default `http://127.0.0.1:4779`), `METATRON_SMOKE_TAG`,
//! `METATRON_SMOKE_MODEL` (`providerID/id`) and `METATRON_SMOKE_PROMPT`.
//! It prints one `info:` line, one compact JSON summary and `delete: ok|failed`,
//! and exits `0` only when a terminal outcome was observed and the session was
//! deleted.

#![forbid(unsafe_code)]

mod auth;
mod client;
pub mod conductor;
mod error;
pub mod measure;
mod sse;
pub mod telemetry;
mod transport;
mod types;
mod wire;

#[cfg(test)]
mod testing;

pub use client::OpenCodeHost;
pub use conductor::{
    CODE_HOST, CODE_PLAN_MISMATCH, CODE_PROMPT, CODE_RECONCILE, CODE_RESERVE, CODE_ROUTE,
    CODE_SNAPSHOT, DEFAULT_MODEL_ID, DispatchError, Host, MAX_PROMPT_BYTES, OperatorNeed,
    OperatorReason, ReconcileOutcome, ReconcileReport, ReconciledAttempt, ReservedTask,
    RouteDispatch, RouteEvidence, RouteTable, SpawnRecord, TRUNCATED_MARKER, WaveReport,
    WaveSelection, dispatch_routed_wave, dispatch_selected_wave, dispatch_wave, reconcile,
};
pub use error::HostError;
pub use sse::{
    DEDUPE_WINDOW, EventKind, EventStream, HostEvent, MAX_EVENT_BYTES, MAX_EVENT_LINE_BYTES,
    stream_session,
};
pub use transport::{ConnectOptions, MAX_RESPONSE_BYTES};
pub use types::{
    Admission, AssistantMessageEvidence, Delivery, ExecutionOutcome, HostInfo, HostMessage,
    InterruptAck, ModelRef, PermissionEffect, PermissionRule, Prompt, ReportedCost, SessionClock,
    SessionId, SessionSpec, SessionState, TokenUsage,
};
