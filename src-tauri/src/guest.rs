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
    request("GET", port, token, path)
}

/// `GET path` and read the answer as JSON. A 404 (a guest service from before
/// that route existed) is `Ok(None)`.
pub fn json<T: serde::de::DeserializeOwned>(port: u16, token: &str, path: &str) -> Result<Option<T>, String> {
    match get(port, token, path)? {
        (200, body) => {
            serde_json::from_str(&body).map(Some).map_err(|e| format!("The guest service sent something unexpected for {path}: {e}"))
        }
        (404, _) => Ok(None),
        (401, _) => Err("The guest service does not accept this machine's token".to_string()),
        (code, body) => Err(format!("The guest service answered {code} for {path}: {}", body.trim())),
    }
}

/// `POST path` with a JSON body; true when the guest service accepted it.
pub fn post(port: u16, token: &str, path: &str, body: &str) -> Result<bool, String> {
    match request_with_body("POST", port, token, path, body)? {
        (200, _) => Ok(true),
        (404 | 405, _) => Ok(false),
        (401, _) => Err("The guest service does not accept this machine's token".to_string()),
        (code, body) => Err(format!("The guest service answered {code} for {path}: {}", body.trim())),
    }
}

fn request(method: &str, port: u16, token: &str, path: &str) -> Result<(u16, String), String> {
    request_with_body(method, port, token, path, "")
}

fn request_with_body(method: &str, port: u16, token: &str, path: &str, body: &str) -> Result<(u16, String), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| format!("The guest service is not reachable: {e}"))?;
    stream.set_read_timeout(Some(TIMEOUT)).and_then(|_| stream.set_write_timeout(Some(TIMEOUT))).map_err(|e| e.to_string())?;
    let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nAccept: application/json\r\n\r\n{body}", body.len());
    stream.write_all(head.as_bytes()).map_err(|e| format!("The guest service did not take the request: {e}"))?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| format!("The guest service did not answer: {e}"))?;
    parse_response(&String::from_utf8_lossy(&raw))
}

fn parse_response(text: &str) -> Result<(u16, String), String> {
    let (head, body) = text.split_once("\r\n\r\n").ok_or("The guest service sent something that is not HTTP")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("The guest service sent no status")?;
    Ok((status, body.to_string()))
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
        assert!(parse_response("garbage").is_err());
        assert!(parse_response("HTTP/1.1 abc\r\n\r\n").is_err());
        assert_eq!(parse_response("HTTP/1.1 404 Not Found\r\n\r\nno").unwrap(), (404, "no".to_string()));
    }
}
