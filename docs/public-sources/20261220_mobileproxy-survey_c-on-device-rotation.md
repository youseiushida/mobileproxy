# C. 再接続を端末内で管理する実装

調査日: 2026-12-20。ソースを読んだだけで、ビルド・実行・実機確認はしていない。「推測」と書いたものはコードからの読み取りで、動かして確かめていない。

この文書では、モバイル回線をいったん切断し、接続し直して IP を変えることを「再接続」と呼ぶ。

## 2 つの実装の比較

| 見る点 | CellularProxy | Proxari |
|---|---|---|
| 状態管理 | 14 状態・17 イベントの状態機械 | 直列のコルーチン。状態は表示用に書くだけ |
| 進み方 | 1 秒ごとに次の段階を試す | ネットワークの喪失・復帰をイベントで待つ。安定化は固定 5 秒 |
| ネットワークが消えたことの確認 | しない | する(期限 30 秒) |
| ネットワークの復帰の条件 | 使えるネットワークが表に 1 つあれば成立 | VALIDATED なモバイル回線 |
| モバイル回線への固定 | 経路を Cellular にしたときだけ。既定は Automatic | なし |
| 再接続中の新しいリクエスト | すぐ 503 | トンネルを先に切る。受け済みのリクエストは最大 30 秒待つ |
| 既存の接続 | 最大 15 秒待つ。残っても閉じない | 待たずに切る |
| コマンドの実行 | root(`su -c`) | Shizuku。コマンドの成否は見ない |
| 途中で落ちたとき | 復元なし | 復元なし |
| 失敗時に回線を復帰させるか | 復帰させない経路がある | 復帰させない経路がある |

どちらも、回線を切ったまま終わる経路を持つ。時間の値に実測の根拠を書いたものは、どちらにも見当たらない。

---

### linusxiong/CellularProxy

端末上で動く HTTP/CONNECT プロキシ。root でモバイルデータか機内モードを切り替え、再接続を状態機械で管理する。

以下の略号を使う。
- SR = `shared-model/src/main/kotlin/com/cellularproxy/shared/rotation`
- AS = `app/src/main/kotlin/com/cellularproxy/app/service`
- CN = `core-network/src/main/kotlin/com/cellularproxy/network`
- PX = `proxy-server/src/main/kotlin/com/cellularproxy/proxy`
- RC = `root-control/src/main/kotlin/com/cellularproxy/root`
- Installer = `AS/CellularProxyRuntimeCompositionInstaller.kt`
- NetBind = `app/src/main/kotlin/com/cellularproxy/app/network/AndroidNetworkRouteBindings.kt`
- AppConfig = `shared-model/src/main/kotlin/com/cellularproxy/shared/config/AppConfig.kt`

**基本**
- URL: https://github.com/linusxiong/CellularProxy
- 読んだコミット: `7b86ad7967925a54fed7a8bd451544184cdfc094`(2026-04-29)。手元の履歴は 1 コミットだけなので、過去の失敗と修正は追えない。
- Kotlin 約 81,400 行。本体が約 29,400 行、テストが約 53,400 行(概数)。
- **ライセンスの記載がない。** LICENSE ファイルも README の記載もない。コードの流用はできない前提で、以下は仕組みだけを書く。
- docs は AI エージェント向けの設計書と作業計画。作業の多くが AI 生成と推測される。

**構成**
- shared-model: 状態機械と判断の純粋関数。
- core-network: 経路を固定した接続と IP 確認。
- proxy-server: 中継と管理 API。
- root-control: root コマンド。
- app: Android との接続と組み立て。
- Cloudflare トンネルは未完成。本番の組み立てでは接続部品が null で、開始しても何も起きない(Installer:115-123, 357-371)。

**IP の変更方法: 全状態**(SR/RotationStateMachine.kt:94-109)

| 状態 | 進むイベント → 次の状態 | 失敗のイベント → 次の状態 |
|---|---|---|
| Idle / Completed / Failed | StartRequested → CheckingCooldown | なし |
| CheckingCooldown | CooldownPassed → CheckingRoot | CooldownRejected → Failed |
| CheckingRoot | RootAvailable → ProbingOldPublicIp | RootUnavailable → Failed |
| ProbingOldPublicIp | OldPublicIpProbeSucceeded → PausingNewRequests | OldPublicIpProbeFailed → Failed |
| PausingNewRequests | NewRequestsPaused → DrainingConnections | なし |
| DrainingConnections | ConnectionsDrained → RunningDisableCommand | なし(期限切れも同じイベント) |
| RunningDisableCommand | RootCommandCompleted(成功)→ WaitingForToggleDelay | 失敗・時間切れ・RootCommandFailedToStart → ResumingProxyRequests |
| WaitingForToggleDelay | ToggleDelayElapsed → RunningEnableCommand | なし |
| RunningEnableCommand | RootCommandCompleted(成功)→ WaitingForNetworkReturn | 失敗・時間切れ・RootCommandFailedToStart → ResumingProxyRequests |
| WaitingForNetworkReturn | NetworkReturned → ProbingNewPublicIp | NetworkReturnTimedOut → ResumingProxyRequests |
| ProbingNewPublicIp | NewPublicIpProbeSucceeded → ResumingProxyRequests | NewPublicIpProbeFailed → ResumingProxyRequests |
| ResumingProxyRequests | ProxyRequestsResumed → Completed | 失敗理由を持っていれば Failed |

- 遷移は同ファイルの 191-366 行。イベントは 17 種(129-174)、失敗理由は 10 種(116-127)。
- リクエストを止める前の失敗は、直接 Failed になる。止めた後の失敗は、必ず「リクエストの再開」を通ってから Failed になる(338-346)。止めっぱなしを状態機械の形で防いでいる。
- IP が同じでも、既定では Completed になる。「変わらなかった」という印だけが付く。strict 設定のときだけ失敗になる(348-366)。

**重複と順序違いの扱い**
- 実行中の開始リクエストは Duplicate を返す。状態は変えない(SR/RotationStateMachine.kt:196-198)。
- 現在の状態に合わないイベントは Ignored(228)。コマンドの種類が現在の段階と違う結果も無視する(271-272, 299-300)。
- 状態の更新ごとに世代番号が進む(SR/RotationControlPlane.kt:31, 42-80)。root コマンドや IP 取得の前にスナップショットを取り、終わったときに現在と違えば Stale として捨てる(RC/RotationRootCommandCoordinator.kt:23-69、CN/RotationPublicIpProbeCoordinator.kt:69-108)。古い非同期の結果が、次の再接続に混ざらない。

**本番で使われているか**
- 使われている。本番の組み立てが全段階をつないでいる(Installer:467-527)。エンドポイントは管理 API の `/api/rotate/mobile-data` と `/api/rotate/airplane-mode`。
- **ただし、完了が外から見えない。** 管理 API と通知が返す状態は、リクエストが戻った時点のスナップショットを変数に入れたもの(AS/ProxyServerForegroundRuntimeLifecycleFactory.kt:193, 217-230, 248)。この変数は、その後の進行では更新されない。
  - 裏で再接続が終わっても、API は途中の状態を返し続ける。新しい IP も成否も取れない。
  - アプリの画面は「進行中」の間、再接続のボタンを出さない(`app/src/main/kotlin/com/cellularproxy/app/ui/CellularProxyRotationScreen.kt:797-805`)。1 回再接続すると、サービスを再起動するまでボタンが戻らないと読める(推測)。
  - 制御部の現在値とクールダウンの残りを返す正しい組み立ても書かれている(PX/server/ProxyServerRuntimeManagementCallbacks.kt:24-55)。本番の経路はそちらを使っていない。

**進め方はポーリング**
- 状態機械はイベント式だが、動かす側は 1 秒ごとに次の段階を試す(AS/ProxyRotationLifecycleDriver.kt:56-89)。ドレイン、切り替えの待ち、ネットワークの復帰は、どれも 1 秒刻みでしか気づかない。
- 開始のリクエストは、ロックを持ったまま root 確認・旧 IP の取得・停止・(接続が 0 なら)切断コマンドまで進む(同 30-42)。アプリ自身の HTTP 期限は 5 秒(AS/LocalManagementApiActionDispatcher.kt:124)。root 確認 2 秒、IP 取得 5 秒、コマンド 10 秒の期限が続くので、遅いと呼び出し側が先に時間切れになる(推測)。
- 1 秒ごとの実行に例外の受け止めがない(56-67)。例外が抜けると次の予約がされず、状態が「実行中」で固まりうる(推測)。IP 取得の例外は手前で失敗に変えているので、起きる場面は限られる。

**ネットワークの喪失・復帰の検知**
- コールバックでネットワークの表を更新する。受け身の登録に加え、`requestNetwork` でモバイル回線を要求し続ける(NetBind:202-252)。Wi-Fi があってもモバイル回線が立つ。
- 再接続の処理は、コールバックを直接待たず、表を 1 秒ごとに読む。
- **ネットワークが消えたことを確かめる状態がない。** 切断コマンドの後は決まった秒数を待つだけで進む。復帰は、使えるネットワークが表に 1 つあれば成立する(SR/RotationNetworkReturnPolicy.kt:24-30)。ネットワークの番号が前と違うかは見ない。古いネットワークが残っていると「復帰した」と誤る余地がある(推測)。
- 「使える」の条件は INTERNET があり、停止中でないこと(NetBind:385-386, 395)。実際に通信できた印(VALIDATED)は見ない。

**IP の確認方法**
- `api.ipify.org` へ HTTPS(Installer:666-671)。経路に固定した自作の HTTP で取る。期限 5 秒、応答は 8 KiB まで。
- 復帰の直後に 1 回だけ試す。再試行はない。最初の 1 回が失敗すると、再接続全体が失敗になる。
- 旧 IP が取れないと始まらない(SR/RotationStateMachine.kt:254-255)。回線が壊れたときの回復手段としては使えない。
- 読み取りの期限は TLS ハンドシェイクの後に設定している(CN/RouteBoundPublicIpProbe.kt:86-87)。ハンドシェイクが止まると終わらない恐れがある(推測)。

**モバイル回線への固定**
- 経路を Cellular にすると、接続ごとに名前解決とソケットをそのネットワークに固定する(NetBind:314-343)。ネットワークがなければ失敗し、ほかのネットワークへフォールバックしない(同 107-116)。漏れない形になっている。
- **既定の経路は Automatic**(AppConfig:54-56)。使えるネットワークを全部候補にして先頭を使う(`shared-model/src/main/kotlin/com/cellularproxy/shared/network/RouteSelector.kt:56-62`)。Wi-Fi があると、次のことが起きうる。
  - 中継が自宅回線から出る(AS/ProxyServerForegroundRuntimeLifecycleFactory.kt:287)。
  - 再接続の旧 IP・新 IP に Wi-Fi の IP を使う(Installer:506)。
  - ネットワークの復帰が、Wi-Fi があるだけで成立する。
- **README と実コードの差**: README.md:15 は「再接続の IP 確認は常にモバイル経路」と書く。画面の IP 表示はモバイルに固定されている(`app/src/main/kotlin/com/cellularproxy/app/ui/CellularProxyApp.kt:907`)。再接続本体は設定の経路を使う(Installer:506)。

**中継の構成**
- 接続ごとにスレッド 1 本(Installer:460)。CONNECT はさらに 2 本のスレッドを作る(PX/forwarding/ConnectTunnelBidirectionalRelay.kt:80)。1 トンネルで 3 本。上限の 64 接続(AppConfig:48)なら約 190 本になる計算。
- 中継のバッファは本番の値で 1 方向 8 KiB(PX/server/ProxyServerRuntime.kt:309)。一方、外向きのソケットに送受 1 MiB ずつをリクエストする(NetBind:349-353, 455)。
- 片方向の終了は相手へ伝える(ConnectTunnelBidirectionalRelay.kt:246-261)。片方が失敗したら両方を閉じる(107-110)。
- リクエストを受け付けた後は、読み取りの期限を外す(PX/server/ProxyClientStreamExchangeHandler.kt:196)。無通信のトンネルを閉じる仕組みは見当たらない。
- UDP と SOCKS はない。

**再接続中のリクエストと接続**
- 新しいプロキシリクエストは、すぐ 503 を返す(PX/ingress/ProxyIngressPreflight.kt:56-62, 106-111、PX/errors/ProxyErrorResponseMapper.kt:119-120)。待たせない。管理 API は止めない。503 の本文は接続数超過や経路なしと同じで、利用側は理由を区別できない。
- 既存の接続は最大 15 秒待つ(Installer:683)。1 本でも残れば 15 秒を使い切る(SR/RotationConnectionDrainPolicy.kt:18-38)。
- 期限が切れても接続を閉じない。そのまま回線を切るので、相手には突然の無応答に見える(推測)。無通信のトンネルが残りやすいので、毎回 15 秒待つことになりやすい(推測)。

**複数台と復帰**
- 1 台で完結する。複数台をまとめる機能はない。
- **途中で落ちると復元しない。** 状態はメモリだけ(Installer:500)。クールダウンも忘れる。回線を切った後に落ちると、切れたまま残る。起動時に回線を復帰させる処理は見当たらない。
- 正常に止めた場合も、予約を取り消すだけで回線を復帰させない(AS/ProxyRotationLifecycleDriver.kt:44-54)。
- **切断コマンドが時間切れ・失敗になると、つなぐコマンドを出さずに終わる**(SR/RotationStateMachine.kt:274-288)。時間切れでもコマンドは効いていることがあるので、切れたまま「失敗」で終わりうる。つなぐコマンドの失敗にも再試行がない(302-316)。
- サービスは START_NOT_STICKY(AS/CellularProxyForegroundService.kt:47)。端末の起動時に始める仕組みもない。
- root での再起動は、強制停止してから画面を開く(RC/RootCommandExecutor.kt:200-207)。プロキシを始めるコマンドは画面の操作からしか出ていない。再起動してもプロキシは自動では戻らないと読める(推測)。

**root と Shizuku の使い方**
- `su -c` に固定の文字列だけを渡す(RC/RootCommandExecutor.kt:174-216)。`svc data disable/enable` と `cmd connectivity airplane-mode enable/disable`。外からの文字列は混ざらない。
- コマンドごとに期限・終了コード・監査記録を持つ。期限を過ぎたらプロセスを強制終了する(RC/BlockingRootCommandProcessExecutor.kt:48-56)。成功・失敗・時間切れ・起動できずの 4 つを区別する。
- root 操作は既定で無効(AppConfig:65-67)。Shizuku は使わない(app の main を検索して 0 件)。

**ハードコードされた値**

| 値 | 場所 | 変更できるか |
|---|---|---|
| 切り替えの待ち 3 秒 | AppConfig:60 | 設定 |
| ネットワークの復帰の期限 60 秒 | AppConfig:61 | 設定 |
| クールダウン 180 秒 | AppConfig:62 | 設定 |
| 同時接続 64 | AppConfig:48 | 設定 |
| ドレイン 15 秒 | Installer:683 | コード固定 |
| root 確認 2 秒 / コマンド 10 秒 | Installer:678-679 | コード固定 |
| 外向き接続 30 秒 | Installer:677 | コード固定 |
| 次の段階を試す間隔 1 秒 | AS/ProxyRotationLifecycleDriver.kt:89 | コード固定 |
| ヘッダーの無通信 60 秒 | PX/server/ProxyServerRuntime.kt:304 | コード固定 |

- 設計書にも同じ値があるが、決めた理由や計測した結果はない(`docs/superpowers/specs/2026-04-25-cellularproxy-design.md:216-218`)。
- 設計書は「機内モードは復帰の期限を長くする」と書く(同 196)。実装は両方とも同じ値を使う(Installer:519-521)。
- クールダウンは失敗の後にもかかる(SR/TerminalRotationTimestampTracker.kt:37-47)。失敗してもすぐには再試行できない。
- 時計は端末の起動からの経過時間(Installer:475)。時刻合わせの影響を受けない。

**テスト・実測**
- 判断は純粋関数で、時刻を引数で受ける。ドレイン・待ち・復帰・クールダウンの判断を、実際に待たずに試せる。
- 時計は関数 1 つで差し替える。テストは変数を進めるだけ(`app/src/test/kotlin/com/cellularproxy/app/service/ProxyRotationLifecycleDriverTest.kt:38, 72, 82`)。
- 1 秒ごとの予約は、間隔を 60 秒にしてキューから取り出し、手動で実行する(同 77, 242-246)。sleep がない。
- ネットワークは一覧を返す関数、root はコマンドの実行役、IP 確認は決まった順に結果を返すモックに差し替える(同 70, 248-321)。
- 実行係のテストには、古い結果の混入、期限の計測開始、失敗時の再開、取り消しの伝播がある(`app/src/test/kotlin/com/cellularproxy/app/service/ProxyRotationExecutionCoordinatorTest.kt:319, 605, 1271, 1388, 1649`)。
- それでも「状態が API に反映されない」「既定の経路で Wi-Fi を計測する」は残っている。再接続のテストは経路を Cellular に固定している(ProxyRotationLifecycleDriverTest.kt:59)。部品ごとのテストでは、組み立ての誤りが見えなかったと推測する。
- CI は整形の検査・単体テスト・ビルドだけ(`.github/workflows/ci.yml`)。実機の結果や実測値の記録は見当たらない。

**安全性**
- 良い点: プロキシ認証は既定で有効(AppConfig:47)。管理 API は常にトークンが要り、比較は一定時間で行う(PX/admission/ProxyRequestAdmissionPolicy.kt:143, 195-204)。秘密は暗号化して保存する設計。
- 待ち受けの既定は `0.0.0.0:8080`(AppConfig:45-46)。プロキシと管理 API が同じポートに載る。
- プロキシ認証を切ると、TLS の接続先名を見て中継する機能も自動で有効になる(PX/server/ProxyClientStreamExchangeHandler.kt:394)。認証なしで使うと開いた中継になる。
- IP 確認の HTTPS で、証明書のホスト名を確かめる設定が見当たらない(CN/RouteBoundPublicIpProbe.kt:169-178)。経路上で偽の IP を返される余地がある。
- 外部への通信は、中継のほかは ipify への IP 確認だけ(読んだ範囲)。

**自作の参考になる点**
- 参考になる点
  - 止めた後の失敗は、必ず再開を通す(SR/RotationStateMachine.kt:338-346)。
  - 副作用の前に世代番号を取り、戻ったときに照合する(RC/RotationRootCommandCoordinator.kt:62-69)。
  - Duplicate・Ignored・Rejected・Stale を分けて返す。
  - 判断を純粋関数にして、時刻を引数で渡す。
  - ネットワークがなければ失敗させ、別のネットワークへフォールバックしない(NetBind:107-116)。
- 避けること
  - 状態機械があっても、1 秒ごとに動かすと待機が刻みに制限される。
  - 「ネットワークが消えた」を状態に持たないこと。
  - 切断コマンドの結果が不明なまま、つなぐコマンドを出さずに終わること。
  - 状態のスナップショットを別の変数に持つこと。完了が見えなくなる。
  - 経路の既定を「自動」にすること。
  - 旧 IP の取得を開始の条件にすること。

**読んだ範囲**
- 読んだ: 状態機械と再接続の全部品、実行係、駆動役、本番の組み立て、ネットワークの固定、IP 確認、root コマンド、停止・ドレイン、中継の主要部、サービス、設計書 2 件、完了計画、README、CI、駆動役のテスト。
- 一部だけ: 画面(CellularProxyApp.kt の 130-549 行と関係箇所)、状態機械と実行係のテスト(テスト名と冒頭)、管理 API の応答。
- 読んでいない: cloudflare-tunnel モジュール、HTTP 中継の細部、診断・監査・設定画面の大半、残りのテスト、中国語版 README。

---

### ghaylansaada/proxari

端末上の HTTP プロキシを、SSH の逆トンネルで VPS に公開する。Shizuku で機内モードを切り替えて IP を変える。

以下、J = `app/src/main/java/com/proxari/android`。

**基本**
- URL: https://github.com/ghaylansaada/proxari
- 読んだコミット: `b03b474578e9ef99143e51d6fb5161f22d3ee0fe`(2026-12-08)。最初の公開の 1 コミットだけ。
- Kotlin、合計約 9,300 行。ライセンスは Apache-2.0(LICENSE、NOTICE あり)。

**構成**
- 端末の `127.0.0.1:8888` でプロキシを動かし、SSH 逆トンネルで VPS の 9999 番に出す。
- PC 側の部品はない。複数台は、1 台ごとに VPS のポートを分ける形になる。まとめて管理する機能はない。

**IP の変更方法**
- 状態は Idle・InProgress(回数と文字列)・Completed の 3 つ(J/runtime/rotation/IpRotationState.kt:8-28)。結果は Success・NoChange・Failure の 3 つ。遷移の表はない。
- 1 回の手順(J/runtime/rotation/IpRotationCoordinator.kt:265-277): 切る → 消えるのを待つ → 一定時間待つ → つなぐ → 戻るのを待つ → 5 秒待つ → IP を取る → 比較する。これを最大 3 回。
- 重複したリクエストは、実行中の処理の結果を一緒に待つ(167-173)。二重には走らない。
- 切っておく時間は 3 秒 × 2 の累乗で、3 秒以上 60 秒以下(496-501)。既定では 3・6・12 秒。IP が変わらなければ長く切る考え方。
- きっかけは 3 つ。手動、60 分ごと、3 セッションの終了ごと。

**ネットワークの検知**
- 喪失も復帰もコールバックで受け、期限 30 秒つきで待つ(J/runtime/connectivity/CellularConnectivityMonitor.kt:53-94, 132-154)。ここはイベントで進む。
- 条件はモバイル回線かつ VALIDATED(57-60)。CellularProxy より厳しい。
- 使うのは `registerNetworkCallback` だけ(90)。モバイル回線を自分で要求しないので、Wi-Fi があるとモバイル回線が立たない端末では待ち続ける(推測)。
- どのネットワークが消えても「切断」にする(77-79)。ネットワークの番号を見ない。新旧のネットワークが重なると、戻った後に古いネットワークの喪失で切断扱いになる余地がある(推測)。

**見つけた不具合**(どれも未実行。コードからの読み取り)
1. **失敗が失敗として返らない。** 「ネットワークが切れない」は中止のはず(KDoc 297-299)。実際は null を返すだけなので次の回へ進む(IpRotationCoordinator.kt:228-232, 305-317)。最後に NoChange で上書きされる(244, 458-462)。Shizuku がつながっていなくても「IP は変わらなかった」と記録される。
2. **回線を切ったまま終わる。** 切った後の待機が時間切れになると、つなぐコマンドを飛ばす(271-273)。全回がそうなると機内モードのまま終わる。最後に戻す処理がない。
3. **Wi-Fi が戻らない。** 切るときは Wi-Fi も切る。つなぐときに Wi-Fi を入れるコマンドがない(J/data/shizuku/ShizukuProvider.kt:70-74)。README:213 は逆の操作をすると書く。
4. **定時の再接続が 1 回で止まる。** 成功すると、再接続の処理が定時の仕組みを再作成する(J/platform/service/ProxyForegroundService.kt:222)。定時に起きた場合、その処理は定時の仕組み自身の中で動いている(同 110、J/runtime/rotation/IpRotationScheduler.kt:38-59)。自分を取り消して終わりを待つため、次の開始まで進まない。成功のログも残らない。
5. **N セッションごとの条件で、再接続が続く。** IP が変わらないと数が戻らない(ProxyForegroundService.kt:220-233)。60 秒ごとのクリーンアップのたびに、また最大 3 回試す。クールダウンはない。設定を 0 にしても止まらない(J/runtime/proxy/ProxyRequestCounter.kt:199-203)。
6. **旧 IP は保存済みの値。** 開始時に取り直さない(IpRotationCoordinator.kt:220)。記録がなければ、何を取っても「変わった」になる。

**モバイル回線への固定**
- **ない。** ソケットをネットワークに固定する呼び出しが 1 つもない(検索で確認)。中継も IP 確認も、端末の既定の経路で出る。
- モバイル回線があれば中継のゲートは開く。既定の経路が Wi-Fi なら、自宅回線から出る。

**中継の構成**
- 接続ごとにコルーチンを作り、ブロックする読み書きをする(J/runtime/proxy/ProxyConnectionHandler.kt:342-359)。共有のスレッドは既定で 64 本なので、トンネル約 30 本で詰まると推測する。
- 接続数の上限がない。説明には「上限を確認する」とあるが処理がない(J/runtime/proxy/LocalHttpProxyServer.kt:141)。
- CONNECT は 30 秒無通信で切れる(ProxyConnectionHandler.kt:329-334)。長い待ちの通信に向かない。
- HTTP の本文は全部メモリに載せる(168-176)。
- HTTP の失敗は、間を置かずに同じリクエストを最大 3 回送る(201-235)。説明には「IP を変えて間隔を広げて再試行」とある(179-184)。POST も再送するので、二重に実行される恐れがある。
- UDP と SOCKS はない。

**再接続中のリクエストと接続**
- 先にトンネルを止め、終わってから戻す(ProxyForegroundService.kt:215-217)。使用中の接続は待たずに切れる。
- 使用中かどうかはセッション API の利用だけで数える(ProxyRequestCounter.kt:55-57)。普通の CONNECT は数えない。大きな転送の途中でも再接続する。
- すでに受けたリクエストは、ゲートで最大 30 秒待つ。過ぎると 503(ProxyConnectionHandler.kt:114-118)。この待機時間は 500 ミリ秒ごとのポーリング(J/runtime/proxy/ProxyRequestGate.kt:57-65)。

**複数台と復帰**
- 再接続の状態を保存しない。途中で落ちると、機内モードのまま残る。
- START_STICKY だが、作り直されたときはプロキシを始めない(ProxyForegroundService.kt:141-156)。サービスだけ残り、中継は戻らない。
- トンネルの切断は 30 秒ごとの確認で見つける(J/runtime/tunnel/SshReverseTunnelManager.kt:184-194)。再接続は 10 秒から倍に延ばし、60 秒まで(198-209)。ネットワークの復帰でも始め直す(135-146)。
- **連続稼働の制限に当たる。** サービスの種別は dataSync で、対象 SDK は 37(`app/src/main/AndroidManifest.xml:38-40`、`app/build.gradle.kts:19`)。Android 15 以降を対象にすると、画面の外では 24 時間に合計 6 時間まで。時間切れの通知で止まらないと、システムが例外を出す([公式文書](https://developer.android.com/develop/background-work/services/fgs/timeout)、2026-12-20 確認)。この通知を受ける処理はない(検索で確認)。

**Shizuku の使い方**
- 別プロセスで shell コマンドを動かす。終了コードも出力も捨て、すぐ戻る(J/data/shizuku/ShizukuUserService.kt:12-16)。コマンドの失敗は、ネットワークが 30 秒変わらないことでしか分からない。
- 切るコマンドは「データ off → Wi-Fi off → 機内モード on」を 1 行でつなぐ(ShizukuProvider.kt:73)。途中で失敗すると残りが動かない。どこまで進んだかも分からない。

**ハードコードされた値**

| 値 | 場所 |
|---|---|
| 再接続 3 回、基準 3 秒、倍率 2、最大 60 秒 | J/domain/model/AppConfig.kt:164, 170, 175, 180 |
| ネットワークの待ち 30 秒、最小の切断 3 秒、安定化 5 秒 | 同 186, 192, 198 |
| 定時 60 分、3 セッション、クリーンアップ 60 秒、古いセッション 300 秒 | 同 114, 121, 127, 133 |
| ゲートの待ち 30 秒、HTTP の再試行 3 回 | 同 157, 155 |
| SSH の確認 30 秒、再接続 5 秒から 60 秒 | 同 65, 71, 76 |

- ほとんどを画面から変えられる。根拠は「通信会社が IP を手放すのに数秒かかる」という説明だけ(同 188-198)。計測した記録はない。

**テスト・実測**
- 中継のゲートのテストが 7 件ある。ネットワーク・再接続・トンネルをモックに差し替え、仮想の時計を進める。
- 再接続・トンネル・中継のテストはない。上の不具合は、どれもテストのない場所にある。

**安全性**
- **認証がない。** README の手順どおりにすると、VPS の 9999 番を誰でも使える(README.md:82-93)。README に注意書きはある(317)。
- SSH の接続先を確かめない(SshReverseTunnelManager.kt:244)。偽の VPS につながっても気づかない。
- SSH の秘密鍵を暗号化せずに端末の DB に保存する。バックアップも許可している(AndroidManifest.xml:19)。
- **このままでは使わないほうがよい。**

**自作の参考になる点**
- 参考になる点
  - 喪失と復帰の両方を、期限つきのイベントで待つ(IpRotationCoordinator.kt:265-277)。
  - 復帰の条件に VALIDATED を使う。
  - 重複したリクエストは、実行中の結果を一緒に待つ。
  - IP が変わらなければ、切る時間を延ばして試す。
- 避けること
  - コマンドの終了コードを捨てること。
  - 回線を復帰させる処理を、成功の道筋にだけ置くこと。
  - 失敗と「変わらなかった」を同じ結果にすること。
  - 定時の仕組みを、その中から再作成すること。
  - 常駐サービスに dataSync を使うこと。

**読んだ範囲**
- 読んだ: 再接続・ネットワーク・中継・トンネル・Shizuku・サービス・設定の値・README・マニフェスト・ビルド設定・テスト全部。
- 読んでいない: 設定・ダッシュボード・ログの画面、テーマ、画面遷移、一部の DB 定義、設定の変換処理の本体。
