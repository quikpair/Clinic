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
| D-1 | **Pure Rust UI: Leptos inside Tauri 2** (decided 2026-12-22) | One language and shared types end to end; Tauri plugins for print/update/mobile. Cost: we build our own grid, scheduler and pickers (doc 01 §1) |
| T-9 | Super admin is its own app with its own navigation (Overview, Tenants, Plans, Devices, Storage, Backups, Health, Settings) — never the clinic's screens | Different job, different people |
| T-10 | One UI, three layouts by available width: desktop (≥1100 px), tablet (700–1099), phone (<700) | Same screens arranged properly on each device (doc 06 §2a) |
| D-3 | **One database per tenant (group with branches)** (decided 2026-12-22) | Needed for offline hubs and per-tenant storage; a branch can still be split out later |
| D-8 | **Today's FHIR-aligned schema, with four differences** (decided 2026-12-22) | Same tables, columns, statuses and FHIR R4 mappings as today's ClinicFlow (`research-existing-app.md`), except: one database per tenant instead of `organization_id` in a shared one; UUIDv7 ids instead of ULID (imported ULIDs kept as they are); money in integer paise instead of `DECIMAL(12,2)`; no database triggers (append-only rules in the service layer) |
| D-9 | **Super admin database + a common company database, or the company's own database** (decided 2026-12-23) | Super admin data (companies, where their data lives, super admin logins) is in the **control database**. A company's data is either in the **common database**, in a Postgres schema of its own (`t_<slug>`, same tables, no `organization_id`), or in **its own database**: one we create on our Postgres server, or one supplied as a connection address (own Postgres, Supabase). Chosen when the company is created; a company in the common database can be **moved to its own database** later (copy, check counts, switch; the old copy is removed by hand). Details: doc 18. Supersedes "one database per tenant" in T-2 / D-3 / D-8 for the cloud; hubs and devices keep one SQLite file per company |
| D-4 | **Printed MRNs from reserved blocks** (decided 2026-12-23) | While online, each clinic PC gets a block of 200 MRNs from the cloud (a new one when fewer than 50 are left), so printed MRNs stay short and look like today's (`ASC-000123`). A PC that runs out while offline numbers with its PC code (`ASC-S1-000001`) until it is back online. Bills, visits, prescriptions, receipts and sales made on a PC carry its code (`PMN/INV/2612/S1/00001`) |
| D-10 | **PostgreSQL everywhere a database is kept: cloud and desktop** (decided 2026-12-23) | The desktop app (Windows, Mac) ships with PostgreSQL inside it: started in the background with the app, data in the app's data folder, nothing to install or set up. Same engine as the cloud, so data moves and sync have no differences to handle, and many people can write at once on a clinic hub. Phones and tablets keep no database of their own: they use the clinic hub or the cloud. Replaces SQLite (SQLCipher) on devices in T-3; SQLite stays only for quick local tests |

## Open — need your answer

| # | Question | Options | Recommendation |
|---|---|---|---|
| D-2 | Product name for the new app | keep "ClinicFlow" · new name | Keep ClinicFlow, version 2 |
| D-5 | First pilot clinics and their modules | — | Pick 2 Booking-only + 1 full clinic |
| D-6 | Apple developer account + code-signing certificates (Mac, Windows) | — | Needed before phase 0 ends for auto-update |
| D-7 | Keep today's ClinicFlow running for current customers until phase 10? | yes · freeze it now | Yes, bug fixes only |
| H-1…H-4 | Staff module: staff without a phone, forgotten check-outs, who sees salaries, doctors' attendance | see doc 13 §10 | As recommended there |
