//! IP を変える「方法」と「切っておく時間」の組み合わせを、回線ごとの結果から選ぶ。
//! 選び方は覚えた記録だけから決まる。

use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// モバイルデータのオン・オフ。電話と SMS は止まらない。
    Data,
    /// 機内モードのオン・オフ。
    Airplane,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    pub method: Method,
    #[serde(rename = "hold_ms", with = "millis")]
    pub hold: Duration,
}

mod millis {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;
    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_millis() as u64)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_millis)
    }
}

/// 軽い順に並べた候補。短い時間から、同じ時間なら設定に書いた方法の順。
pub fn ladder(methods: &[Method], holds: &[Duration]) -> Vec<Recipe> {
    let mut holds = holds.to_vec();
    holds.sort();
    holds.iter().flat_map(|&hold| methods.iter().map(move |&method| Recipe { method, hold })).collect()
}

/// 回線ごとに保存する記録。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tuning {
    /// SIM の事業者。変わったら記録を捨てる。
    pub sim: String,
    pub best: Option<Recipe>,
    /// `best` で続けて成功した回数。
    pub streak: u32,
}

impl Tuning {
    pub fn new(sim: String) -> Self {
        Self { sim, ..Self::default() }
    }

    /// 今回試す候補を、試す順に返す。
    pub fn plan(&self, ladder: &[Recipe], probe_lighter_every: u32) -> Vec<Recipe> {
        let known = self.best.and_then(|best| ladder.iter().position(|r| *r == best));
        let probe = probe_lighter_every > 0 && self.streak > 0 && self.streak.is_multiple_of(probe_lighter_every);
        let start = match known {
            Some(i) if probe => i.saturating_sub(1),
            Some(i) => i,
            None => 0,
        };
        ladder[start..].to_vec()
    }

    pub fn succeeded(&mut self, recipe: Recipe) {
        self.streak = if self.best == Some(recipe) { self.streak.saturating_add(1) } else { 1 };
        self.best = Some(recipe);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(method: Method, secs: u64) -> Recipe {
        Recipe { method, hold: Duration::from_secs(secs) }
    }

    fn rungs() -> Vec<Recipe> {
        ladder(&[Method::Data, Method::Airplane], &[Duration::from_secs(60), Duration::ZERO])
    }

    #[test]
    fn 短い時間から並ぶ() {
        use Method::*;
        assert_eq!(rungs(), [r(Data, 0), r(Airplane, 0), r(Data, 60), r(Airplane, 60)]);
    }

    #[test]
    fn 成功した候補から始める() {
        let mut t = Tuning::new("44051".into());
        assert_eq!(t.plan(&rungs(), 3).len(), 4);
        t.succeeded(r(Method::Airplane, 0));
        assert_eq!(t.plan(&rungs(), 3)[0], r(Method::Airplane, 0));
    }

    #[test]
    fn 決まった回数ごとに軽い候補を先に試す() {
        let mut t = Tuning::new(String::new());
        for _ in 0..3 {
            t.succeeded(r(Method::Airplane, 0));
        }
        assert_eq!(t.plan(&rungs(), 3)[..2], [r(Method::Data, 0), r(Method::Airplane, 0)]);
        t.succeeded(r(Method::Airplane, 0));
        assert_eq!(t.plan(&rungs(), 3)[0], r(Method::Airplane, 0));
    }

    #[test]
    fn 候補から消えた記録は使わない() {
        let mut t = Tuning::new(String::new());
        t.succeeded(r(Method::Airplane, 999));
        assert_eq!(t.plan(&rungs(), 3), rungs());
    }
}
