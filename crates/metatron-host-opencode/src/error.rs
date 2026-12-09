//! Host client errors.
//!
//! No variant carries the server password. The credential only ever exists in
//! the pre-encoded `Authorization` request header; it is never placed in a URL,
//! a request body or a diagnostic string, so `Display` and `Debug` cannot leak
//! it.
//!
//! Non-success responses are not echoed either: their bodies are never read for
//! a diagnostic and no variant carries server text. The status code is the
//! actionable fact, and not reading the body bounds the work a failing host can
//! cause.

use std::{fmt, io};

/// Errors returned by [`crate::OpenCodeHost`].
#[derive(Debug)]
pub enum HostError {
    /// The host rejected the credentials (`401`/`403`).
    Auth,
    /// A non-success status that is not an authentication failure. The response
    /// body is deliberately not captured.
    Status {
        /// HTTP status code.
        status: u16,
    },
    /// The response was not the shape the verified contract describes.
    Protocol {
        /// What could not be understood.
        detail: String,
    },
    /// One SSE event frame was not valid JSON. The stream aborts; see
    /// [`crate::EventStream`].
    MalformedEvent {
        /// Decoder detail, including the byte offset. Never echo the frame.
        detail: String,
    },
    /// A response body, SSE line or SSE event exceeded its cap.
    Oversized {
        /// Which bound was crossed.
        what: &'static str,
        /// The cap in bytes.
        limit: usize,
    },
    /// A caller-supplied value is not valid for this host.
    InvalidInput(&'static str),
    /// Transport I/O failure.
    Io(io::Error),
    /// A configured timeout elapsed.
    Timeout,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth => f.write_str(
                "the host rejected the server password (HTTP 401); check OPENCODE_SERVER_PASSWORD",
            ),
            Self::Status { status } => write!(f, "the host returned HTTP {status}"),
            Self::Protocol { detail } => write!(f, "unexpected host response: {detail}"),
            Self::MalformedEvent { detail } => write!(f, "malformed event frame: {detail}"),
            Self::Oversized { what, limit } => {
                write!(f, "{what} exceeds the {limit}-byte limit")
            }
            Self::InvalidInput(message) => f.write_str(message),
            Self::Io(err) => write!(f, "host transport I/O error: {err}"),
            Self::Timeout => f.write_str("the host did not answer within the timeout"),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for HostError {
    fn from(err: io::Error) -> Self {
        if err.kind() == io::ErrorKind::TimedOut {
            Self::Timeout
        } else {
            Self::Io(err)
        }
    }
}

impl HostError {
    pub(crate) fn protocol(detail: impl Into<String>) -> Self {
        Self::Protocol {
            detail: detail.into(),
        }
    }

    pub(crate) fn malformed(detail: impl Into<String>) -> Self {
        Self::MalformedEvent {
            detail: detail.into(),
        }
    }
}

/// Map a `ureq` transport failure onto the host error surface.
pub(crate) fn transport(err: ureq::Error) -> HostError {
    match err {
        ureq::Error::StatusCode(status) => HostError::Status { status },
        ureq::Error::Timeout(_) => HostError::Timeout,
        ureq::Error::Io(err) => HostError::from(err),
        ureq::Error::BodyExceedsLimit(limit) => HostError::Oversized {
            what: "response body",
            limit: usize::try_from(limit).unwrap_or(usize::MAX),
        },
        other => HostError::protocol(format!("http transport failure: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_the_setting_without_a_secret() {
        let rendered = HostError::Auth.to_string();
        assert!(rendered.contains("OPENCODE_SERVER_PASSWORD"));
        assert!(!rendered.contains("Basic "));
    }

    #[test]
    fn io_timeout_maps_to_timeout() {
        let err = HostError::from(io::Error::new(io::ErrorKind::TimedOut, "late"));
        assert!(matches!(err, HostError::Timeout));
        let err = HostError::from(io::Error::new(io::ErrorKind::BrokenPipe, "gone"));
        assert!(matches!(err, HostError::Io(_)));
    }
}
