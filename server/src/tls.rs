//! TLS の暗号の実装を選ぶ所。

use std::sync::Arc;
use tokio_rustls::rustls::crypto::{CryptoProvider, ring};

/// ring が非推奨なのは、耐量子計算機暗号に対応していないため。脆弱性ではない。
/// ここで守るのは管理 API とグローバル IP の問い合わせだけで、利用者の通信は利用者自身の TLS が守る。
/// 対応している aws-lc-rs は、ビルドに別のツールが必要なので採らない。
#[allow(deprecated)]
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}
