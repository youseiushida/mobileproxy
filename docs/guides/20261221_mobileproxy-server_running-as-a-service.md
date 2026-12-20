# mpxd の常駐のさせ方

先に `mpxd --check config.toml` がすべて `OK` になることを確かめる。

共通の注意:

- スマホの「USB デバッグを許可」は、PC のユーザーごとに覚えられる。`--check` で確かめたのと同じユーザーで動かす。
- PC がスリープしないようにしておく。
- スマホや adb を待つのは mpxd 自身が行う。ここでの設定は、PC の起動時に始めることと、mpxd が落ちたときに起動し直すことのため。
- 強制終了してもよい。IP を変えている途中でも、スマホは自分で元の設定に戻る。

## Linux(systemd)

[`server/mpxd.example.service`](../../server/mpxd.example.service) の `User` と場所を直し、`/etc/systemd/system/mpxd.service` に置く。

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now mpxd
journalctl -u mpxd -f            # 記録を見る
```

書式は `systemd-analyze verify` で確かめた。実際の常時運転は、まだ試していない。

## Windows(タスク スケジューラ)

管理者の PowerShell で、`server` フォルダから実行する。落ちていれば、1 分以内に起動し直す。

```powershell
$dir = (Get-Location).Path
Register-ScheduledTask -TaskName mpxd `
  -Action (New-ScheduledTaskAction -Execute "$dir\target\release\mpxd.exe" -Argument config.toml -WorkingDirectory $dir) `
  -Trigger (New-ScheduledTaskTrigger -AtStartup), (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)) `
  -Settings (New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries) `
  -Principal (New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType S4U)
```

- 実行時間の制限を外しているのは、既定では 3 日で止められるため。
- mpxd の記録は画面に出ない。状態は管理 API で見る。
- 外すときは `Unregister-ScheduledTask -TaskName mpxd`。

コマンドが正しく組み立てられることは確かめた。実際の登録は、まだ試していない。
