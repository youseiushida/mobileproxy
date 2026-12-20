# Android・adb・povo の、設計の根拠になる仕様

AOSP は `android16-release` ブランチ。Pixel 8 の実機のビルドとは異なる場合がある。

| 記号 | 事実 | 根拠 |
|---|---|---|
| P1 | `setAirplaneMode` は設定値を書いてブロードキャストを投げるだけで戻る。**戻った時点で無線が切れた保証は無い** | [Connectivity](https://android.googlesource.com/platform/packages/modules/Connectivity/+/627eb3c63e7c7cb3cb9f8ea319e4bb1676079c3a) `ConnectivityService.java` 7664-7676 行 |
| P2 | 機内モードの切り替えには `NETWORK_SETTINGS` などが要り、shell はこれを宣言している | 同 3937-3942 行、[frameworks/base](https://android.googlesource.com/platform/frameworks/base/+/99b01a65cc4c104933788b3143285ab6bae65827) `packages/Shell/AndroidManifest.xml` 290 行 |
| P3 | `onAvailable` の直後に必ず `onCapabilitiesChanged`、`onLinkPropertiesChanged` が続く（Android 8 以降）。コールバックの引数はほかのコールバックとの順序が保証される。コールバックの中で同期 API を呼ぶと競合する | Connectivity `ConnectivityManager.java` 4237-4248 行 |
| P4 | `registerNetworkCallback` では、条件を満たさなくなったネットワークごとに `onLost` が来る | 同 4287-4288 行 |
| P5 | `Network.bindSocket` したソケットの通信は、プロセスの既定に関係なくそのネットワークから出る。接続前に呼ぶ必要がある | Connectivity `Network.java` 413-444 行 |
| P6 | 無線が明示的に切られた状態は `ServiceState.STATE_POWER_OFF`。変化は `TelephonyCallback.ServiceStateListener` で届く | frameworks/base `ServiceState.java` 100-103 行、`TelephonyCallback.java` 819 行〜 |
| P7 | `cmd phone data enable/disable` は、既定のデータ SIM のモバイルデータだけを切り替える | [Telephony](https://android.googlesource.com/platform/packages/services/Telephony/+/3066368aaebabf12ee002da3a6ceb46169a79071) `TelephonyShellCommand.java` 963-995 行、`PhoneInterfaceManager.java` 3215-3259 行 |
| P8 | `host:track-devices` は、端末の抜き差しと状態の変化のたびに新しい一覧を送る（ポーリング不要） | [adb](https://android.googlesource.com/platform/packages/modules/adb/+/ce023afef190b0cea7f8939e9dd5ee3ee79b137b) `docs/dev/services.md` 24-30 行 |
| P9 | `host:transport:<serial>` の後に `localabstract:<path>` を頼むと、端末内のソケットへ直接つながる（`adb forward` の登録は不要） | 同 44-48 行、223 行 |
| P10 | adb は既定では 1 ストリームにつき未確認のパケットを 1 つしか流さない。`ADB_BURST_MODE` で緩むが実験的な機能 | adb `docs/dev/delayed_ack.md` |
| P12 | `requestNetwork` は、条件に合うネットワークが無ければ立ち上げようとし、要求は解放するまで続く | Connectivity `ConnectivityManager.java` 4942-4944 行、4979 行 |
| P11 | povo はトッピングが無いと最大 128kbps。180 日間有効なトッピングが無いと利用停止の判定対象になる | [povo2.0 の確認事項](https://povo.jp/en/information/)（2026-12-20 閲覧） |
| P13 | 登録済みの eSIM を有効にする `switchToSubscription` は、`WRITE_EMBEDDED_SUBSCRIPTIONS` を持つ呼び出し元なら利用者の同意画面を出さずに進む。shell はこの権限を宣言している。2 枚のうちどちらの枠に入れるか(portIndex)も指定できる | [telephony](https://android.googlesource.com/platform/frameworks/opt/telephony/+/3449e9e2cd2738d8cdeb88514498f728622e3a6b) `src/java/com/android/internal/telephony/euicc/EuiccController.java` 1154-1265 行、2179-2183 行。frameworks/base `packages/Shell/AndroidManifest.xml` 66 行 |
| P14 | 既定のデータ SIM を替える `setDefaultDataSubId` に要るのは `MODIFY_PHONE_STATE`。shell はこれを宣言している | 同 `subscription/SubscriptionManagerService.java` 3197-3221 行。`AndroidManifest.xml` 258 行 |
| P15 | `cmd phone` には、eSIM の切り替えや既定のデータ SIM の変更をするコマンドが見当たらない。使うなら、端末側のプログラムから API を呼ぶことになる | P7 と同じバージョンの `TelephonyShellCommand.java` のコマンドの一覧 |
| P16 | 通信要求に SIM を指定すると、その SIM で処理するかが判定される。2 枚同時にデータを流せるかは、端末が許す同時接続数などに左右される。このソースだけでは Pixel 8 の答えは出ない | 同 `data/PhoneSwitcher.java` 1195-1245 行、1486-1512 行 |
