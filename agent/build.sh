#!/usr/bin/env bash
# agent.jar を作る。
# 使い方: agent/build.sh <kotlinc のフォルダ> <Android SDK のパス>
# Kotlin 2.5.0 の公式配布物(sha256 eed3e0c9…815a27)と、build-tools 36.1.0、platform 36 で確認した。
set -euo pipefail
kotlinc=${1:?kotlinc のフォルダ}; sdk=${2:?Android SDK のパス}
here=$(cd "$(dirname "$0")" && pwd); work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
win() { cygpath -w "$1" 2>/dev/null || echo "$1"; }
android_jar=$(win "$sdk/platforms/android-36/android.jar")
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)

java -Xmx1g -cp "$(win "$kotlinc/lib/kotlin-compiler.jar")" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
  -kotlin-home "$(win "$kotlinc")" -no-jdk -no-reflect -jvm-target 11 -Werror -cp "$android_jar" \
  -d "$(win "$work/classes.jar")" $(for f in "$here"/src/*.kt; do win "$f"; done)
mkdir -p "$here/out"
java -Xmx1g -cp "$(win "$tools/lib/d8.jar")" com.android.tools.r8.R8 --release --min-api 31 --lib "$android_jar" \
  --pg-conf "$(win "$here/rules.pro")" --output "$(win "$here/out/agent.jar")" \
  "$(win "$work/classes.jar")" "$(win "$kotlinc/lib/kotlin-stdlib.jar")"
ls -l "$here/out/agent.jar"
