# ClinicFlow 2 (Rust) — working notes for Claude Code

Plan lives in `docs/` — read `docs/00-overview.md` first, then the doc for the area you touch. Open questions are in
`docs/09-decisions.md`; don't build past an open decision without asking.

Clinical behaviour (patients, MRN, encounters, appointments vs tokens, capacity, pharmacy) follows today's ClinicFlow
spec: `../Clinic-Backend/docs/SPEC.md`. The Billing app (`~/Herd/Billing-and-order-App/docs`) is the reference for
per-tenant databases (docs/20), desktop offline + sync (docs/18), licences (docs/19), storage/backups (docs/31, 38).

## Rules (from the plan)
- Pure Rust: UI is Leptos (CSR/WASM) in Tauri 2; no TypeScript in the product. Shared components live in `crates/ui-kit`.
- Every screen has desktop (≥1100), tablet (700–1099) and phone (<700) layouts, by container width. Super admin has its own navigation.
- `crates/domain` has no I/O. All writes go through services in one transaction that also writes the change log
  (and the outbox for WhatsApp/email). Never write synced tables directly.
- IDs are UUIDv7. Every synced table has `version`, `updated_at` (HLC), `updated_by_device`, `deleted_at`.
- Human numbers (bill no., MRN, tokens) come from node-code series, never `SERIAL`.
- SQL must run on Postgres **and** SQLite (sea-query); no DB triggers or Postgres-only defaults in synced tables.
- Module gate checked in the service (`require_module`), API, UI and licence.
- Money in integer minor units or `rust_decimal`, never `f64`.
- Secrets (DB URLs, storage keys, tokens) sealed; never logged.
- Staff words: Book, Check in, Call next, Bill, Pay, Done, No-show. Keep staff screens simple; no translation work.
- Mock-ups (`docs/mockups/*.html`) are agreed before a screen is built.
- CI checks stay fast (2–3 min); installers and mobile builds only on release tags.
