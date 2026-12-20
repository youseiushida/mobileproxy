//! スマホ側との中継。1 接続につき 1 本のストリームを、長さ付きのフレームで包む。
//! リクエストと応答の形は `agent/src/Relay.kt` の説明と同じ。

use crate::clock;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream};

const BUFFER: usize = 16 * 1024;

pub trait Io: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send> Io for T {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    host: String,
    pub port: u16,
}

impl Target {
    pub fn new(host: &str, port: u16) -> Option<Self> {
        let ok = !host.is_empty()
            && host.len() <= 255
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'));
        (ok && port != 0).then(|| Self { host: host.into(), port })
    }
    pub fn host(&self) -> &str {
        &self.host
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Ipv4,
    Ipv6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    NoNetwork,
    Dns,
    Refused,
    Unreachable,
    Denied,
    PhoneLost,
    Timeout,
}

impl OpenError {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoNetwork => "no_network",
            Self::Dns => "dns_failed",
            Self::Refused => "connection_refused",
            Self::Unreachable => "host_unreachable",
            Self::Denied => "destination_denied",
            Self::PhoneLost => "phone_lost",
            Self::Timeout => "connect_timeout",
        }
    }
}

/// 宛先までつながった接続。
pub struct Tunnel {
    io: Pin<Box<dyn Io>>,
}

impl Tunnel {
    pub async fn open(io: impl Io + 'static, target: &Target, families: &[Family]) -> Result<Self, OpenError> {
        let mut io: Pin<Box<dyn Io>> = Box::pin(io);
        let order = families.iter().fold(0u8, |n, f| n * 10 + if *f == Family::Ipv4 { 4 } else { 6 });
        let mut request = vec![order];
        request.extend(target.port.to_be_bytes());
        request.push(target.host.len() as u8);
        request.extend(target.host.as_bytes());
        io.write_all(&request).await.map_err(|_| OpenError::PhoneLost)?;
        match io.read_u8().await {
            Ok(0) => Ok(Self { io }),
            Ok(1) => Err(OpenError::NoNetwork),
            Ok(2) => Err(OpenError::Dns),
            Ok(3) => Err(OpenError::Refused),
            Ok(5) => Err(OpenError::Denied),
            Ok(_) => Err(OpenError::Unreachable),
            Err(_) => Err(OpenError::PhoneLost),
        }
    }

    /// 普通のストリームとして使えるようにする。異常終了は、読み取りのエラーではなく終わりに見える。
    pub fn into_stream(self, idle: Duration) -> DuplexStream {
        let (near, mut far) = tokio::io::duplex(BUFFER);
        tokio::spawn(async move { self.splice(&mut far, Vec::new(), idle).await });
        near
    }

    /// 両方向が正常に終わるまで中継する。`first` は、`client` からすでに読んであった分。
    /// エラーなら、利用者側も異常終了として閉じること。
    pub async fn splice(self, client: &mut (impl AsyncRead + AsyncWrite + Unpin), first: Vec<u8>, idle: Duration) -> io::Result<()> {
        let (far_read, mut far_write) = tokio::io::split(self.io);
        let (mut near_read, mut near_write) = tokio::io::split(client);
        let moved = AtomicU64::new(0);

        let up = async {
            for part in first.chunks(BUFFER) {
                far_write.write_all(&(part.len() as u16).to_be_bytes()).await?;
                far_write.write_all(part).await?;
            }
            let mut buf = vec![0; BUFFER];
            loop {
                let n = near_read.read(&mut buf[2..]).await?;
                buf[..2].copy_from_slice(&(n as u16).to_be_bytes());
                far_write.write_all(&buf[..n + 2]).await?;
                far_write.flush().await?;
                moved.fetch_add(1, Ordering::Relaxed);
                if n == 0 {
                    return io::Result::Ok(());
                }
            }
        };
        let down = async {
            let mut far_read = BufReader::with_capacity(BUFFER, far_read);
            let mut buf = vec![0; BUFFER];
            loop {
                let mut left = far_read.read_u16().await? as usize;
                if left == 0 {
                    near_write.shutdown().await?;
                    return io::Result::Ok(());
                }
                while left > 0 {
                    let want = left.min(BUFFER);
                    let n = far_read.read(&mut buf[..want]).await?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    near_write.write_all(&buf[..n]).await?;
                    left -= n;
                }
                near_write.flush().await?;
                moved.fetch_add(1, Ordering::Relaxed);
            }
        };
        // `idle` の間まったく動きが無ければ閉じる。見るのは `idle` ごとなので、実際には最長でその 2 倍
        let silence = async {
            let mut seen = moved.load(Ordering::Relaxed);
            loop {
                clock::sleep(idle).await;
                let now = moved.load(Ordering::Relaxed);
                if now == seen {
                    return io::Error::from(io::ErrorKind::TimedOut);
                }
                seen = now;
            }
        };
        tokio::select! {
            done = async { tokio::try_join!(up, down) } => done.map(|_| ()),
            e = silence => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Duration = Duration::from_secs(60);

    async fn pair() -> (Tunnel, DuplexStream) {
        let (near, mut far) = tokio::io::duplex(1 << 20);
        let target = Target::new("example.com", 443).unwrap();
        let open = Tunnel::open(near, &target, &[Family::Ipv4, Family::Ipv6]);
        let answer = async {
            let mut head = [0; 15];
            far.read_exact(&mut head).await.unwrap();
            assert_eq!(&head, b"\x2e\x01\xbb\x0bexample.com");
            far.write_u8(0).await.unwrap();
        };
        (tokio::join!(open, answer).0.unwrap(), far)
    }

    #[tokio::test]
    async fn 片側だけ送り終えても反対側は続く() {
        let (tunnel, mut far) = pair().await;
        let (mut user, mut client) = tokio::io::duplex(1024);
        let relay = tokio::spawn(async move { tunnel.splice(&mut client, b"pi".to_vec(), IDLE).await });
        user.write_all(b"ng").await.unwrap();
        user.shutdown().await.unwrap();
        let mut got = [0; 10];
        far.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"\0\x02pi\0\x02ng\0\0");
        far.write_all(b"\0\x04pong\0\0").await.unwrap();
        let mut answer = Vec::new();
        user.read_to_end(&mut answer).await.unwrap();
        assert_eq!(answer, b"pong");
        relay.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn 終端が無いまま切れたら異常とする() {
        let (tunnel, mut far) = pair().await;
        let (_user, mut client) = tokio::io::duplex(1024);
        far.write_all(b"\0\x04po").await.unwrap();
        drop(far);
        let e = tunnel.splice(&mut client, Vec::new(), IDLE).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test(start_paused = true)]
    async fn 動きが無ければ閉じる() {
        let (tunnel, _far) = pair().await;
        let (_user, mut client) = tokio::io::duplex(1024);
        assert_eq!(tunnel.splice(&mut client, Vec::new(), IDLE).await.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn 宛先の名前を確かめる() {
        assert!(Target::new("2001:db8::1", 443).is_some());
        for (host, port) in [("", 80), ("a b", 80), ("a\r\nx", 80), ("example.com", 0)] {
            assert!(Target::new(host, port).is_none());
        }
    }
}
