# 01 — Architecture and tech stack

## 1. Stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** (stable, edition 2024) | One language for server, hub, sync, storage, desktop and mobile shells |
| App shells | **Tauri 2** | Windows, macOS, Linux, Android, iOS from one project; small installers (~10 MB vs ~150 MB Electron); auto-update; plugins for printing, notifications, deep links, biometrics |
| HTTP server | **Axum** + Tower | Same router runs in the cloud and embedded in the desktop hub |
| Database access | **sea-query + sqlx** (or SeaORM on top) | One query builder → Postgres SQL in the cloud, SQLite SQL on devices |
| Cloud DB | **PostgreSQL 15+** (ours, tenant's own, or Supabase) | One database per tenant |
| Device DB | **SQLite + SQLCipher** (encrypted) | Runs everywhere incl. phones; patient data encrypted at rest |
| Migrations | `sqlx migrate`, one folder per dialect, generated from the same definitions | Same schema version everywhere |
| Files | `object_store` crate (S3, R2, Supabase S3, GCS, Azure, local disk) + Google Drive driver | Storage router (doc 04) |
| Jobs | Postgres-backed queue (`jobs` table, `SKIP LOCKED`) in the cloud; same table in SQLite on the hub | No Redis needed |
| Realtime | WebSocket (Axum) for queue/token boards; Postgres `LISTEN/NOTIFY` in the cloud | |
| Auth | Our own: Argon2id passwords, short JWT (Ed25519) + refresh, device tokens, offline PIN | Works offline |
| Licences | Ed25519-signed licence per device (same design as Billing app docs/19) | |
| PDF / print | HTML templates → system print (desktop silent print), `typst` for server-side PDFs | |
| Observability | `tracing` + OpenTelemetry, Sentry | |
| Tests | `cargo nextest`, Playwright for UI | |

### UI layer — recommended choice

**Recommended: TypeScript UI (SolidJS or React) + Tailwind + a headless component kit, inside Tauri.**
All business logic stays in Rust; the UI calls it through Tauri commands (desktop/mobile) or HTTP (PWA) via one
generated client (`specta` / `ts-rs` export Rust types to TypeScript, so types never drift).

Why not a pure-Rust UI: Leptos and Dioxus work and also target desktop + web + mobile, but a clinic app is mostly
**data grids, calendars, date pickers, rich forms, drag-and-drop schedules and charts**. The TypeScript ecosystem has
mature, accessible versions of all of these (TanStack Table/Virtual, FullCalendar-class schedulers, Radix/Ark UI,
cmdk). In Rust we would build most of them ourselves. This is the one place where "everything in Rust" costs more
than it gives. If you prefer pure Rust anyway, the plan works unchanged with **Leptos + Tauri** — see doc 09, D-1.

## 2. Repository layout (Cargo workspace + one UI package)

```
crates/
  domain/          entities, rules, state machines, module registry, permissions — no I/O
  store/           repositories over sea-query; Postgres + SQLite backends; migrations
  sync/            change log, push/pull, cursors, conflict rules, LAN discovery (mDNS)
  files/           storage router: accounts, priority, caps, fallback, replication (doc 04)
  backup/          pg_dump / SQLite backup → zstd → age encryption → destinations
  auth/            passwords, JWT, device tokens, PIN, licence verify/sign
  api/             Axum routes + OpenAPI (utoipa) — used by cloud server AND clinic hub
  booking/         slot engine, holds, public booking, widget/API/WhatsApp adapters
  notify/          WhatsApp (Meta / Quikpair), SMS, email, push; outbox
  control/         control-plane services: tenants, plans, provisioning, licences
apps/
  server/          cloud binary: control plane + tenant API + public booking + jobs
  clinic/          Tauri 2 app: src-tauri (Rust) — desktop, Android, iOS; embeds hub server
  ui/              the shared UI (desktop + mobile + PWA builds)
  admin/           Super admin console (web only, served by server on admin host)
  booking-web/     public booking page + embeddable widget (tiny bundle)
  display/         token/queue TV screen (browser, Android TV or Tauri kiosk)
docs/
```

Rules (to keep the workspace healthy):

- `domain` never touches I/O. Services take a `Store` trait, so the same code runs on Postgres and SQLite.
- Every write goes through a service inside a transaction and appends to the **change log** (doc 03) and, if it has
  outside effects (WhatsApp, email), to the **outbox**.
- Module gates are checked in the service layer, not only in the UI (doc 02 §4).
- IDs are **UUIDv7** everywhere (sortable, generated offline without clashes). Human numbers (MRN, bill no.) come
  from per-device series (doc 03 §5).
- Money: integer minor units (`i64` paise) or `rust_decimal`; never `f64`.

## 3. Runtime setups (per tenant, chosen by Super admin)

Same idea as the Billing app's setups A–D:

| Setup | Who holds the data | Internet down |
|---|---|---|
| **Cloud** | Tenant DB in the cloud. Each app keeps a local copy and syncs. | Each device keeps working on its own copy; syncs later |
| **Cloud + hub** | Cloud DB **and** a hub PC at the clinic with a full copy | Counter PCs and tablets switch to the hub over the LAN, so they still see each other's work |
| **Offline only** | Hub PC only. No cloud DB. Backups go to Drive / USB / S3 | Nothing changes |
| **Web only** | Cloud DB; staff use the PWA in a browser | Read-only cache + small write queue |

A tenant can move between setups later (cloud → offline and back), following Billing app docs/40.

```
Clinic                                           Cloud (VPS)
┌───────────────────────────────┐                ┌───────────────────────────────┐
│ Hub PC: Tauri app + Axum hub  │◀── sync ──────▶│ server: Axum                  │
│   SQLite (encrypted)          │   (HTTPS/WSS)  │  ├ control plane (our PG)     │
│   ▲            ▲              │                │  ├ tenant API → tenant PG     │
│ LAN│(mDNS)     │LAN           │                │  ├ public booking / widget /  │
│ Counter PC   Doctor tablet    │                │  │  Booking API / WhatsApp     │
│ (own SQLite)  (own SQLite)    │                │  └ jobs: backups, reminders   │
└───────────────────────────────┘                └───────────────────────────────┘
```

## 4. How a request reaches the right database

1. Every signed-in request carries a JWT with `tenant_id`, `clinic_id`, `user_id`, `device_id`, granted modules.
2. The server looks up the tenant in the control plane (cached), opens a pooled connection to **that tenant's** DB
   (`deadpool` / sqlx pool per tenant, idle pools closed after N minutes).
3. Public links (`/b/<clinic-slug>`, widget, Booking API key, WhatsApp number) resolve to a tenant through the
   control plane's directory first.
4. Jobs loop over active tenants and run each one's due jobs in its own DB.

## 5. Deployment

- `server` runs on the existing Hostinger VPS (systemd, behind Nginx/Caddy), next to the current ClinicFlow until
  customers are moved. Control-plane Postgres on the VPS (or managed).
- Desktop installers: GitHub Releases on a public releases repo, Tauri updater (signed). macOS needs signing +
  notarisation for auto-update; Windows signing recommended (SmartScreen).
- Mobile: Play Store and App Store. Android also as a direct APK for clinic tablets.
- CI: GitHub Actions, kept **fast (2–3 min)** for checks; slow builds (mobile, installers) only on release tags.
