//! 管理 API。プロキシとは別のポートで待ち受ける。1 本の接続で受けるリクエストは 1 つ。

use crate::clock;
use crate::events::{EventLog, Page};
use crate::fleet::{Activate, Fleet, Rotate};
use crate::http::{Head, read_head, reason};
use crate::line::machine::{ActivateReply, RotateReply};
use crate::proxy::auth::same_secret;
use serde::Serialize;
use serde_json::{Value, json};
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

const BODY_LIMIT: usize = 1024;

pub struct Api {
    pub fleet: Arc<Fleet>,
    pub events: Arc<EventLog>,
    pub token: String,
    pub handshake: Duration,
    pub tls: Option<TlsAcceptor>,
}

impl Api {
    pub async fn handle(self: Arc<Self>, client: TcpStream) {
        let _ = match &self.tls {
            None => self.answer(client).await,
            Some(tls) => match clock::within(self.handshake, tls.accept(client)).await {
                Ok(Ok(client)) => self.answer(client).await,
                _ => return,
            },
        };
    }

    async fn answer(&self, mut io: impl AsyncRead + AsyncWrite + Unpin) -> io::Result<()> {
        let request = clock::within(self.handshake, async {
            let Some(head) = read_head(&mut io).await? else { return io::Result::Ok(None) };
            let length = head.header("content-length").map_or(Ok(0), str::parse).unwrap_or(usize::MAX);
            if length > BODY_LIMIT || head.header("transfer-encoding").is_some() {
                return Ok(Some((head, None)));
            }
            let mut body = head.rest.clone();
            let missing = length.saturating_sub(body.len());
            (&mut io).take(missing as u64).read_to_end(&mut body).await?;
            Ok(Some((head, Some(body))))
        });
        let Ok(request) = request.await else { return Ok(()) };
        let Some((head, body)) = request? else { return Ok(()) };

        let token = head.header("authorization").and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("");
        if !same_secret(&self.token, token) {
            return send(&mut io, 401, &error("unauthorized")).await;
        }
        let Some(body) = body else { return send(&mut io, 400, &error("bad_body")).await };

        let (path, query) = head.target.split_once('?').unwrap_or((&head.target, ""));
        if path == "/events" && head.method == "GET" {
            return self.events(&mut io, &head, query).await;
        }
        let (status, answer) = self.route(&head.method, path, &body).await;
        send(&mut io, status, &answer).await
    }

    async fn route(&self, method: &str, path: &str, body: &[u8]) -> (u16, Value) {
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (method, &parts[..]) {
            ("GET", ["lines"]) => (200, json!({ "lines": self.fleet.views() })),
            ("GET", ["lines", id]) => match self.fleet.line(id) {
                Some(line) => (200, json!(line.view())),
                None => unknown_line(),
            },
            ("POST", ["lines", id, "rotate"]) => match self.fleet.rotate(id).await {
                None => unknown_line(),
                Some(Rotate::Reply(RotateReply::Accepted(n))) => (202, json!({ "operation": n, "joined": false })),
                Some(Rotate::Reply(RotateReply::Joined(n))) => (202, json!({ "operation": n, "joined": true })),
                Some(Rotate::Reply(RotateReply::NotReady)) => (409, error("line_not_ready")),
                Some(Rotate::TooFewReady) => (409, error("too_few_ready")),
            },
            ("POST", ["lines", id, "activate"]) => match self.fleet.activate(id).await {
                None => unknown_line(),
                Some(Activate::Reply(ActivateReply::Accepted(n))) => (202, json!({ "operation": n, "joined": false })),
                Some(Activate::Reply(ActivateReply::Joined(n))) => (202, json!({ "operation": n, "joined": true })),
                Some(Activate::Reply(ActivateReply::Active)) => (200, json!({ "active": true })),
                Some(Activate::Reply(ActivateReply::NotReady)) => (409, error("line_not_ready")),
                Some(Activate::TooFewReady) => (409, error("too_few_ready")),
                Some(Activate::PhoneBusy) => (409, error("phone_busy")),
            },
            ("PUT", ["lines", id, "enabled"]) => match (self.fleet.line(id), serde_json::from_slice::<bool>(body)) {
                (None, _) => unknown_line(),
                (_, Err(_)) => (400, error("body_must_be_true_or_false")),
                (Some(line), Ok(enabled)) => {
                    line.set_enabled(enabled).await;
                    (200, json!(line.view()))
                }
            },
            (_, ["lines"] | ["lines", _] | ["lines", _, "rotate" | "activate" | "enabled"] | ["events"]) => (405, error("method_not_allowed")),
            _ => (404, error("not_found")),
        }
    }

    async fn events(&self, io: &mut (impl AsyncRead + AsyncWrite + Unpin), head: &Head, query: &str) -> io::Result<()> {
        let from = head.header("last-event-id").or_else(|| query.split('&').find_map(|p| p.strip_prefix("after=")));
        let mut after = match from.map(str::parse).transpose() {
            Ok(n) => n,
            Err(_) => return send(io, 400, &error("bad_event_id")).await,
        };
        if !head.header("accept").is_some_and(|a| a.contains("text/event-stream")) {
            return send(io, 200, &self.events.after(after)).await;
        }
        io.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n").await?;
        let mut changed = self.events.subscribe();
        loop {
            changed.borrow_and_update();
            let Page { truncated, events } = self.events.after(after);
            let mut out = String::new();
            if truncated {
                out.push_str("event: truncated\ndata: {}\n\n");
            }
            for e in &events {
                out.push_str(&format!("id: {}\ndata: {}\n\n", e.id, serde_json::to_string(e)?));
                after = Some(e.id);
            }
            io.write_all(out.as_bytes()).await?;
            io.flush().await?;
            let mut byte = [0];
            tokio::select! {
                r = changed.changed() => if r.is_err() { return Ok(()) },
                // 相手はもう何も送らないはずなので、読めたら終わり
                _ = io.read(&mut byte) => return Ok(()),
            }
        }
    }
}

fn error(name: &str) -> Value {
    json!({ "error": name })
}

fn unknown_line() -> (u16, Value) {
    (404, error("unknown_line"))
}

async fn send(io: &mut (impl AsyncWrite + Unpin), status: u16, body: &impl Serialize) -> io::Result<()> {
    let body = serde_json::to_vec(body)?;
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    io.write_all(head.as_bytes()).await?;
    io.write_all(&body).await?;
    io.shutdown().await
}
