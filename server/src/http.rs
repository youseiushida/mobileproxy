//! HTTP/1 の先頭部分の読み取り。解析そのものは httparse に任せる。

use std::io;
use tokio::io::{AsyncRead, AsyncReadExt};

const HEAD_LIMIT: usize = 16 * 1024;
const HEADERS: usize = 100;

pub struct Head {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, Vec<u8>)>,
    /// 先頭部分の後ろに、すでに届いていたボディ。
    pub rest: Vec<u8>,
}

impl Head {
    pub fn header(&self, name: &str) -> Option<&str> {
        let (_, value) = self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?;
        std::str::from_utf8(value).ok()
    }
}

/// 何も届かずに閉じられたら `None`。
pub async fn read_head(io: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Head>> {
    let mut bytes = Vec::with_capacity(1024);
    loop {
        if io.take((HEAD_LIMIT - bytes.len()) as u64).read_buf(&mut bytes).await? == 0 {
            return if bytes.is_empty() { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        let mut headers = [httparse::EMPTY_HEADER; HEADERS];
        let mut request = httparse::Request::new(&mut headers);
        let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
        if let httparse::Status::Complete(end) = request.parse(&bytes).map_err(invalid)? {
            return Ok(Some(Head {
                method: request.method.unwrap_or_default().into(),
                target: request.path.unwrap_or_default().into(),
                headers: request.headers.iter().map(|h| (h.name.to_string(), h.value.to_vec())).collect(),
                rest: bytes[end..].to_vec(),
            }));
        }
        if bytes.len() == HEAD_LIMIT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request head is too large"));
        }
    }
}

/// ステータスコードとボディ。
pub fn parse_response(bytes: &[u8]) -> Option<(u16, &[u8])> {
    let mut headers = [httparse::EMPTY_HEADER; HEADERS];
    let mut response = httparse::Response::new(&mut headers);
    match response.parse(bytes) {
        Ok(httparse::Status::Complete(end)) => Some((response.code?, &bytes[end..])),
        _ => None,
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        407 => "Proxy Authentication Required",
        409 => "Conflict",
        _ => "Bad Gateway",
    }
}
