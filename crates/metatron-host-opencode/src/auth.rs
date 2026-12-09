//! HTTP Basic credentials for `opencode serve`.
//!
//! Probe §5: `GET /api/info` without a header returns `401`, `Bearer` returns
//! `401`, and HTTP Basic with user `opencode` plus the server password returns
//! `200`. The password is either `OPENCODE_SERVER_PASSWORD` at launch or the
//! `server password <token>` line the CLI prints. The caller supplies it; this
//! module never reads the environment or the log itself.

use crate::error::HostError;

/// The fixed Basic auth user the host accepts.
pub(crate) const AUTH_USER: &str = "opencode";

/// Build the `Authorization` header value for `password`.
///
/// The result is the only place the password is materialised. Callers must not
/// log it.
pub(crate) fn basic_authorization(password: &str) -> Result<String, HostError> {
    validate(password)?;
    let mut plain = String::with_capacity(AUTH_USER.len() + 1 + password.len());
    plain.push_str(AUTH_USER);
    plain.push(':');
    plain.push_str(password);
    Ok(format!("Basic {}", base64(plain.as_bytes())))
}

fn validate(password: &str) -> Result<(), HostError> {
    if password.is_empty() {
        return Err(HostError::InvalidInput(
            "the server password must not be empty",
        ));
    }
    if password.chars().any(char::is_control) {
        return Err(HostError::InvalidInput(
            "the server password must not contain control characters",
        ));
    }
    Ok(())
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding (RFC 4648 §4).
///
/// Hand-rolled rather than added as a dependency: the only caller encodes one
/// short header value, and `ureq`'s build already dominates the tree.
fn base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[usize::from(b0 >> 2)] as char);
        out.push(ALPHABET[usize::from((b0 & 0b11) << 4 | b1 >> 4)] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[usize::from((b1 & 0b1111) << 2 | b2 >> 6)] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[usize::from(b2 & 0b11_1111)] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 4648 §10 test vectors.
    #[test]
    fn base64_matches_rfc_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn header_uses_the_fixed_user() {
        let header = basic_authorization("s3cret").unwrap();
        assert_eq!(header, "Basic b3BlbmNvZGU6czNjcmV0");
    }

    #[test]
    fn rejects_empty_and_control_characters() {
        assert!(matches!(
            basic_authorization(""),
            Err(HostError::InvalidInput(_))
        ));
        assert!(matches!(
            basic_authorization("pa\r\nss"),
            Err(HostError::InvalidInput(_))
        ));
        assert!(matches!(
            basic_authorization("pa\0ss"),
            Err(HostError::InvalidInput(_))
        ));
    }
}
