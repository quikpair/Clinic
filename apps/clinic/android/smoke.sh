#!/usr/bin/env bash
# Opens the APK on a running emulator: it must install, stay open and show the sign-in screen. Screenshots in ./shots.
set -euo pipefail
apk=$1; pkg=com.quikpair.clinicflow; mkdir -p shots
adb install "$apk"
adb logcat -c
adb shell am start -W -n "$pkg/.MainActivity"
seen() { adb shell uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || return 1; [[ "$(adb shell cat /sdcard/ui.xml)" == *"$1"* ]]; }
ok=0
for _ in $(seq 30); do if seen "Change server"; then ok=1; break; fi; sleep 3; done
adb exec-out screencap -p > shots/sign-in.png
adb shell cat /sdcard/ui.xml > shots/ui.xml || true
adb logcat -d > shots/logcat.txt || true
adb shell pidof "$pkg" >/dev/null || { echo "::error::ClinicFlow closed by itself"; grep -E "FATAL|AndroidRuntime|panicked" shots/logcat.txt | head -40; exit 1; }
[ "$ok" = 1 ] || { echo "::error::The sign-in screen did not appear"; exit 1; }
# Type a clinic that does not exist: "Wrong clinic…" proves the phone reaches ClinicFlow online.
tap_box() { # centre of the nth text box
  local b; b=$(adb shell cat /sdcard/ui.xml | tr '>' '\n' | grep 'class="android.widget.EditText"' | sed -n "$1p" | grep -oE 'bounds="[^"]+"' | grep -oE '[0-9]+' | tr '\n' ' ') || true
  [ -n "$b" ] || { echo "::error::Text box $1 is not on the screen"; exit 1; }
  read -r x1 y1 x2 y2 <<<"$b"; adb shell input tap $(((x1 + x2) / 2)) $(((y1 + y2) / 2)); sleep 2
}
n=0
for text in no-such-clinic smoke@example.com not-a-password; do
  n=$((n + 1)); tap_box $n; adb shell input text "$text"; sleep 1
  if [ $n = 1 ]; then adb exec-out screencap -p > shots/keyboard.png; fi
  adb shell uiautomator dump /sdcard/ui.xml >/dev/null
done
adb shell input keyevent 66
ok=0
for _ in $(seq 10); do if seen "Wrong clinic"; then ok=1; break; fi; sleep 2; done
adb exec-out screencap -p > shots/reached-server.png
[ "$ok" = 1 ] || { echo "::error::The app did not reach ClinicFlow online"; exit 1; }
echo "ClinicFlow opens and reaches ClinicFlow online"
