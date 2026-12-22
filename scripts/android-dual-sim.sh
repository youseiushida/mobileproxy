#!/usr/bin/env bash
# 1 台に SIM が 2 つあるとき、データ用でない SIM でも同時に通信できるか、データ用の SIM の切り替えに何秒かかるかを計測する。
# 使い方: scripts/android-dual-sim.sh <adb のパス> <Android SDK のパス> <端末のシリアル> [往復の回数]
# データ用の SIM が繰り返し切り替わり、そのたびにモバイル回線が切れる。終わったら、データ用の SIM と SIM ごとのデータのオン・オフを元へ戻す。
# 途中で adb が切れても、端末側の監視が元に戻す。シリアルと IP アドレスは記録しない。
set -euo pipefail
adb=${1:?adb のパス}; sdk=${2:?Android SDK のパス}; serial=${3:?端末のシリアル}; rounds=${4:-3}
total=$((150 + rounds * 2 * 70))
here=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d)
out="$here/results/android-dual-sim_$(date +%Y%m%dT%H%M%S).txt"
remote=/data/local/tmp/mproxy-dual-sim.jar
win() { cygpath -w "$1" 2>/dev/null || echo "$1"; }
dev() { MSYS2_ARG_CONV_EXCL='*' "$adb" -s "$serial" "$@" </dev/null; }
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
android_jar=$(win "$sdk/platforms/android-36/android.jar")

javac -nowarn -Xlint:-deprecation -encoding UTF-8 --release 11 -cp "$android_jar" -d "$(win "$work/classes")" \
  "$(win "$here/NetHoldProbe.java")" "$(win "$here/DualSimProbe.java")" 2>"$work/javac.log" || { cat "$work/javac.log"; exit 1; }
(cd "$work/classes" && java -cp "$(win "$tools/lib/d8.jar")" com.android.tools.r8.D8 --min-api 31 --lib "$android_jar" \
  --output "$(win "$work/probe.jar")" ./*.class)

[ "$(dev shell cmd connectivity airplane-mode | tr -d '\r')" = disabled ] || { echo "機内モードがオンなので中止" >&2; exit 1; }
original=$(dev shell settings get global multi_sim_data_call | tr -d '\r')
flags=$(dev shell "settings list global" | tr -d '\r' | grep -E '^mobile_data[0-9]+=[01]$' | paste -sd, -)
case "$original" in ''|*[!0-9]*) echo "データ用の SIM が分からない: $original" >&2; exit 1;; esac
[ -n "$flags" ] || { echo "SIM ごとのデータの設定が読めない" >&2; exit 1; }
run="CLASSPATH=$remote app_process / DualSimProbe"
cleanup() {
  dev shell "$run restore $original $flags; rm -f $remote; for p in \$(pgrep -f '[m]proxy-guard'); do kill -9 -\$p; done" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
dev push "$(win "$work/probe.jar")" "$remote" >/dev/null 2>&1
# 切り替える前に監視を置く
dev shell "setsid sh -c 'sleep $total; $run restore $original $flags; rm -f $remote' mproxy-guard >/dev/null 2>&1 </dev/null &"
{
  date -Iseconds
  dev shell 'echo "$(getprop ro.product.model) / Android $(getprop ro.build.version.release) / $(getprop ro.build.id) / SIM=$(getprop gsm.sim.operator.alpha) / $(getprop gsm.network.type) / wifi_on=$(settings get global wifi_on) / mobile_data_always_on=$(settings get global mobile_data_always_on)"'
  echo "rounds=$rounds 元のデータ用 SIM=sub$original $flags"
  dev shell "$run run $rounds $original $flags" || true
} 2>&1 | tr -d '\r' | tee "$out"
trap - EXIT; cleanup
echo "終了後: データ用 SIM=sub$(dev shell settings get global multi_sim_data_call | tr -d '\r') $(dev shell "settings list global" | tr -d '\r' | grep -E '^mobile_data[0-9]+=' | paste -sd, -) airplane=$(dev shell cmd connectivity airplane-mode | tr -d '\r')" | tee -a "$out"
