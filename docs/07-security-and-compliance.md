# 07 — Security and health-data protection

Health records are sensitive personal data (India DPDP Act 2023; ABDM rules for health data). With data on many
devices, this must be built in, not added later.

## Data at rest
- Device DBs: **SQLCipher** (AES-256). Key in the OS keychain (macOS Keychain, Windows DPAPI/Credential Manager,
  Android Keystore, iOS Keychain), never in a file next to the DB.
- Local files cache: encrypted with the same key.
- Cloud: tenant DB on TLS-only connections; storage buckets private; backups encrypted with `age` before upload.
- Secrets in the control plane sealed with AES-256-GCM (`SEAL_KEY`), shown masked.

## Data in transit
- TLS everywhere. Hub ↔ device on the LAN: TLS with the hub's certificate pinned at pairing.
- Device tokens are per device, revocable from Super admin; a lost phone can be **remote-wiped** on its next connection.

## Access
- Roles and `module.action` permissions; per-clinic roles.
- Session lock after idle (configurable, e.g. 5 min) → PIN to resume.
- **Audit log** of every read of a patient record (who, when, device) and every change (before/after). Append-only, synced.
- Super admin impersonation: reason required, time-boxed, banner shown to the clinic, audited (today's ClinicFlow spec §54–56).
- Break-glass access for emergencies, audited and reported to the owner.

## Privacy features
- Consent records (booking terms, WhatsApp opt-in, data sharing).
- Patient data export and deletion request handling (DPDP).
- Token TV shows token + first name only (or token only) by clinic choice.
- Sync scopes limit what reaches phones (doc 03 §2).

## Supply chain and updates
- Signed installers and signed Tauri updates; `cargo deny` / `cargo audit` in CI; pinned dependencies.
- Minimum supported app version per tenant; old versions are told to update.
