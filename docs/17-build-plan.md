# 17 — Build plan (what is built, in what order)

Started 2026-12-22. Open decisions D-2…D-7 (doc 09) follow their recommendations until told otherwise: keep the name
ClinicFlow, one database per tenant, reserved MRN blocks, keep today's app running for current customers.

## Can one Rust codebase really cover everything?

Yes. The same code ships as:

| Target | How |
|---|---|
| Windows, macOS, Linux desktop | `apps/clinic` (Tauri 2) wrapping `apps/clinic-ui` (Leptos → WebAssembly) |
| Android, iOS | the same Tauri 2 project (`tauri android build`, `tauri ios build`) |
| Browser / PWA | `apps/clinic-ui` built with Trunk, served by the server |
| Cloud server | `apps/server` (Axum) on Postgres, one database per tenant |
| Clinic hub (offline) | the same API inside the desktop app, on SQLite, reachable over the LAN |

Online, offline and hybrid come from the store working on **both Postgres and SQLite with the same queries**
(sea-query), UUIDv7 ids made on any device, and the change log that sync replays (doc 03).

## Workspace

```
crates/domain    rules with no I/O: money, ids, HLC, numbering, billing totals, pharmacy FEFO,
                 visit states, roles, WhatsApp webhook parsing + signature + coexistence rules
crates/store     database: one pool (Postgres or SQLite), migrations, repositories, change log, outbox
crates/notify    WhatsApp: Meta Graph client, fake client, onboarding, coexistence, outbox worker
crates/api       Axum routes shared by the cloud server and the clinic hub
crates/ui-kit    Leptos components + design tokens (same tokens as the mock-ups)
apps/server      cloud / hub binary
apps/clinic-ui   Leptos app: login, reception, billing counter, pharmacy counter, WhatsApp settings + inbox
apps/clinic      Tauri 2 shell (desktop + mobile), can run the hub inside
```

## Slices, in order

| # | Slice | State |
|---|---|---|
| 1 | Workspace, CI (fmt, clippy, tests, WASM check) | built |
| 2 | Domain rules + unit tests | built |
| 3 | Store: migrations for Postgres and SQLite, change log, outbox, tenant directory | built |
| 4 | API: sign in, patients, check in + tokens, today's list with doctor filter | built |
| 5 | Billing counter API: ready to bill, services, bill + pay, earlier dues, bill to account | built |
| 6 | Pharmacy counter API: prescriptions queue, FEFO batches, sale | built |
| 7 | WhatsApp: Embedded Signup + coexistence, webhooks, inbox, sending, outbox worker (doc 16) | built |
| 8 | Leptos UI: shell with desktop / tablet / phone layouts, the screens above | built |
| 9 | Tauri shell for desktop and mobile | built (installers on release tags) |
| 10 | Sync push/pull between hub and cloud, LAN discovery | next |
| 11 | Booking engine, doctor EMR, lab, radiology, HRM, expenses, storage router, backups | after |

"Built" means code in the repo that compiles and passes its tests in CI; it is not yet used by a clinic.

## Running it

```bash
cargo run -p clinicflow-server -- --demo          # SQLite in ./data, demo tenant + logins, http://localhost:7420
DATABASE_URL=postgres://… cargo run -p clinicflow-server
```

Demo logins (local only): `reception@demo` / `demo1234`, `pharmacy@demo` / `demo1234`, `admin@demo` / `demo1234`.
