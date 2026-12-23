#!/usr/bin/env bash
# Our changes to the Android project that `cargo tauri android init` makes. Run from apps/clinic/src-tauri after init.
set -euo pipefail
app=gen/android/app
cp ../android/MainActivity.kt "$app/src/main/java/com/quikpair/clinicflow/MainActivity.kt"
# A clinic hub on the Wi-Fi is plain http://192.168.…:7420, which release builds refuse by default.
sed -i.bak 's/manifestPlaceholders\["usesCleartextTraffic"\] = "false"/manifestPlaceholders["usesCleartextTraffic"] = "true"/' "$app/build.gradle.kts"
rm "$app/build.gradle.kts.bak"
grep -q 'usesCleartextTraffic"\] = "true"' "$app/build.gradle.kts"
! grep -q 'usesCleartextTraffic"\] = "false"' "$app/build.gradle.kts"
# The ClinicFlow icon, now that there is an Android project to put it in.
cargo tauri icon icons/icon.png
