//! HTTP plumbing: one authenticated, bounded request path.
//!
//! Choices here that are not obvious:
//!
//! * `http_status_as_error(false)` so `401` can be mapped to
//!   [`HostError::Auth`] instead of a generic transport error.
//! * Redirects are disabled: the host API has no legitimate redirect, and a
//!   redirect is the one way the credential-bearing `Authorization` header could
//!   be replayed somewhere it does not belong.
//! * The event stream uses its own agent with no total timeout, because a
//!   stream that is open for minutes is healthy. Only connect and
//!   response-header timeouts apply; there is no per-read deadline, so the
//!   caller owns cancellation (see [`crate::OpenCodeHost::stream`]).
//! * TLS is not built in; base URLs must be `http://`. Because the credential is
//!   cleartext Basic auth, the authority must be loopback unless the caller
//!   explicitly opts out through [`ConnectOptions::allow_non_loopback`].

use std::io::Read;
use std::net::IpAddr;
use std::time::Duration;

use ureq::http::Response;
use ureq::{Agent, Body};

use crate::auth;
use crate::error::{HostError, transport};

/// Cap on a JSON response body, in bytes.
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Connection policy for [`crate::OpenCodeHost::connect_with`].
///
/// The default is loopback-only. The password travels as cleartext HTTP Basic,
/// so an authority that is not `127.0.0.0/8`, `::1` or `localhost` means the
/// credential is readable by everything on that network path.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConnectOptions {
    allow_non_loopback: bool,
}

impl ConnectOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opt in to sending the cleartext credential to a non-loopback authority.
    ///
    /// Only use this on a network path you control and trust (for example a
    /// local container bridge). It does not add TLS; the password stays
    /// readable on the wire.
    pub fn allow_non_loopback(mut self) -> Self {
        self.allow_non_loopback = true;
        self
    }

    pub fn permits_non_loopback(&self) -> bool {
        self.allow_non_loopback
    }
}

pub(crate) struct Transport {
    base: String,
    authorization: String,
    agent: Agent,
    stream_agent: Agent,
}

impl Transport {
    pub(crate) fn connect(
        base_url: &str,
        password: &str,
        options: ConnectOptions,
    ) -> Result<Self, HostError> {
        Ok(Self {
            base: normalize_base(base_url, options)?,
            authorization: auth::basic_authorization(password)?,
            agent: request_agent(),
            stream_agent: stream_agent(),
        })
    }

    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    pub(crate) fn get(&self, path: &str) -> Result<Vec<u8>, HostError> {
        let response = self
            .agent
            .get(self.url(path))
            .header("Authorization", self.authorization.as_str())
            .header("Accept", "application/json")
            .call()
            .map_err(transport)?;
        finish(response)
    }

    /// `body` is the already-serialized JSON payload, if the endpoint takes one.
    pub(crate) fn post(&self, path: &str, body: Option<&str>) -> Result<Vec<u8>, HostError> {
        let request = self
            .agent
            .post(self.url(path))
            .header("Authorization", self.authorization.as_str());
        let response = match body {
            Some(body) => request
                .header("Content-Type", "application/json")
                .send(body)
                .map_err(transport)?,
            None => request.send_empty().map_err(transport)?,
        };
        finish(response)
    }

    pub(crate) fn delete(&self, path: &str) -> Result<(), HostError> {
        let mut response = self
            .agent
            .delete(self.url(path))
            .header("Authorization", self.authorization.as_str())
            .call()
            .map_err(transport)?;
        check_status(&mut response)?;
        // A 2xx is accepted for what it is; the probe observed `204 No Content`.
        // The body, if any, is not read: delete has nothing to return.
        Ok(())
    }

    /// Open the SSE stream.
    ///
    /// The reader is `Send` so the caller can drive it on its own thread; it has
    /// no per-read deadline, so that thread is also the caller's escape hatch
    /// (see [`crate::OpenCodeHost::stream`]). Each frame is bounded as it is
    /// parsed by [`crate::MAX_EVENT_LINE_BYTES`] and
    /// [`crate::MAX_EVENT_BYTES`], which is the only bound that can apply to a
    /// stream of unknown length.
    pub(crate) fn open_stream(&self, path: &str) -> Result<Box<dyn Read + Send>, HostError> {
        let mut response = self
            .stream_agent
            .get(self.url(path))
            .header("Authorization", self.authorization.as_str())
            .header("Accept", "text/event-stream")
            .call()
            .map_err(transport)?;
        check_status(&mut response)?;
        if !is_event_stream(&response) {
            // Probe §5: a wrong path answers `200 text/html` — the web UI — so
            // a 200 alone does not prove the stream endpoint was reached.
            return Err(HostError::protocol(
                "the stream endpoint did not answer with `Content-Type: text/event-stream`",
            ));
        }
        Ok(Box::new(response.into_body().into_reader()))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

fn is_event_stream(response: &Response<Body>) -> bool {
    let Some(value) = response.headers().get("content-type") else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
    let media_type = value.split(';').next().unwrap_or_default().trim();
    media_type.eq_ignore_ascii_case("text/event-stream")
}

fn request_agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(REQUEST_TIMEOUT))
        .user_agent(concat!(
            "metatron-host-opencode/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .into()
}

fn stream_agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(REQUEST_TIMEOUT))
        .user_agent(concat!(
            "metatron-host-opencode/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .into()
}

fn finish(mut response: Response<Body>) -> Result<Vec<u8>, HostError> {
    check_status(&mut response)?;
    read_limited(&mut response)
}

fn check_status(response: &mut Response<Body>) -> Result<(), HostError> {
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(());
    }
    if matches!(status, 401 | 403) {
        return Err(HostError::Auth);
    }
    // The body is neither read nor rendered: the status is the actionable fact,
    // and a failing host must not be able to make the client ingest megabytes
    // to build a message.
    Err(HostError::Status { status })
}

fn read_limited(response: &mut Response<Body>) -> Result<Vec<u8>, HostError> {
    let limit = MAX_RESPONSE_BYTES as u64;
    if let Some(length) = response.body().content_length()
        && length > limit
    {
        // Refuse before allocating anything: `Content-Length` is a claim, so the
        // streaming cap still applies below.
        return Err(HostError::Oversized {
            what: "response body",
            limit: MAX_RESPONSE_BYTES,
        });
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|err| match err {
            ureq::Error::BodyExceedsLimit(_) => HostError::Oversized {
                what: "response body",
                limit: MAX_RESPONSE_BYTES,
            },
            other => transport(other),
        })
}

fn normalize_base(base_url: &str, options: ConnectOptions) -> Result<String, HostError> {
    let uri: ureq::http::Uri = base_url
        .parse()
        .map_err(|_| HostError::InvalidInput("the host base URL is not a valid URI"))?;
    if uri.scheme_str() != Some("http") {
        return Err(HostError::InvalidInput(
            "the host base URL must be http://; this client is built without TLS",
        ));
    }
    let Some(authority) = uri.authority() else {
        return Err(HostError::InvalidInput(
            "the host base URL must carry a host and port",
        ));
    };
    if authority.as_str().contains('@') {
        return Err(HostError::InvalidInput(
            "the host base URL must not carry userinfo; the credential is sent as a header",
        ));
    }
    if uri.query().is_some() || base_url.contains('#') {
        return Err(HostError::InvalidInput(
            "the host base URL must not carry a query or fragment",
        ));
    }
    if !is_loopback_host(authority.host()) && !options.permits_non_loopback() {
        return Err(HostError::InvalidInput(
            "the host authority is not loopback and the password is sent as cleartext; pass ConnectOptions::new().allow_non_loopback() to override",
        ));
    }
    Ok(base_url.trim_end_matches('/').to_owned())
}

/// `127.0.0.0/8`, `::1` and `localhost`, with optional IPv6 brackets.
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => address.is_loopback(),
        Ok(IpAddr::V6(address)) => address.is_loopback(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOPBACK: ConnectOptions = ConnectOptions {
        allow_non_loopback: false,
    };

    #[test]
    fn base_urls_are_normalized_and_restricted() {
        assert_eq!(
            normalize_base("http://127.0.0.1:4777/", LOOPBACK).unwrap(),
            "http://127.0.0.1:4777"
        );
        assert_eq!(
            normalize_base("http://127.0.0.1:4777", LOOPBACK).unwrap(),
            "http://127.0.0.1:4777"
        );
        assert_eq!(
            normalize_base(
                "http://host/prefix/",
                ConnectOptions::new().allow_non_loopback()
            )
            .unwrap(),
            "http://host/prefix"
        );
        for bad in [
            "https://127.0.0.1:4777",
            "127.0.0.1:4777",
            "http://",
            "http://host:4777/?x=1",
            "http://host:4777/#frag",
        ] {
            assert!(
                matches!(
                    normalize_base(bad, LOOPBACK),
                    Err(HostError::InvalidInput(_))
                ),
                "{bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn loopback_authorities_are_accepted_by_default() {
        for good in [
            "http://127.0.0.1:4777",
            "http://127.9.8.7:4777",
            "http://[::1]:4777",
            "http://localhost:4777",
            "http://LOCALHOST:4777",
        ] {
            assert!(
                normalize_base(good, LOOPBACK).is_ok(),
                "{good:?} should be accepted"
            );
        }
    }

    #[test]
    fn non_loopback_authorities_need_the_opt_in() {
        for lan in [
            "http://192.168.1.10:4777",
            "http://10.0.0.5:4777",
            "http://[fd00::1]:4777",
        ] {
            let refused = normalize_base(lan, LOOPBACK).unwrap_err();
            assert!(matches!(refused, HostError::InvalidInput(_)), "{lan:?}");
            assert!(refused.to_string().contains("allow_non_loopback"));
            assert!(
                normalize_base(lan, ConnectOptions::new().allow_non_loopback()).is_ok(),
                "{lan:?} should be accepted after opting in"
            );
        }
    }

    #[test]
    fn userinfo_in_the_authority_is_refused_even_when_opting_in() {
        for with_userinfo in ["http://u:p@127.0.0.1:4777", "http://u:p@192.168.1.10:4777"] {
            let error = normalize_base(with_userinfo, ConnectOptions::new().allow_non_loopback())
                .unwrap_err();
            assert!(matches!(error, HostError::InvalidInput(_)), "{error:?}");
            assert!(error.to_string().contains("userinfo"), "{error}");
        }
    }

    #[test]
    fn paths_append_to_the_base() {
        let transport =
            Transport::connect("http://127.0.0.1:1", "pw", ConnectOptions::new()).unwrap();
        assert_eq!(transport.url("/api/info"), "http://127.0.0.1:1/api/info");
        assert_eq!(transport.base(), "http://127.0.0.1:1");
    }

    #[test]
    fn the_default_policy_is_loopback_only() {
        assert!(!ConnectOptions::default().permits_non_loopback());
        assert!(
            ConnectOptions::new()
                .allow_non_loopback()
                .permits_non_loopback()
        );
    }
}
