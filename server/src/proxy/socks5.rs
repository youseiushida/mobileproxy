//! SOCKS5(RFC 1928、認証は RFC 1929)。CONNECT だけを受ける。

use super::{Denied, Proxy};
use crate::line::actor::Refusal;
use crate::relay::{OpenError, Target};
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const PASSWORD: u8 = 2;
const COMMAND_NOT_SUPPORTED: u8 = 7;
const ADDRESS_NOT_SUPPORTED: u8 = 8;

pub async fn serve(proxy: &Proxy, mut client: TcpStream) -> io::Result<()> {
    let Some((line, target)) = proxy.in_time(handshake(proxy, &mut client)).await? else {
        return client.shutdown().await;
    };
    match proxy.open(&line, &target).await {
        Ok(opened) => {
            reply(&mut client, 0).await?;
            proxy.relay(client, opened, Vec::new()).await
        }
        Err(denied) => {
            reply(&mut client, code(denied)).await?;
            client.shutdown().await
        }
    }
}

fn code(denied: Denied) -> u8 {
    match denied {
        Denied::UnknownLine => 1,
        Denied::Line(Refusal::Open(OpenError::Denied)) => 2,
        Denied::Line(Refusal::Open(OpenError::Dns | OpenError::Unreachable | OpenError::Timeout)) => 4,
        Denied::Line(Refusal::Open(OpenError::Refused)) => 5,
        // 回線が使えない
        Denied::Line(_) => 3,
    }
}

async fn reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

/// 拒否したときは、応答を送ってから `None`。
async fn handshake(proxy: &Proxy, s: &mut TcpStream) -> io::Result<Option<(String, Target)>> {
    version(s, 5).await?;
    let methods = bytes(s).await?;
    if !methods.contains(&PASSWORD) {
        s.write_all(&[5, 0xff]).await?;
        return Ok(None);
    }
    s.write_all(&[5, PASSWORD]).await?;

    version(s, 1).await?;
    let (user, password) = (bytes(s).await?, bytes(s).await?);
    let line = match (std::str::from_utf8(&user), std::str::from_utf8(&password)) {
        (Ok(user), Ok(password)) => proxy.users.authorize(user, password),
        _ => None,
    };
    s.write_all(&[1, u8::from(line.is_none())]).await?;
    let Some(line) = line.map(String::from) else { return Ok(None) };

    version(s, 5).await?;
    let command = s.read_u8().await?;
    s.read_u8().await?;
    let host = match s.read_u8().await? {
        1 => Ipv4Addr::from(s.read_u32().await?).to_string(),
        3 => String::from_utf8(bytes(s).await?).unwrap_or_default(),
        4 => Ipv6Addr::from(s.read_u128().await?).to_string(),
        _ => {
            reply(s, ADDRESS_NOT_SUPPORTED).await?;
            return Ok(None);
        }
    };
    let port = s.read_u16().await?;
    if command != 1 {
        reply(s, COMMAND_NOT_SUPPORTED).await?;
        return Ok(None);
    }
    let Some(target) = Target::new(&host, port) else {
        reply(s, ADDRESS_NOT_SUPPORTED).await?;
        return Ok(None);
    };
    Ok(Some((line, target)))
}

async fn version(s: &mut TcpStream, want: u8) -> io::Result<()> {
    if s.read_u8().await? == want { Ok(()) } else { Err(io::ErrorKind::InvalidData.into()) }
}

/// 長さ 1 バイトに続くデータ。
async fn bytes(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut out = vec![0; s.read_u8().await? as usize];
    s.read_exact(&mut out).await?;
    Ok(out)
}
