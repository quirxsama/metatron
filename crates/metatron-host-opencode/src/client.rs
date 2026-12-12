//! The host client.

use std::fmt;
use std::io::Read;

use serde::Serialize;
use serde_json::Value;

use crate::error::HostError;
use crate::sse::{EventStream, stream_session};
use crate::transport::{ConnectOptions, Transport};
use crate::types::{
    Admission, HostInfo, HostMessage, InterruptAck, ModelRef, PermissionEffect, Prompt, SessionId,
    SessionSpec, SessionState,
};
use crate::wire::{
    WireAdmission, WireCreate, WireInfo, WireInterrupt, WirePrompt, WireSession, WireSetModel,
    envelope_data, host_message,
};

const INFO_PATH: &str = "/api/info";
const EVENT_PATH: &str = "/api/event";
const SESSION_PATH: &str = "/api/session";

/// A blocking client for one `opencode serve` instance.
///
/// `Debug` prints the base URL and the host version only; the credential is not
/// reachable from it.
pub struct OpenCodeHost {
    transport: Transport,
    info: HostInfo,
}

impl fmt::Debug for OpenCodeHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenCodeHost")
            .field("base_url", &self.transport.base())
            .field("version", &self.info.version)
            .finish()
    }
}

impl OpenCodeHost {
    /// Connect with HTTP Basic credentials and prove both connectivity and auth
    /// with `GET /api/info` (probe §5: no header, `Bearer` and a wrong password
    /// all return `401`).
    ///
    /// `password` is `OPENCODE_SERVER_PASSWORD` or the `server password <token>`
    /// line from the launch log. It is never echoed by an error.
    ///
    /// The authority must be loopback; see [`Self::connect_with`].
    pub fn connect(base_url: &str, password: &str) -> Result<Self, HostError> {
        Self::connect_with(base_url, password, ConnectOptions::new())
    }

    /// Connect with an explicit connection policy.
    ///
    /// The password is cleartext HTTP Basic, so a non-loopback authority is
    /// refused unless [`ConnectOptions::allow_non_loopback`] says otherwise.
    pub fn connect_with(
        base_url: &str,
        password: &str,
        options: ConnectOptions,
    ) -> Result<Self, HostError> {
        let transport = Transport::connect(base_url, password, options)?;
        let info: WireInfo = parse(&transport.get(INFO_PATH)?, "host info")?;
        Ok(Self {
            transport,
            info: info.into(),
        })
    }

    /// What `/api/info` reported at connect time.
    pub fn info(&self) -> &HostInfo {
        &self.info
    }

    pub fn base_url(&self) -> &str {
        self.transport.base()
    }

    /// Create a session. Retrying the same [`SessionSpec::id`] returns the same
    /// session: create is idempotent by id (probe §5).
    ///
    /// The returned identity is verified before the session is used: the id must
    /// equal the requested id and `location.directory` must match the requested
    /// directory after path normalisation. The host accepts any id starting with
    /// `ses` and does not prove that this client created it, so this check — not
    /// the derived id — is what prevents a host (or a stale session) from
    /// redirecting work into a session this attempt does not own.
    pub fn create_session(&self, spec: &SessionSpec) -> Result<SessionState, HostError> {
        let body = encode(&WireCreate::from(spec), "session create")?;
        let bytes = self.transport.post(SESSION_PATH, Some(&body))?;
        let session: WireSession = parse_data(&bytes, "session")?;
        let state = SessionState::from(session);
        if state.id != spec.id.as_str() {
            return Err(HostError::protocol(format!(
                "the host returned session `{}` for requested `{}`",
                state.id,
                spec.id.as_str()
            )));
        }
        let requested = normalize_path(&spec.directory);
        let returned = state.directory.as_deref().map(normalize_path);
        if returned.as_deref() != Some(requested.as_str()) {
            return Err(HostError::protocol(
                "the session was created outside the requested directory",
            ));
        }
        Ok(state)
    }

    /// Evaluate one concrete action on an existing session. `Ask` can create
    /// a pending request; this method never answers or saves an approval.
    /// A decision is not evidence that a tool actually enforced the rule.
    pub fn evaluate_permission(
        &self,
        session: &SessionId,
        agent: &str,
        action: &str,
        resources: &[&str],
    ) -> Result<PermissionEffect, HostError> {
        #[derive(serde::Deserialize)]
        struct Decision {
            id: String,
            effect: String,
        }

        if agent.trim().is_empty()
            || action.trim().is_empty()
            || resources.is_empty()
            || resources.iter().any(|r| r.trim().is_empty())
        {
            return Err(HostError::InvalidInput("permission target is missing"));
        }
        let path = format!("{}/permission", session_path(session));
        let body = encode(
            &serde_json::json!({
                "agent": agent, "action": action, "resources": resources
            }),
            "permission",
        )?;
        let bytes = self.transport.post(&path, Some(&body))?;
        let decision: Decision = parse_data(&bytes, "permission")?;
        if decision.id.trim().is_empty() {
            return Err(HostError::protocol("invalid permission decision ID"));
        }
        match decision.effect.as_str() {
            "allow" => Ok(PermissionEffect::Allow),
            "deny" => Ok(PermissionEffect::Deny),
            "ask" => Ok(PermissionEffect::Ask),
            _ => Err(HostError::protocol("unknown permission effect")),
        }
    }

    /// Switch the session model. Routing is session-scoped; a prompt has no
    /// model field (probe §6, row 7).
    ///
    /// The probe verified that the endpoint exists, not what it returns, so any
    /// `2xx` is treated as the acknowledgement and the body is ignored.
    pub fn set_model(&self, session: &SessionId, model: &ModelRef) -> Result<(), HostError> {
        let body = encode(
            &WireSetModel {
                model: model.into(),
            },
            "model switch",
        )?;
        let path = format!("{}/model", session_path(session));
        self.transport.post(&path, Some(&body))?;
        Ok(())
    }

    /// Admit a prompt. The answer is an admission, not a result: the turn is
    /// followed through [`Self::stream`] and reconciled through [`Self::state`].
    pub fn prompt(&self, session: &SessionId, prompt: &Prompt) -> Result<Admission, HostError> {
        let body = encode(&WirePrompt::from(prompt), "prompt")?;
        let path = format!("{}/prompt", session_path(session));
        let bytes = self.transport.post(&path, Some(&body))?;
        let admission: WireAdmission = parse_data(&bytes, "prompt admission")?;
        Ok(admission.into())
    }

    /// Ask the host to stop the running turn.
    ///
    /// `interrupted: false` means the session was already idle. It is not
    /// evidence that anything stopped, so the caller must reconcile from
    /// [`Self::state`] instead of reporting a successful cancellation.
    pub fn interrupt(&self, session: &SessionId) -> Result<InterruptAck, HostError> {
        let path = format!("{}/interrupt", session_path(session));
        let bytes = self.transport.post(&path, None)?;
        let ack: WireInterrupt = parse(&bytes, "interrupt acknowledgement")?;
        Ok(InterruptAck {
            interrupted: ack.interrupted,
        })
    }

    /// Delete a session (`DELETE /api/session/{id}`).
    ///
    /// The probe observed `204 No Content` on success. A `404` is reported as
    /// [`HostError::Status`] with status 404 and is deliberately **not** treated
    /// as success: "already gone" and "never existed" are indistinguishable, so
    /// an operator who expected to delete something must see that expectation
    /// was not met. Callers that want idempotence decide it themselves.
    pub fn delete_session(&self, session: &SessionId) -> Result<(), HostError> {
        self.transport.delete(&session_path(session))
    }

    /// The host's own view of the session. This is the reconciliation source:
    /// `outcome`, token totals, advisory cost and the clock. Use
    /// [`SessionState::terminal_outcome`] rather than reading `outcome`
    /// directly, so a stale idle stamp cannot settle a running session.
    pub fn state(&self, session: &SessionId) -> Result<SessionState, HostError> {
        let bytes = self.transport.get(&session_path(session))?;
        let state: WireSession = parse_data(&bytes, "session")?;
        Ok(state.into())
    }

    /// The post-hoc message list, newest behaviour included.
    ///
    /// Every item must carry a string `id` and `type`; an item without them is a
    /// protocol error rather than a fabricated placeholder.
    pub fn messages(&self, session: &SessionId, limit: u32) -> Result<Vec<HostMessage>, HostError> {
        let path = format!("{}/message?limit={limit}", session_path(session));
        let value = decode(&self.transport.get(&path)?)?;
        let items: Vec<Value> = serde_json::from_value(envelope_data(value)?)
            .map_err(|err| HostError::protocol(format!("message list: {err}")))?;
        items.into_iter().map(host_message).collect()
    }

    /// Open the global event stream filtered to `session`.
    ///
    /// The stream is volatile and at-least-once: it does not replay what was
    /// missed, duplicates are collapsed by [`EventStream`] (best-effort), and
    /// `seq` is an ordering hint only.
    ///
    /// The returned stream is `Send` when its reader is; the host reader is, so
    /// it can be moved to a worker thread. There is **no per-read deadline**:
    /// `next()` blocks until the host sends a frame or closes the socket, and
    /// dropping the stream is the only cancellation. Drive it on a dedicated
    /// thread and enforce the deadline there.
    pub fn stream(
        &self,
        session: &SessionId,
    ) -> Result<EventStream<Box<dyn Read + Send>>, HostError> {
        let reader = self.transport.open_stream(EVENT_PATH)?;
        Ok(stream_session(reader, session))
    }
}

/// Lexical path normalisation for the create-time directory check.
///
/// No filesystem access, no symlink resolution, no tilde expansion: the host
/// echoes the directory string it stored, so the comparison only needs to ignore
/// redundant separators, `.` segments and a trailing slash.
fn normalize_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if matches!(segments.last(), Some(last) if *last != "..") {
                    segments.pop();
                } else if !absolute {
                    segments.push("..");
                }
            }
            other => segments.push(other),
        }
    }
    let joined = segments.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

fn session_path(session: &SessionId) -> String {
    format!("{SESSION_PATH}/{session}")
}

fn encode<T: Serialize>(value: &T, what: &str) -> Result<String, HostError> {
    serde_json::to_string(value)
        .map_err(|err| HostError::protocol(format!("could not encode the {what} request: {err}")))
}

fn decode(bytes: &[u8]) -> Result<Value, HostError> {
    serde_json::from_slice(bytes)
        .map_err(|err| HostError::protocol(format!("response is not JSON: {err}")))
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T, HostError> {
    serde_json::from_slice(bytes)
        .map_err(|err| HostError::protocol(format!("{what} payload: {err}")))
}

fn parse_data<T: serde::de::DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T, HostError> {
    let value = decode(bytes)?;
    serde_json::from_value(envelope_data(value)?)
        .map_err(|err| HostError::protocol(format!("{what} payload: {err}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::sse::EventKind;
    use crate::testing::{FakeServer, Reply};
    use crate::transport::MAX_RESPONSE_BYTES;
    use crate::types::{Delivery, ExecutionOutcome, PermissionRule, ReportedCost, TokenUsage};

    const INFO: &str = r#"{"version":"2.5.0","pid":7,"capabilities":{"persistentPty":true}}"#;

    fn info_reply() -> Reply {
        Reply::json(INFO)
    }

    fn session() -> SessionId {
        SessionId::parse("ses_0123456789abcdef").expect("valid session id")
    }

    fn host(server: &FakeServer) -> OpenCodeHost {
        OpenCodeHost::connect(server.base_url(), "pw").expect("connected")
    }

    #[test]
    fn connect_maps_401_to_auth_without_leaking_the_password() {
        let server = FakeServer::start(vec![Reply::status(401, r#"{"_tag":"UnauthorizedError"}"#)]);
        let password = "correct-horse-battery-staple";
        let error = OpenCodeHost::connect(server.base_url(), password).unwrap_err();
        assert!(matches!(error, HostError::Auth), "{error:?}");
        let rendered = format!("{error}|{error:?}");
        assert!(!rendered.contains(password), "{rendered}");
        let request = server.request(0);
        assert_eq!(request.method(), "GET");
        assert_eq!(request.path(), "/api/info");
        assert!(
            request
                .header("authorization")
                .is_some_and(|value| value.starts_with("Basic "))
        );
    }

    #[test]
    fn connect_reads_the_info_payload() {
        let server = FakeServer::start(vec![Reply::json(
            r#"{"version":"2.5.0","pid":7,"hostname":"box","urls":["http://127.0.0.1:4777"],
                "paths":{"state":"/s"},"capabilities":{"persistentPty":true},"futureField":1}"#,
        )]);
        let host = host(&server);
        assert_eq!(host.info().version, "2.5.0");
        assert_eq!(host.info().pid, Some(7));
        assert_eq!(host.info().hostname.as_deref(), Some("box"));
        assert_eq!(host.info().capabilities["persistentPty"], json!(true));
        assert_eq!(
            host.info().urls.as_ref().unwrap()[0],
            "http://127.0.0.1:4777"
        );
        assert_eq!(host.info().paths.as_ref().unwrap()["state"], "/s");
        assert_eq!(host.base_url(), server.base_url());
    }

    #[test]
    fn a_response_without_the_expected_shape_is_a_protocol_error() {
        let server = FakeServer::start(vec![Reply::json("{}")]);
        let error = OpenCodeHost::connect(server.base_url(), "pw").unwrap_err();
        assert!(matches!(error, HostError::Protocol { .. }), "{error:?}");
    }

    #[test]
    fn create_session_sends_a_ses_id_and_is_idempotent() {
        let reply = |outcome: &str| {
            json!({
                "data": {
                    "id": session().as_str(),
                    "model": {"id": "deepseek-v4.1-flash", "providerID": "opencode-go"},
                    "cost": 0,
                    "tokens": {"input": 1, "output": 2, "reasoning": 3, "cache": {"read": 4, "write": 5}},
                    "outcome": outcome,
                    "projectID": "prj_1",
                    "location": {"directory": "/w"},
                    "time": {"created": 1, "updated": 2, "busy": 3, "idle": 4}
                }
            })
            .to_string()
        };
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json(&reply("succeeded")),
            Reply::json(&reply("succeeded")),
        ]);
        let host = host(&server);
        let spec = SessionSpec::new(
            session(),
            "/w",
            ModelRef::new("opencode-go", "deepseek-v4.1-flash"),
            vec![PermissionRule::allow_all()],
        );
        let first = host.create_session(&spec).unwrap();
        let second = host.create_session(&spec).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.id, session().as_str());
        assert!(first.id.starts_with("ses"));

        let request = server.request(1);
        assert_eq!(request.method(), "POST");
        assert_eq!(request.path(), "/api/session");
        let body = request.json();
        assert_eq!(body["id"], session().as_str());
        assert!(body["id"].as_str().unwrap().starts_with("ses_"));
        assert_eq!(body["model"]["providerID"], "opencode-go");
        assert_eq!(body["location"]["directory"], "/w");
        assert_eq!(body["permissions"][0]["effect"], "allow");
    }

    #[test]
    fn create_session_rejects_a_session_it_did_not_ask_for() {
        let body = json!({
            "data": {"id": "ses_someoneelse", "location": {"directory": "/w"}}
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let spec = SessionSpec::new(
            session(),
            "/w",
            ModelRef::new("opencode-go", "m"),
            vec![PermissionRule::allow_all()],
        );
        let error = host.create_session(&spec).unwrap_err();
        assert!(matches!(error, HostError::Protocol { .. }), "{error:?}");
        assert!(
            error.to_string().contains("ses_someoneelse"),
            "the mismatch should be diagnosable: {error}"
        );
    }

    #[test]
    fn create_session_rejects_a_session_outside_the_requested_directory() {
        let body = json!({
            "data": {"id": session().as_str(), "location": {"directory": "/elsewhere"}}
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let spec = SessionSpec::new(
            session(),
            "/w",
            ModelRef::new("opencode-go", "m"),
            vec![PermissionRule::allow_all()],
        );
        let error = host.create_session(&spec).unwrap_err();
        assert!(matches!(error, HostError::Protocol { .. }), "{error:?}");
    }

    #[test]
    fn create_session_accepts_a_normalized_echo_of_the_directory() {
        let body = json!({
            "data": {"id": session().as_str(), "location": {"directory": "/w//work/."}}
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let spec = SessionSpec::new(
            session(),
            "/w/work/",
            ModelRef::new("opencode-go", "m"),
            vec![PermissionRule::allow_all()],
        );
        let state = host.create_session(&spec).unwrap();
        assert_eq!(state.directory.as_deref(), Some("/w//work/."));
    }

    #[test]
    fn paths_are_normalized_for_the_directory_check() {
        for (requested, returned) in [
            ("/w/work/", "/w/work"),
            ("/w/work", "/w//work/."),
            ("/", "/"),
            ("/a/../b", "/b"),
            ("../w", "../w"),
            ("", ""),
        ] {
            assert_eq!(normalize_path(requested), normalize_path(returned));
        }
        assert_ne!(normalize_path("/w"), normalize_path("/w/x"));
        assert_ne!(normalize_path("/W"), normalize_path("/w"));
    }

    #[test]
    fn prompt_sends_no_model_field_and_a_rejected_shape_is_a_status_error() {
        let admission = json!({
            "data": {
                "id": "in_1",
                "sessionID": session().as_str(),
                "admittedSeq": 11,
                "prompt": {"text": "say hello"},
                "delivery": "queue",
                "timeCreated": 1,
                "promotedSeq": 12
            }
        })
        .to_string();
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json(&admission),
            Reply::status(
                400,
                r#"{"_tag":"InvalidRequestError","kind":"Payload","message":"Unexpected field"}"#,
            ),
        ]);
        let host = host(&server);
        let mut prompt = Prompt::text("say hello");
        prompt.delivery = Some(Delivery::Queue);
        prompt.resume = Some(false);
        prompt.id = Some("prm_1".to_owned());
        prompt.metadata = Some(json!({"attempt": 3}));
        let admitted = host.prompt(&session(), &prompt).unwrap();
        assert_eq!(admitted.id, "in_1");
        assert_eq!(admitted.session_id.as_deref(), Some(session().as_str()));
        assert_eq!(admitted.seq, Some(11));

        let request = server.request(1);
        assert_eq!(request.path(), format!("/api/session/{}/prompt", session()));
        let body = request.json();
        let mut keys: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["delivery", "id", "metadata", "resume", "text"]);
        assert!(
            body.get("model").is_none(),
            "the prompt schema has no model field"
        );

        let error = host
            .prompt(&session(), &Prompt::text("second"))
            .unwrap_err();
        let rendered = error.to_string();
        match error {
            HostError::Status { status } => assert_eq!(status, 400),
            other => panic!("expected a status error, got {other:?}"),
        }
        assert!(
            !rendered.contains("InvalidRequestError"),
            "server text must not be echoed: {rendered}"
        );
    }

    #[test]
    fn interrupt_distinguishes_stopped_from_already_idle() {
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json(r#"{"interrupted":true}"#),
            Reply::json(r#"{"interrupted":false}"#),
        ]);
        let host = host(&server);
        let ack = host.interrupt(&session()).unwrap();
        assert!(ack.confirmed());
        assert!(!ack.needs_reconciliation());
        let idle = host.interrupt(&session()).unwrap();
        assert!(!idle.confirmed());
        assert!(idle.needs_reconciliation());

        let request = server.request(1);
        assert_eq!(request.method(), "POST");
        assert_eq!(
            request.path(),
            format!("/api/session/{}/interrupt", session())
        );
        assert!(request.body.is_empty());
    }

    #[test]
    fn state_exposes_the_interrupted_outcome_and_real_tokens() {
        let body = json!({
            "data": {
                "id": session().as_str(),
                "model": {"id": "deepseek-v4.1-flash", "providerID": "opencode-go", "variant": "fast"},
                "cost": 0,
                "tokens": {"input": 120, "output": 40, "reasoning": 10, "cache": {"read": 5, "write": 6}},
                "outcome": "interrupted",
                "projectID": "prj_1",
                "location": {"directory": "/w"},
                "time": {"created": 1, "updated": 2, "busy": 3, "idle": 4},
                "futureField": {"nested": true}
            }
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let state = host.state(&session()).unwrap();
        assert_eq!(state.id, session().as_str());
        assert_eq!(
            state.outcome,
            Some(ExecutionOutcome::Interrupted),
            "the host's outcome is the reconciliation truth"
        );
        assert!(state.is_idle());
        assert_eq!(state.directory.as_deref(), Some("/w"));
        assert_eq!(
            state.model.as_ref().map(|model| model.provider_id.as_str()),
            Some("opencode-go")
        );
        assert_eq!(
            state.tokens,
            Some(TokenUsage {
                input: 120,
                output: 40,
                reasoning: 10,
                cache_read: 5,
                cache_write: 6,
            })
        );
        assert_eq!(state.tokens.map(|tokens| tokens.total()), Some(170));
    }

    #[test]
    fn a_stale_idle_stamp_does_not_settle_the_session() {
        let body = json!({
            "data": {
                "id": session().as_str(),
                "outcome": "succeeded",
                "time": {"created": 1, "updated": 30, "idle": 10, "busy": 20}
            }
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let state = host.state(&session()).unwrap();
        assert!(!state.is_idle(), "busy is newer than idle");
        assert_eq!(
            state.terminal_outcome(),
            None,
            "an outcome without confirmed idleness must not settle the session"
        );
        assert_eq!(state.outcome, Some(ExecutionOutcome::Succeeded));
    }

    #[test]
    fn a_confirmed_idle_session_settles() {
        let body = json!({
            "data": {
                "id": session().as_str(),
                "outcome": "succeeded",
                "time": {"created": 1, "updated": 30, "busy": 20, "idle": 30}
            }
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let state = host.state(&session()).unwrap();
        assert!(state.is_idle());
        assert_eq!(state.terminal_outcome(), Some(&ExecutionOutcome::Succeeded));
    }

    #[test]
    fn advisory_cost_is_never_presented_as_actual_spend() {
        let with_zero_cost = json!({
            "data": {"id": session().as_str(), "cost": 0, "outcome": "succeeded"}
        })
        .to_string();
        let without_cost = json!({
            "data": {"id": session().as_str(), "outcome": "succeeded"}
        })
        .to_string();
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json(&with_zero_cost),
            Reply::json(&without_cost),
        ]);
        let host = host(&server);
        let state = host.state(&session()).unwrap();
        assert_eq!(state.cost, ReportedCost::Advisory { amount: 0.0 });
        assert_eq!(state.cost.advisory_amount(), Some(0.0));
        assert!(
            state.cost.is_reported_zero(),
            "a reported zero is an advisory figure, not evidence of zero spend"
        );
        let unstated = host.state(&session()).unwrap();
        assert_eq!(unstated.cost, ReportedCost::Unavailable);
        assert_eq!(unstated.cost.advisory_amount(), None);
        assert_eq!(
            unstated.tokens, None,
            "absent tokens stay unknown, not zero"
        );
    }

    #[test]
    fn a_failing_response_body_is_not_read_or_echoed() {
        // A 500 that claims an enormous body: the client must not read it to
        // build a message.
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::status(500, "server exploded: secret detail")
                .declared_length(MAX_RESPONSE_BYTES * 2),
        ]);
        let host = host(&server);
        let error = host.state(&session()).unwrap_err();
        let rendered = error.to_string();
        assert!(
            matches!(&error, HostError::Status { status: 500 }),
            "{error:?}"
        );
        assert!(!rendered.contains("secret detail"), "{rendered}");
    }

    #[test]
    fn messages_are_bounded_by_the_requested_limit() {
        let body = json!({
            "data": [
                {"id": "msg_1", "type": "assistant", "sessionID": session().as_str(), "content": []},
                {"id": "msg_2", "type": "idle", "sessionID": session().as_str(), "outcome": "interrupted"}
            ]
        })
        .to_string();
        let server = FakeServer::start(vec![info_reply(), Reply::json(&body)]);
        let host = host(&server);
        let messages = host.messages(&session(), 5).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].kind, "assistant");
        assert_eq!(messages[1].kind, "idle");
        assert_eq!(messages[1].outcome(), Some(ExecutionOutcome::Interrupted));
        assert_eq!(
            server.request(1).path(),
            format!("/api/session/{}/message?limit=5", session())
        );
    }

    #[test]
    fn permission_decisions_are_agent_and_resource_specific_and_never_approve_ask() {
        use crate::types::PermissionEffect::{Allow, Ask, Deny};
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json(r#"{"data":{"id":"opaque_a","effect":"allow"}}"#),
            Reply::json(r#"{"data":{"id":"per_b","effect":"deny"}}"#),
            Reply::json(r#"{"data":{"id":"per_c","effect":"ask"}}"#),
            Reply::json(r#"{"data":{"id":"per_d","effect":"maybe"}}"#),
            Reply::json(r#"{"data":{"effect":"allow"}}"#),
            Reply::json(r#"{"data":{"id":" ","effect":"allow"}}"#),
        ]);
        let host = host(&server);
        let check =
            |resources: &[&str]| host.evaluate_permission(&session(), "build", "edit", resources);
        assert!(matches!(check(&[]), Err(HostError::InvalidInput(_))));
        assert!(matches!(check(&[" "]), Err(HostError::InvalidInput(_))));
        assert_eq!(check(&["src/a"]).unwrap(), Allow);
        assert_eq!(check(&["src/a", "src/b"]).unwrap(), Deny);
        assert_eq!(check(&["src/c"]).unwrap(), Ask);
        assert!(matches!(check(&["src/d"]), Err(HostError::Protocol { .. })));
        assert!(matches!(check(&["src/e"]), Err(HostError::Protocol { .. })));
        assert!(matches!(check(&["src/f"]), Err(HostError::Protocol { .. })));
        let request = server.request(2);
        assert_eq!(request.method(), "POST");
        assert_eq!(
            request.path(),
            format!("/api/session/{}/permission", session())
        );
        assert_eq!(
            request.json(),
            json!({
                "agent":"build","action":"edit","resources":["src/a","src/b"]
            })
        );
    }

    #[test]
    fn set_model_posts_the_reference_and_tolerates_an_unprobed_response() {
        let server = FakeServer::start(vec![info_reply(), Reply::json("")]);
        let host = host(&server);
        host.set_model(&session(), &ModelRef::new("opencode-go", "other-model"))
            .unwrap();
        let request = server.request(1);
        assert_eq!(request.method(), "POST");
        assert_eq!(request.path(), format!("/api/session/{}/model", session()));
        let body = request.json();
        assert_eq!(body["model"]["providerID"], "opencode-go");
        assert_eq!(body["model"]["id"], "other-model");
    }

    #[test]
    fn the_event_stream_filters_deduplicates_and_reaches_terminal_state() {
        let foreign = json!({
            "id": "evt_foreign",
            "type": "session.execution.failed",
            "data": {"sessionID": "ses_other"}
        });
        let started = json!({
            "id": "evt_started",
            "type": "session.execution.started",
            "data": {"sessionID": session().as_str()},
            "durable": {"aggregateID": session().as_str(), "seq": 1, "version": 1}
        });
        let succeeded = json!({
            "id": "evt_succeeded",
            "type": "session.execution.succeeded",
            "data": {"sessionID": session().as_str()},
            "durable": {"aggregateID": session().as_str(), "seq": 2, "version": 1}
        });
        let body = format!(
            "data: {foreign}\n\ndata: {started}\n\ndata: {succeeded}\n\ndata: {succeeded}\n\n"
        );
        let server = FakeServer::start(vec![info_reply(), Reply::sse(&body)]);
        let host = host(&server);
        let events: Vec<_> = host
            .stream(&session())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(events.len(), 2, "the duplicate id must collapse");
        assert_eq!(events[0].kind, EventKind::ExecutionStarted);
        assert_eq!(events[1].outcome(), Some(ExecutionOutcome::Succeeded));
        assert_eq!(events[1].seq, Some(2));

        let request = server.request(1);
        assert_eq!(request.path(), "/api/event");
        assert_eq!(request.header("accept"), Some("text/event-stream"));
    }

    #[test]
    fn the_stream_requires_an_event_stream_content_type() {
        // Probe §5: a wrong path answers 200 with the web UI, not SSE.
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json("<html>web ui</html>").with_content_type("text/html"),
        ]);
        let host = host(&server);
        let error = match host.stream(&session()) {
            Ok(_) => panic!("a 200 text/html answer must not be accepted"),
            Err(error) => error,
        };
        assert!(matches!(error, HostError::Protocol { .. }), "{error:?}");
        assert!(error.to_string().contains("text/event-stream"));
    }

    #[test]
    fn the_stream_accepts_sse_with_parameters_and_any_case() {
        let event = json!({
            "id": "evt_1",
            "type": "session.execution.succeeded",
            "data": {"sessionID": session().as_str()}
        });
        let body = format!("data: {event}\n\n");
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::sse(&body).with_content_type("Text/Event-Stream; charset=utf-8"),
        ]);
        let host = host(&server);
        let events: Vec<_> = host
            .stream(&session())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].outcome(), Some(ExecutionOutcome::Succeeded));
    }

    #[test]
    fn an_oversized_response_body_is_refused() {
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::json(r#"{"data":{"id":"ses_0123456789abcdef"}}"#)
                .declared_length(MAX_RESPONSE_BYTES + 1),
        ]);
        let host = host(&server);
        let error = host.state(&session()).unwrap_err();
        assert!(
            matches!(
                error,
                HostError::Oversized {
                    what: "response body",
                    limit: MAX_RESPONSE_BYTES
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn delete_session_reports_absence_as_a_status_error() {
        let server = FakeServer::start(vec![
            info_reply(),
            Reply::no_content(),
            Reply::status(404, r#"{"_tag":"SessionNotFoundError"}"#),
        ]);
        let host = host(&server);
        host.delete_session(&session()).unwrap();

        let request = server.request(1);
        assert_eq!(request.method(), "DELETE");
        assert_eq!(request.path(), format!("/api/session/{}", session()));

        let error = host.delete_session(&session()).unwrap_err();
        assert!(
            matches!(&error, HostError::Status { status: 404 }),
            "{error:?}"
        );
        assert!(!error.to_string().contains("SessionNotFoundError"));
    }

    #[test]
    fn debug_output_never_contains_the_password_or_the_opt_in() {
        let server = FakeServer::start(vec![info_reply()]);
        let host = OpenCodeHost::connect_with(
            server.base_url(),
            "super-secret-value",
            ConnectOptions::new().allow_non_loopback(),
        )
        .unwrap();
        let rendered = format!("{host:?}");
        assert!(!rendered.contains("super-secret-value"), "{rendered}");
        assert!(!rendered.contains("allow_non_loopback"), "{rendered}");
        assert!(rendered.contains("OpenCodeHost"));
        assert!(rendered.contains(server.base_url()));
        assert_eq!(host.base_url(), server.base_url());
    }

    #[test]
    fn a_non_loopback_host_is_refused_before_any_request() {
        let error = OpenCodeHost::connect("http://192.168.1.10:4777", "pw").unwrap_err();
        assert!(matches!(error, HostError::InvalidInput(_)), "{error:?}");
        assert!(error.to_string().contains("allow_non_loopback"), "{error}");
    }
}
