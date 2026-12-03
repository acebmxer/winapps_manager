//! Talks to the guest service inside Windows (see `guest-service/`): plain
//! HTTP on 127.0.0.1, every request carrying the machine's token.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const TIMEOUT: Duration = Duration::from_secs(4);

/// How busy the Windows machine is (the guest service's `/metrics`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub cpu_percent: f64,
    pub cpu_mhz: u32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub disk_used_gb: f64,
    pub disk_total_gb: f64,
}

/// Which Windows this is (the guest service's `/windows`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowsInfo {
    pub product: String,
    pub version: String,
    pub build: String,
}

/// `GET path` on the guest service; returns the status code and the body.
pub fn get(port: u16, token: &str, path: &str) -> Result<(u16, String), String> {
    let (status, body) = request("GET", port, token, path, "", TIMEOUT)?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// `GET path` and read the answer as JSON. A 404 (a guest service from before
/// that route existed) is `Ok(None)`.
pub fn json<T: serde::de::DeserializeOwned>(port: u16, token: &str, path: &str) -> Result<Option<T>, String> {
    json_within(port, token, path, TIMEOUT)
}

/// Like `json`, for an answer that takes a while to make (the list of apps).
pub fn json_within<T: serde::de::DeserializeOwned>(port: u16, token: &str, path: &str, timeout: Duration) -> Result<Option<T>, String> {
    let (status, body) = request("GET", port, token, path, "", timeout)?;
    let text = String::from_utf8_lossy(&body);
    match status {
        200 => serde_json::from_str(&text).map(Some).map_err(|e| format!("The guest service sent something unexpected for {path}: {e}")),
        404 => Ok(None),
        401 => Err("The guest service does not accept this machine's token".to_string()),
        code => Err(format!("The guest service answered {code} for {path}: {}", text.trim())),
    }
}

/// `GET path` for something that is not text (a picture). `Ok(None)` when the
/// guest service has none (404).
pub fn bytes(port: u16, token: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
    match request("GET", port, token, path, "", TIMEOUT)? {
        (200, body) => Ok(Some(body)),
        (404, _) => Ok(None),
        (401, _) => Err("The guest service does not accept this machine's token".to_string()),
        (code, body) => Err(format!("The guest service answered {code} for {path}: {}", String::from_utf8_lossy(&body).trim())),
    }
}

/// `POST path` with a JSON body; true when the guest service accepted it.
pub fn post(port: u16, token: &str, path: &str, body: &str) -> Result<bool, String> {
    let (status, reply) = request("POST", port, token, path, body, TIMEOUT)?;
    match status {
        200 => Ok(true),
        404 | 405 => Ok(false),
        401 => Err("The guest service does not accept this machine's token".to_string()),
        code => Err(format!("The guest service answered {code} for {path}: {}", String::from_utf8_lossy(&reply).trim())),
    }
}

fn request(method: &str, port: u16, token: &str, path: &str, body: &str, timeout: Duration) -> Result<(u16, Vec<u8>), String> {
    request_with(method, port, token, path, "application/json", &[], body.as_bytes(), timeout)
}

/// `POST path` with a body that is not JSON (a program to install), plus extra
/// headers. Returns the status and the answer's text.
pub fn post_bytes(
    port: u16,
    token: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, String), String> {
    let (status, reply) = request_with("POST", port, token, path, "application/octet-stream", headers, body, timeout)?;
    Ok((status, String::from_utf8_lossy(&reply).into_owned()))
}

#[allow(clippy::too_many_arguments)]
fn request_with(
    method: &str,
    port: u16,
    token: &str,
    path: &str,
    content_type: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<(u16, Vec<u8>), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| format!("The guest service is not reachable: {e}"))?;
    stream.set_read_timeout(Some(timeout)).and_then(|_| stream.set_write_timeout(Some(timeout))).map_err(|e| e.to_string())?;
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\n{extra}Content-Length: {}\r\nConnection: close\r\nAccept: */*\r\n\r\n", body.len());
    // One write: the request leaves in one piece, as it always did.
    let mut message = head.into_bytes();
    message.extend_from_slice(body);
    stream.write_all(&message).map_err(|e| format!("The guest service did not take the request: {e}"))?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| format!("The guest service did not answer: {e}"))?;
    parse_response(&raw)
}

/// Splits an HTTP answer into its status and its body (undoing chunked
/// transfer, which a server uses for an answer of unknown length).
fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("The guest service sent something that is not HTTP")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let body = &raw[split + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("The guest service sent no status")?;
    let chunked = head.lines().skip(1).any(|l| l.to_ascii_lowercase().replace(' ', "").starts_with("transfer-encoding:chunked"));
    Ok((status, if chunked { dechunk(body)? } else { body.to_vec() }))
}

fn dechunk(mut rest: &[u8]) -> Result<Vec<u8>, String> {
    const BAD: &str = "The guest service sent a damaged answer";
    let mut out = Vec::new();
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n").ok_or(BAD)?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16).map_err(|_| BAD)?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size + 2 {
            return Err(BAD.to_string());
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

/// Whether the guest service is up and accepts the token.
pub fn healthy(port: u16, token: &str) -> bool {
    matches!(get(port, token, "/health"), Ok((200, body)) if body.contains("\"ok\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Answers one request with `reply`, and hands back what it was sent.
    fn serve_once(reply: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = conn.read(&mut buf).unwrap();
            conn.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn the_token_is_sent_as_a_bearer_header() {
        let (port, seen) = serve_once("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"status\":\"ok\"}\n");
        assert!(healthy(port, "tok123"));
        let request = seen.join().unwrap();
        assert!(request.starts_with("GET /health HTTP/1.1\r\n"));
        assert!(request.contains("Authorization: Bearer tok123\r\n"));
    }

    #[test]
    fn json_answers_are_read_and_old_guests_are_tolerated() {
        let (port, _s) = serve_once("HTTP/1.1 200 OK\r\n\r\n{\"product\":\"Windows 11 Pro\",\"version\":\"24H2\",\"build\":\"26100\"}");
        let info: Option<WindowsInfo> = json(port, "t", "/windows").unwrap();
        assert_eq!(info.unwrap().product, "Windows 11 Pro");
        let (port, _s) = serve_once("HTTP/1.1 404 Not Found\r\n\r\nnot found");
        assert_eq!(json::<WindowsInfo>(port, "t", "/windows").unwrap(), None);
        let (port, _s) = serve_once("HTTP/1.1 401 Unauthorized\r\n\r\n{}");
        assert!(json::<WindowsInfo>(port, "t", "/windows").unwrap_err().contains("token"));
        let (port, _s) = serve_once("HTTP/1.1 200 OK\r\n\r\nnot json");
        assert!(json::<WindowsInfo>(port, "t", "/windows").is_err());
    }

    #[test]
    fn metrics_are_read() {
        let body = "{\"cpu_percent\":65.6,\"cpu_mhz\":3686,\"ram_used_mb\":2507,\"ram_total_mb\":4091,\"disk_used_gb\":16.5,\"disk_total_gb\":39.0}";
        let reply: &'static str = Box::leak(format!("HTTP/1.1 200 OK\r\n\r\n{body}").into_boxed_str());
        let (port, _s) = serve_once(reply);
        let m: Metrics = json(port, "t", "/metrics").unwrap().unwrap();
        assert_eq!((m.cpu_mhz, m.ram_total_mb), (3686, 4091));
    }

    #[test]
    fn posts_say_whether_the_guest_took_them() {
        let (port, seen) = serve_once("HTTP/1.1 200 OK\r\n\r\n{\"synced\":true}");
        assert_eq!(post(port, "tok", "/time/sync", "{\"unix\": 1796267972}"), Ok(true));
        let request = seen.join().unwrap();
        assert!(request.starts_with("POST /time/sync HTTP/1.1\r\n") && request.contains("Authorization: Bearer tok\r\n"));
        assert!(request.contains("Content-Length: 20\r\n") && request.ends_with("{\"unix\": 1796267972}"), "{request}");
        let (port, _s) = serve_once("HTTP/1.1 404 Not Found\r\n\r\n");
        assert_eq!(post(port, "t", "/time/sync", "{}"), Ok(false));
        let (port, _s) = serve_once("HTTP/1.1 500 Internal Server Error\r\n\r\n{\"error\":\"no time service\"}");
        assert!(post(port, "t", "/time/sync", "{}").unwrap_err().contains("no time service"));
    }

    #[test]
    fn a_refused_token_is_not_healthy() {
        let (port, _seen) = serve_once("HTTP/1.1 401 Unauthorized\r\n\r\n{\"error\":\"unauthorized\"}\n");
        assert!(!healthy(port, "wrong"));
    }

    #[test]
    fn nothing_listening_is_not_healthy() {
        let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        assert!(!healthy(port, "x"));
        assert!(get(port, "x", "/health").unwrap_err().contains("not reachable"));
    }

    #[test]
    fn odd_answers_are_errors() {
        assert!(parse_response(b"garbage").is_err());
        assert!(parse_response(b"HTTP/1.1 abc\r\n\r\n").is_err());
        assert_eq!(parse_response(b"HTTP/1.1 404 Not Found\r\n\r\nno").unwrap(), (404, b"no".to_vec()));
    }

    #[test]
    fn chunked_answers_are_put_back_together() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n7;ext=1\r\n, world\r\n0\r\n\r\n";
        assert_eq!(parse_response(raw).unwrap(), (200, b"hello, world".to_vec()));
        assert!(parse_response(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n").is_err());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\nshort\r\n").is_err());
    }

    #[test]
    fn pictures_come_back_as_they_are() {
        let png: &'static [u8] = b"\x89PNG\r\n\x1a\n\0\xff\xfe binary \r\n\r\n tail";
        let mut reply = b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n\r\n".to_vec();
        reply.extend_from_slice(png);
        let reply: &'static [u8] = Box::leak(reply.into_boxed_slice());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = conn.read(&mut buf).unwrap();
            conn.write_all(reply).unwrap();
        });
        assert_eq!(bytes(port, "t", "/icon?id=x").unwrap(), Some(png.to_vec()));
        let (port, _s) = serve_once("HTTP/1.1 404 Not Found\r\n\r\n{}");
        assert_eq!(bytes(port, "t", "/icon?id=x").unwrap(), None);
    }
}
