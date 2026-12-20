#!/usr/bin/env bash
# adb サーバーが 5555-5585 の待ち受けをエミュレータと誤認するか、
# ADB_LOCAL_TRANSPORT_MAX_PORT=5554 で走査を止められるかを計測する。
# 使い方: scripts/adb-emulator-scan.sh <adb のパス> <観測秒数>
# 既存の adb サーバー(5037)には触れず、専用ポートを使い、終わったら止める。
set -euo pipefail
adb=${1:?adb のパス}; window=${2:?観測秒数}
out="$(dirname "$0")/results/adb-emulator-scan_$(date +%Y%m%dT%H%M%S).txt"
observe() { # $1=ラベル $2=adb サーバーのポート $3=MAX_PORT(空なら既定)
  ( unset ADB_LOCAL_TRANSPORT_MAX_PORT
    if [ -n "$3" ]; then export ADB_LOCAL_TRANSPORT_MAX_PORT="$3"; fi
    "$adb" -P "$2" start-server >/dev/null 2>&1
    seen=$(timeout "$window" "$adb" -P "$2" track-devices 2>/dev/null | tr -d '\r' | grep -ao 'emulator-[0-9]*' | sort -u | tr '\n' ' ' || true)
    "$adb" -P "$2" kill-server >/dev/null 2>&1 || true
    echo "$1 max_port=${3:-default} window=${window}s emulators_seen=[${seen% }]" )
}
{
  date -Iseconds; "$adb" version | tr -d '\r' | sed -n 1,2p
  echo "listeners_5555-5585:"; netstat -ano | tr -d '\r' | grep LISTENING | grep -E ':55(5[5-9]|[67][0-9]|8[0-5]) ' || echo "  none"
  observe default 5048 "" & observe limited 5049 5554 & wait
} | tee "$out"
