# 02 — Super admin, tenants, clinics, modules, plans

## 1. Words

| Word | Meaning |
|---|---|
| **Platform** | Us. The Super admin console and the control-plane database |
| **Tenant** | A customer business (one clinic, or a group with many branches). Has **one database** |
| **Clinic / branch** | A place where patients are seen. A tenant has 1..n clinics |
| **Module** | A switchable part of the product (Booking, Reception, Billing …) |
| **Plan** | A priced bundle of modules + limits. A tenant can also have per-module overrides |
| **Device** | One installed desktop/mobile app (or hub). Has a licence |

## 2. Control plane (our Postgres) — tables

```
tenants              id, name, slug, country, tz, status(trial|active|past_due|read_only|suspended), setup(cloud|cloud_hub|offline|web)
clinics              id, tenant_id, name, slug, address, phone, tz, booking_enabled
tenant_databases     tenant_id, kind(platform|own_postgres|supabase|offline), url_sealed, direct_url_sealed, schema_version, status
plans                id, name, price, period, modules[], limits{users, clinics, doctors, appointments_per_month, storage_gb, devices}
subscriptions        tenant_id, plan_id, period_end, custom_price, status
module_overrides     tenant_id, module, enabled, limits{}, expires_at          ← "give only Booking", "add Billing for 30 days"
devices              id, tenant_id, clinic_id, kind(desktop|hub|mobile|display), machine_hash, node_code(S1..), last_seen, app_version
licences             device_id, payload, signature, renew_by, grace_until
activation_keys      tenant_id, code, uses_left, expires_at
storage_accounts     (doc 04)          backup_destinations (doc 04)
directory            login_email → tenant; booking slug → tenant/clinic; api_key_hash → tenant; whatsapp_number → tenant
platform_audit       who, what, tenant, before/after, at
```

Secrets (DB URLs, storage keys, WhatsApp tokens) are **sealed** with AES-256-GCM using a server key (`SEAL_KEY`),
shown masked after save.

## 3. Super admin console — what it does

- **Tenants:** create, suspend, move setup (cloud ↔ offline), impersonate with reason + banner (time-boxed, audited).
- **New tenant wizard** (one page, four steps):
  1. Business: name, country, time zone, owner name/phone/email, first clinic.
  2. **Modules:** pick a plan *or* tick modules one by one (Booking only / Booking + Billing / Full). Limits per module.
  3. **Database:** *Create for me* (new DB in our Postgres) · *Own Postgres* (paste URL) · *Supabase* (paste URL)
     · *Offline only*. Test connection → must be PG 15+, empty or ours → migrate → seed.
  4. **Files & backups:** platform default, or add the tenant's own storage accounts and backup destinations (doc 04).
  → Create. Shows "Setting up…" until ready; a failed step rolls back the directory rows (never drops tables it didn't create).
- **Clinics** under a tenant: add/remove branches, booking slug, per-clinic modules (a branch may only use Booking).
- **Plans & pricing**, subscriptions, payments recorded, trials, grace, read-only on expiry.
- **Devices & licences:** list, revoke, offline activation code (paste PC code → get activation code).
- **Health board:** per tenant — DB size, schema version, last backup + where, storage used per account, sync lag per
  device, error rate, WhatsApp status. Red when backup > 48 h old or a storage account > 90 % full.
- **Release channels:** stable / beta per tenant; minimum app version.

## 4. Modules

| Module | Key | Needs | Gives |
|---|---|---|---|
| Core (always on) | `core` | — | Users, roles, clinics, patients registry, settings, audit |
| Booking | `booking` | core | Doctor schedules, slots, appointments, booking link, widget, Booking API, reminders |
| Reception & Queue | `reception` | core | Walk-ins, check-in, tokens, queue, TV display, kiosk |
| WhatsApp | `whatsapp` | core | Inbox, booking bot, reminders, bill/report delivery, staff menus by role (doc 11) |
| Doctor / EMR | `emr` | core | Vitals, consultation, diagnosis, prescriptions, history, templates |
| Billing | `billing` | core | Services/price list, bills, payments, receipts, day close, packages, insurance |
| Pharmacy | `pharmacy` | billing | Medicines, suppliers, purchase bills, batches, expiry, sales from prescriptions, GST, H1 register (doc 12) |
| Laboratory | `lab` | core | Orders, samples, results, reports |
| Radiology | `radiology` | core | Orders, studies, reports, image links |
| Patient portal | `portal` | core | Patient login, records, bills, bookings |
| Reports | `reports` | core | Cross-module reports and dashboards |
| HRM | `hrm` | core | Staff, documents with expiry, roster, attendance, leave, payroll, doctor pay share (doc 13) |
| Expenses | `expenses` | core | Expenses with bill photos, recurring, petty cash, approvals, profit view (doc 14) |
| Interop | `interop` | core | FHIR / ABDM |

Dependencies are minimal on purpose (same as current ClinicFlow ADR-0012): every module can be sold alone with core.

**Where the gate is enforced (all four, never only the UI):**

1. **Service layer** — `require_module(ctx, Module::Billing)?` at the top of every service in that module.
2. **API** — route groups are mounted per module; a disabled module returns `403 module_disabled`.
3. **UI** — navigation, menus, command palette and screens built from the granted module list.
4. **Licence** — offline devices get the module list inside the signed licence, so a hub can't switch modules on alone.

Turning a module **off** hides it and blocks writes; data stays. Turning it back on shows the old data again.

## 5. Users, roles, permissions (inside the tenant DB)

- Roles: Owner, Clinic admin, Receptionist, Nurse, Doctor, Lab tech, Lab in-charge, Scan room technician, Radiologist,
  Pharmacist, Billing, Viewer — editable. Each role gets its own dashboard and sidebar (doc 10).
- Permissions are `module.action` keys (`booking.create`, `billing.refund` …) registered in `domain::permissions`
  and seeded by migrations. A permission of a disabled module is ignored.
- A user can work in several clinics of the tenant with a different role in each.
- Desktop/mobile login: email or phone + password online; **4–6 digit PIN** for quick switch at a shared counter, and
  offline sign-in using the last verified password hash on that device.

## 6. Licences and activation

Same as the Billing app (its docs/19): a device activates by signing in, by activation key, or by offline code. The
server returns an Ed25519-signed licence (tenant, device, modules, limits, renew-by, grace-until). Verified on every
start and hourly, offline too; renews silently when online. Expired → read-only after grace.

**Built 2026-12-30** (`crates/store/src/licence.rs`) for PCs connected to ClinicFlow online: signed at every sync round,
30 days, then the PC only shows until it syncs. The signing key is made on first use and sealed in the control database
(`push_keys`, id `licence`); a PC keeps the public half from its first round. Connecting again takes the key anew. Not
built: activation codes for a clinic kept only on a PC, which has no limit.
