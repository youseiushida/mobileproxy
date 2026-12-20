//! 待つ処理と時刻の取得は、ここだけに置く。長さは必ず呼び出し側が設定から渡す。
#![allow(clippy::disallowed_methods)]

use std::future::Future;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

pub struct Expired;

/// 期限までに終わらなければ中断する。
pub async fn within<T>(limit: Duration, work: impl Future<Output = T>) -> Result<T, Expired> {
    tokio::time::timeout(limit, work).await.map_err(|_| Expired)
}

pub fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
