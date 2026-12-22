# ClinicFlow 2 (Rust)

Clinic management for single clinics and groups: booking, reception & queue, doctor records, billing, pharmacy, lab,
radiology — **each module switched on per clinic by Super admin**.

One Rust codebase, many targets:

- **Desktop app** — Windows, macOS, Linux (Tauri 2), with a real desktop UI: menus, tabs, panes, keyboard shortcuts.
- **Mobile app** — Android and iOS (Tauri 2 mobile).
- **PWA / web** — same UI in the browser.
- **Cloud server** — Axum; control plane + one database per tenant (our Postgres, the clinic's own Postgres, or Supabase).
- **Clinic hub** — the same server inside the desktop app, so the clinic keeps working when the internet is down.

Plus: many storage accounts per tenant with priority, size caps and fallback (e.g. R2 #1 → R2 #2 → Supabase → local),
encrypted backups to Google Drive / S3 / local, and booking through a link, a website widget, WhatsApp or a public API.

**Status:** planning. Start with [docs/00-overview.md](docs/00-overview.md). Desktop UI mock-up:
[docs/mockups/desktop.html](docs/mockups/desktop.html).
