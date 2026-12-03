//! Talks to the guest service inside Windows (see `guest-service/`): plain
//! HTTP on 127.0.0.1, every request carrying the machine's token.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(4);

/// `GET path` on the guest service; returns the status code and the body.
pub fn get(port: u16, token: &str, path: &str) -> Result<(u16, String), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| format!("The guest service is not reachable: {e}"))?;
    stream.set_read_timeout(Some(TIMEOUT)).and_then(|_| stream.set_write_timeout(Some(TIMEOUT))).map_err(|e| e.to_string())?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nAccept: application/json\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(|e| format!("The guest service did not take the request: {e}"))?;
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
