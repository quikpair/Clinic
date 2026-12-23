# 19 — Desktop app (Windows, Mac) with PostgreSQL inside

Decision D-10 (2026-12-23). Same approach as the Billing app (its docs/18), in Rust: Tauri 2 instead of Electron,
the clinic server (`apps/server`) instead of Next.js, `postgresql_embedded` instead of `embedded-postgres`.

## What happens on a clinic PC
1. **Install:** one file, `ClinicFlow-Setup-<v>.exe` (Windows, installs for the current user, no admin needed) or
   `ClinicFlow-<v>-mac-arm64.dmg` / `…-mac-x64.dmg`. PostgreSQL 18 is inside the app; nothing else to install.
2. **First start:** PostgreSQL is unpacked into the app's data folder and its database is created (up to a minute;
   the screen says "Starting ClinicFlow…"). Then **Set up this clinic**: company, first clinic, owner login.
3. **Every start:** PostgreSQL starts on this computer only (127.0.0.1:7421, password made once per computer and kept
   in the data folder), then the clinic server on 127.0.0.1:7420, then the screens. Closing the app stops PostgreSQL.
   After a crash or power cut the next start stops the left-over PostgreSQL and starts it cleanly; `fsync` is on,
   so nothing saved is lost.
4. **Clinic hub:** a file named `hub-lan` in the data folder makes the clinic server listen on the clinic network
   (0.0.0.0:7420) for other PCs, tablets and phones. PostgreSQL itself is never on the network.

| | Windows | Mac |
|---|---|---|
| Data folder | `%APPDATA%\com.quikpair.clinicflow` | `~/Library/Application Support/com.quikpair.clinicflow` |
| Inside | `postgresql/` (the program), `pgdata/` (the data), `postgres-password`, `sealing.key`, `device-id` | same |

## Updates
- Installed apps check the releases repository at start (after a minute) and every 4 hours, download a newer
  version quietly, and install it **when the app is closed** — never in the middle of a visit.
- An update replaces the program only; the data folder stays. Database changes run on the next start.
- Updates are signed (Tauri updater key); an app only installs updates signed with that key.

## Releasing
```bash
git tag -a desktop-v2.0.1 -m "What changed" && git push origin desktop-v2.0.1
```
`.github/workflows/desktop-release.yml` builds Windows, Mac (Apple chip) and Mac (Intel) on GitHub, then publishes
release `v<version>` with the installers, the update files and `latest.json` to the releases repository
(`vars.RELEASES_REPO` = thamjeedpbr/Clinic-Flow-Release, public, no source code). Settings it needs are listed at the top of the workflow.
Download page: `/download` on the ClinicFlow website (deploy/README.md) always shows the newest release.
Not yet: code signing (D-6), so Windows shows "More info → Run anyway" and Mac needs "Open Anyway" once in System
Settings › Privacy & Security. The Mac app is signed ad hoc (`signingIdentity: "-"`): with no signature at all, Macs
with an Apple chip call a downloaded app damaged and offer no way to open it. Also not yet: sync with the cloud (doc 03).

## Android app
The same screens in a Tauri Android app, `ClinicFlow-<v>.apk`, part of every desktop release and on `/download`. It has no
database: it signs in to ClinicFlow online, or to a clinic hub on the Wi-Fi (Sign in › Change server).
- `.github/workflows/android.yml` makes the Android project (`cargo tauri android init`, not kept in git), applies
  `apps/clinic/android/prepare.sh`, builds, signs, and opens the app on an Android emulator before anything is published.
- `git tag android-v2.0.0 && git push origin android-v2.0.0` adds the APK to a release that is already published.
- **Signing key:** one key forever (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, alias `clinicflow`). Phones
  refuse an update signed with another key.
- Updates: staff download the new APK and install it over the old one. Not yet: Google Play, an "update available" message.
