//! Streamable HTTP transport (single JSON responses, no server-initiated SSE stream).
//! Requests are forwarded through a channel to whoever owns the `Server` (UI thread or a loop),
//! so the agent always edits the same document the user sees.

use std::sync::mpsc;
use std::time::Duration;

pub struct HttpRequest {
    pub body: String,
    pub reply: mpsc::Sender<Option<String>>,
}

pub struct HttpServer {
    pub addr: String,
    pub requests: mpsc::Receiver<HttpRequest>,
}

fn is_loopback(addr: &str) -> bool {
    addr.starts_with("127.") || addr.starts_with("localhost:") || addr.starts_with("[::1]:")
}

/// Allowed browser origins: local pages only (protects against DNS rebinding).
fn origin_allowed(origin: &str) -> bool {
    ["http://localhost", "https://localhost", "http://127.0.0.1", "https://127.0.0.1"]
        .iter()
        .any(|o| origin == *o || origin.strip_prefix(o).is_some_and(|rest| rest.starts_with(':')))
}

/// Start listening on `addr` (e.g. "127.0.0.1:7431"). Binding to a non-loopback address
/// requires a bearer `token`. `wake` is called after each request is queued.
pub fn start(addr: &str, token: Option<String>, wake: impl Fn() + Send + 'static) -> Result<HttpServer, String> {
    if !is_loopback(addr) && token.is_none() {
        return Err("refusing to listen on a non-loopback address without an auth token".into());
    }
    let server = tiny_http::Server::http(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    let addr = server.server_addr().to_ip().map(|a| a.to_string()).unwrap_or_else(|| addr.to_string());
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("mcp-http".into())
        .spawn(move || {
            for mut req in server.incoming_requests() {
                let header = |name: &str| {
                    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_owned())
                };
                let respond = |req: tiny_http::Request, code: u16, body: String| {
                    let ct = tiny_http::Header::from_bytes("Content-Type", "application/json").expect("static header");
                    let _ = req.respond(tiny_http::Response::from_string(body).with_status_code(code).with_header(ct));
                };
                if let Some(o) = header("Origin").filter(|o| !origin_allowed(o)) {
                    respond(req, 403, format!(r#"{{"error":"origin {o} not allowed"}}"#));
                    continue;
                }
                if let Some(t) = &token
                    && header("Authorization").as_deref() != Some(&format!("Bearer {t}"))
                {
                    respond(req, 401, r#"{"error":"unauthorized"}"#.into());
                    continue;
                }
                if req.url().split('?').next() != Some("/mcp") {
                    respond(req, 404, r#"{"error":"not found, use /mcp"}"#.into());
                    continue;
                }
                if *req.method() != tiny_http::Method::Post {
                    respond(req, 405, r#"{"error":"only POST is supported"}"#.into());
                    continue;
                }
                let mut body = String::new();
                use std::io::Read;
                if req.as_reader().take(16 * 1024 * 1024).read_to_string(&mut body).is_err() {
                    respond(req, 400, r#"{"error":"body must be UTF-8 JSON"}"#.into());
                    continue;
                }
                let (rtx, rrx) = mpsc::channel();
                if tx.send(HttpRequest { body, reply: rtx }).is_err() {
                    return; // owner gone
                }
                wake();
                match rrx.recv_timeout(Duration::from_secs(120)) {
                    Ok(Some(resp)) => respond(req, 200, resp),
                    Ok(None) => respond(req, 202, String::new()),
                    Err(_) => respond(req, 503, r#"{"error":"application did not answer"}"#.into()),
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(HttpServer { addr, requests: rx })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_policy() {
        assert!(origin_allowed("http://localhost:3000"));
        assert!(origin_allowed("http://127.0.0.1"));
        assert!(!origin_allowed("http://localhost.evil.com"));
        assert!(!origin_allowed("https://example.com"));
        assert!(start("0.0.0.0:0", None, || {}).is_err());
    }
}
