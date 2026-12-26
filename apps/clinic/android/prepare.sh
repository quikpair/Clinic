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
# Android 17 asks apps made for it (target 37) for a permission before they may reach the Wi-Fi network, where a clinic
# hub is. Stay on 36 until the app asks for it.
sed -i.bak 's/targetSdk = 37/targetSdk = 36/' "$app/build.gradle.kts"
rm "$app/build.gradle.kts.bak"
grep -q 'targetSdk = 36' "$app/build.gradle.kts"
# Check in and Check out ask the phone where it is (doc 13). The web view asks the person, only if it is declared here.
# The phone need not have GPS: a tablet without it can still install the app.
manifest="$app/src/main/AndroidManifest.xml"
python3 - "$manifest" <<'PY'
import sys
path = sys.argv[1]
text = open(path, encoding="utf-8").read()
lines = """    <uses-permission android:name="android.permission.ACCESS_COARSE_LOCATION" />
    <uses-permission android:name="android.permission.ACCESS_FINE_LOCATION" />
    <uses-feature android:name="android.hardware.location.gps" android:required="false" />
    <uses-feature android:name="android.hardware.location" android:required="false" />
"""
if "ACCESS_FINE_LOCATION" not in text:
    at = text.index("    <application")
    text = text[:at] + lines + text[at:]
    open(path, "w", encoding="utf-8").write(text)
PY
grep -q 'android.permission.ACCESS_FINE_LOCATION' "$manifest"
grep -q 'android.permission.ACCESS_COARSE_LOCATION' "$manifest"
# The ClinicFlow icon, now that there is an Android project to put it in.
cargo tauri icon icons/icon.png
