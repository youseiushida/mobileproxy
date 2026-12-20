# 使うライブラリとツールの安全確認、実装で分かった adb の仕様

確認日: 2026-12-20〜21。

## 1. 結論

**使うのをやめるべき致命的な問題は見つからなかった。** 知っておくべき点が 1 つある。

- `ring` の `default_provider` は、rustls 0.23.48 から非推奨になった。理由は「耐量子計算機暗号に対応していない」([rustls 0.23.49](https://docs.rs/crate/rustls/0.23.49/source/src/crypto/ring/mod.rs) `src/crypto/ring/mod.rs` の `default_provider`)。今の時点で破れるという意味ではない。
- このリポジトリの TLS は、管理 API とグローバル IP の問い合わせだけに使う。利用者の通信は、利用者自身の TLS が守る。そこで使い続ける。理由は `server/src/tls.rs` に書いた。

## 2. 確かめたこと

| 対象 | 確かめ方 | 結果 |
|---|---|---|
| `server/Cargo.lock` の全ライブラリと、Kotlin の標準ライブラリ・コンパイラ 2.5.0 | [OSV](https://osv.dev/) にバージョン番号で照会(60 件) | 既知の脆弱性は該当なし |
| ビルド時に動くコード(`build.rs`): httparse 1.10.1、proc-macro2 1.0.107、quote 1.0.47、ring 0.17.14、rustls 0.23.49、serde・serde_core 1.0.230、serde_json 1.0.157、zmij 1.0.23 | ソースを読んだ | rustc のバージョンの確認と、出力用フォルダへの生成だけ。ring は C とアセンブリのコンパイル。外部との通信は無い |
| コンパイル中に動くマクロ: serde_derive 1.0.230、tokio-macros 2.7.2 | ソースを読んだ | 通信もファイルの書き込みも無い |
| Kotlin 2.5.0 の配布物 | [公式の配布ページ](https://github.com/JetBrains/kotlin/releases/tag/v2.5.0)の値と照合 | sha256 `eed3e0c994d7588d27f74e80c5623a97118006d78ed2c5bb756af97903815a27` で一致 |

バージョンは `Cargo.lock` で固定し、`--locked` でビルドする。mpxd 自身は `unsafe` を禁じている(`server/Cargo.toml`)。

未確認の点: 全ライブラリの全行を読んだわけではない。未公表の脆弱性は分からない。

## 3. adb の仕様

番号は `docs/public-sources/20261220_mobileproxy-design_android-adb-primitives.md` の続き。

| 記号 | 事実 | 根拠 |
|---|---|---|
| P17 | `exec:` で動かしたプロセスは、内部で疑似端末(PTY)につながれる。接続が閉じると、OS がプロセスに SIGHUP を送る | [adb ce023af](https://android.googlesource.com/platform/packages/modules/adb/+/ce023afef190b0cea7f8939e9dd5ee3ee79b137b/daemon/shell_service.cpp) `daemon/shell_service.cpp` 828-842 行 |
