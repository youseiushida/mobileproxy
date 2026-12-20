# mpxd をサービスとして動かす

PC の起動時に mpxd を自動で起動し、異常終了したときは再起動する設定の手順。

## 始める前に

- `mpxd --check config.toml` の結果がすべて `OK` になることを確認する。
- `--check` を実行したのと同じ OS ユーザーで動かす。USB デバッグの許可は、PC のユーザーごとに保存されるため。
- PC がスリープしないように設定する。

mpxd は、起動した時点でスマホが接続されていなくてもよい。スマホを接続すると、その回線が自動で使えるようになる。

## Linux(systemd)

[`server/mpxd.example.service`](../../server/mpxd.example.service) の `User` とパスを環境に合わせて変更し、`/etc/systemd/system/mpxd.service` に保存する。

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now mpxd
journalctl -u mpxd -f            # ログを見る
```

> [!NOTE]
> 構文は `systemd-analyze verify` で確認済み。長時間の運用は未確認。

## Windows(タスク スケジューラ)

管理者の PowerShell で、`server` フォルダから実行する。mpxd が異常終了すると、1 分以内に再起動する。

```powershell
$dir = (Get-Location).Path
Register-ScheduledTask -TaskName mpxd `
  -Action (New-ScheduledTaskAction -Execute "$dir\target\release\mpxd.exe" -Argument config.toml -WorkingDirectory $dir) `
  -Trigger (New-ScheduledTaskTrigger -AtStartup), (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)) `
  -Settings (New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries) `
  -Principal (New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType S4U)
```

- この方法ではログが画面に表示されない。状態は管理 API で確認する。
- 登録を解除するには `Unregister-ScheduledTask -TaskName mpxd` を実行する。

> [!NOTE]
> コマンドの構文は確認済み。タスクの登録と長時間の運用は未確認。
