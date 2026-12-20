#!/usr/bin/env bash
# 機内モード(airplane)かモバイルデータ(data)を何秒切れば IP が変わるかを測る。idle は切らずに待つだけの対照。その間も adb が切れないかも分かる(切れたら出力が途中で終わる)。
# 使い方: scripts/android-rotation-hold.sh <adb のパス> <Android SDK のパス> <端末のシリアル> <airplane|data|idle> <切っておく秒数>...
# モバイル回線(airplane では Wi-Fi も)が繰り返し切れる。途中で adb が切れても、端末側の見張りが元に戻す。
# シリアルと IP アドレスは記録しない。
set -euo pipefail
adb=${1:?adb のパス}; sdk=${2:?Android SDK のパス}; serial=${3:?端末のシリアル}; method=${4:?airplane か data か idle}; shift 4
[ $# -gt 0 ] || { echo "切っておく秒数を 1 つ以上" >&2; exit 1; }
limit=60
restore='cmd connectivity airplane-mode disable; cmd phone data enable'
total=$(awk -v l=$limit 'BEGIN{s=60; for(i=1;i<ARGC;i++) s+=ARGV[i]+l; printf "%d", s}' "$@")
here=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d)
out="$here/results/android-rotation-hold_$(date +%Y%m%dT%H%M%S).txt"
remote=/data/local/tmp/mproxy-rotation-hold.jar
win() { cygpath -w "$1" 2>/dev/null || echo "$1"; }
dev() { MSYS2_ARG_CONV_EXCL='*' "$adb" -s "$serial" "$@" </dev/null; }
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
android_jar=$(win "$sdk/platforms/android-36/android.jar")

javac -nowarn -Xlint:-deprecation -encoding UTF-8 --release 11 -cp "$android_jar" -d "$(win "$work/classes")" \
  "$(win "$here/NetHoldProbe.java")" "$(win "$here/RotationHoldProbe.java")" 2>"$work/javac.log" || { cat "$work/javac.log"; exit 1; }
(cd "$work/classes" && java -cp "$(win "$tools/lib/d8.jar")" com.android.tools.r8.D8 --min-api 31 --lib "$android_jar" \
  --output "$(win "$work/probe.jar")" ./*.class)

[ "$(dev shell cmd connectivity airplane-mode | tr -d '\r')" = disabled ] || { echo "機内モードがオンなので中止" >&2; exit 1; }
[ "$(dev shell settings get global mobile_data | tr -d '\r')" = 1 ] || { echo "モバイルデータがオフなので中止" >&2; exit 1; }
cleanup() {
  dev shell "$restore; rm -f $remote; for p in \$(pgrep -f '[m]proxy-guard'); do kill -9 -\$p; done" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
dev push "$(win "$work/probe.jar")" "$remote" >/dev/null 2>&1
# 切る前に見張りを置く
dev shell "setsid sh -c 'sleep $total; $restore; rm -f $remote' mproxy-guard >/dev/null 2>&1 </dev/null &"
{
  date -Iseconds
  dev shell 'echo "$(getprop ro.product.model) / Android $(getprop ro.build.version.release) / $(getprop ro.build.id) / SIM=$(getprop gsm.sim.operator.alpha) / $(getprop gsm.network.type) / wifi_on=$(settings get global wifi_on)"'
  echo "method: $method holds: $*"
  dev shell "CLASSPATH=$remote timeout $total app_process / RotationHoldProbe $method $limit $*"
} 2>&1 | tr -d '\r' | tee "$out"
echo "終了後: airplane=$(dev shell cmd connectivity airplane-mode | tr -d '\r') wifi_on=$(dev shell settings get global wifi_on | tr -d '\r') mobile_data=$(dev shell settings get global mobile_data | tr -d '\r')" | tee -a "$out"
