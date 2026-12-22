//! 状態機械を動かす。通知を 1 つずつ渡し、返ってきた指示を実行する。

use super::machine::{ActivateReply, Effect, Event, Ips, Line, Phase, PhoneCommand, PhoneEvent, Policy, RotateReply, Slot};
use super::tuner::Recipe;
use crate::clock;
use crate::events::EventLog;
use crate::log;
use crate::observer::IpObserver;
use crate::phone::{Phone, SimId};
use crate::relay::{Family, OpenError, Target, Tunnel};
use crate::store::{Saved, Store};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tokio::task::AbortHandle;

/// 外部に公開する現在の状態。
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct View {
    pub id: String,
    /// 同じスマホの回線は、同時には 1 つしか使えない。
    pub phone: String,
    pub sim: SimId,
    pub state: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub enabled: bool,
    pub ip: Option<Ips>,
    pub connections: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<u64>,
    /// 今、IP を変えるのに使う方法。まだ分かっていなければ空。
    pub learned: Option<Recipe>,
}

impl View {
    pub fn ready(&self) -> bool {
        self.enabled && self.state == Phase::Ready
    }
}

enum Request {
    Rotate { operation: u64, reply: oneshot::Sender<RotateReply> },
    Activate { operation: u64, reply: oneshot::Sender<ActivateReply> },
    SetEnabled { enabled: bool, reply: oneshot::Sender<()> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Disabled,
    Standby,
    NotReady,
    TooManyConnections,
    Open(OpenError),
}

impl Refusal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Disabled => "line_disabled",
            Self::Standby => "line_standby",
            Self::NotReady => "line_not_ready",
            Self::TooManyConnections => "too_many_connections",
            Self::Open(e) => e.name(),
        }
    }
}

pub struct LineSpec {
    pub id: String,
    pub phone_id: String,
    pub sim: SimId,
    pub phone: Arc<dyn Phone>,
    /// スマホへの指示の送信側と、スマホからの通知の受信側。
    pub commands: mpsc::Sender<PhoneCommand>,
    pub events: mpsc::Receiver<PhoneEvent>,
    pub families: Vec<Family>,
    pub max_connections: usize,
    pub connect: Duration,
    pub policy: Policy,
}

/// プロキシ側が持つ、回線のハンドル。
pub struct LineHandle {
    phone: Arc<dyn Phone>,
    families: Vec<Family>,
    connect: Duration,
    slots: Arc<Semaphore>,
    connections: Arc<watch::Sender<usize>>,
    /// 値が変わったら、開いている接続をすべて閉じる。
    generation: watch::Receiver<u64>,
    view: watch::Receiver<View>,
    requests: mpsc::Sender<Request>,
}

/// 使用中の接続 1 本。手放すと数が減る。
pub struct Lease {
    generation: watch::Receiver<u64>,
    connections: Arc<watch::Sender<usize>>,
    _slot: OwnedSemaphorePermit,
}

impl Lease {
    /// 回線が切れる、または再接続のために閉じるときに戻る。
    pub async fn revoked(&mut self) {
        let _ = self.generation.changed().await;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.connections.send_modify(|n| *n -= 1);
    }
}

impl LineHandle {
    pub fn view(&self) -> View {
        View { connections: *self.connections.borrow(), ..self.view.borrow().clone() }
    }

    pub async fn open(&self, target: &Target) -> Result<(Tunnel, Lease), Refusal> {
        // 「使える」と見てから数に入るまでの間に閉じる指示が来ても、見落とさないように先に控える
        let mut generation = self.generation.clone();
        generation.borrow_and_update();
        let view = self.view.borrow().clone();
        if !view.enabled {
            return Err(Refusal::Disabled);
        }
        if view.state != Phase::Ready {
            return Err(if view.state == Phase::Standby { Refusal::Standby } else { Refusal::NotReady });
        }
        let slot = self.slots.clone().try_acquire_owned().map_err(|_| Refusal::TooManyConnections)?;
        self.connections.send_modify(|n| *n += 1);
        let mut lease = Lease { generation, connections: self.connections.clone(), _slot: slot };
        let opened = tokio::select! {
            r = clock::within(self.connect, self.phone.open(target, &self.families)) => r,
            _ = lease.revoked() => return Err(Refusal::NotReady),
        };
        let tunnel = opened.unwrap_or(Err(OpenError::Timeout)).map_err(Refusal::Open)?;
        Ok((tunnel, lease))
    }

    /// 戻ったときには、受け付けた結果が `view` に反映されている。
    pub async fn rotate(&self, operation: u64) -> RotateReply {
        let (reply, answer) = oneshot::channel();
        let _ = self.requests.send(Request::Rotate { operation, reply }).await;
        answer.await.unwrap_or(RotateReply::NotReady)
    }

    /// 戻ったときには、受け付けた結果が `view` に反映されている。
    pub async fn activate(&self, operation: u64) -> ActivateReply {
        let (reply, answer) = oneshot::channel();
        let _ = self.requests.send(Request::Activate { operation, reply }).await;
        answer.await.unwrap_or(ActivateReply::NotReady)
    }

    pub async fn set_enabled(&self, enabled: bool) {
        let (reply, answer) = oneshot::channel();
        let _ = self.requests.send(Request::SetEnabled { enabled, reply }).await;
        let _ = answer.await;
    }
}

struct Actor {
    id: String,
    phone_id: String,
    sim: SimId,
    line: Line,
    phone: Arc<dyn Phone>,
    families: Arc<[Family]>,
    observer: Arc<dyn IpObserver>,
    log: Arc<EventLog>,
    store: Arc<Store>,
    commands: mpsc::Sender<PhoneCommand>,
    /// 期限と IP の確認の結果が戻ってくる所。
    inbox: mpsc::Sender<Event>,
    generation: watch::Sender<u64>,
    view: watch::Sender<View>,
    connections: watch::Receiver<usize>,
    step: Option<AbortHandle>,
    recheck: Option<AbortHandle>,
}

/// 通知のキューの長さ。あふれたら送る側が待つので、失われることは無い。
const QUEUE: usize = 64;

pub fn spawn(spec: LineSpec, observer: Arc<dyn IpObserver>, log: Arc<EventLog>, store: Arc<Store>) -> LineHandle {
    let Saved { enabled, tuning } = store.get(&spec.id);
    let line = Line::new(spec.policy, enabled, tuning);
    let (inbox, internal) = mpsc::channel(QUEUE);
    let (requests, request_rx) = mpsc::channel(QUEUE);
    let connections = Arc::new(watch::Sender::new(0));
    let (generation, generation_rx) = watch::channel(0);
    let actor = Actor {
        id: spec.id,
        phone_id: spec.phone_id,
        sim: spec.sim,
        line,
        phone: spec.phone.clone(),
        families: spec.families.clone().into(),
        observer,
        log,
        store,
        commands: spec.commands,
        inbox,
        generation,
        view: watch::Sender::new(View::default()),
        connections: connections.subscribe(),
        step: None,
        recheck: None,
    };
    actor.view.send_replace(actor.view());
    let view_rx = actor.view.subscribe();
    tokio::spawn(actor.run(spec.events, internal, request_rx));
    LineHandle {
        phone: spec.phone,
        families: spec.families,
        connect: spec.connect,
        slots: Arc::new(Semaphore::new(spec.max_connections)),
        connections,
        generation: generation_rx,
        view: view_rx,
        requests,
    }
}

impl Actor {
    fn view(&self) -> View {
        let line = &self.line;
        View {
            id: self.id.clone(),
            phone: self.phone_id.clone(),
            sim: self.sim,
            state: line.phase(),
            reason: line.reason().map(Into::into),
            enabled: line.enabled(),
            ip: line.ips(),
            connections: 0,
            operation: line.operation(),
            learned: line.tuning().best,
        }
    }

    async fn run(
        mut self,
        mut phone: mpsc::Receiver<PhoneEvent>,
        mut internal: mpsc::Receiver<Event>,
        mut requests: mpsc::Receiver<Request>,
    ) {
        loop {
            tokio::select! {
                Some(e) = phone.recv() => self.handle(Event::Phone(e)).await,
                Some(e) = internal.recv() => self.handle(e).await,
                Ok(()) = self.connections.changed() => {
                    let n = *self.connections.borrow_and_update();
                    self.handle(Event::Connections(n)).await;
                }
                request = requests.recv() => match request {
                    Some(Request::Rotate { operation, reply }) => {
                        let answer = self.line.rotate_reply(operation);
                        if answer == RotateReply::Accepted(operation) {
                            self.handle(Event::Rotate { operation }).await;
                        }
                        let _ = reply.send(answer);
                    }
                    Some(Request::Activate { operation, reply }) => {
                        let answer = self.line.activate_reply(operation);
                        if answer == ActivateReply::Accepted(operation) {
                            self.handle(Event::Activate { operation }).await;
                        }
                        let _ = reply.send(answer);
                    }
                    Some(Request::SetEnabled { enabled, reply }) => {
                        self.handle(Event::SetEnabled(enabled)).await;
                        let _ = reply.send(());
                    }
                    None => return,
                },
            }
        }
    }

    async fn handle(&mut self, event: Event) {
        let effects = self.line.handle(event);
        // 使えなくなったことを先に見せてから、切る指示を出す
        self.view.send_replace(self.view());
        for effect in effects {
            self.perform(effect).await;
        }
    }

    async fn perform(&mut self, effect: Effect) {
        match effect {
            Effect::Phone(command) => {
                let _ = self.commands.send(command).await;
            }
            Effect::CloseConnections => self.generation.send_modify(|g| *g += 1),
            Effect::Observe { token } => {
                let (observer, phone, families, inbox) =
                    (self.observer.clone(), self.phone.clone(), self.families.clone(), self.inbox.clone());
                tokio::spawn(async move {
                    let result = observer.observe(&*phone, &families).await;
                    let _ = inbox.send(Event::Observed { token, result }).await;
                });
            }
            Effect::Arm { slot, token, after } => {
                let inbox = self.inbox.clone();
                let timer = tokio::spawn(async move {
                    clock::sleep(after).await;
                    let _ = inbox.send(Event::Timer { slot, token }).await;
                });
                let old = match slot {
                    Slot::Step => &mut self.step,
                    Slot::Recheck => &mut self.recheck,
                };
                if let Some(old) = old.replace(timer.abort_handle()) {
                    old.abort();
                }
            }
            Effect::Publish(record) => self.log.push(&self.id, record),
            Effect::Save => {
                let saved = Saved { enabled: self.line.enabled(), tuning: self.line.tuning().clone() };
                let (store, id) = (self.store.clone(), self.id.clone());
                let result = tokio::task::spawn_blocking(move || store.set(&id, saved)).await;
                if let Ok(Err(e)) = result {
                    log(&format!("{}: state was not saved: {e}", self.id));
                }
            }
        }
    }
}
