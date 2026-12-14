#!/usr/bin/env bash
set -euo pipefail

ANDROID="$(cd "$(dirname "$0")/.." && pwd)"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export JAVA_HOME="${JAVA_HOME:-/opt/android-studio/jbr}"
ADB="$ANDROID_HOME/platform-tools/adb"
APP=app.vleerapp.vleer

if [ "${1:-}" != "logs" ]; then
  "$ANDROID/scripts/build-core.sh"
  "$ADB" wait-for-device
  "$ANDROID/gradlew" -p "$ANDROID" -q :app:installDebug
  "$ADB" shell am force-stop "$APP"
  "$ADB" shell am start -n "$APP/.MainActivity" >/dev/null
fi

uid="$("$ADB" shell pm list packages -U "$APP" | tr -d '\r' | sed -n "s/^package:$APP uid://p")"
exec "$ADB" logcat -v color --uid="$uid" -T 1
