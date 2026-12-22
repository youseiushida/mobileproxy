//! プロキシから回線まで E2E で確かめる。スマホと、IP を返すサービスだけをモックにする。

use crate::events::EventLog;
use crate::fleet::Fleet;
use crate::line::actor::{LineSpec, spawn};
use crate::line::machine::{Ips, PhoneCommand, PhoneEvent, Policy};
use crate::line::tuner::{Method, ladder};
use crate::observer::IpObserver;
use crate::phone::hub::{self, Member};
use crate::phone::{BoxFuture, Order, Phone, Signal, Sim, SimId};
use crate::proxy::{Proxy, auth::Users};
use crate::relay::{Family, OpenError, Target, Tunnel};
use crate::{accept, api::Api, config::Protocol, store::Store};
use serde_json::Value;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

const LONG: Duration = Duration::from_secs(30);
const PASSWORD: &str = "alice-password-1";
const TOKEN: &str = "token-token-token";

/// 機内モードで切ったときだけ IP が変わるスマホ。SIM が 2 つあり、IP は SIM ごとに違う。
/// つなぐと、まず自分の IP を送り、後は届いたものを返す。
struct FakePhone {
    ip: AtomicU8,
    sim: AtomicU32,
}

impl FakePhone {
    fn new(ip: u8) -> Self {
        Self { ip: AtomicU8::new(ip), sim: AtomicU32::new(1) }
    }
}

impl Phone for FakePhone {
    fn run<'a>(&'a self, mut orders: mpsc::Receiver<Order>, signals: mpsc::Sender<Signal>) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let mut net = 1;
            let sims = [1, 2].map(|id| Sim { id, name: String::new(), carrier: id.into(), embedded: true, active: id == 1 }).to_vec();
            let mut next = vec![Signal::Up { cut: vec![], sims, data_sim: Some(1) }, Signal::NetUp { net, sim: Some(1) }];
            loop {
                for e in next.drain(..) {
                    let _ = signals.send(e).await;
                }
                let sim = self.sim.load(Ordering::SeqCst);
                next = match orders.recv().await {
                    None => return,
                    Some(Order::Select(to)) if to == sim => vec![],
                    Some(Order::Select(to)) => {
                        self.sim.store(to, Ordering::SeqCst);
                        net += 1;
                        vec![Signal::Line(PhoneEvent::NetDown(net - 1)), Signal::NetUp { net, sim: Some(to) }]
                    }
                    Some(Order::Line(PhoneCommand::Cut { method: Method::Data, .. })) => vec![Signal::Line(PhoneEvent::NetDown(net))],
                    Some(Order::Line(PhoneCommand::Cut { method: Method::Airplane, .. })) => {
                        self.ip.fetch_add(1, Ordering::SeqCst);
                        vec![Signal::Line(PhoneEvent::NetDown(net)), Signal::Line(PhoneEvent::RadioOff)]
                    }
                    Some(Order::Line(PhoneCommand::Restore(_))) => {
                        net += 1;
                        vec![Signal::Line(PhoneEvent::RadioOn), Signal::NetUp { net, sim: Some(sim) }]
                    }
                    Some(Order::Line(PhoneCommand::Select)) => vec![],
                };
            }
        })
    }

    fn open<'a>(&'a self, target: &'a Target, families: &'a [Family]) -> BoxFuture<'a, Result<Tunnel, OpenError>> {
        let refused = u8::from(target.host() == "refused.test") * 3;
        let last = self.ip.load(Ordering::SeqCst) + 50 * (self.sim.load(Ordering::SeqCst) as u8 - 1);
        let ip = Ipv4Addr::new(203, 0, 113, last).to_string();
        Box::pin(async move {
            let (near, mut far) = tokio::io::duplex(64 * 1024);
            tokio::spawn(async move {
                let mut head = [0; 4];
                far.read_exact(&mut head).await?;
                far.read_exact(&mut vec![0; head[3] as usize]).await?;
                far.write_all(&[refused, 0, ip.len() as u8 + 1]).await?;
                far.write_all(format!("{ip}\n").as_bytes()).await?;
                let (mut read, mut write) = tokio::io::split(far);
                tokio::io::copy(&mut read, &mut write).await
            });
            Tunnel::open(near, target, families).await
        })
    }
}

struct FakeObserver;

impl IpObserver for FakeObserver {
    fn observe<'a>(&'a self, line: &'a dyn Phone, families: &'a [Family]) -> BoxFuture<'a, Result<Ips, String>> {
        Box::pin(async move {
            let target = Target::new("ip.test", 443).unwrap();
            let tunnel = line.open(&target, families).await.map_err(|e| e.name().to_string())?;
            let mut ip = String::new();
            BufReader::new(tunnel.into_stream(LONG)).read_line(&mut ip).await.map_err(|e| e.to_string())?;
            let mut ips = Ips::default();
            ips.set(ip.trim().parse().map_err(|_| "not an IP".to_string())?);
            Ok(ips)
        })
    }
}

struct Server {
    http: SocketAddr,
    socks: SocketAddr,
    api: SocketAddr,
    _dir: Dir,
}

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 回線ごとに別のスマホを使う。
async fn start(lines: &[&str], min_ready: usize) -> Server {
    let lines: Vec<_> = lines.iter().enumerate().map(|(i, id)| (*id, i, 1)).collect();
    start_on(&lines, min_ready).await
}

/// `lines` は (回線、スマホの番号、SIM)。同じスマホの回線は、最初の 1 つだけが使える状態で始まる。
async fn start_on(lines: &[(&str, usize, SimId)], min_ready: usize) -> Server {
    static COUNT: AtomicU8 = AtomicU8::new(0);
    let name = format!("mpxd-test-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::SeqCst));
    let dir = Dir(std::env::temp_dir().join(name));
    std::fs::create_dir(&dir.0).unwrap();
    let store = Arc::new(Store::load(&dir.0.join("state.json")).unwrap());
    let events = Arc::new(EventLog::new(100, 1));
    let policy = Policy {
        ladder: ladder(&[Method::Data, Method::Airplane], &[Duration::ZERO]),
        probe_lighter_every: 0,
        drain: Duration::ZERO,
        cut: LONG,
        restore: LONG,
        select: LONG,
        observe_retry: LONG,
        recheck: LONG,
    };
    let mut handles = std::collections::BTreeMap::new();
    for phone_number in 0..lines.len() {
        let phone: Arc<dyn Phone> = Arc::new(FakePhone::new(100 * phone_number as u8 + 1));
        let mut members = Vec::new();
        for (id, _, sim) in lines.iter().filter(|l| l.1 == phone_number) {
            let (commands, command_rx) = mpsc::channel(64);
            let (event_tx, line_events) = mpsc::channel(64);
            members.push(Member { line: id.to_string(), sim: *sim, events: event_tx, commands: command_rx });
            let spec = LineSpec {
                id: id.to_string(),
                phone_id: format!("phone{phone_number}"),
                sim: *sim,
                phone: phone.clone(),
                commands,
                events: line_events,
                families: vec![Family::Ipv4],
                max_connections: 4,
                connect: LONG,
                policy: policy.clone(),
            };
            handles.insert(id.to_string(), spawn(spec, Arc::new(FakeObserver), events.clone(), store.clone()));
        }
        if !members.is_empty() {
            hub::spawn(format!("phone{phone_number}"), phone, members, store.clone());
        }
    }
    let fleet = Arc::new(Fleet::new(handles, min_ready, 1));
    let api = Arc::new(Api { fleet: fleet.clone(), events, token: TOKEN.into(), handshake: LONG, tls: None });
    let users = Users([("alice".to_string(), PASSWORD.to_string())].into());
    let proxy = Arc::new(Proxy { fleet, users, handshake: LONG, idle: LONG });

    let mut bound = Vec::new();
    for protocol in [Protocol::Http, Protocol::Socks5] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        bound.push(listener.local_addr().unwrap());
        let proxy = proxy.clone();
        tokio::spawn(accept::serve(listener, 16, LONG, move |c| proxy.clone().handle(c, protocol)));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = Server { http: bound[0], socks: bound[1], api: listener.local_addr().unwrap(), _dir: dir };
    tokio::spawn(accept::serve(listener, 16, LONG, move |c| api.clone().handle(c)));
    for (i, (id, phone, _)) in lines.iter().enumerate() {
        let first = lines.iter().position(|l| l.1 == *phone) == Some(i);
        server.wait(|e| e["line"] == **id && e["state"] == if first { "ready" } else { "standby" }).await;
    }
    server
}

impl Server {
    async fn api_with(&self, token: &str, method: &str, path: &str, body: &str) -> (u16, Value) {
        let mut s = TcpStream::connect(self.api).await.unwrap();
        let request = format!("{method} {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        s.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        s.read_to_end(&mut answer).await.unwrap();
        let (status, body) = crate::http::parse_response(&answer).unwrap();
        (status, serde_json::from_slice(body).unwrap())
    }

    async fn api(&self, method: &str, path: &str, body: &str) -> (u16, Value) {
        self.api_with(TOKEN, method, path, body).await
    }

    /// SSE で最初から読み、合うイベントが来るまで待つ。
    async fn wait(&self, want: impl Fn(&Value) -> bool) -> Value {
        let mut s = TcpStream::connect(self.api).await.unwrap();
        let request = format!("GET /events HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nAccept: text/event-stream\r\n\r\n");
        s.write_all(request.as_bytes()).await.unwrap();
        let mut lines = BufReader::new(s).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some(event) = line.strip_prefix("data: ").map(|d| serde_json::from_str(d).unwrap()).filter(&want) {
                return event;
            }
        }
        panic!("イベントの流れが終わった");
    }

    /// CONNECT の応答の先頭部分と、その後の接続。
    async fn connect(&self, auth: &str, target: &str) -> (String, BufReader<TcpStream>) {
        let mut s = TcpStream::connect(self.http).await.unwrap();
        // 先頭部分と同時に届いたデータも、失わずに宛先へ送られること
        let request = format!("CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n\r\nhello\n");
        s.write_all(request.as_bytes()).await.unwrap();
        let mut s = BufReader::new(s);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") && s.read_line(&mut head).await.unwrap() > 0 {}
        (head, s)
    }
}

async fn line(s: &mut BufReader<TcpStream>) -> String {
    let mut line = String::new();
    s.read_line(&mut line).await.unwrap();
    line.trim_end().into()
}

const ALICE_A: &str = "YWxpY2UtbGluZS1hOmFsaWNlLXBhc3N3b3JkLTE="; // alice-line-a:alice-password-1
const ALICE_B: &str = "YWxpY2UtbGluZS1iOmFsaWNlLXBhc3N3b3JkLTE="; // alice-line-b:alice-password-1
const ALICE_X: &str = "YWxpY2UtbGluZS14OmFsaWNlLXBhc3N3b3JkLTE="; // alice-line-x:alice-password-1

#[tokio::test]
async fn 指定した回線から出る() {
    let server = start(&["a", "b"], 0).await;
    for (auth, ip) in [(ALICE_A, "203.0.113.1"), (ALICE_B, "203.0.113.101")] {
        let (head, mut s) = server.connect(auth, "example.com:443").await;
        assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
        assert_eq!((line(&mut s).await, line(&mut s).await), (ip.to_string(), "hello".to_string()));
    }
}

#[tokio::test]
async fn 使えなければ別の回線に替えずに拒否する() {
    let server = start(&["a", "b"], 0).await;
    assert_eq!(server.api("PUT", "/lines/b/enabled", "false").await.0, 200);
    for (auth, target, status, error) in [
        ("", "example.com:443", 407, "authentication_required"),
        (ALICE_X, "example.com:443", 502, "unknown_line"),
        (ALICE_B, "example.com:443", 502, "line_disabled"),
        (ALICE_A, "refused.test:443", 502, "connection_refused"),
        (ALICE_A, "example.com", 400, "bad_request"),
    ] {
        let (head, _) = server.connect(auth, target).await;
        assert!(head.starts_with(&format!("HTTP/1.1 {status} ")) && head.contains(&format!("X-Mproxy-Error: {error}\r\n")), "{head}");
    }
}

#[tokio::test]
async fn socks5で使える() {
    let server = start(&["a"], 0).await;
    let greet = |password: &str| {
        let mut out = b"\x05\x01\x02\x01\x0calice-line-a".to_vec();
        out.push(password.len() as u8);
        out.extend(password.as_bytes());
        out
    };
    for (host, code) in [("example.com", 0), ("refused.test", 5)] {
        let mut s = TcpStream::connect(server.socks).await.unwrap();
        s.write_all(&greet(PASSWORD)).await.unwrap();
        s.write_all(&[&[5, 1, 0, 3, host.len() as u8], host.as_bytes(), &[1, 0xbb]].concat()).await.unwrap();
        let mut answer = [0; 14];
        s.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer[..6], [5, 2, 1, 0, 5, code]);
        if code == 0 {
            assert_eq!(line(&mut BufReader::new(s)).await, "203.0.113.1");
        }
    }
    let mut s = TcpStream::connect(server.socks).await.unwrap();
    s.write_all(&greet("wrong")).await.unwrap();
    let mut answer = Vec::new();
    s.read_to_end(&mut answer).await.unwrap();
    assert_eq!(answer, [5, 2, 1, 1]);
}

#[tokio::test]
async fn ipを変え_成功した方法を記憶し_使用中の接続は異常終了にする() {
    let server = start(&["a"], 0).await;
    let (_, mut s) = server.connect(ALICE_A, "example.com:443").await;
    assert_eq!((line(&mut s).await, line(&mut s).await), ("203.0.113.1".into(), "hello".into()));

    let (status, answer) = server.api("POST", "/lines/a/rotate", "").await;
    assert_eq!((status, &answer["joined"]), (202, &Value::Bool(false)));
    let end = server.wait(|e| e["type"] == "rotation_finished").await;
    assert_eq!((&end["operation"], &end["result"]), (&answer["operation"], &"changed".into()));
    let changed = server.wait(|e| e["type"] == "ip_changed").await;
    assert_eq!((&changed["cause"], &changed["new"]["ipv4"]), (&"rotation".into(), &"203.0.113.2".into()));
    assert_eq!(s.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::ConnectionReset);

    server.wait(|e| e["state"] == "ready" && e["id"].as_u64() > changed["id"].as_u64()).await;
    let (_, view) = server.api("GET", "/lines/a", "").await;
    assert_eq!((&view["state"], &view["ip"]["ipv4"], &view["learned"]["method"]), (&"ready".into(), &"203.0.113.2".into(), &"airplane".into()));
}

#[tokio::test]
async fn 同じスマホの回線は_指示で切り替える() {
    let server = start_on(&[("a", 0, 1), ("b", 0, 2)], 0).await;
    let (head, _) = server.connect(ALICE_B, "example.com:443").await;
    assert!(head.starts_with("HTTP/1.1 502 ") && head.contains("X-Mproxy-Error: line_standby\r\n"), "{head}");
    assert_eq!(server.api("POST", "/lines/b/rotate", "").await.1["error"], "line_not_ready");
    assert_eq!(server.api("POST", "/lines/a/activate", "").await, (200, serde_json::json!({ "active": true })));
    let (_, mut s) = server.connect(ALICE_A, "example.com:443").await;
    assert_eq!(line(&mut s).await, "203.0.113.1");

    let (status, answer) = server.api("POST", "/lines/b/activate", "").await;
    assert_eq!((status, &answer["joined"]), (202, &Value::Bool(false)));
    let end = server.wait(|e| e["type"] == "activation_finished").await;
    assert_eq!((&end["line"], &end["operation"], &end["result"]), (&"b".into(), &answer["operation"], &"activated".into()));
    assert_eq!(line(&mut s).await, "hello");
    assert_eq!(s.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::ConnectionReset, "前の回線の接続は切れる");

    let (_, views) = server.api("GET", "/lines", "").await;
    let state = |id: &str| views["lines"].as_array().unwrap().iter().find(|v| v["id"] == id).unwrap().clone();
    assert_eq!((&state("a")["state"], &state("b")["state"], &state("b")["ip"]["ipv4"]), (&"standby".into(), &"ready".into(), &"203.0.113.51".into()));
    assert_eq!((&state("a")["phone"], &state("b")["phone"], &state("b")["sim"]), (&"phone0".into(), &"phone0".into(), &2.into()));
    let (_, mut s) = server.connect(ALICE_B, "example.com:443").await;
    assert_eq!(line(&mut s).await, "203.0.113.51");
    let (head, _) = server.connect(ALICE_A, "example.com:443").await;
    assert!(head.contains("X-Mproxy-Error: line_standby\r\n"), "{head}");
    assert_eq!(server.api("POST", "/lines/b/rotate", "").await.0, 202);
}

#[tokio::test]
async fn 切り替えも_残す回線の数と_変更中のスマホを守る() {
    let server = start_on(&[("a", 0, 1), ("b", 0, 2), ("c", 1, 1)], 1).await;
    assert_eq!(server.api("POST", "/lines/b/activate", "").await.0, 202, "c が残る");
    server.wait(|e| e["type"] == "activation_finished").await;
    server.api("PUT", "/lines/c/enabled", "false").await;
    assert_eq!(server.api("POST", "/lines/a/activate", "").await.1["error"], "too_few_ready");
    server.api("PUT", "/lines/c/enabled", "true").await;
    assert_eq!(server.api("POST", "/lines/x/activate", "").await.0, 404);
    assert_eq!(server.api("GET", "/lines/a/activate", "").await.0, 405);
}

#[tokio::test]
async fn 残す回線の数を割るなら拒否する() {
    let server = start(&["a", "b"], 1).await;
    server.api("PUT", "/lines/b/enabled", "false").await;
    let (status, answer) = server.api("POST", "/lines/a/rotate", "").await;
    assert_eq!((status, &answer["error"]), (409, &"too_few_ready".into()));
    server.api("PUT", "/lines/b/enabled", "true").await;
    assert_eq!(server.api("POST", "/lines/a/rotate", "").await.0, 202);
}

#[tokio::test]
async fn 管理apiのエラー応答() {
    let server = start(&["a"], 0).await;
    assert_eq!(server.api_with("wrong", "GET", "/lines", "").await.0, 401);
    for (method, path, body, status) in [
        ("GET", "/lines", "", 200),
        ("GET", "/lines/x", "", 404),
        ("GET", "/", "", 404),
        ("GET", "/lines/a/rotate", "", 405),
        ("PUT", "/lines/a/enabled", "maybe", 400),
        ("GET", "/events?after=x", "", 400),
        ("GET", "/events?after=0", "", 200),
    ] {
        assert_eq!(server.api(method, path, body).await.0, status, "{method} {path}");
    }
}
