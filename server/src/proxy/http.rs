//! HTTP プロキシ。CONNECT と、`http://` で始まる通常のリクエストを受ける。

use super::{Denied, Proxy};
use crate::http::{Head, read_head, reason};
use crate::line::actor::Refusal;
use crate::relay::{OpenError, Target};
use std::io;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

pub async fn serve(proxy: &Proxy, mut client: TcpStream) -> io::Result<()> {
    let Some(head) = proxy.in_time(read_head(&mut client)).await? else { return Ok(()) };
    let Some(line) = head.header("proxy-authorization").and_then(|h| proxy.users.authorize_basic(h)) else {
        return refuse(&mut client, 407, "authentication_required").await;
    };
    let Some((target, first)) = plan(&head) else {
        return refuse(&mut client, 400, "bad_request").await;
    };
    let opened = match proxy.open(&line, &target).await {
        Ok(opened) => opened,
        Err(denied) => {
            let status = if denied == Denied::Line(Refusal::Open(OpenError::Denied)) { 403 } else { 502 };
            return refuse(&mut client, status, denied.name()).await;
        }
    };
    if head.method == "CONNECT" {
        client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
    }
    proxy.relay(client, opened, first).await
}

/// 接続先と、最初に送るデータ。
fn plan(head: &Head) -> Option<(Target, Vec<u8>)> {
    if head.method == "CONNECT" {
        return Some((authority(&head.target, None)?, head.rest.clone()));
    }
    let rest = head.target.get(..7).filter(|s| s.eq_ignore_ascii_case("http://")).map(|_| &head.target[7..])?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut out = format!("{} {slash}{path} HTTP/1.1\r\n", head.method).into_bytes();
    // 1 本の接続で運ぶリクエストは 1 つだけ。次のリクエストが別の宛先でも混ざらないように、終わったら閉じさせる
    let listed: Vec<&str> = head.header("connection").map(|v| v.split(',').map(str::trim).collect()).unwrap_or_default();
    for (name, value) in &head.headers {
        let hop = ["connection", "keep-alive", "upgrade", "te"].iter().any(|h| name.eq_ignore_ascii_case(h))
            || name.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("proxy-"))
            || listed.iter().any(|l| name.eq_ignore_ascii_case(l));
        if !hop {
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b": ");
            out.extend_from_slice(value);
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(&head.rest);
    Some((authority(host, Some(80))?, out))
}

/// `example.com:443` や `[2001:db8::1]:443`。
fn authority(text: &str, default_port: Option<u16>) -> Option<Target> {
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (host, port) = rest.split_once(']')?;
            (host, port.strip_prefix(':'))
        }
        None => match text.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        },
    };
    let port = match port {
        Some(p) => p.parse().ok()?,
        None => default_port?,
    };
    Target::new(host, port)
}

async fn refuse(client: &mut TcpStream, status: u16, error: &str) -> io::Result<()> {
    let challenge = if status == 407 { "Proxy-Authenticate: Basic realm=\"mpxd\"\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {status} {}\r\n{challenge}X-Mproxy-Error: {error}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        reason(status)
    );
    client.write_all(head.as_bytes()).await?;
    client.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(method: &str, target: &str, headers: &[(&str, &str)]) -> Head {
        let headers = headers.iter().map(|(n, v)| (n.to_string(), v.as_bytes().to_vec())).collect();
        Head { method: method.into(), target: target.into(), headers, rest: b"body".to_vec() }
    }

    #[test]
    fn 宛先を読む() {
        let want = |host, port| Target::new(host, port);
        assert_eq!(authority("example.com:443", None), want("example.com", 443));
        assert_eq!(authority("[2001:db8::1]:443", None), want("2001:db8::1", 443));
        assert_eq!(authority("example.com", Some(80)), want("example.com", 80));
        for bad in ["example.com", "example.com:", "example.com:99999", "[::1", ":443", ""] {
            assert_eq!(authority(bad, None), None, "{bad}");
        }
    }

    #[test]
    fn 通常のリクエストは_認証を外して書き直す() {
        let h = head("POST", "http://example.com?q=1", &[
            ("Host", "example.com"),
            ("Proxy-Authorization", "Basic secret"),
            ("Connection", "keep-alive, X-Hop"),
            ("X-Hop", "1"),
            ("Content-Length", "4"),
        ]);
        let (target, first) = plan(&h).unwrap();
        assert_eq!(target, Target::new("example.com", 80).unwrap());
        let want = "POST /?q=1 HTTP/1.1\r\nHost: example.com\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody";
        assert_eq!(String::from_utf8(first).unwrap(), want);
        assert!(plan(&head("GET", "/", &[])).is_none());
        assert!(plan(&head("GET", "ftp://example.com/", &[])).is_none());
    }
}
