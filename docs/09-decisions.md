# 09 — Decisions

## Taken in this plan (change by editing here)

| # | Decision | Why |
|---|---|---|
| T-1 | Rust + **Tauri 2** for desktop, Android, iOS; same UI as PWA | One codebase for all targets the brief asks for |
| T-2 | **One database per tenant** (ours / own Postgres / Supabase / offline-only), control plane separate | Same as Billing app docs/20; isolation, data ownership, easy export |
| T-3 | Postgres in the cloud, **SQLite (SQLCipher)** on devices, one query layer | Postgres can't run on phones; one Rust code path |
| T-4 | Local-first with change log + HLC; server decides scarce resources | Works offline; no lost bookings |
| T-5 | Storage router with ordered accounts, caps, fallback, replica | The R2 1 → R2 2 → Supabase → local requirement |
| T-6 | Module gates in service, API, UI and licence | A module switched off can't be used by any path |
| T-7 | UUIDv7 ids, node-code numbering | Offline creation without clashes |
| T-8 | Own auth (Argon2id + JWT Ed25519 + device tokens + PIN) | Must work offline; no dependency on Supabase Auth |

## Open — need your answer

| # | Question | Options | Recommendation |
|---|---|---|---|
| D-1 | **UI language** | (a) TypeScript UI (SolidJS/React) + Rust core · (b) pure Rust UI (Leptos) + Tauri · (c) Dioxus (pure Rust, own renderer) | **(a)** — best grids/calendars/forms, fastest to a polished UI; all logic still Rust |
| D-2 | Product name for the new app | keep "ClinicFlow" · new name | Keep ClinicFlow, version 2 |
| D-3 | Tenant = clinic or group? | DB per tenant (group with branches) · DB per branch | Per tenant; a branch can still be split out later |
| D-4 | Printed MRN format | node-prefixed `CLN-S1-000123` · reserved number blocks | Reserved blocks (short numbers) |
| D-5 | First pilot clinics and their modules | — | Pick 2 Booking-only + 1 full clinic |
| D-6 | Apple developer account + code-signing certificates (Mac, Windows) | — | Needed before phase 0 ends for auto-update |
| D-7 | Keep today's ClinicFlow running for current customers until phase 10? | yes · freeze it now | Yes, bug fixes only |
