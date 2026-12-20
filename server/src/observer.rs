//! グローバル IP を、対象の回線を通して問い合わせる。回線を渡さないと呼べないので、自宅の IP を誤って測れない。

use crate::clock;
use crate::http;
use crate::line::machine::Ips;
use crate::phone::{BoxFuture, Phone};
use crate::relay::{Family, Target};
use crate::tls;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};

pub trait IpObserver: Send + Sync + 'static {
    /// `families` のすべてを確かめられたときだけ成功とする。
    fn observe<'a>(&'a self, line: &'a dyn Phone, families: &'a [Family]) -> BoxFuture<'a, Result<Ips, String>>;
}

/// 応答の読み方。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Format {
    Text,
    Json { field: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub target: Target,
    pub path: String,
    pub format: Format,
}

pub struct HttpsObserver {
    endpoints: Vec<Endpoint>,
    deadline: Duration,
    tls: TlsConnector,
}

impl HttpsObserver {
    pub fn new(endpoints: Vec<Endpoint>, deadline: Duration) -> Result<Self, rustls::Error> {
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.into() };
        let config = ClientConfig::builder_with_provider(tls::provider())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self { endpoints, deadline, tls: TlsConnector::from(Arc::new(config)) })
    }

    async fn ask(&self, line: &dyn Phone, endpoint: &Endpoint, family: Family) -> Result<IpAddr, String> {
        const ANSWER_LIMIT: u64 = 64 * 1024;
        let host = endpoint.target.host();
        let tunnel = line.open(&endpoint.target, &[family]).await.map_err(|e| e.name().to_string())?;
        let name = ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
        let mut tls = self.tls.connect(name, tunnel.into_stream(self.deadline)).await.map_err(|e| e.to_string())?;
        // HTTP/1.0 で問い合わせると、分割された応答(chunked)を読む必要が無い
        let request = format!("GET {} HTTP/1.0\r\nHost: {host}\r\nAccept: */*\r\nConnection: close\r\n\r\n", endpoint.path);
        tls.write_all(request.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut answer = Vec::new();
        // 終了通知(close_notify)を省くサーバーがあるので、そこまでの中身で判断する
        let _ = tls.take(ANSWER_LIMIT).read_to_end(&mut answer).await;
        let ip = read_answer(&answer, &endpoint.format)?;
        if ip.is_ipv4() == (family == Family::Ipv4) { Ok(ip) } else { Err("answered with the other IP family".into()) }
    }
}

fn read_answer(answer: &[u8], format: &Format) -> Result<IpAddr, String> {
    let (status, body) = http::parse_response(answer).ok_or("not an HTTP response")?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let text = match format {
        Format::Text => std::str::from_utf8(body).map_err(|_| "not text")?.to_string(),
        Format::Json { field } => {
            let json: serde_json::Value = serde_json::from_slice(body).map_err(|_| "not JSON")?;
            json.get(field).and_then(|v| v.as_str()).ok_or_else(|| format!("no field {field}"))?.to_string()
        }
    };
    text.trim().parse().map_err(|_| "not an IP address".into())
}

impl IpObserver for HttpsObserver {
    fn observe<'a>(&'a self, line: &'a dyn Phone, families: &'a [Family]) -> BoxFuture<'a, Result<Ips, String>> {
        Box::pin(async move {
            let mut ips = Ips::default();
            'family: for &family in families {
                let mut errors = Vec::new();
                for endpoint in &self.endpoints {
                    let answer = clock::within(self.deadline, self.ask(line, endpoint, family)).await;
                    match answer.unwrap_or_else(|_| Err("no answer within deadlines.observe".into())) {
                        Ok(ip) => {
                            ips.set(ip);
                            continue 'family;
                        }
                        Err(e) => errors.push(format!("{}: {e}", endpoint.target.host())),
                    }
                }
                return Err(format!("{family:?}: {}", errors.join(", ")));
            }
            Ok(ips)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 応答を読む() {
        let ip: IpAddr = "203.0.113.5".parse().unwrap();
        let json = Format::Json { field: "ip".into() };
        assert_eq!(read_answer(b"HTTP/1.1 200 OK\r\nA: b\r\n\r\n203.0.113.5\n", &Format::Text), Ok(ip));
        assert_eq!(read_answer(b"HTTP/1.1 200 OK\r\n\r\n{\"ip\":\"203.0.113.5\"}", &json), Ok(ip));
        for bad in [&b"HTTP/1.1 503 No\r\n\r\n203.0.113.5"[..], b"HTTP/1.1 200 OK\r\n\r\n<html>", b"", b"HTTP/1.1 200 OK\r\n\r\n{}"] {
            assert!(read_answer(bad, &Format::Text).is_err());
            assert!(read_answer(bad, &json).is_err());
        }
    }
}
