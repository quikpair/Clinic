# 08 — Roadmap

Order chosen so that a **Booking-only** clinic can go live early, while the offline foundations are in from day one.

| Phase | What | Done when |
|---|---|---|
| **0. Foundations** | Cargo workspace, CI (2–3 min), `domain`/`store` crates with Postgres + SQLite, UUIDv7 + change-log columns, migrations, Leptos `ui-kit` (grid, scheduler, pickers, dialogs) + app shell with desktop/tablet/phone layouts (menu, tabs, panes, status bar, palette), Tauri desktop build | Empty app installs on Windows + Mac, signs in, shows the shell |
| **1. Control plane + Super admin** | Tenants, clinics, plans, module overrides, DB provisioning (create / own PG / Supabase), licences, devices, activation | Super admin creates a Booking-only tenant with its own DB in < 2 min |
| **2. Booking** | Doctors, schedules, slot engine with holds, desk calendar, booking link, widget, public Booking API + webhooks, reminders | A clinic takes bookings from link, widget and desk |
| **3. WhatsApp** | Meta / Quikpair providers, booking bot, reminders, manage-by-reply, inbox | Patient books and cancels on WhatsApp |
| **4. Reception & queue** | Patients registry, walk-ins, check-in, tokens, queue, TV display, kiosk, printing | Full front desk runs on the desktop app |
| **4b. Notifications** | Bell + pop-ups + desktop push for every hand-over (doc 15); mobile push and WhatsApp alerts follow with phases 8 and 3 | A report ready reaches the ordering doctor within seconds |
| **5. Offline & hub** | Local SQLite on devices, sync push/pull, conflicts screen, hub mode + LAN discovery, node-code numbering, offline login | Pull the internet cable for a day: nothing stops, all syncs back |
| **6. Storage router + backups** | Storage accounts with priority/caps/fallback/replica, backups to Drive/S3/local, schedules, test restore, health board | R2 #1 fills → R2 #2 takes over with no one noticing |
| **7. Billing** | Services, bills, payments, day close, packages | Booking + Billing tenants live |
| **8. Doctor / EMR + mobile apps** | Vitals, consultation, prescriptions, templates, history; Android + iOS release | Doctor works from tablet/phone, offline too |
| **9. Pharmacy, Lab, Radiology, Portal, Reports** | Pharmacy purchase/stock/sale (doc 12); lab and scan room/radiologist screens (doc 10) | Full clinic |
| **9b. Staff WhatsApp, HRM, Expenses** | Role menus on WhatsApp (doc 11); HRM (doc 13); Expenses (doc 14) | Owner runs staff and money from the same app |
| **10. Move customers** | Importer from current ClinicFlow (MySQL) → tenant DB; run side by side; switch | Existing clinics moved without data loss |
| **11. Interop** | FHIR, ABDM | |

## Extra ideas (worth doing)

**For bookings and fewer no-shows**
- Pay-to-confirm (small deposit by UPI link) for clinics with high no-shows.
- Smart waitlist: a cancelled slot is offered automatically on WhatsApp to the next person.
- Recall campaigns: "your BP review is due" from follow-up dates set in consultation.
- "Running late" broadcast: doctor late 30 min → WhatsApp all of today's booked patients in one click.
- Live queue link for patients: "you are 4th, about 20 min" so they wait at home, not in the hall.
- Google Business Profile "Book" button and Instagram link pointing to the booking page.

**For the clinic team**
- Command palette + keyboard flow so a receptionist never needs the mouse.
- Voice dictation for doctors (on-device where possible) into notes.
- Prescription templates per diagnosis; print in English with Malayalam instructions for the patient.
- End-of-day summary on WhatsApp to the owner.

**For you (the platform)**
- Health board with red flags (no backup in 48 h, storage > 90 %, device not synced 24 h, licence ending).
- Usage-based add-ons (extra appointments/month, extra storage, extra WhatsApp numbers) from today's plan engine.
- White-label: clinic's own domain for booking page, own app name/logo in the desktop title bar.
- Release channels (beta clinics first) and remote config/feature flags per tenant.
- Remote support: with the clinic's consent, view their screen state and sync log from Super admin.
- AI receptionist (phone/WhatsApp) booking through the public API — matches your current marketing.
