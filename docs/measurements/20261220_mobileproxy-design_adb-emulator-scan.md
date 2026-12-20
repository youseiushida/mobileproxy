# adb が別のサービスをエミュレータと誤認するか

スクリプト: `scripts/adb-emulator-scan.sh`　結果: `scripts/results/adb-emulator-scan_20261220T213419.txt`

- 環境: Windows 11、adb 37.0.1-15733141。TCP 5555 番は SoftEther VPN Server（`vpnserver_x64.exe`）が待ち受けている。Pixel 8 は未接続。
- 既定ポート（5037）の adb サーバーでは、存在しない `emulator-5554 offline` が `adb devices -l` に出た（手動で 2 回実行して 2 回。スクリプトでの記録は無い）。
- 専用ポート（5048・5049）で 15 秒観測すると、`ADB_LOCAL_TRANSPORT_MAX_PORT` の有無に関係なく出なかった。

## 分かったこと・分からないこと

- 「一覧にある端末 = 使える端末」としてはいけない。設定に書いたシリアルだけを対象にする。
- 対照側でも誤認が出なかったので、`ADB_LOCAL_TRANSPORT_MAX_PORT` に効果があるかは**分からない**。既定ポートと専用ポートで差が出た理由も未確認。
