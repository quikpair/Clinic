# 01 — Architecture and tech stack

## 1. Stack

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** (stable, edition 2024) | One language for server, hub, sync, storage, desktop and mobile shells |
| UI | **Leptos** (Rust → WebAssembly) | Same Rust types as the server; one language |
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
| Tests | `cargo nextest`; `wasm-bindgen-test` for UI parts; Playwright for end-to-end screens | |

### UI layer — decided: pure Rust (Leptos inside Tauri 2)

Decided 2026-12-22 (doc 09, D-1): **the UI is written in Rust too**, with **Leptos** (client-side, compiled to
WebAssembly) running inside the Tauri 2 shell. There is no TypeScript in the product.

- **One language end to end.** The UI uses the same `domain` types as the server (patient, appointment, money), so
  there is no second copy of the types and no generated client to keep in step.
- **Desktop and mobile:** Tauri commands call Rust services directly. **PWA:** the same Leptos app built for the
  browser, calling the cloud API with the same Rust request types.
- **Styling:** plain CSS with design tokens (doc 06), container queries for desktop / tablet / phone layouts.
- **Components:** we build our own small kit (`crates/ui-kit`): button, input, combobox, date/time picker, data grid
  (virtualised), day/week/resource scheduler, tabs, splitter, dialog, sheet, toast, command palette, menus, toggles.
  `leptos-use` for browser helpers; Thaw or Leptonic only as a reference. Budget for this in phase 0 (doc 08) — it is
  the main cost of going pure Rust, because grids and calendars are not ready-made as they are in JavaScript.
- **Why not Dioxus:** it is also good, but Tauri 2 has the plugins we need now (updater, silent printing, deep links,
  notifications, biometrics, barcode scanner, file system) on desktop and mobile. Leptos + Tauri gets all of them.

What "faster" means here, so expectations are right: in a Tauri app the screen is drawn by the system web view
whichever UI language is used, and Leptos updates it very efficiently (fine-grained signals, no virtual DOM). The
speed staff will feel comes mostly from **reading the local database** (no waiting for the internet) and Rust
services, which we have either way. The win of pure Rust is one language and shared types, with fewer bugs between
UI and server.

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
  ui-kit/          Leptos component kit + design tokens (shared by every screen app)
apps/
  server/          cloud binary: control plane + tenant API + public booking + jobs
  clinic/          Tauri 2 app: src-tauri (Rust) — desktop, Android, iOS; embeds hub server
  clinic-ui/       Leptos app for the clinic (desktop + tablet + phone layouts; also the PWA build)
  admin/           Super admin console (Leptos; own navigation; web + desktop build)
  booking-web/     public booking page + embeddable widget (Leptos, small WASM bundle)
  display/         token/queue TV screen (Leptos; browser, Android TV or Tauri kiosk)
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
