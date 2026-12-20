# G. adb 経由の基盤技術と計測

調査日: 2026-12-20。対象は 7 件。コードを読んだだけで、ビルドも実行もしていない。
「推測」と書いたものは、コードから考えた結果で、動かして確かめていない。
根拠の `ファイル:行` は各リポジトリのルートからの相対パス。長いパスは各節の「略記」で縮めた。

この組で分かったことの要約:

| 知りたかったこと | 分かったこと |
|---|---|
| APK なしで shell 権限の常駐プロセスを作れるか | 作れる。scrcpy が `app_process` で行っている |
| そのプロセスから `requestNetwork` を使えるか | **scrcpy は使っていない。この組に証拠は無い** |
| PC が切れたことをどう知るか | ソケットや標準入力の EOF。ポーリングは不要 |
| 異常終了の後始末 | 別プロセスを親と標準入力でつなぎ、EOF を合図に戻す |
| adb のトンネルがつながったか | `connect` の成功では分からない。相手から 1 バイト届いて初めて成功とする |
| USB-NCM と adb と Wi-Fi の速度比較 | **実測は見つからなかった** |
| IP の変化と再接続時間の計測方法 | mobile-proxy-tester が参考になる。ただし時間の計測方法に問題がある |

---

### Genymobile/scrcpy

Android の画面を PC に映して操作するツール。広く使われている完成品。ここでは映像と音声を除き、shell 権限の常駐プロセスと adb 接続の作りだけを見た。

- **基本**
  - https://github.com/Genymobile/scrcpy / 読んだコミット `3d624f8bab1295f3e8afc104296024128f62189a` / 2026-12-12 / バージョン 5.1(`server/build.gradle:13`)
  - 端末側は Java、PC 側は C。388 ファイル。Apache-2.0
  - 略記: `S/` = `server/src/main/java/com/genymobile/scrcpy/`

- **構成**: PC が jar を端末へ送り、`adb shell` から `app_process` で起動する。両者は adb のトンネル越しに抽象 Unix ソケットでつながる。1 プロセスが 1 台を受け持つ。

- **APK なしの常駐プロセスの作り方**
  - `CLASSPATH=<jar> app_process / <クラス名>` で起動する(`doc/develop.md:73-87`, `app/src/server.c:216-253`)。jar の中身は署名なしの APK。
  - 置き場所は `/data/local/tmp`。shell は書けるが、他のアプリは書けない。だから中身をすり替えられない(`doc/develop.md:80-82`)。
  - 毎回 push する(`app/src/server.c:57-70`)。起動後に端末側が自分の jar を消す(`S/CleanUp.java:174-180,194`)。
  - PC と端末のバージョンが完全に一致しないと起動しない(`S/Options.java:334-336`, `doc/develop.md:119-125`)。
  - root で動いていたら shell(UID 2000)に落とす(`S/Server.java:278-289`)。
  - 終了は必ず `System.exit`。Android の内部スレッドが残り、プロセスが終わらないことがあるため(`S/Server.java:211-224`)。
  - メインの Looper は、そのままでは止められない。リフレクションで差し替えている(`S/Server.java:196-209`)。

- **ダミーの Context**
  - `ActivityThread` をリフレクションで作り、システムの Context を取り出す(`S/Workarounds.java:31-51,137-146`)。
  - それを包み、パッケージ名を `com.android.shell` と名乗る(`S/FakeContext.java:19,60-101`)。
  - `getSystemService` で得た管理クラスの中の Context は、クリップボード、Samsung の semclipboard、activity の 3 つだけ差し替える(`S/FakeContext.java:103-126`)。
  - 他は `ServiceManager.getService` と `Stub.asInterface` で Binder を直接取る(`S/wrappers/ServiceManager.java:40-48`)。

- **ConnectivityManager は使っていない**
  - `server/src` を `ConnectivityManager`、`requestNetwork`、`NetworkCallback`、`IConnectivity`、`TelephonyManager` で検索した。該当なし。`android.net` は `Uri` とローカルソケットだけ。
  - したがって「shell のプロセスから `requestNetwork` で携帯回線を掴める」ことの根拠にはならない。実機で確かめる必要がある。
  - 推測: ダミーの Context から得た ConnectivityManager は、中の Context がシステムのまま残る。パッケージ名と UID が合わず拒まれるおそれがある。上の 3 つと同じ差し替えか、`CameraManager` のようにダミーの Context を渡して作る方法(`S/wrappers/ServiceManager.java:101-111`)が要りそう。

- **shell プロセスで通知(コールバック)を受けられるか**
  - 受けられる例はある。クリップボード(`S/control/Controller.java:144-163`)、画面の変化(`S/wrappers/DisplayManager.java:204-242`)。
  - 知らないメソッドが呼ばれても落ちないようにしている。`AbstractMethodError` を捕まえて、空の応答を書く(`S/wrappers/DisplayWindowListener.java:26-36`)。
  - **通知は、エラーもなく届かなくなることがある。** Android 14 では `DisplayListener` が何も送らない不具合があり、直接は検出できない。Android 15 の更新でまた壊れた(`S/display/DisplayMonitor.java:22-26`)。作者は別の通知に切り替えた。

- **PC が切れたことの検出(端末側)**
  - 制御スレッドが読み込みで待つ。切れると例外になり、それを「正常な終わり」として扱う(`S/control/Controller.java:279-291,321-330`)。
  - そこからメインの Looper を止め、停止 → ソケットを shutdown → スレッドを待つ → 後始末、の順に進む(`S/Server.java:48-65,170-193`)。
  - 書き込み側は EPIPE で気付く(`S/util/IO.java:71-87`)。相手が読まないときに備え、映像と音声だけ送信期限が 10 秒(`S/device/DesktopConnection.java:22,105-111`)。10 秒の理由は書かれていない。

- **異常終了の後始末**
  - 端末が外れるとサーバーは強制終了される(`S/CleanUp.java:18-22`)。だから別の `app_process` を先に起動し、戻す値を引数で渡す(`S/CleanUp.java:125-142`)。
  - 子は `setsid()` で親から離れる。「端末によっては親と一緒に終わらされる」ため(`S/CleanUp.java:187-193`)。
  - 子は標準入力を読んで待つ。-1 か例外なら親プロセスが終了したと見なし、設定を戻す(`S/CleanUp.java:210-222`)。**ポーリングも固定時間の待機も無い。**
  - 弱点(コードの順番から分かること): 設定を変えた後で子を起動している(`S/CleanUp.java:54-119`)。その間に終了すると戻らない。端末の再起動にも対応しない。

- **adb reverse と forward の使い分け**
  - 既定は reverse。PC が先に待ち受け、端末がつなぎに来る。だから再試行が不要(`app/src/adb/adb_tunnel.c:30-35`, `doc/develop.md:49-57`)。
  - 失敗したら forward に切り替える(`app/src/adb/adb_tunnel.c:132-146`)。古い Android で `adb connect` 経由だと reverse が使えない(`FAQ.md:82-89`)。
  - **forward は、端末で誰も待っていなくても connect が成功する。** そこで端末が 1 バイト送り、PC はそれを読めたら成功とする(`app/src/server.c:493-510`, `S/device/DesktopConnection.java:66-92`, `doc/develop.md:331-334`)。
  - つながったら、すぐトンネルの登録を消す(`app/src/server.c:720-722`)。
  - 端末側がつなぐ前に終了したら、プロセスの監視が accept を中断する。永久に待たない(`app/src/server.c:772-785`)。
  - 停止はソケットを閉じて 1 秒待ち、だめなら adb を強制終了する。端末がスリープしていると、ソケットを閉じても待機が解けない機種がある(`app/src/server.c:1142-1173`)。

- **認証**: 無い。ソケット名に 31 ビットの乱数が入る(`app/src/server.c:1085-1092`)。目的は名前の衝突を避けること(`doc/develop.md:319-320`)。相手の UID は確かめず、先につないだ者が通る。

- **複数台と復帰**: 再接続はしない。切れたら終わる(`app/src/scrcpy.c:100-107`)。端末はシリアル番号で選ぶ(`app/src/adb/adb.c:519-665`)。未認可の端末は別扱いで知らせる(`app/src/adb/adb.c:552-572`)。

- **バージョンとメーカーごとの回避策**(網羅ではない)

  | 対象 | 内容 | 場所 |
  |---|---|---|
  | Samsung、Android 12 以上 | ConfigurationController を先に用意 | `S/Workarounds.java:58-65` |
  | ONYX | アプリ情報を埋めると壊れるので飛ばす | `S/Workarounds.java:67-73` |
  | Honor、Android 14 | 画面の電源の扱いを変える | `S/device/Device.java:147-155` |
  | 一部の機種 | 「USB デバッグ(セキュリティ設定)」と再起動が必要 | `FAQ.md:157-163` |
  | Android のバージョンの違い | 隠し API の引数違いを順に試す | `S/wrappers/ContentProvider.java:53-76`, `S/wrappers/ActivityManager.java:47-59`, `S/wrappers/PowerManager.java:29-38,54-65` |

  Pixel 専用の回避策は、読んだ範囲には無かった。

- **ハードコードされた値**(どれも根拠の記載は見つからなかった)

  | 値 | 用途 | 場所 |
  |---|---|---|
  | 100 回 × 100 ms | forward のときの接続の再試行 | `app/src/server.c:667-670` |
  | 10 秒 | 映像・音声の送信期限 | `S/device/DesktopConnection.java:22` |
  | 1 秒 | 停止を待つ時間 | `app/src/server.c:1142-1173` |
  | 40 回 × 250 ms | `adb tcpip` の待ち | `app/src/server.c:878-881` |
  | 500 ms | 電源ボタンの後の待ち。作者が「dirty hack」と書いている | `S/control/Controller.java:234-241` |
  | 16 件 | 端末から PC への通知のキュー。あふれたら捨てて警告 | `S/control/DeviceMessageSender.java:14,20-24` |

- **テスト・実測**: 単体テストは、通信文の組み立て、設定、文字列の処理が中心。切断と後始末のテストは無い。

- **安全性**: 外部への通信は見当たらなかった。PC 側は 127.0.0.1 だけで待つ(`app/src/adb/adb_tunnel.c:14`)。PC から離れた adb サーバーを使う場合、通信は暗号化されない(`doc/tunnels.md:21-22`)。読んだ範囲で致命的な問題は無い。

- **自作の参考になる点**
  - 参考にすること
    - `/data/local/tmp` に置き、`app_process` で起動する(`doc/develop.md:73-87`)。
    - reverse を基本にし、どちらの向きでも相手の 1 バイトを確かめる(`app/src/server.c:493-510`)。
    - 監視の別プロセスを標準入力の EOF で動かす(`S/CleanUp.java:187-222`)。機内モードの解除忘れに使える。
    - adb は終了コードを信じない。`adb connect` は失敗しても 0 を返す(`app/src/adb/adb.c:382-402`)。
  - 避けること
    - 設定を変えてから監視を起動する順番。機内モードでは **監視が先、入れるのは後** にする。
    - 通知だけに頼ること。来なくなったときに気付く手段も要る(`S/display/DisplayMonitor.java:22-26`)。
    - バージョンの違う adb を混ぜること。互いにサーバーを止め合う(`FAQ.md:94-103`)。

- **読んだ範囲**
  - 通読: `Server`、`CleanUp`、`Workarounds`、`FakeContext`、`DesktopConnection`、`IO`、`Settings`、主な wrappers、`DisplayMonitor`、`server.c`、`adb.c`、`adb_tunnel.c`、`util/intr.c`、`util/process.c`、`doc/develop.md`、`doc/tunnels.md`、`FAQ.md`
  - 一部だけ: `Controller.java`(95-330)、`Device.java`(1-200)、`Options.java`、`scrcpy.c`、`util/net.c`
  - 読んでいない: 映像、音声、OpenGL、残りの wrappers、`adb_parser.c`

---

### Genymobile/gnirehtet

スマホが PC の回線を使う「逆テザリング」のツール。自作とは **通信の向きが逆**。作者は積極的に保守していないと書いている(`README.md:16-17`)。中継部とバッファ、端末の抜き差しの扱いが参考になる。

- **基本**
  - https://github.com/Genymobile/gnirehtet / `1eb2e58bc91e268dba62561d11e3bebd9b100883` / 2023-07-09 / v2.5.1
  - Rust の中継 6,693 行。ほかに Java の中継と Android アプリ。Apache-2.0
  - 略記: `R/` = `relay-rust/src/relay/`、`A/` = `app/src/main/java/com/genymobile/gnirehtet/`

- **構成**: スマホの VpnService → 抽象ソケット → `adb reverse` → PC の中継(31416 番)→ 普通のソケット。

- **IP の変更方法**: 無し。**モバイル回線への固定**: 無し(向きが逆のため)。

- **中継の構成**
  - 1 スレッドのイベントループ。mio 0.6.23 を使う。ロックは無い(`R/selector.rs:39-53`)。
  - 閉じた接続は、その回のイベントを全部処理してから取り除く。処理中に番号が使い回されるのを防ぐ(`R/selector.rs:42-43,89-104,110-123`)。
  - **置けない分はネットワークから読まない。** 送り先が詰まったら読み込みの監視を外し、空きができたら取りに行く(`DEVELOP.md:371-418`, `R/tcp_connection.rs:733-766`, `R/client.rs:322-351`)。メモリが増え続けない。
  - UDP は、いっぱいなら捨てる(`R/udp_connection.rs:213`)。
  - バッファの単位は 64 KiB(`R/ipv4_packet.rs:20`)。端末ごとに 16 個で 1 MiB(`R/client.rs:126`)。TCP 1 本に 4 個で 256 KiB(`R/tcp_connection.rs:174`)。UDP も同じ(`R/udp_connection.rs:71`)。
  - 計算すると、TCP 1,000 本でおよそ 256 MiB になる。イベント駆動でも、接続ごとのバッファが大きいとメモリは軽くならない。
  - IPv4 だけ。それ以外は捨てる(`A/Forwarder.java:102-110`)。認証なし。PC 側は 127.0.0.1 だけで待つ(`R/tunnel_server.rs:64-69`)。
  - 接続数の上限と、TCP の無通信の期限は見つからなかった。

- **adb reverse の落とし穴**
  - 中継が動いていなくても、端末側の connect は成功する。そこで PC が先に 4 バイトの番号を送り、読めたら接続済みとする(`DEVELOP.md:234-240`, `A/RelayTunnel.java:53-74`, `R/client.rs:48-49,207-223`)。
  - scrcpy の 1 バイトと同じ考え。**forward でも reverse でも connect の成功は当てにならない**、と 2 つの実装が示している。

- **複数台と復帰**
  - 抜き差しは adb サーバーの `host:track-devices` で知る(`relay-rust/src/adb_monitor.rs:47,69-84`)。一覧が変わると届くので、ポーリングが不要。
  - 新しく `device` になった番号だけを拾う(`relay-rust/src/adb_monitor.rs:157-182`)。拾うとスレッドを 1 本作り、導入の確認、reverse、起動を順に行う(`relay-rust/src/main.rs:405-453,488-500`)。
  - 自動実行を使わない場合、挿し直した後は人が `gnirehtet tunnel` を打つ(`README.md:182-185`)。**挿し直すと reverse の登録が消える** ため。
  - スマホ側は 5 秒ごとに再接続する(`A/RelayTunnelProvider.java:28,113-123`)。

- **読んで気付いた弱点**(推測。動かしていない)
  - OKAY を待つ間に adb が切れると、EOF を見落として空回りする(`relay-rust/src/adb_monitor.rs:86-93`)。
  - adb が FAIL を返すと、待たずに何度も再接続する(同 60-67, 75-84)。
  - adb サーバーに再接続しても、接続済みの一覧を消さない(同 40-67)。その端末の再設定が行われないことがある。
  - 一覧を受けるバッファが 1,024 バイト(同 48)。番号が 16 文字なら約 40 台で足りなくなる。
  - 全端末を 1 スレッドで扱うのに、想定外のエラーで panic する(`R/client.rs:185`, `R/tcp_connection.rs:216`)。1 台の異常で全台が止まりうる。

- **ハードコードされた値**

  | 値 | 用途 | 場所 | 根拠 |
  |---|---|---|---|
  | 0x4000 | MTU | `A/GnirehtetService.java:47-48` | 計測して決めたとある。数値の記載はない |
  | 120 秒 | UDP の無通信の期限 | `R/udp_connection.rs:38` | 記載なし |
  | 60 秒 | 期限切れのクリーンアップの間隔 | `R/relay.rs:31` | 記載なし |
  | 1 秒 / 5 秒 | adb サーバー再起動後の待ち(成功 / 失敗) | `relay-rust/src/adb_monitor.rs:49-50` | 記載なし |
  | 500 ms | APK 導入後の待ち | `relay-rust/src/main.rs:413-415` | 記載なし |
  | 5 秒 | スマホ側の再接続 | `A/RelayTunnelProvider.java:28` | 記載なし |

- **テスト・実測**: adb の監視、バッファ、ヘッダーに単体テストがある。Rust 版は Java 版より CPU とメモリが少ないと書くが、数値の記載はない(`README.md:29-30`)。

- **安全性**: 既定の DNS は 8.8.8.8(`A/GnirehtetService.java:128-131`)。依存が古い(mio 0.6、net2 0.2)。部品として取り込むより、考え方だけ参考にするのがよい。

- **自作の参考になる点**
  - 参考にすること: `host:track-devices` での抜き差しの検出。置けない分は読まない流量の調整。最初の数バイトでの到達確認。
  - 避けること: 接続ごとの大きな固定バッファ。全端末で共有するスレッドでの panic。adb に再接続したときに古い一覧を残すこと。

- **読んだ範囲**
  - 通読: `relay.rs`、`selector.rs`、`tunnel_server.rs`、`client.rs`、`router.rs`、`udp_connection.rs`、`stream_buffer.rs`、`main.rs`、`DEVELOP.md`、`README.md`、Android 側のトンネルと転送
  - 一部だけ: `adb_monitor.rs`(270 行まで)、`tcp_connection.rs`(17-800)、`datagram_buffer.rs`、`byte_buffer.rs`、`connection.rs`
  - 読んでいない: ヘッダーの処理、`relay-java`、`cli_args`、`logger`

---

### lytkuh/NetBridgePro

1 台のスマホの回線を Windows PC で使うためのアプリの組。IP を変えるツールではない。機能は多いが、文書とコードの食い違いと、安全性の問題が目立つ。

- **基本**
  - https://github.com/lytkuh/NetBridgePro / `bef0a2bee6bc39de90a33543ab15552b79c87d0e` / 2026-11-11 / v1.5.0
  - Kotlin 約 3,100 行(主なフォルダ)、C# 5,310 行。MIT。見えるコミットは 1 つだけ
  - 略記: `K/` = `android/app/src/main/java/pro/netbridge/android/`、`W/` = `windows/src/`

- **PC とスマホの接続方式**
  - 試す順番は、USB テザリング(NCM か RNDIS)→ adb forward → Wi-Fi → Bluetooth。adb は最後の手段に近い(`W/Net/ConnectionManager.cs:200-226`)。README の順番とは違う(`README.md:27`)。
  - NCM は adb shell の `svc usb setFunctions ncm`(だめなら `rndis`)で入れる。その後 500 ms ごとに 16 回まで見に行く(`W/Net/ConnectionManager.cs:188-197`)。
  - スマホの場所は、各アダプターのゲートウェイの 59110 番へつないで探す(`W/Net/TetherMonitor.cs:82-129`)。
  - **方式ごとの速度の比較は無い。** 「NCM が最速」は理屈だけ(`docs/ARCHITECTURE.md:34-42`)。
  - 付属の速度測定も当てにならない。上りは 256 KiB を 1 回送り、決めた秒数で割る(`W/Net/SpeedTest.cs:100-108`)。既定の 10 秒なら、計算上 0.2 Mbps ほどで頭打ちになる。

- **IP の変更方法**: 無し。機内モードの入り切りはあるが、電波の方式を切り替えるため。入れて 3.5 秒固定で待ち、切る(`W/Net/NetModeController.cs:174-195`)。その後 1.2 秒ごとに見に行く(同 197-227)。IP は確かめない。文書には「再登録は普通 5〜15 秒」とあるが、計測した条件は無い(`docs/NETWORK-CONTROL.md:46`)。

- **モバイル回線への固定**: **無し。** 普通の `Socket().connect` でつなぐ(`K/proxy/MultiProxyServer.kt:299-306`)。Kotlin 全体を検索しても `ConnectivityManager`、`requestNetwork`、`TRANSPORT_CELLULAR` は無い。推測: スマホの Wi-Fi が入っていれば、家の回線から出る。
  - Windows 側は、Microsoft 関係の宛先を既定で PC から直接出す(`W/Core/SettingsStore.cs:31-34`, `W/Net/LocalProxy.cs:524-530`)。

- **中継の構成**: 1 接続でスレッドを約 3 本ふさぐ(`K/proxy/MultiProxyServer.kt:562-572`)。接続数の上限は無い。推測: 同時接続が増えると、スレッドの枠(既定 64)が埋まって止まる。接続の期限は 12 秒、中継前の読み込みは 30 秒。

- **作者の失敗と対処方法**

  | 失敗 | 対処方法 | 場所 |
  |---|---|---|
  | TCP がつながっても、通信できるとは限らなかった | 実際に HTTP を通し、204 が返るかを見る | `W/Net/ConnectionManager.cs:297-334` |
  | SOCKS5 の認証でバージョンの 1 バイトを読み忘れ、永久に止まった | 読むようにした | `K/proxy/MultiProxyServer.kt:231-240` |
  | 先読みして戻す処理でバイトが消えた | 戻さない設計にした | `K/proxy/MultiProxyServer.kt:131-134` |
  | PC の VPN が名前解決を汚した | 名前のまま送り、スマホで解決する | `W/Net/LocalProxy.cs:251-256` |
  | accept の失敗 1 回で中継が全部止まった | 2 秒おきに 6 回まで再起動 | `K/proxy/MultiProxyServer.kt:77-107` |

  - ただし生存確認は今も TCP の connect だけ(`W/Net/TetherMonitor.cs:82-97`, `W/Net/ConnectionManager.cs:465-477`)。adb forward では、スマホ側が停止していても成功に見える(scrcpy の項を参照)。

- **複数台と復帰**: 1 台だけ(`W/Net/ConnectionManager.cs:163-164`)。複数台は予定(`docs/ROADMAP.md:20`)。再接続は 7 秒ごと(同 124-130)、監視は 1 秒ごと(同 443-485)。どれもポーリング。

- **テスト・実測**: 認証トークンと電波の方式の変換だけ。

- **安全性**(致命的な問題あり。**使わないこと**)
  - プロキシの認証に抜けがある(悪用を避けるため、場所と詳細は省いた)。既定で 0.0.0.0 で待つので、使わない方がよい。
  - **adb をミラーから自動で落として使う。** 取得元は Tencent のミラー。ハッシュも署名も確かめない(`W/Adb/AdbServerManager.cs:18-20,153-200`)。文書には Google と書いてある(`docs/ARCHITECTURE.md:104`)。
  - ペアリングの手順に問題がある(悪用を避けるため、場所と詳細は省いた)。
  - APK の署名に使う情報の管理に問題がある(悪用を避けるため、場所と詳細は省いた)。

- **文書とコードの違い**
  - UDP に対応とあるが、PC 側は CONNECT しか受けない(`docs/ARCHITECTURE.md:60-61` と `W/Net/LocalProxy.cs:340-344`)。
  - 分割された UDP は捨てるとあるが、その欄を見ていない(`docs/PROTOCOL.md:88` と `K/proxy/MultiProxyServer.kt:418-445`)。

- **自作の参考になる点**
  - 参考にすること: 実際に HTTP を通して確かめる。名前解決はスマホ側で行う。adb サーバーと直接話す(`W/Adb/AdbServerClient.cs:45-217`)。
  - 避けること: connect だけの生存確認。SOCKS4 の受け付け。携帯回線に固定しない接続。固定 3.5 秒の待ち。

- **読んだ範囲**
  - 通読: `README.md`、`docs/` の全部、中継、ブリッジ、接続管理、adb、機内モード、設定、マニフェスト
  - 一部だけ: `LocalProxy.cs`(60 行以降)、`SignalMonitor.kt`(30-150)、`BridgeClient.cs`(40-200)
  - 読んでいない: 画面、`DohClient.cs`、`AppFirewall.cs`、`SystemProxySetter.cs`、テストの中身

---

### quanticdata-io/mobile-proxy-tester

プロキシの出口 IP が、いつ、どれくらいの時間で変わるかを計測するツール。プロキシ販売会社が作った。小さく、読みやすく、テストもある。計測の下敷きに向く。

- **基本**
  - https://github.com/quanticdata-io/mobile-proxy-tester / `3cccbb3a7c94f3a28048f77d61208f5a11d0099a` / 2026-11-18 / v0.1.0
  - Python。本体 1,486 行、テスト 615 行。依存は `httpx` だけ(`pyproject.toml:14`)。MIT
  - 略記: `P/` = `src/mobile_proxy_tester/`

- **構成**: 3 つの計測方法がある。
  - `watch`: 一定の間隔で出口 IP を見て、同じ IP がどれだけ続くかを計測する。
  - `rotate`: IP を変える URL を呼び、新しい IP が出るまでの時間を計測する。
  - `pool`: 多数のプロキシを 1 回ずつ通し、IP の種類を数える。

- **1 回の計測**
  - プロキシ越しに、IP を返すサイトへ要求を出す。毎回、新しい接続を張る(`P/sampler.py:68-86`)。
  - 通信会社の名前は、プロキシを通さず直接調べる。同じ IP は 2 度調べない(`P/lookup.py:136-166`)。
  - 失敗も 1 件として、エラーの内容とともに残す(`P/sampler.py:88-102`)。
  - 時間の差には、単調増加する時計(monotonic clock)を使う。表示用の時刻は別に持つ(`P/sampler.py:21-22,53-54`)。

- **IP が変わるまでの時間(`rotate`)**
  - 最初に現在の IP を見る。URL を呼ぶ。2 秒ごとに見て、違う IP が出たら終わり。60 秒で諦める(`P/sampler.py:185-226`)。
  - 同じ IP のままなら「変化なし」とみなす。再試行はしない。
  - まとめは、成功した数、既に見た IP に当たった数、時間の中央値と最大値(`P/analysis.py:145-168`)。

- **統計**
  - IP の続いた時間は、「少なくとも」と「長くても」の幅で出す(`P/analysis.py:17-57`)。間隔を空けて見る以上、正確な値は分からないと認めた、良い書き方。
  - 種類の数は、IP そのものと、/24(IPv6 は /48)の両方で数える(`P/analysis.py:69-73,185-196`)。
  - 遅延は 50% 点と 95% 点(`P/analysis.py:60-66,125-126`)。
  - 信頼区間、2 つの条件の比較、必要な回数の目安は **無い**。既定の 5 回(`P/cli.py:112`)に根拠は書かれていない。

- **計測方法の問題点**(コードを読んで分かったこと)
  1. **時間の計測開始が遅い。** URL の応答が来てから時計を始める(`P/sampler.py:206-207`)。コメントは「呼んでから」(`P/sampler.py:181`)。再接続が終わるまで応答をしない作りだと、かかった時間がほぼ 0 に見える。
  2. **間隔が粗い。** 2 秒おきに加え、断の間の 1 回は最長 20 秒待つ(`P/sampler.py:50`)。1 秒単位の差は見えない。
  3. **失敗した回が時間の集計から消える**(`P/analysis.py:159`)。中央値だけ見ると、良く見える。
  4. 最初の確認に失敗すると、元の IP が空のままになる。次に見えた IP は、同じ IP でも「変わった」とみなす(`P/sampler.py:201-217`)。
  5. 前の回の後で IP が勝手に変わっていても、次の回の成功とみなす。呼ぶ直前に IP を確認し直さないため(`P/sampler.py:203-217`)。
  6. 「長くても」の値が、本当の上限より短いことがある。前の確認からその IP を初めて見るまでの時間を足していない(`P/analysis.py:53`)。例: 5 分おきで、B が 5 分と 10 分に見え、15 分に C になった。B は 0 分の直後から 15 分の直前まで、15 分近く続いた可能性がある。それでもツールは「長くても 10 分」と出す。
  7. 断の長さを集計しない。失敗の件数だけ(`P/analysis.py:113-115`)。
  8. IPv4 と IPv6 を分けない。推測: 両方で答えるサイトを使うと、交互に出ただけで「変わった」とみなす。
  9. JSON で返った IP が、正しい形かを確かめない(`P/lookup.py:70-83`)。

- **ハードコードされた値**(全部、引数で変えられる。`P/cli.py:65,97-98,112-115`)
  - 1 回の期限 20 秒、`watch` の間隔 30 秒、長さ 10 分、`rotate` は 5 回、確認 2 秒、諦め 60 秒、回の間 10 秒。
  - 10 秒は、この会社の「10 秒に 1 回まで」という制限から来ている(`P/sampler.py:198-199`)。ほかは根拠の記載なし。

- **テスト・実測**
  - 127.0.0.1 に偽のプロキシを立て、IP を変える URL と通信会社の検索も同じサーバーで再現する(`tests/conftest.py:1-10,33-57`)。「応答は成功だが IP は同じ」という場合も試せる(`tests/conftest.py:39`)。
  - 時計と待機時間を外から差し替えるので、30 分の計測も一瞬で試せる(`tests/conftest.py:144-157`, `tests/test_tester.py:180-188`)。
  - 実際の回線の測定結果は無い。README の例はサンプルと明記している(`README.md:27`)。

- **安全性**
  - 既定では、確認のたびに `api.quanticdata.io` へ接続する(`P/lookup.py:23`)。自分の出口 IP と使う時刻が、プロキシ販売会社に伝わる。使うなら `--echo-url` で自分のサーバーに変える。
  - パスワードは伏せて表示する(`P/proxy.py:39-42`)。読んだ範囲で致命的な問題は無い。

- **限界として作者が書いていること**: 通信会社の判定は IP の登録情報によるもので、携帯回線の証明ではない。携帯では多くの人が 1 つの IP を共有するので、同じ IP にまた当たるのは普通(`README.md:140-146`)。

- **自作の参考になる点(Pixel 8 + povo の計測)**
  - 参考にすること
    - 失敗も含めた 1 件ごとの記録を CSV に残す(列は `P/cli.py:201-215`)。
    - 「既に見た IP」を「変わらなかった」と分けて数える。
    - IP と /24 の両方で種類を数える。
    - 単調増加する時計(monotonic clock)、毎回新しい接続、時計を差し替えられるテスト。
  - 変えること
    - 時計は **コマンドを出す直前** に始める。コマンドの応答、回線の断、回線の復帰、最初に通信できた時刻、新しい IP の確認、を別々に残す。
    - 端末側の時刻は、通知(`onLost`、`onAvailable`)から取る。外からの確認は裏付けに使う。
    - 毎回、コマンドの直前に現在の IP を確認し直す。見られなかった回は、比較から外して別に数える。
    - 60 秒で諦めた回を捨てない。「60 秒以上」として、成功率と並べて出す。
    - IPv4 と IPv6 を別々に計測する。
    - 条件の比較は、順番を混ぜて同じ回数ずつ行う。このツールには無い。

- **読んだ範囲**: 本体 8 ファイル、テスト 2 ファイル、`README.md`、`CHANGELOG.md`、`SECURITY.md`、`examples/`、`pyproject.toml` を通読。読んでいない: `__init__.py`、`CONTRIBUTING.md`、CI の設定。

---

### nth-zik/cb-pro-proxy

スマホの通信を外のプロキシへ送る VPN アプリ。自作とは **向きが逆**(スマホはプロキシの利用者)。adb のコマンドで操作できる。Android 側だけを見た。

- **基本**: https://github.com/nth-zik/cb-pro-proxy / `7c060647aeea99d61e1ef4020bae1014dba00549` / 2026-09-10 / v1.0.44 / Kotlin 5,303 行と React Native。MIT。略記: `C/` = `android/app/src/main/java/com/cbv/vpn/`
- **IP の変更方法**: 無し。
- **モバイル回線への固定**: 無し。複数の回線から選ぶ予備の処理では、Wi-Fi を携帯より優先する(`C/TCPConnection.kt:103-108`)。自作で同じ処理を使うと逆効果になる。
- **中継の構成**: パケットが無いと、最大 10〜200 ms スリープして確認し直す(`C/VPNConnectionService.kt:616-628,760-791`)。接続ごとにスレッドを作る。UDP は DNS だけ。DNS は **プロキシを通さず直接** 出る(`C/UDPHandler.kt:37-51`)。
- **復帰**
  - **良い点: 世代番号。** 接続と切断のたびに番号を 1 増やし、遅れて動いた古い処理は番号が違えば何もしない(`C/VPNConnectionPolicy.kt:14-40`)。人が止めた後に自動で復活する事故と、古い停止コマンドが新しい接続を切る事故を防ぐ。テストもある(`android/app/src/test/java/com/cbv/vpn/VPNReconnectTest.kt:89-96,166-174`)。
  - 回線の変化は `CONNECTIVITY_ACTION` をマニフェストで受ける(`android/app/src/main/AndroidManifest.xml:63`)。`registerNetworkCallback` は無い。推測: Android 7 以降向けのアプリには届かないので、実際には働かない。テストは受信処理を直接呼ぶため、これに気付けない(`VPNReconnectTest.kt:53-55`)。
- **ハードコードされた値**: 再起動の前 500 ms(`C/VPNConnectionService.kt:331`)、復帰の前 2 秒(同 704-708)、回線変化の後 3 秒(`C/VPNIntentReceiver.kt:36`)、停止の後 250 ms(同 93)、読み取り開始の待ち 50 ms(`C/TCPConnection.kt:299`)、失敗 3 回でエラー表示(`C/VPNConnectionService.kt:120`)。どれも根拠の記載なし。
- **安全性**
  - 操作のレシーバーが公開されていて、権限の確認が無い(`android/app/src/main/AndroidManifest.xml:50-65`)。スマホの中の別のアプリが、通信先のプロキシを書き換えられる。
  - プロキシのパスワードを普通の設定ファイルに保存する(`C/VPNConnectionService.kt:79-90`)。README は安全な保管場所に置くと書く(`README.md:54`)。
  - 公開用の署名鍵の管理に問題がある(悪用を避けるため、場所と詳細は省いた)。
- **自作の参考になる点**: 世代番号は参考にする。再接続の途中で次のコマンドが来たときに使える。スリープして確認し直すループ、固定時間の待機、権限の無いレシーバーは避ける。
- **読んだ範囲**: `VPNConnectionPolicy`、`ConnectionManager`、`UDPHandler`、テスト、マニフェストを通読。`VPNConnectionService`(1-860)、`VPNIntentReceiver`(1-262, 560-766)、`TCPConnection`(1-330)は一部。iOS、画面、`docs/`、`VPNModule.kt` は読んでいない。

---

### TheGP/4g-proxies-providers

モバイルプロキシ業者の一覧。README だけで、コードは無い(https://github.com/TheGP/4g-proxies-providers、`533ca486679e512f0f8a0dd81c2e9be5c80427ac`、2026-08-16、ライセンスの記載なし)。
紹介料つきのリンクが多く、評価の根拠も無い。自作用のツールとして Proxysmart、Proxidize、Localtonet、Magic-Networks、iProxy を挙げている(`README.md:74-79`)。
1 日に 2〜3 回しか IP を変えられない業者への不満が書かれている(`README.md:13`)。技術の情報は無い。

### lester-01/proxyhut

プロキシ事業の名前だけを置いた場所。README と `project.json` しか無い(https://github.com/lester-01/proxyhut、`d9d7ddd318446de621764b7ac608e4d47a2cc8b3`、2026-12-05、ライセンスの記載なし)。
中継のコードは非公開の別リポジトリにあり、ここにはまだ無いと書いてある(`README.md:14,24`)。Android アプリも骨組みだけ(`README.md:13`)。
参考になるものは無い。
