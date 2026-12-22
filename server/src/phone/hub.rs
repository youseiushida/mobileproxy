//! 1 台のスマホを、その SIM を使う複数の回線で分け合う。同時に使える SIM は 1 つなので、使う回線は 1 つだけ。
//! どの回線を使うかは指示で決まり、再起動しても残る。スマホが別の SIM を使っていたら、指示された SIM へ戻す。

use super::{Order, Phone, Signal, Sim, SimId};
use crate::line::machine::{PhoneCommand, PhoneEvent};
use crate::log;
use crate::store::Store;
use std::sync::Arc;
use tokio::sync::mpsc;

/// 回線ごとの、スマホとのやり取りの接続。
pub struct Member {
    pub line: String,
    pub sim: SimId,
    pub events: mpsc::Sender<PhoneEvent>,
    pub commands: mpsc::Receiver<PhoneCommand>,
}

#[derive(Debug, PartialEq, Eq)]
enum Out {
    Line(usize, PhoneEvent),
    Phone(Order),
    /// 使う回線を保存する。
    Save(String),
}

/// 判断だけを行う。同じ通知の列からは、必ず同じ結果になる。
struct Hub {
    lines: Vec<(String, SimId)>,
    active: usize,
    saved: Option<String>,
    /// スマホが使える間だけ、その SIM の一覧。
    sims: Option<Vec<Sim>>,
}

impl Hub {
    fn carrier(&self, i: usize) -> Option<String> {
        self.sims.as_ref()?.iter().find(|s| s.id == self.lines[i].1).map(|s| s.carrier.to_string())
    }

    fn choose(&mut self, i: usize, out: &mut Vec<Out>) {
        self.active = i;
        if self.saved.as_deref() != Some(&self.lines[i].0) {
            self.saved = Some(self.lines[i].0.clone());
            out.push(Out::Save(self.lines[i].0.clone()));
        }
    }

    fn signal(&mut self, signal: Signal) -> Vec<Out> {
        let mut out = Vec::new();
        match signal {
            Signal::Up { cut, sims, data_sim } => {
                // 保存した回線、無ければ今のデータ用の SIM の回線、それも無ければ設定の最初の回線
                let saved = self.saved.as_ref().and_then(|line| self.lines.iter().position(|(id, _)| id == line));
                let current = data_sim.and_then(|sim| self.lines.iter().position(|(_, s)| *s == sim));
                self.choose(saved.or(current).unwrap_or(0), &mut out);
                self.sims = Some(sims);
                out.extend((0..self.lines.len()).filter(|i| *i != self.active).map(|i| Out::Line(i, PhoneEvent::Standby { reason: None })));
                match self.carrier(self.active) {
                    Some(sim) => out.extend([Out::Phone(Order::Select(self.lines[self.active].1)), Out::Line(self.active, PhoneEvent::Up { cut, sim })]),
                    None => out.push(Out::Line(self.active, PhoneEvent::Down { reason: "sim_absent".into() })),
                }
            }
            Signal::Down { reason } => {
                self.sims = None;
                out.extend((0..self.lines.len()).map(|i| Out::Line(i, PhoneEvent::Down { reason: reason.clone() })));
            }
            Signal::NetUp { net, sim } => {
                if sim.is_none_or(|sim| sim == self.lines[self.active].1) {
                    out.push(Out::Line(self.active, PhoneEvent::NetUp(net)));
                } else if self.carrier(self.active).is_some() {
                    // 別の SIM の回線。使う回線には渡さず、指示された SIM へ戻す
                    out.push(Out::Phone(Order::Select(self.lines[self.active].1)));
                }
            }
            Signal::Line(event) => out.push(Out::Line(self.active, event)),
        }
        out
    }

    fn command(&mut self, from: usize, command: PhoneCommand) -> Vec<Out> {
        let mut out = Vec::new();
        match command {
            PhoneCommand::Select if self.sims.is_none() => {}
            PhoneCommand::Select => match self.carrier(from) {
                None => out.push(Out::Line(from, PhoneEvent::Standby { reason: Some("sim_absent".into()) })),
                Some(sim) => {
                    if from != self.active {
                        out.push(Out::Line(self.active, PhoneEvent::Standby { reason: None }));
                        self.choose(from, &mut out);
                    }
                    out.extend([Out::Phone(Order::Select(self.lines[from].1)), Out::Line(from, PhoneEvent::Up { cut: vec![], sim })]);
                }
            },
            // 復帰の指示は、待機になった回線からでも通す。切れたままにしない
            PhoneCommand::Restore(_) => out.push(Out::Phone(Order::Line(command))),
            PhoneCommand::Cut { .. } if from == self.active => out.push(Out::Phone(Order::Line(command))),
            PhoneCommand::Cut { .. } => {}
        }
        out
    }
}

const QUEUE: usize = 64;

pub fn spawn(id: String, phone: Arc<dyn Phone>, members: Vec<Member>, store: Arc<Store>) {
    let (orders, order_rx) = mpsc::channel(QUEUE);
    let (signal_tx, mut signals) = mpsc::channel(QUEUE);
    let (merged, mut commands) = mpsc::channel(QUEUE);
    let mut hub = Hub { lines: Vec::new(), active: 0, saved: store.selected(&id), sims: None };
    let mut events = Vec::new();
    for (i, mut member) in members.into_iter().enumerate() {
        hub.lines.push((member.line, member.sim));
        events.push(member.events);
        let merged = merged.clone();
        tokio::spawn(async move {
            while let Some(command) = member.commands.recv().await {
                if merged.send((i, command)).await.is_err() {
                    return;
                }
            }
        });
    }
    tokio::spawn(async move { phone.run(order_rx, signal_tx).await });
    tokio::spawn(async move {
        loop {
            let out = tokio::select! {
                Some(signal) = signals.recv() => hub.signal(signal),
                Some((from, command)) = commands.recv() => hub.command(from, command),
                else => return,
            };
            for o in out {
                match o {
                    Out::Line(i, event) => drop(events[i].send(event).await),
                    Out::Phone(order) => drop(orders.send(order).await),
                    Out::Save(line) => {
                        let (store, id) = (store.clone(), id.clone());
                        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || store.select(&id, line)).await {
                            log(&format!("selected line was not saved: {e}"));
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::tuner::Method;
    use std::time::Duration;

    fn sim(id: SimId, carrier: i64) -> Sim {
        Sim { id, name: String::new(), carrier, embedded: true, active: true }
    }

    fn hub(saved: Option<&str>) -> Hub {
        Hub { lines: vec![("au".into(), 2), ("povo".into(), 1)], active: 0, saved: saved.map(Into::into), sims: None }
    }

    fn up(data_sim: Option<SimId>) -> Signal {
        Signal::Up { cut: vec![], sims: vec![sim(1, 10), sim(2, 20)], data_sim }
    }

    #[test]
    fn 使う回線は_保存_今のデータ用のsim_設定の最初の順で決める() {
        for (saved, data_sim, want) in [(Some("povo"), Some(2), 1), (None, Some(1), 1), (None, Some(9), 0), (None, None, 0), (Some("gone"), None, 0)] {
            let mut hub = hub(saved);
            let out = hub.signal(up(data_sim));
            let (line, sim, carrier) = [("au", 2, "20"), ("povo", 1, "10")][want];
            assert!(out.contains(&Out::Phone(Order::Select(sim))), "指示された SIM へ合わせる");
            assert!(out.contains(&Out::Line(want, PhoneEvent::Up { cut: vec![], sim: carrier.into() })));
            assert!(out.contains(&Out::Line(1 - want, PhoneEvent::Standby { reason: None })));
            assert_eq!(out.contains(&Out::Save(line.into())), saved != Some(line));
        }
    }

    #[test]
    fn 指示で切り替え_前の回線は待機にする() {
        let mut hub = hub(None);
        hub.signal(up(Some(2)));
        let out = hub.command(1, PhoneCommand::Select);
        let want = [
            Out::Line(0, PhoneEvent::Standby { reason: None }),
            Out::Save("povo".into()),
            Out::Phone(Order::Select(1)),
            Out::Line(1, PhoneEvent::Up { cut: vec![], sim: "10".into() }),
        ];
        assert_eq!(out, want);
        assert_eq!(hub.signal(Signal::NetUp { net: 5, sim: Some(1) }), [Out::Line(1, PhoneEvent::NetUp(5))]);
        assert_eq!(hub.signal(Signal::Line(PhoneEvent::RadioOff)), [Out::Line(1, PhoneEvent::RadioOff)]);
    }

    #[test]
    fn 別のsimの回線は渡さず_指示されたsimへ戻す() {
        let mut hub = hub(None);
        hub.signal(up(Some(2)));
        assert_eq!(hub.signal(Signal::NetUp { net: 5, sim: Some(1) }), [Out::Phone(Order::Select(2))]);
        assert_eq!(hub.signal(Signal::NetUp { net: 6, sim: None }), [Out::Line(0, PhoneEvent::NetUp(6))]);
    }

    #[test]
    fn スマホに無いsimへは切り替えない() {
        let mut hub = hub(None);
        hub.signal(Signal::Up { cut: vec![], sims: vec![sim(2, 20)], data_sim: Some(2) });
        assert_eq!(hub.command(1, PhoneCommand::Select), [Out::Line(1, PhoneEvent::Standby { reason: Some("sim_absent".into()) })]);
        let mut hub = self::hub(Some("povo"));
        let out = hub.signal(Signal::Up { cut: vec![], sims: vec![sim(2, 20)], data_sim: Some(2) });
        assert_eq!(out, [Out::Line(0, PhoneEvent::Standby { reason: None }), Out::Line(1, PhoneEvent::Down { reason: "sim_absent".into() })]);
    }

    #[test]
    fn 待機の回線からは_復帰の指示だけ通す() {
        let mut hub = hub(None);
        hub.signal(up(Some(2)));
        let cut = PhoneCommand::Cut { method: Method::Airplane, limit: Duration::ZERO };
        assert_eq!(hub.command(1, cut), []);
        assert_eq!(hub.command(0, cut), [Out::Phone(Order::Line(cut))]);
        let restore = PhoneCommand::Restore(Method::Airplane);
        assert_eq!(hub.command(1, restore), [Out::Phone(Order::Line(restore))]);
        assert_eq!(hub.signal(Signal::Down { reason: "usb_lost".into() }).len(), 2);
        assert_eq!(hub.command(1, PhoneCommand::Select), [], "スマホがいない間は切り替えない");
    }
}
