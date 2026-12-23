# 00 — Overview: what we are building and is it possible

A new ClinicFlow, written in **Rust**, that runs as:

| Target | How | Same code? |
|---|---|---|
| **Windows / macOS / Linux desktop app** | Tauri 2 shell (Rust) + shared UI | ✅ |
| **Android app** | Tauri 2 mobile target | ✅ |
| **iOS / iPadOS app** | Tauri 2 mobile target (needs a Mac + Xcode + Apple developer account to build and publish) | ✅ |
| **PWA / website** | The same UI built for the browser, talking to the cloud API | ✅ |
| **Cloud server** | Axum (Rust) binary on the VPS | ✅ shares the Rust domain crates |
| **Clinic hub (offline server on a clinic PC)** | The same Axum server, embedded inside the desktop app | ✅ |

**Short answer: yes.** One Cargo workspace holds all the business logic **and the UI** (Leptos, pure Rust). One UI
codebase is used by every screen target, with desktop, tablet and phone layouts. Tauri 2 (stable since Oct 2024) builds the desktop and mobile apps from the same project; the
browser build of that UI is the PWA.

What is *not* identical everywhere, and why:

- **Local database.** Desktop and mobile keep an encrypted **SQLite** copy (Postgres cannot run on a phone).
  The cloud uses **Postgres** (ours or the clinic's own, or Supabase). One query layer (`sea-query`) writes SQL for both.
- **PWA offline.** A browser cannot run our Rust server. The PWA works online, keeps a read cache, and queues a
  few safe actions (new booking, check-in) until the internet is back. Full offline work = desktop or mobile app.
- **Hardware** (silent printing, barcode/label printers, token TV, scanners) — desktop app only, through Tauri plugins.

## The model in one picture

```
                          ┌──────────── Super admin (control plane, our Postgres) ───────────┐
                          │ tenants · clinics · plans · modules · licences · devices         │
                          │ DB connections (sealed) · storage accounts · backup destinations │
                          └────────────┬──────────────────────┬──────────────────────┬────────┘
                                       │                      │                      │
                         Tenant A DB (our Postgres)   Tenant B DB (own Postgres)   Tenant C (offline only)
                         modules: Booking             modules: Booking+Billing     modules: all
                                       │                      │                      │
                ┌──────────────────────┼──────────┐           │            Clinic hub PC (SQLite)
          Desktop app   Mobile app   PWA   Booking link   WhatsApp bot          ▲   LAN   ▲
          (SQLite copy, syncs)              / widget / API                  counter PCs   tablets
```

- **Super admin** creates **tenants** (a clinic business), their **clinics/branches**, picks **modules**
  (Booking only, Booking + Billing, …) and where the tenant's **database**, **files** and **backups** live.
- **Each tenant has its own database** — exactly like the Billing app (its docs/20). It can be:
  a database we create in our Postgres, the tenant's **own Postgres**, a **Supabase** project, or **offline only** (on the clinic hub PC).
- **Hybrid**: every app keeps a local copy and a change log. Online → it syncs every few seconds. Internet down
  → it keeps working; the clinic hub serves other PCs and tablets over the LAN. Back online → it syncs and shows
  any conflicts on a screen.

## Documents

| Doc | What |
|---|---|
| [01-architecture.md](01-architecture.md) | Stack, workspace layout, runtime setups |
| [02-tenancy-modules-plans.md](02-tenancy-modules-plans.md) | Super admin, tenants, clinics, module switching, plans, licences, DB per tenant |
| [03-offline-and-sync.md](03-offline-and-sync.md) | Hybrid online/offline, clinic hub, sync protocol, conflicts |
| [04-storage-and-backups.md](04-storage-and-backups.md) | Many storage accounts with priority, caps and fallback; database backups |
| [05-booking-channels.md](05-booking-channels.md) | Booking link, embeddable widget, WhatsApp, public Booking API |
| [06-ui-design.md](06-ui-design.md) | Desktop-style UI, design system, screen list, mobile UI |
| [07-security-and-compliance.md](07-security-and-compliance.md) | Health-data protection, encryption, audit, DPDP |
| [08-roadmap.md](08-roadmap.md) | Phases, milestones, extra ideas |
| [09-decisions.md](09-decisions.md) | Decisions taken and open questions |
| [10-roles-and-screens.md](10-roles-and-screens.md) | Sign-in and each role's dashboard: reception, nurse, doctor, lab, scan room, radiologist, clinic admin |
| [11-whatsapp-for-staff.md](11-whatsapp-for-staff.md) | WhatsApp menus by role: doctor, nurse, lab, scan room, radiologist, admin |
| [12-pharmacy.md](12-pharmacy.md) | Pharmacy: purchase, batch stock, sale from prescription, GST |
| [13-hrm.md](13-hrm.md) | HRM: staff, roster, attendance, leave, payroll |
| [14-expenses.md](14-expenses.md) | Expenses, petty cash, profit per clinic |
| [16-whatsapp-coexistence.md](16-whatsapp-coexistence.md) | WhatsApp connect (Embedded Signup, coexistence with the phone app), webhooks, inbox |
| [17-build-plan.md](17-build-plan.md) | What is built, what is checked, and the order for porting today's whole app |
| [research-existing-app.md](research-existing-app.md) | Today's app: every feature, route, table, FHIR mapping, number series and state machine |
| [15-notifications.md](15-notifications.md) | Notifications: bell, pop-up, push, WhatsApp; who is told at each hand-over |
| [mockups/patients-doctors.html](mockups/patients-doctors.html) | Port step 2: Patients (phone-first search, register with "Already registered?", Family, Documents, Merge), Settings › Doctors (clinics & fees, hours with slots or token sessions, time off and requests), phone views |
| [mockups/patient.html](mockups/patient.html) | Patient page: tabs under the name, General tab, medicine search with free text, fixed action bar, history sheet, new patient |
| [mockups/reception-billing.html](mockups/reception-billing.html) | Reception billing counter, same layout: patients ready to bill in the sidebar, bill, collect payment |
| [mockups/pharmacy-counter.html](mockups/pharmacy-counter.html) | Pharmacy counter like the Billing app: prescriptions sidebar, bill, collect payment |
| [mockups/notifications.html](mockups/notifications.html) | Notification bell: panel, To do, pop-ups, urgent alerts, what I get |
| [mockups/whatsapp-staff.html](mockups/whatsapp-staff.html) | WhatsApp chats for doctor, lab, radiologist |
| [mockups/roles.html](mockups/roles.html) | Mock-up of sign-in and every role's dashboard (desktop, tablet, phone) |
| [mockups/desktop.html](mockups/desktop.html) | Clickable mock-up of the desktop main window and Super admin |

## Relation to today's ClinicFlow

Today's ClinicFlow (Laravel + Vue + MySQL, `Clinic-Backend` / `Clinic-Frontend`) holds a detailed product spec
(`Clinic-Backend/docs/SPEC.md`): patient master, MRN, encounters, appointments vs tokens, capacity plans, pharmacy ERP,
FHIR/ABDM. **That spec stays the source for clinical behaviour.** This repo changes the *platform*: Rust, desktop-first,
offline, per-tenant databases and storage. An importer moves existing ClinicFlow tenants across (doc 08, phase 9).
