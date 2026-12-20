#!/usr/bin/env bash
# APK なし(shell 権限)で、モバイル回線の requestNetwork を保持できるか、固定して通信できるかを計測する。
# 使い方: scripts/android-net-hold.sh <adb のパス> <Android SDK のパス> <端末のシリアル>
# 端末の mobile_data_always_on を一時的に 0 にし、終わったら元の値へ戻す。機内モードや回線のオン・オフはしない。
# 端末にはプログラムを 1 つ置き、終わったら消す。シリアルと IP アドレスは記録しない。
set -euo pipefail
adb=${1:?adb のパス}; sdk=${2:?Android SDK のパス}; serial=${3:?端末のシリアル}
hold=45; limit=45   # ネットワークの解放の猶予は 30 秒(ConnectivityService の DEFAULT_LINGER_DELAY_MS)。それより長くする
here=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d)
out="$here/results/android-net-hold_$(date +%Y%m%dT%H%M%S).txt"
remote=/data/local/tmp/mproxy-net-hold.jar
win() { cygpath -w "$1" 2>/dev/null || echo "$1"; }
dev() { MSYS2_ARG_CONV_EXCL='*' "$adb" -s "$serial" "$@" </dev/null; }
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
android_jar=$(win "$sdk/platforms/android-36/android.jar")

javac -nowarn -encoding UTF-8 --release 11 -cp "$android_jar" -d "$(win "$work/classes")" "$(win "$here/NetHoldProbe.java")"
java -cp "$(win "$tools/lib/d8.jar")" com.android.tools.r8.D8 --min-api 30 --lib "$android_jar" \
  --output "$(win "$work/probe.jar")" "$(win "$work")"/classes/*.class

original=$(dev shell settings get global mobile_data_always_on | tr -d '\r')
case "$original" in 0|1) ;; *) echo "mobile_data_always_on が想定外: $original" >&2; exit 1;; esac
cleanup() {
  dev shell "settings put global mobile_data_always_on $original; rm -f $remote; for p in \$(pgrep -f '[m]proxy-guard'); do kill -9 -\$p; done" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
dev push "$(win "$work/probe.jar")" "$remote" >/dev/null
# USB が抜けても戻るように、先に端末側へ監視を置く
dev shell "setsid sh -c 'sleep 300; settings put global mobile_data_always_on $original; rm -f $remote' mproxy-guard >/dev/null 2>&1 </dev/null &"
{
  date -Iseconds
  dev shell 'echo "$(getprop ro.product.model) / Android $(getprop ro.build.version.release) / $(getprop ro.build.id) / SIM=$(getprop gsm.sim.operator.alpha)"'
  echo "hold=${hold}s limit=${limit}s mobile_data_always_on(元の値)=$original"
  dev shell "CLASSPATH=$remote timeout 240 app_process / NetHoldProbe $original $hold $limit"
} 2>&1 | tr -d '\r' | tee "$out"
echo "戻った後の値: $(dev shell settings get global mobile_data_always_on | tr -d '\r')" | tee -a "$out"
