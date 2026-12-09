//! A canned HTTP/1.1 server for tests.
//!
//! No external process and no real network: a loopback listener on port 0 that
//! serves scripted replies in order and records the requests it saw. Each reply
//! advertises `Connection: close`, so the client cannot silently reuse a socket
//! the scripted server has already closed.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// A request the fake host received.
#[derive(Clone)]
pub(crate) struct Captured {
    pub(crate) head: String,
    pub(crate) body: String,
}

/// `Debug` prints the request line, the body and only whether a credential was
/// present: the `Authorization` value must never be rendered, because a failing
/// assertion message would otherwise copy it into logs.
impl std::fmt::Debug for Captured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let authorization = self.header("authorization").map(|_| "<redacted>");
        f.debug_struct("Captured")
            .field("request_line", &self.request_line())
            .field("authorization", &authorization)
            .field("body", &self.body)
            .finish()
    }
}

impl Captured {
    pub(crate) fn request_line(&self) -> &str {
        self.head.lines().next().unwrap_or_default()
    }

    pub(crate) fn method(&self) -> &str {
        self.request_line().split(' ').next().unwrap_or_default()
    }

    pub(crate) fn path(&self) -> &str {
        self.request_line().split(' ').nth(1).unwrap_or_default()
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then_some(value.trim())
        })
    }

    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|err| panic!("request body is not JSON: {err}"))
    }
}

/// A scripted response.
pub(crate) struct Reply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    /// `None` means "no Content-Length": body ends when the connection closes.
    length: Option<usize>,
}

impl Reply {
    fn new(status: u16, content_type: &'static str, body: Vec<u8>, length: Option<usize>) -> Self {
        Self {
            status,
            content_type,
            body,
            length,
        }
    }

    pub(crate) fn json(body: &str) -> Self {
        let body = body.as_bytes().to_vec();
        let length = Some(body.len());
        Self::new(200, "application/json", body, length)
    }

    pub(crate) fn status(status: u16, body: &str) -> Self {
        let body = body.as_bytes().to_vec();
        let length = Some(body.len());
        Self::new(status, "application/json", body, length)
    }

    pub(crate) fn sse(body: &str) -> Self {
        Self::new(200, "text/event-stream", body.as_bytes().to_vec(), None)
    }

    /// `204 No Content`: no body, no `Content-Length`.
    pub(crate) fn no_content() -> Self {
        Self::new(204, "application/json", Vec::new(), None)
    }

    /// Claim a different `Content-Length` than the bytes actually written.
    pub(crate) fn declared_length(mut self, length: usize) -> Self {
        self.length = Some(length);
        self
    }

    pub(crate) fn with_content_type(mut self, content_type: &'static str) -> Self {
        self.content_type = content_type;
        self
    }
}

pub(crate) struct FakeServer {
    base: String,
    requests: Arc<Mutex<Vec<Captured>>>,
}

impl FakeServer {
    /// Start a server that answers the given replies, in order, one per
    /// connection.
    pub(crate) fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fake host");
        let address = listener.local_addr().expect("fake host address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            for reply in replies {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let Ok(request) = read_request(&mut stream) else {
                    continue;
                };
                recorded.lock().expect("recorded requests").push(request);
                write_reply(&mut stream, &reply);
            }
        });
        Self {
            base: format!("http://{address}"),
            requests,
        }
    }

    pub(crate) fn base_url(&self) -> &str {
        &self.base
    }

    pub(crate) fn requests(&self) -> Vec<Captured> {
        self.requests.lock().expect("recorded requests").clone()
    }

    pub(crate) fn request(&self, index: usize) -> Captured {
        self.requests()
            .get(index)
            .unwrap_or_else(|| panic!("no request at index {index}"))
            .clone()
    }
}

fn read_request(stream: &mut TcpStream) -> std::io::Result<Captured> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut header: Option<(usize, String)> = None;
    let mut needed = 0;
    loop {
        if header.is_none()
            && let Some(position) = find(&raw, b"\r\n\r\n")
        {
            let head = String::from_utf8_lossy(&raw[..position]).into_owned();
            needed = position + 4 + content_length(&head);
            header = Some((position, head));
        }
        if let Some((position, head)) = &header
            && raw.len() >= needed
        {
            let body = String::from_utf8_lossy(&raw[position + 4..needed]).into_owned();
            return Ok(Captured {
                head: head.clone(),
                body,
            });
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            let (position, head) = match header.take() {
                Some(header) => header,
                None => (raw.len(), String::from_utf8_lossy(&raw).into_owned()),
            };
            let body = String::from_utf8_lossy(&raw[position.min(raw.len())..]).into_owned();
            return Ok(Captured { head, body });
        }
        raw.extend_from_slice(&chunk[..read]);
        assert!(raw.len() <= 1 << 20, "request head is unexpectedly large");
    }
}

fn write_reply(stream: &mut TcpStream, reply: &Reply) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nConnection: close\r\n",
        reply.status,
        reason(reply.status),
        reply.content_type
    );
    if let Some(length) = reply.length {
        head.push_str(&format!("Content-Length: {length}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&reply.body);
    let _ = stream.flush();
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Status",
    }
}

fn content_length(head: &str) -> usize {
    head.lines()
        .skip(1)
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_debug_redacts_the_authorization_value() {
        let captured = Captured {
            head: "POST /api/session HTTP/1.1\r\nAuthorization: Basic c2VjcmV0OnB3\r\nContent-Length: 2"
                .to_owned(),
            body: "{}".to_owned(),
        };
        let rendered = format!("{captured:?}");
        assert!(!rendered.contains("Basic "), "{rendered}");
        assert!(!rendered.contains("c2VjcmV0"), "{rendered}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(rendered.contains("POST /api/session"), "{rendered}");
    }
}
