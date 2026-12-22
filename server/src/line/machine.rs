//! 回線の状態機械。入出力も時計も持たない。同じ通知の列からは、必ず同じ結果になる。

use super::tuner::{Method, Recipe, Tuning};
use serde::Serialize;
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

pub type NetId = u64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Ips {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipv4: Option<Ipv4Addr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<Ipv6Addr>,
}

impl Ips {
    pub fn set(&mut self, ip: IpAddr) {
        match ip {
            IpAddr::V4(ip) => self.ipv4 = Some(ip),
            IpAddr::V6(ip) => self.ipv6 = Some(ip),
        }
    }

    /// 種類ごとに、変わったかどうか。IPv6 は回線に割り当てられる先頭 64 ビットで比較する。
    fn changes(&self, new: &Ips) -> impl Iterator<Item = bool> {
        let v4 = self.ipv4.zip(new.ipv4).map(|(a, b)| a != b);
        let v6 = self.ipv6.zip(new.ipv6).map(|(a, b)| a.segments()[..4] != b.segments()[..4]);
        v4.into_iter().chain(v6)
    }

    fn all_changed(&self, new: &Ips) -> bool {
        let mut changes = self.changes(new).peekable();
        changes.peek().is_some() && changes.all(|c| c)
    }

    fn any_changed(&self, new: &Ips) -> bool {
        self.changes(new).any(|c| c)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Offline,
    /// 同じスマホの別の回線が使われている。指示があれば切り替える。
    Standby,
    /// この回線の SIM へ切り替えている。
    Switching,
    Waiting,
    Observing,
    Ready,
    Draining,
    Cutting,
    Holding,
    Restoring,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneEvent {
    /// スマホがこの回線の SIM を使い始めた。`sim` は SIM の通信会社。
    Up { cut: Vec<Method>, sim: String },
    /// スマホが別の回線の SIM を使っている。`reason` があれば、この回線へ切り替えられなかった理由。
    Standby { reason: Option<String> },
    Down { reason: String },
    NetUp(NetId),
    NetDown(NetId),
    /// 同じ回線のまま、端末側の IP が変わった。
    NetChanged(NetId),
    RadioOff,
    RadioOn,
    CommandFailed { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneCommand {
    /// `limit` が過ぎても復帰の指示が届かなければ、スマホが自分で回線を復帰させる。
    Cut { method: Method, limit: Duration },
    Restore(Method),
    /// この回線の SIM へ切り替える。
    Select,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// 現在の段階の期限。
    Step,
    /// 使用中の IP の再確認。
    Recheck,
}

#[derive(Clone, Debug)]
pub enum Event {
    Phone(PhoneEvent),
    Rotate { operation: u64 },
    Activate { operation: u64 },
    SetEnabled(bool),
    Connections(usize),
    Observed { token: u64, result: Result<Ips, String> },
    Timer { slot: Slot, token: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Phone(PhoneCommand),
    CloseConnections,
    Observe { token: u64 },
    Arm { slot: Slot, token: u64, after: Duration },
    Publish(Record),
    Save,
}

/// 外部へ通知するイベント。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Record {
    State {
        state: Phase,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    IpChanged { cause: Cause, old: Ips, new: Ips },
    ObserveFailed { message: String },
    RotationStarted { operation: u64 },
    RotationAttempt { operation: u64, #[serde(flatten)] recipe: Recipe, result: Attempt },
    RotationFinished {
        operation: u64,
        result: Outcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    ActivationStarted { operation: u64 },
    ActivationFinished {
        operation: u64,
        result: Activation,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Enabled { enabled: bool },
    PhoneError { message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Rotation,
    Unrequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Attempt {
    Changed,
    Unchanged,
    CutFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Changed,
    /// 候補をすべて試したが、変わらなかった。回線は使える。
    Unchanged,
    /// 途中で続けられなくなった。変わったかどうかは分からない。
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Activation {
    Activated,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub ladder: Vec<Recipe>,
    pub probe_lighter_every: u32,
    pub drain: Duration,
    pub cut: Duration,
    pub restore: Duration,
    pub select: Duration,
    pub observe_retry: Duration,
    pub recheck: Duration,
}

#[derive(Clone, Debug)]
struct Rotation {
    operation: u64,
    before: Ips,
    recipe: Recipe,
    rest: VecDeque<Recipe>,
    cut_failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RotateReply {
    Accepted(u64),
    /// すでに変更中。その操作の番号。
    Joined(u64),
    NotReady,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivateReply {
    Accepted(u64),
    /// すでに切り替え中。その操作の番号。
    Joined(u64),
    /// すでにこの回線が使われている。
    Active,
    NotReady,
}

pub struct Line {
    policy: Policy,
    phase: Phase,
    reason: Option<String>,
    enabled: bool,
    ips: Option<Ips>,
    tuning: Tuning,
    net: Option<NetId>,
    radio_off: bool,
    rotation: Option<Rotation>,
    activation: Option<u64>,
    connections: usize,
    /// 期限と確認に付ける番号。合わない通知は古いので捨てる。
    last_token: u64,
    step: u64,
    recheck: u64,
    observing: Option<u64>,
    recheck_due: bool,
    observe_failing: bool,
    out: Vec<Effect>,
}

impl Line {
    pub fn new(policy: Policy, enabled: bool, tuning: Tuning) -> Self {
        Self {
            policy,
            phase: Phase::Offline,
            reason: Some("starting".into()),
            enabled,
            ips: None,
            tuning,
            net: None,
            radio_off: false,
            rotation: None,
            activation: None,
            connections: 0,
            last_token: 0,
            step: 0,
            recheck: 0,
            observing: None,
            recheck_due: false,
            observe_failing: false,
            out: Vec::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn ips(&self) -> Option<Ips> {
        self.ips
    }
    pub fn tuning(&self) -> &Tuning {
        &self.tuning
    }
    pub fn operation(&self) -> Option<u64> {
        self.rotation.as_ref().map(|r| r.operation).or(self.activation)
    }

    /// 指示を受け付けるかどうか。受け付けるなら、続けて `handle(Event::Rotate)` を呼ぶ。
    pub fn rotate_reply(&self, operation: u64) -> RotateReply {
        match &self.rotation {
            Some(r) => RotateReply::Joined(r.operation),
            None if self.phase == Phase::Ready => RotateReply::Accepted(operation),
            None => RotateReply::NotReady,
        }
    }

    /// 指示を受け付けるかどうか。受け付けるなら、続けて `handle(Event::Activate)` を呼ぶ。
    pub fn activate_reply(&self, operation: u64) -> ActivateReply {
        match (self.phase, self.activation) {
            (_, Some(running)) => ActivateReply::Joined(running),
            (Phase::Standby, None) => ActivateReply::Accepted(operation),
            (Phase::Offline, None) => ActivateReply::NotReady,
            _ => ActivateReply::Active,
        }
    }

    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Phone(e) => self.phone(e),
            Event::Rotate { operation } => self.rotate(operation),
            Event::Activate { operation } => self.activate(operation),
            Event::SetEnabled(enabled) if enabled != self.enabled => {
                self.enabled = enabled;
                self.publish(Record::Enabled { enabled });
                self.out.push(Effect::Save);
            }
            Event::SetEnabled(_) => {}
            Event::Connections(n) => self.connections_changed(n),
            Event::Observed { token, result } if self.observing == Some(token) => {
                self.observing = None;
                self.observed(result);
            }
            Event::Observed { .. } => {}
            Event::Timer { slot: Slot::Step, token } if token == self.step => self.step_expired(),
            Event::Timer { slot: Slot::Recheck, token } if token == self.recheck => {
                self.recheck_due = true;
                self.recheck_if_used();
            }
            Event::Timer { .. } => {}
        }
        std::mem::take(&mut self.out)
    }

    fn phone(&mut self, event: PhoneEvent) {
        match event {
            PhoneEvent::Up { cut, sim } => {
                if self.tuning.sim != sim {
                    self.tuning = Tuning::new(sim);
                    self.out.push(Effect::Save);
                }
                self.net = None;
                self.radio_off = cut.contains(&Method::Airplane);
                for method in cut {
                    self.out.push(Effect::Phone(PhoneCommand::Restore(method)));
                }
                // 切り替えの途中なら、期限を付けたまま回線を待つ
                if self.phase != Phase::Switching {
                    self.enter(Phase::Waiting, None);
                }
            }
            PhoneEvent::Standby { reason } => {
                self.net = None;
                self.out.push(Effect::CloseConnections);
                if let (Phase::Cutting | Phase::Holding, Some(r)) = (self.phase, &self.rotation) {
                    self.out.push(Effect::Phone(PhoneCommand::Restore(r.recipe.method)));
                }
                self.finish(Outcome::Failed, Some(reason.as_deref().unwrap_or("standby")));
                self.enter(Phase::Standby, reason);
            }
            PhoneEvent::Down { reason } => {
                self.net = None;
                self.out.push(Effect::CloseConnections);
                self.finish(Outcome::Failed, Some("phone_lost"));
                if self.phase != Phase::Offline || self.reason.as_deref() != Some(&reason) {
                    self.enter(Phase::Offline, Some(reason));
                }
            }
            PhoneEvent::NetUp(net) => {
                self.net = Some(net);
                if matches!(self.phase, Phase::Waiting | Phase::Restoring | Phase::Observing | Phase::Switching) {
                    self.observe();
                }
            }
            PhoneEvent::NetDown(net) if self.net == Some(net) => {
                self.net = None;
                self.out.push(Effect::CloseConnections);
                match self.phase {
                    Phase::Cutting => self.hold_if_cut(),
                    // 戻った直後にまた切れることがある。もう一度、得るのを待つ
                    Phase::Observing if self.rotation.is_some() => self.await_restore(),
                    Phase::Observing if self.activation.is_some() => self.await_select(),
                    Phase::Ready | Phase::Observing | Phase::Draining => {
                        self.finish(Outcome::Failed, Some("line_lost"));
                        self.enter(Phase::Waiting, Some("line_lost".into()));
                    }
                    _ => {}
                }
            }
            PhoneEvent::NetDown(_) => {}
            PhoneEvent::NetChanged(net) => {
                if self.net == Some(net) && matches!(self.phase, Phase::Ready | Phase::Observing) {
                    self.start_observation();
                }
            }
            PhoneEvent::RadioOff => {
                self.radio_off = true;
                if self.phase == Phase::Cutting {
                    self.hold_if_cut();
                }
            }
            PhoneEvent::RadioOn => self.radio_off = false,
            PhoneEvent::CommandFailed { message } => {
                self.publish(Record::PhoneError { message });
                if self.phase == Phase::Cutting {
                    self.give_up_cut();
                } else if self.phase == Phase::Switching {
                    self.finish(Outcome::Failed, Some("select_failed"));
                    self.enter(Phase::Waiting, Some("select_failed".into()));
                }
            }
        }
    }

    fn activate(&mut self, operation: u64) {
        if self.phase != Phase::Standby {
            return;
        }
        self.activation = Some(operation);
        self.publish(Record::ActivationStarted { operation });
        self.out.push(Effect::Phone(PhoneCommand::Select));
        self.await_select();
    }

    fn await_select(&mut self) {
        self.enter(Phase::Switching, None);
        self.arm_step(self.policy.select);
    }

    fn rotate(&mut self, operation: u64) {
        let (Phase::Ready, Some(before)) = (self.phase, self.ips) else { return };
        let mut rest: VecDeque<_> = self.tuning.plan(&self.policy.ladder, self.policy.probe_lighter_every).into();
        let Some(recipe) = rest.pop_front() else { return };
        self.rotation = Some(Rotation { operation, before, recipe, rest, cut_failed: false });
        self.publish(Record::RotationStarted { operation });
        self.enter(Phase::Draining, None);
        if self.connections == 0 { self.cut() } else { self.arm_step(self.policy.drain) }
    }

    fn connections_changed(&mut self, n: usize) {
        let opened = n > self.connections;
        self.connections = n;
        if n == 0 && self.phase == Phase::Draining {
            self.cut();
        } else if opened {
            self.recheck_if_used();
        }
    }

    fn step_expired(&mut self) {
        match self.phase {
            Phase::Draining => {
                self.out.push(Effect::CloseConnections);
                self.cut();
            }
            Phase::Cutting => self.give_up_cut(),
            Phase::Holding => self.restore(),
            Phase::Restoring => {
                let method = self.rotation.as_ref().map(|r| r.recipe.method);
                self.finish(Outcome::Failed, Some("restore_timeout"));
                self.enter(Phase::Waiting, Some("restore_timeout".into()));
                // コマンドが届いていなかった場合に備え、もう一度復帰を指示する
                self.out.extend(method.map(|m| Effect::Phone(PhoneCommand::Restore(m))));
            }
            Phase::Observing => self.start_observation(),
            Phase::Switching => {
                self.finish(Outcome::Failed, Some("select_timeout"));
                self.enter(Phase::Waiting, Some("select_timeout".into()));
            }
            Phase::Offline | Phase::Standby | Phase::Waiting | Phase::Ready => {}
        }
    }

    fn cut(&mut self) {
        let Some(r) = &self.rotation else { return };
        let Recipe { method, hold } = r.recipe;
        // 復帰の指示は、遅くとも切れるのを待つ期限と切っておく時間の後に出る。そこから戻るまでの期限を足せば、ぶつからない
        let limit = self.policy.cut + hold + self.policy.restore;
        self.out.push(Effect::Phone(PhoneCommand::Cut { method, limit }));
        self.enter(Phase::Cutting, None);
        self.arm_step(self.policy.cut);
    }

    /// 切れたことを示す通知が揃ったら、切っておく時間に入る。
    fn hold_if_cut(&mut self) {
        let Some(recipe) = self.rotation.as_ref().map(|r| r.recipe) else { return };
        if self.net.is_some() || (recipe.method == Method::Airplane && !self.radio_off) {
            return;
        }
        if recipe.hold.is_zero() {
            self.restore();
        } else {
            self.enter(Phase::Holding, None);
            self.arm_step(recipe.hold);
        }
    }

    fn give_up_cut(&mut self) {
        if let Some(r) = &mut self.rotation {
            r.cut_failed = true;
        }
        let still_up = self.net.is_some();
        self.restore();
        // 切れなかったのなら、新しい回線の知らせは来ない
        if still_up {
            self.observe();
        }
    }

    fn restore(&mut self) {
        let Some(r) = &self.rotation else { return };
        self.out.push(Effect::Phone(PhoneCommand::Restore(r.recipe.method)));
        self.await_restore();
    }

    fn await_restore(&mut self) {
        self.enter(Phase::Restoring, None);
        self.arm_step(self.policy.restore);
    }

    fn observe(&mut self) {
        self.enter(Phase::Observing, None);
        self.start_observation();
    }

    fn start_observation(&mut self) {
        let token = self.token();
        self.observing = Some(token);
        self.out.push(Effect::Observe { token });
    }

    fn observed(&mut self, result: Result<Ips, String>) {
        let new = match result {
            Ok(ips) => {
                self.observe_failing = false;
                ips
            }
            Err(message) => {
                if !std::mem::replace(&mut self.observe_failing, true) {
                    self.publish(Record::ObserveFailed { message });
                }
                return match self.phase {
                    Phase::Observing => self.arm_step(self.policy.observe_retry),
                    _ => self.arm_recheck(),
                };
            }
        };
        let cause = if self.rotation.is_some() { Cause::Rotation } else { Cause::Unrequested };
        if let Some(old) = self.ips.replace(new).filter(|old| old.any_changed(&new)) {
            self.publish(Record::IpChanged { cause, old, new });
        }
        if self.phase != Phase::Observing {
            return self.arm_recheck();
        }
        if let Some(mut r) = self.rotation.take() {
            let changed = r.before.all_changed(&new);
            let result = match (changed, r.cut_failed) {
                (true, _) => Attempt::Changed,
                (false, true) => Attempt::CutFailed,
                (false, false) => Attempt::Unchanged,
            };
            self.publish(Record::RotationAttempt { operation: r.operation, recipe: r.recipe, result });
            if changed {
                self.tuning.succeeded(r.recipe);
                self.out.push(Effect::Save);
            } else if let Some(next) = r.rest.pop_front() {
                r.recipe = next;
                r.cut_failed = false;
                self.rotation = Some(r);
                return self.cut();
            }
            self.rotation = Some(r);
            self.finish(if changed { Outcome::Changed } else { Outcome::Unchanged }, None);
        }
        if let Some(operation) = self.activation.take() {
            self.publish(Record::ActivationFinished { operation, result: Activation::Activated, reason: None });
        }
        self.enter(Phase::Ready, None);
        self.arm_recheck();
    }

    fn finish(&mut self, result: Outcome, reason: Option<&str>) {
        if let Some(r) = self.rotation.take() {
            self.publish(Record::RotationFinished { operation: r.operation, result, reason: reason.map(Into::into) });
        }
        // 切り替えが成功するのは、IP を確認できたときだけ。ここへ来るのは失敗
        if let Some(operation) = self.activation.take() {
            self.publish(Record::ActivationFinished { operation, result: Activation::Failed, reason: reason.map(Into::into) });
        }
    }

    /// 使われている間だけ確かめる。使われていなければ、次に使われたときまで待つ。
    fn recheck_if_used(&mut self) {
        if self.phase == Phase::Ready && self.recheck_due && self.connections > 0 && self.observing.is_none() {
            self.recheck_due = false;
            self.start_observation();
        }
    }

    fn enter(&mut self, phase: Phase, reason: Option<String>) {
        self.phase = phase;
        self.reason = reason.clone();
        self.step = self.token(); // 前の段階の期限を無効にする
        self.recheck = self.token();
        self.recheck_due = false;
        self.observing = None;
        self.publish(Record::State { state: phase, reason });
    }

    fn arm_step(&mut self, after: Duration) {
        self.step = self.token();
        self.out.push(Effect::Arm { slot: Slot::Step, token: self.step, after });
    }

    fn arm_recheck(&mut self) {
        self.recheck = self.token();
        self.recheck_due = false;
        self.out.push(Effect::Arm { slot: Slot::Recheck, token: self.recheck, after: self.policy.recheck });
    }

    fn token(&mut self) -> u64 {
        self.last_token += 1;
        self.last_token
    }

    fn publish(&mut self, record: Record) {
        self.out.push(Effect::Publish(record));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tuner::ladder;
    use super::Effect::{Arm, CloseConnections, Observe, Phone, Publish, Save};
    use super::*;
    use Method::{Airplane, Data};

    const ZERO: Duration = Duration::ZERO;
    const HOLD: Duration = Duration::from_secs(60);

    fn policy(holds: &[Duration]) -> Policy {
        let s = Duration::from_secs;
        Policy {
            ladder: ladder(&[Data, Airplane], holds),
            probe_lighter_every: 50,
            drain: s(1),
            cut: s(2),
            restore: s(3),
            select: s(6),
            observe_retry: s(4),
            recheck: s(5),
        }
    }

    fn ips(n: u8) -> Ips {
        Ips { ipv4: Some([203, 0, 113, n].into()), ipv6: Some([0x2001, 0xdb8, 0, n.into(), 0, 0, 0, 1].into()) }
    }

    /// 通知を順に流し、記録を集める。期限と確認は、直近に出された番号を使う。
    struct Run {
        line: Line,
        effects: Vec<Effect>,
    }

    impl Run {
        fn new(holds: &[Duration]) -> Self {
            Self { line: Line::new(policy(holds), true, Tuning::default()), effects: vec![] }
        }
        fn ready(holds: &[Duration]) -> Self {
            let mut run = Self::new(holds);
            run.phone(PhoneEvent::Up { cut: vec![], sim: "44051".into() });
            run.phone(PhoneEvent::NetUp(1));
            run.observe(Ok(ips(1)));
            assert_eq!(run.line.phase(), Phase::Ready);
            run.effects.clear();
            run
        }
        fn send(&mut self, e: Event) {
            let out = self.line.handle(e);
            self.effects.extend(out);
        }
        fn phone(&mut self, e: PhoneEvent) {
            self.send(Event::Phone(e));
        }
        fn observe(&mut self, result: Result<Ips, String>) {
            let token = self.effects.iter().rev().find_map(|e| match e { Observe { token } => Some(*token), _ => None }).unwrap();
            self.send(Event::Observed { token, result });
        }
        fn expire(&mut self, want: Slot) {
            let token = self.effects.iter().rev().find_map(|e| match e { Arm { slot, token, .. } if *slot == want => Some(*token), _ => None }).unwrap();
            self.send(Event::Timer { slot: want, token });
        }
        fn commands(&self) -> Vec<Command> {
            let command = |e: &Effect| match *e {
                Phone(PhoneCommand::Cut { method, .. }) => Some(Cut(method)),
                Phone(PhoneCommand::Restore(method)) => Some(Restore(method)),
                _ => None,
            };
            self.effects.iter().filter_map(command).collect()
        }
        fn outcomes(&self) -> Vec<(Outcome, Option<String>)> {
            self.effects.iter().filter_map(|e| match e { Publish(Record::RotationFinished { result, reason, .. }) => Some((*result, reason.clone())), _ => None }).collect()
        }
    }

    #[derive(Debug, PartialEq)]
    enum Command {
        Cut(Method),
        Restore(Method),
    }
    use Command::{Cut, Restore};

    fn activations(run: &Run) -> Vec<(Activation, Option<String>)> {
        run.effects.iter().filter_map(|e| match e { Publish(Record::ActivationFinished { result, reason, .. }) => Some((*result, reason.clone())), _ => None }).collect()
    }

    #[test]
    fn 待機中の回線は_指示で切り替え_ipを確認できたら成功とする() {
        let mut run = Run::ready(&[ZERO]);
        run.phone(PhoneEvent::Standby { reason: None });
        assert_eq!(run.line.phase(), Phase::Standby);
        assert!(run.effects.contains(&CloseConnections));
        assert_eq!(run.line.rotate_reply(1), RotateReply::NotReady);
        assert_eq!(run.line.activate_reply(5), ActivateReply::Accepted(5));
        run.send(Event::Activate { operation: 5 });
        assert!(run.effects.contains(&Phone(PhoneCommand::Select)));
        assert_eq!((run.line.phase(), run.line.activate_reply(6)), (Phase::Switching, ActivateReply::Joined(5)));
        run.phone(PhoneEvent::Up { cut: vec![], sim: "44051".into() });
        assert_eq!(run.line.phase(), Phase::Switching, "回線を得るまでは切り替え中");
        run.phone(PhoneEvent::NetUp(2));
        run.phone(PhoneEvent::NetDown(2));
        assert_eq!(run.line.phase(), Phase::Switching, "得た直後に切れたら、もう一度待つ");
        run.phone(PhoneEvent::NetUp(3));
        assert!(activations(&run).is_empty());
        run.observe(Ok(ips(2)));
        assert_eq!(activations(&run), [(Activation::Activated, None)]);
        assert_eq!((run.line.phase(), run.line.activate_reply(7)), (Phase::Ready, ActivateReply::Active));
    }

    #[test]
    fn 切り替えられなければ失敗とし_理由を残す() {
        for (event, phase, reason) in [
            (None, Phase::Waiting, "select_timeout"),
            (Some(PhoneEvent::CommandFailed { message: "x".into() }), Phase::Waiting, "select_failed"),
            (Some(PhoneEvent::Standby { reason: Some("sim_absent".into()) }), Phase::Standby, "sim_absent"),
            (Some(PhoneEvent::Down { reason: "usb_absent".into() }), Phase::Offline, "phone_lost"),
        ] {
            let mut run = Run::ready(&[ZERO]);
            run.phone(PhoneEvent::Standby { reason: None });
            run.send(Event::Activate { operation: 5 });
            match event {
                Some(e) => run.phone(e),
                None => run.expire(Slot::Step),
            }
            assert_eq!(activations(&run), [(Activation::Failed, Some(reason.to_string()))]);
            assert_eq!(run.line.phase(), phase);
        }
    }

    #[test]
    fn 切っている途中で待機になったら_先に復帰させる() {
        let mut run = Run::ready(&[HOLD]);
        run.send(Event::Rotate { operation: 1 });
        run.phone(PhoneEvent::Standby { reason: None });
        assert_eq!(run.commands(), [Cut(Data), Restore(Data)]);
        assert_eq!(run.outcomes(), [(Outcome::Failed, Some("standby".into()))]);
    }

    #[test]
    fn データで変わらなければ機内モードへ進み_次からはそれで始める() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 7 });
        run.phone(PhoneEvent::NetDown(1));
        run.phone(PhoneEvent::NetUp(2));
        run.observe(Ok(ips(1)));
        assert_eq!(run.line.phase(), Phase::Cutting);
        run.phone(PhoneEvent::NetDown(2));
        assert_eq!(run.line.phase(), Phase::Cutting, "機内モードでは無線の停止も待つ");
        run.phone(PhoneEvent::RadioOff);
        run.phone(PhoneEvent::RadioOn);
        run.phone(PhoneEvent::NetUp(3));
        run.observe(Ok(ips(2)));
        assert_eq!(run.commands(), [Cut(Data), Restore(Data), Cut(Airplane), Restore(Airplane)]);
        assert_eq!(run.outcomes(), [(Outcome::Changed, None)]);
        assert_eq!((run.line.phase(), run.line.ips()), (Phase::Ready, Some(ips(2))));
        assert!(run.effects.contains(&Save));
        run.effects.clear();
        run.send(Event::Rotate { operation: 8 });
        assert_eq!(run.commands(), [Cut(Airplane)]);
    }

    #[test]
    fn 片方の種類だけの変化は成功とみなさない() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 1 });
        run.phone(PhoneEvent::NetDown(1));
        run.phone(PhoneEvent::NetUp(2));
        let half = Ips { ipv4: ips(9).ipv4, ..ips(1) };
        run.observe(Ok(half));
        assert!(run.effects.contains(&Publish(Record::IpChanged { cause: Cause::Rotation, old: ips(1), new: half })));
        assert!(run.outcomes().is_empty());
        assert_eq!(run.line.phase(), Phase::Cutting);
    }

    #[test]
    fn 候補が尽きたら変わらなかったと報告し_使える状態にする() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 1 });
        for net in 1..=2 {
            run.phone(PhoneEvent::NetDown(net));
            run.phone(PhoneEvent::RadioOff);
            run.phone(PhoneEvent::NetUp(net + 1));
            run.observe(Ok(ips(1)));
        }
        assert_eq!(run.outcomes(), [(Outcome::Unchanged, None)]);
        assert_eq!(run.line.phase(), Phase::Ready);
    }

    #[test]
    fn 切れなくても必ず復帰させる() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 1 });
        run.expire(Slot::Step);
        assert_eq!(run.commands(), [Cut(Data), Restore(Data)]);
        assert_eq!(run.line.phase(), Phase::Observing, "回線は切れていないので、新しい回線を待たない");
    }

    #[test]
    fn 戻らなければ失敗とし_もう一度復帰を指示して待ち続ける() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 1 });
        run.phone(PhoneEvent::NetDown(1));
        run.expire(Slot::Step);
        assert_eq!(run.commands(), [Cut(Data), Restore(Data), Restore(Data)]);
        assert_eq!(run.outcomes(), [(Outcome::Failed, Some("restore_timeout".into()))]);
        run.phone(PhoneEvent::NetUp(2));
        run.observe(Ok(ips(2)));
        assert_eq!(run.line.phase(), Phase::Ready);
    }

    #[test]
    fn 切っておく時間は切れた後に数える() {
        let mut run = Run::ready(&[HOLD]);
        run.send(Event::Rotate { operation: 1 });
        assert!(!run.effects.iter().any(|e| matches!(e, Arm { after, .. } if *after == HOLD)));
        run.phone(PhoneEvent::NetDown(1));
        assert!(run.effects.iter().any(|e| matches!(e, Arm { after, .. } if *after == HOLD)));
        assert_eq!(run.commands(), [Cut(Data)]);
        run.expire(Slot::Step);
        assert_eq!(run.commands(), [Cut(Data), Restore(Data)]);
        let limit = Duration::from_secs(2 + 60 + 3);
        assert!(run.effects.contains(&Phone(PhoneCommand::Cut { method: Data, limit })), "切っておく時間より先に、スマホが復帰させない");
    }

    #[test]
    fn 使用中の接続が終わるのを待ち_期限が来たら閉じる() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Connections(2));
        run.send(Event::Rotate { operation: 1 });
        assert_eq!(run.line.phase(), Phase::Draining);
        run.send(Event::Connections(1));
        assert!(run.commands().is_empty());
        run.expire(Slot::Step);
        assert!(run.effects.contains(&CloseConnections));
        assert_eq!(run.commands(), [Cut(Data)]);
    }

    #[test]
    fn 切れたまま現れた端末は_まず復帰させる() {
        let mut run = Run::new(&[ZERO]);
        run.phone(PhoneEvent::Up { cut: vec![Airplane], sim: "44051".into() });
        assert_eq!(run.commands(), [Restore(Airplane)]);
    }

    #[test]
    fn 確認できないうちは使える状態にせず_失敗とも言わない() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 1 });
        run.phone(PhoneEvent::NetDown(1));
        run.phone(PhoneEvent::NetUp(2));
        run.observe(Err("timeout".into()));
        run.expire(Slot::Step);
        run.observe(Err("timeout".into()));
        assert_eq!(run.line.phase(), Phase::Observing);
        assert!(run.outcomes().is_empty());
        let failures = run.effects.iter().filter(|e| matches!(e, Publish(Record::ObserveFailed { .. }))).count();
        assert_eq!(failures, 1, "続けて失敗しても、知らせるのは 1 回");
        run.expire(Slot::Step);
        run.observe(Ok(ips(2)));
        assert_eq!(run.outcomes(), [(Outcome::Changed, None)]);
    }

    #[test]
    fn 指示していない変化を_使われているときだけ見つける() {
        let mut run = Run::new(&[ZERO]);
        run.phone(PhoneEvent::Up { cut: vec![], sim: String::new() });
        run.phone(PhoneEvent::NetUp(1));
        run.observe(Ok(ips(1)));
        let observed = |run: &Run| run.effects.iter().filter(|e| matches!(e, Observe { .. })).count();
        run.expire(Slot::Recheck);
        assert_eq!(observed(&run), 1, "使われていなければ問い合わせない");
        run.send(Event::Connections(1));
        assert_eq!(observed(&run), 2);
        run.observe(Ok(ips(2)));
        assert!(run.effects.contains(&Publish(Record::IpChanged { cause: Cause::Unrequested, old: ips(1), new: ips(2) })));
        assert_eq!(run.line.phase(), Phase::Ready);
    }

    #[test]
    fn 古い番号の通知は捨てる() {
        let mut run = Run::ready(&[ZERO]);
        run.send(Event::Rotate { operation: 1 });
        run.send(Event::Timer { slot: Slot::Step, token: 1 });
        run.send(Event::Observed { token: 1, result: Ok(ips(5)) });
        run.phone(PhoneEvent::NetDown(99));
        assert_eq!(run.line.phase(), Phase::Cutting);
    }

    /// どんな順番で通知が来ても、切ったままにならず、使えないのに使えるとは言わない。
    #[test]
    fn でたらめな順番でも守ることは守る() {
        let mut seed = 1u64;
        let mut next = move |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..300 {
            let mut run = Run::new(&[ZERO, HOLD]);
            let (mut cut, mut net, mut step, mut token, mut rotations) = (None, None, 0, 0, 0);
            for i in 0..200 {
                let event = match next(15) {
                    13 => {
                        net = None;
                        // スマホがいない間に切れたままになった分は、使う回線が現れたときに復帰させる
                        if run.line.phase() == Phase::Offline {
                            cut = None;
                        }
                        Event::Phone(PhoneEvent::Standby { reason: None })
                    }
                    14 => Event::Activate { operation: i },
                    0 => Event::Phone(PhoneEvent::Up { cut: cut.into_iter().collect(), sim: "1".into() }),
                    1 => { net = None; Event::Phone(PhoneEvent::Down { reason: "usb".into() }) }
                    2 | 3 => { net = Some(i); Event::Phone(PhoneEvent::NetUp(i)) }
                    4 | 5 => match net.take() { Some(n) => Event::Phone(PhoneEvent::NetDown(n)), None => continue },
                    6 => Event::Phone(PhoneEvent::RadioOff),
                    7 => Event::Phone(PhoneEvent::RadioOn),
                    8 => Event::Connections(next(3) as usize),
                    9 => Event::Timer { slot: Slot::Step, token: step },
                    10 => Event::Phone(PhoneEvent::CommandFailed { message: "x".into() }),
                    11 => Event::Rotate { operation: i },
                    _ => Event::Observed { token, result: if next(4) == 0 { Err("x".into()) } else { Ok(ips(next(3) as u8)) } },
                };
                if matches!(event, Event::Phone(PhoneEvent::Up { .. })) {
                    net = None;
                }
                for effect in run.line.handle(event) {
                    match effect {
                        Phone(PhoneCommand::Cut { method: m, .. }) => { assert_eq!(cut, None, "復帰させる前に次を切らない"); cut = Some(m) }
                        Phone(PhoneCommand::Restore(_)) => cut = None,
                        Arm { slot: Slot::Step, token: t, .. } => step = t,
                        Observe { token: t } => token = t,
                        Publish(Record::RotationStarted { .. } | Record::ActivationStarted { .. }) => rotations += 1,
                        Publish(Record::RotationFinished { .. } | Record::ActivationFinished { .. }) => rotations -= 1,
                        _ => {}
                    }
                }
                let phase = run.line.phase();
                if !matches!(phase, Phase::Cutting | Phase::Holding | Phase::Offline) {
                    assert_eq!(cut, None, "{phase:?} なのに切れたまま");
                }
                if phase == Phase::Ready {
                    assert!(net.is_some() && run.line.ips().is_some());
                }
                assert_eq!(rotations, run.line.operation().is_some() as i32, "始めた操作は必ず 1 回だけ終わる");
            }
        }
    }
}
