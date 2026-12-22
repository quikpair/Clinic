# ClinicFlow (existing Laravel app): research for the Rust rewrite

## Sources
- **Backend:** `/Users/thamjeedlal/Clinic/Clinic-Backend`
  - Code is split by domain under `app/Domain/*`, not `app/Modules`.
  - The super-admin panel is Filament, in `app/Filament`.
  - Shared infrastructure is in `app/Support/*`.
- **Routes:**
  - `routes/api.php`: 542 routes under `/api/v1`, taken from `php artisan route:list`.
  - `routes/mcp.php`: an MCP server and an OAuth 2.1 server at the site root.
  - `routes/console.php`: the scheduler.
  - `routes/channels.php`: realtime broadcast channels.
- **Docs:**
  - `docs/SPEC.md`: 244 sections.
  - `docs/PLAN.md`: phases 1A–1O.
  - `docs/decisions/0001…0016`: the ADRs.
  - One doc per module: `fhir.md`, `database.md`, `tenancy.md`, `queue.md`, `laboratory.md`, `pharmacy.md`, `billing.md`, `appointment.md`, `reception.md`, `whatsapp*.md`, `abdm.md`, `ai-connectors.md`, `storage.md`, `backup.md` and others.
- **Frontend:** `/Users/thamjeedlal/Clinic/Clinic-Frontend/src/modules`, which has these modules: analytics, auth, billing, booking, clinical, home, interop, kiosk, lab, legal, patients, pharmacy, portal, public, queue, radiology, reception, settings, tv, whatsapp.

## 0. Cross-cutting conventions (from `docs/database.md`, `docs/tenancy.md`, ADR-0001/0002/0014)

**Database engine**
- MySQL 8 (8.4 LTS), InnoDB, `utf8mb4_0900_ai_ci`, strict mode.
- SPEC.md still says "PostgreSQL" in a few places, but ADR-0014 replaced that with MySQL.

**Tenancy**
- One database with a shared schema. There are no separate databases per tenant.
- Every table a tenant owns has `organization_id` (ULID, foreign key to `organizations`).
- Tables owned by a clinic also have `clinic_id`.
- The organization always comes from the auth token; an `organization_id` in a request body is ignored.
- Models use a global scope (`BelongsToOrganization`, `BelongsToClinic`). If there is no tenant context, the query throws `MissingTenantContext`, so it fails closed.
- The active clinic comes from the `X-Clinic-Id` header and must be one the user can access.
- An id from another tenant returns 404.
- Background jobs set the tenant themselves with `TenantContext::runFor(...)`.
- Hierarchy: Platform → Organization (the tenant) → Clinic → Department → Room → Users.
- Patients belong to the organization, not to a clinic. `patient_clinics` tracks which clinics a patient has visited.

**IDs**
- Domain tables use ULID primary keys (`char(26)`, Laravel `ulid()`).
- Reference and infrastructure tables use bigint auto-increment: `countries`, `permissions`, `features`, history and event tables, `concepts` and a few others.
- Patient, Practitioner, Appointment and Encounter also have a `fhir_id` UUID column (unique).
- Human-readable numbers (MRN, invoice no, …) are separate columns, issued by `number_sequences`.

**Money**
- `DECIMAL(12,2)`; pharmacy and supplier totals use `DECIMAL(14,2)`.
- Tax rates are `DECIMAL(5,2)` and quantities `DECIMAL(10,3)`.
- In PHP, money is handled as strings through `App\Support\Money\Decimal`, never as floats.
- Currency is stored per organization and on invoices (`char(3)`); the default is INR.

**Soft deletes**
- Only the `documents` table uses them (`deleted_at`).
- Everything else uses status columns: `status` / `is_active`, plus `void`, `superseded`, `revoked` and `archived` states.

**Timestamps**
- Times are stored in UTC.
- Availability and number periods are worked out in the clinic's timezone.

**Generated columns stand in for partial unique indexes**
- `user_roles.clinic_key`
- `queue_tokens.active_patient_key`
- `cash_shifts.open_user_id`
- `queues.owner_key`
- `patients.full_name`
- `medicines.search_label` (fulltext)
- `drug_reference.search_label`

**Append-only logs**
- `audit_logs` and `access_logs` have no foreign keys.
- Database triggers block UPDATE and DELETE on them.
- They are partitioned by month (`RANGE COLUMNS(created_at)`, primary key `(id, created_at)`).
- `stock_movements` is partitioned the same way and also loses its foreign keys (`2026_10_24_100100_partition_log_tables.php`).

**Other infrastructure**
- `outbox_events`: the outbox pattern for side effects.
- `idempotency_keys`: the `Idempotency-Key` header, plus per-table `idempotency_key` unique columns.
- `webhook_inbox`: inbound webhooks, deduplicated by `(provider, external_id)`.

**Optimistic locking**
- `clinical_notes.lock_version` and `scan_reports.lock_version`.
- Most other concurrency control uses `SELECT … FOR UPDATE` row locks (queues, stock).

**CHECK constraint**
- `stock` has `stock_non_negative`: every `qty_*` column must be ≥ 0.

## 1. Feature inventory

Feature flags (`app/Domain/Subscription/Feature.php`): core, booking, reception, queue, tv, nurse, doctor, laboratory, radiology, pharmacy, central_warehouse, billing, patient_portal, whatsapp, reports, advanced_reports, interoperability, abdm, ai_connectors.

System roles (`RoleKey`): company_admin, clinic_admin, receptionist, booking_operator, doctor, nurse, lab_technician, lab_manager, radiology_technician, radiologist, pharmacist, pharmacy_manager, purchase_officer, inventory_manager, warehouse_manager, billing_staff, accountant, tv_manager.

Product modes A–F are in SPEC §2: Booking only → Booking+Reception → Reception+Doctor → Clinic → Full Clinic → Enterprise.

In the route lists below, G = GET, P = POST, U = PUT/PATCH, D = DELETE. All paths are under `/api/v1`.

| # | Area (backend domain / frontend module) | What it does | Main routes |
|---|---|---|---|
| 1 | Auth & sessions (Identity / auth) | Staff login with optional TOTP MFA, rotating refresh tokens, password reset, session list and revoke, impersonation code exchange | `P auth/login`, `auth/login/mfa`, `auth/refresh`, `auth/logout(-all)`, `G auth/me`, `auth/mfa/setup\|confirm\|disable`, `auth/password/forgot\|reset`, `G\|D auth/sessions`, `P auth/impersonation/exchange\|end` |
| 2 | Organization, clinics, departments, rooms (Organization, Clinic / settings) | Tenant profile, branding, settings key/value store, clinic CRUD (working hours, token, booking, lab, radiology and pharmacy settings), clinic closures, departments, rooms | `G\|U organizations/current`, `clinics` CRUD, `clinics/{c}/departments`, `clinics/{c}/rooms`, `clinics/{c}/closures`, `U departments/{d}`, `U rooms/{r}`, `G setup` (setup checklist) |
| 3 | Users & RBAC (Identity / settings) | Users, roles (per organization, system and custom), permissions, user_roles with an optional clinic scope, enable/disable | `users` CRUD + `disable`/`enable`, `G roles`, `U roles/{r}/permissions`, `G permissions` |
| 4 | Subscription & entitlements (Subscription / settings) | Plans, features, role seat limits, usage limits (clinics, active patients, appointments per period, WhatsApp numbers, TV screens, storage), add-ons, overrides, usage alerts at 80/90/100%, change requests, platform invoices | `G subscription`, `subscription/catalog`, `P subscription/preview`, `P subscription/change-requests`, `G subscription/invoices`, `P subscription/invoices/{i}/pay` |
| 5 | Super Admin (Filament `app/Filament`) | Organizations, Plans, Addons, PlatformAdmins, PlatformInvoices, SubscriptionChanges, ImpersonationSessions (read-only or support mode, with reason and code), AuditLogs, WhatsApp numbers and webhook events, system health, logs, backups, storage, AI connectors overview | Filament UI, not the API |
| 6 | Audit, access logs, break-glass | Append-only audit log (before/after), patient access log, break-glass access grants that expire | `G audit-logs`, `G access-logs`, `G\|P break-glass`, `D break-glass/{g}` |
| 7 | Patients (Patient / patients) | Organization-wide patient master: MRN, phone that is optional and not unique, unknown-name patients, duplicate-candidate search, contacts, family relationships and shared phone (contact_groups), documents, merge with preview, archive/reactivate, per-clinic link, timeline | `patients` CRUD, `G patients/search/candidates`, `patients/{p}/contacts\|relationships\|documents\|clinics\|timeline`, `P patients/{p}/archive\|reactivate`, `P patient-merges(/preview)`, `G\|U contact-groups`, `G documents/{d}/url` |
| 8 | Practitioners & schedules (Booking / booking) | Doctors and their clinic links (fee, follow-up fee and days, online booking, token prefix), weekly schedules (slot or token mode), schedule exceptions, time-off requests with approval, fee-share rules | `practitioners` CRUD, `U practitioners/{p}/clinics`, `G\|U …/schedules`, `…/exceptions`, `…/time-off-requests`, `P time-off-requests/{t}/approve\|reject\|cancel`, `…/fee-rules` |
| 9 | Appointments / booking (Booking / booking) | Slot or token booking, availability, confirm, check-in, no-show, reschedule, cancel, PDF, waitlist, bulk cancel (blocks time, notifies), booking requests (patient asks for a day part and staff confirm), payment holds (`pending_payment`), reminders, usage counting | `G\|P appointments`, `G appointments/summary`, `G\|U appointments/{a}`, `P …/confirm\|check-in\|complete\|no-show\|reschedule\|cancel`, `G …/pdf`, `G availability`, `P appointments/bulk-cancel(/preview)`, `G …/bulk-cancel/{b}`, `P …/resend`, `G\|P waitlist`, `P waitlist/{w}/cancel`, `G booking-requests`, `P …/confirm\|decline` |
| 10 | Public booking & check-in (public) | Public booking site per organization slug (`organizations.public_slug`), phone OTP, signed booking-confirmation link and PDF, online check-in | `G public/{org}`, `…/clinics\|practitioners\|availability`, `P …/appointments/otp`, `P …/appointments`, `G …/appointments/{a}(/pdf)` (signed), `P …/check-in(/otp)` |
| 11 | Reception (Reception / reception) | Front desk dashboard, walk-ins, check-in of appointments (creates encounter and token), issue token, print token, doctor list | `G reception/dashboard\|doctors`, `P walk-ins`, `P reception/appointments/{a}/check-in`, `G encounters`, `G encounters/{e}`, `P encounters/{e}/issue-token`, `G tokens/{t}/print` |
| 12 | Queue & tokens (Queue / queue) | Per-doctor (or department or clinic) daily queue, token state machine, call-next with priority and call order, doctor live status (break, delayed…), pause/close/resume/reset, metrics (average consult time, estimated wait) | `G queues`, `G queues/{q}`, `P queues/{q}/call-next`, `P queues/{q}/{action}`, `U queues/{q}/doctor-state`, `G queues/{q}/metrics`, `G doctor/queue`, `P tokens/{t}/{action}` |
| 13 | TV display & devices (Device / tv, settings) | Device pairing (TV, kiosk, reception, pharmacy scanner, lab workstation) with a hashed one-time code, TV screens mapped to doctors, realtime board | `devices` CRUD, `P devices/{d}/pairing-code`, `P devices/pair`, `G tv/display`, `P tv/broadcasting/auth`, `G\|U tv-screens` |
| 14 | Kiosk (Kiosk / kiosk) | Self check-in and walk-in kiosk with OTP, printed token slip | `G kiosk/config`, `P kiosk/otp\|verify\|check-in\|walk-in`, `G kiosk/tokens/{t}/slip`, `kiosks` CRUD + pairing-code |
| 15 | Nurse / vitals (Clinical / clinical) | Vitals stored as Observations (LOINC + UCUM, plausibility ranges); arrived → triaged | `G\|P encounters/{e}/vitals` |
| 16 | Doctor consultation (Clinical / clinical) | Start (from the queue or as a walk-in), versioned notes (draft → final → amended/superseded), diagnoses (Conditions), problems, allergies, no-known-allergies flag, prescription editor with drug safety warnings and overrides, orders (lab, radiology, procedure, referral) from order sets, referrals, follow-ups, certificates with PDF, complete-and-next, prescription favourites, form templates per specialty, clinical summary and history | `P consultations`, `P encounters/{e}/start`, `G\|U …/consultation`, `P …/finalize`, `P clinical-notes/{n}/amend`, `P …/diagnoses`, `D\|U conditions/{c}`, `G\|P patients/{p}/allergies`, `U allergies/{a}`, `P patients/{p}/problems\|no-known-allergies`, `G patients/{p}/conditions\|clinical-summary\|clinical-history\|last-prescription`, `U …/prescription`, `P …/orders`, `D orders/{o}`, `P orders/{o}/cancel`, `P …/referrals\|follow-ups\|certificates\|complete-and-next`, `G prescriptions/{p}/pdf`, `G certificates/{c}/pdf`, `form-templates`, `order-sets`, `prescription-favourites`, `G clinical/references` |
| 17 | Worklist / tasks / inbox | Role worklists (vitals pending, results to review…) and the task engine | `G worklist`, `P tasks/{t}/complete` |
| 18 | Laboratory (Laboratory / lab, settings) | Test catalog (LOINC, age/sex ranges, panels, critical limits), categories, referring doctors with commission, lab orders (from the doctor or walk-in), specimen collect/receive/reject with Code128 labels, result entry, flags, second verifier, release, versioned and amended reports, share link, PDF, settings | `G\|P lab-tests`, `U lab-tests/{t}`, `lab-test-categories`, `referring-doctors`, `P lab-orders`, `G lab-orders/{o}`, `P …/accept\|specimens\|verify\|release\|cancel-items`, `U …/results`, `G …/labels`, `P specimens/{s}/receive\|reject`, `P lab-reports/{r}/amend\|share-link`, `G …/pdf`, `G laboratory/worklist`, `G\|U laboratory/settings`, `G shared/lab-reports/{r}` |
| 19 | Radiology (Radiology / radiology) | Service catalog (modality, prep, template), scan orders, exams (schedule by room and slot, start, complete), images (upload URL, attach/detach), reports (draft → final → amended), ImagingStudy (DICOM UID and PACS endpoint), slips, worklist and schedule | `radiology-services` CRUD, `P scan-orders`, `P scan-orders/{o}/accept\|cancel`, `G scan-exams/{e}`, `P\|D …/schedule`, `P …/start\|complete\|finalize`, `U …/report`, `P …/images(/upload-url)`, `D scan-images/{i}`, `G …/slip`, `P scan-reports/{r}/amend`, `G …/pdf`, `G radiology/worklist\|schedule\|slots`, `G\|U radiology/settings` |
| 20 | Pharmacy ERP (Pharmacy / pharmacy) | Medicine master (barcodes, schedule, HSN, GST), categories, manufacturers, suppliers and supplier ledger, warehouses and locations, batch stock by bucket, FEFO, reservations, dispensing prescriptions, counter sales and returns, purchase requests → POs (approval bands) → GRN → purchase returns, supplier payments, adjustments, transfers, opening stock, reorder suggestions, expiry, reports, dashboard | `medicines` CRUD, `medicine-categories`, `manufacturers`, `suppliers` CRUD + `/ledger`, `/payments`, `/returns`; `warehouses`, `warehouses/{w}/locations`, `U inventory-locations/{l}`, `G inventory/medicines/{m}`, `P opening-stock`, `P stock-adjustments`, `stock-transfers` + `/{t}/{action}`, `purchase-requests` (+ `decide`/`convert`), `purchase-orders` (+ `submit`/`decide`/`send`/`cancel`), `goods-receipts`, `purchase-approval-policies`, `G pharmacy/prescriptions`, `pharmacy-orders/{o}` (+ `reserve`/`dispense`/`release`/`bill`/`cancel`), `sales` (+ `returns`), `G pharmacy/batches\|stock-search\|dashboard`, `G reorder-suggestions`, `G reports/pharmacy/{report}`, `G\|U pharmacy/settings` |
| 21 | Central warehouse (Pharmacy, feature `central_warehouse`) | Branch needs → requisitions (transfers), purchase plan → POs, per-warehouse reorder and max levels | `G pharmacy/central`, `G …/{w}/branch-needs\|purchase-plan`, `P …/{w}/requisitions\|purchase-orders`, `G\|U warehouses/{w}/stock-levels` |
| 22 | Billing core & module (Billing / billing) | Services and per-clinic prices; invoices (draft or issued, discounts with a cap, void); payments with allocations, receipts and refunds; refund approvals; payment methods (with charges), payment accounts (cash, bank, UPI) with statements; collection points; pay-first policies per module and stage; cash shifts (drawer) and expenses; credit accounts (corporate/insurance) with settlements; health packages; doctor fee shares and earnings; referral commissions; payouts; outstanding dues and reminders; patient statement; billing reports | `services` CRUD + `U …/prices`, `G\|P invoices`, `G\|U\|D invoices/{i}`, `P …/issue\|discount\|void`, `P\|D …/account`, `G …/pdf`, `G billing/worklist`, `G\|P payments`, `G payments/{p}(/receipt)`, `P …/refund\|refund-approvals`, `refund-approvals` (+ `approve`/`reject`/`complete`/`cancel`), `payment-methods`, `payment-accounts` (+ `statement`), `collection-points`, `payment-policies`, `cash-shifts` (+ `current`, `close`), `expenses`, `expense-categories`, `credit-accounts` (+ `invoices`, `settlements`), `health-packages`, `payouts` (+ `due`, `payees`, `statement`, `pdf`), `G billing/outstanding`, `P …/{p}/remind`, `G patients/{p}/dues\|statement`, `G reports/billing/{r}`, `reports/collections`, `reports/bookings` |
| 23 | Online payments (Billing) | Gateway accounts (Razorpay), payment links and dynamic UPI QR, webhook inbox, simulate, appointment advance payments | `G\|U payment-gateway`, `G\|P payment-requests`, `G …/{r}`, `P …/cancel\|simulate`, `G\|U billing/settings`, `P webhooks/payments/{provider}/{account}` |
| 24 | Patient portal (Portal / portal) | Phone-OTP accounts linked to several patients (family), sessions, home, notifications, preferences and quiet hours, consents, push, appointments (book, cancel, PDF), queue status, check-in, bills and pay, lab, scan and prescription PDFs, documents, visit feedback, PWA manifest | `P portal/{org}/auth/otp\|verify`, `G portal/{org}/info\|manifest.webmanifest`, `G portal/me\|home\|notifications\|preferences\|consents\|sessions\|appointments\|queue\|bills\|lab-reports\|scan-reports\|prescriptions\|documents\|visits`, `P portal/appointments`, `P …/cancel`, `P portal/bills/pay`, `P portal/check-in`, `P portal/visits/{e}/feedback`, `P\|D portal/push-subscriptions` |
| 25 | Notifications (Support/Notifications) | In-app staff notifications, patient feed, delivery log (dedupe), preferences, per-event channel policies with fallback, web push (VAPID), click tracking | `G notifications`, `P notifications/read`, `G notifications/unread-count`, `G\|U notifications/preferences`, `G\|U notification-policies`, `G notification-deliveries`, `push-subscriptions`, `G push/key`, `G\|P patients/{p}/consents` |
| 26 | WhatsApp (WhatsApp / whatsapp) | Meta Cloud API tech provider (Embedded Signup) and a Quikpair provider, numbers mapped to clinics (one clinic or central), coexistence sync, bot conversational flows (booking, token, cancel, status), human handoff inbox, templates mapped to events, WhatsApp Flows booking forms (versioned, published per number), in-WhatsApp payment configuration, greeting, visit feedback, simulator | `G\|P webhooks/whatsapp`, `P webhooks/quikpair/{a}`, `G whatsapp/setup`, `P whatsapp/numbers`, `U\|D …/{n}`, `U …/{n}/clinics`, `P whatsapp/onboarding/complete`, `P whatsapp/quikpair`, `whatsapp/templates` (+ `sync`), `U whatsapp/settings`, `P whatsapp/simulator`, `whatsapp/conversations` (+ `counts`, `reply`, `take-over`, `release`, `resolve`), `whatsapp/booking-forms` CRUD + `publish` + `retry`, `P whatsapp/flows/endpoint`, `G feedback(/summary)` |
| 27 | FHIR / interoperability (FHIR / interop) | Read-only FHIR R4 API produced from the relational data; CapabilityStatement, read, search, `$everything`, bulk `$export` (NDJSON); validation; terminology (code systems, value sets, expand) | `G fhir/r4/metadata`, `G fhir/r4/{type}`, `G fhir/r4/{type}/{id}`, `G fhir/r4/Patient/{id}/$everything`, `P fhir/r4/$export`, `P fhir/r4/Patient/{id}/$export`, `G …/$export-status/{job}`, `G …/$export-file/{job}/{type}`, `G interoperability(/exports)`, `P interoperability/validate`, `G terminology/code-systems\|value-sets`, `G terminology/value-sets/{key}/expand` |
| 28 | ABDM (India) (ABDM / interop) | ABDM gateway connection (sandbox or prod, HIP/HIU), ABHA link/unlink per patient, care contexts per finished encounter, consent artefacts, exchange log, gateway callbacks | `G abdm`, `U abdm/connection`, `P abdm/connection/verify`, `G abdm/care-contexts\|consents\|logs`, `P abdm/care-contexts/sync`, `G\|P\|D patients/{p}/abha`, `P abdm/callbacks/{path}` |
| 29 | AI connectors (AiConnector / settings) | Remote MCP server plus OAuth 2.1 (dynamic client registration, PKCE), read/write access, personal tokens, activity log | `G ai-connectors(/connections)`, `D …/{c}`, `G …/{c}/activity`, `P ai-connectors/tokens`, `P …/oauth/details\|approve\|deny`; root: `/.well-known/oauth-*`, `/oauth/register\|authorize\|token\|revoke`, `POST\|GET\|DELETE /mcp` |
| 30 | Analytics & reports (Analytics / analytics) | Operations overview, patient flow (stage timings from `visit_timestamps`), doctor stats, booking, collection and billing reports | `G analytics/overview\|flow\|doctors`, `G reports/bookings\|collections` |
| 31 | Imports / exports | CSV/XLSX import jobs with column mapping and row validation; organization data export (zip) | `imports` (+ `importers`, `template`, `mapping`, `start`, `rows`), `G\|P exports`, `G exports/{e}/download` |
| 32 | Lookups, countries, misc | Countries (phone rules, currency, timezone), generic lookups for pickers (concepts by value set and others), client error reporting, health check | `G countries(/{code})`, `P countries/validate-phone`, `G lookups/{lookup}`, `P client-errors`, `G health` |
| 33 | Storage / backup (Support) | Per-organization R2 bucket or the platform bucket (`storage_connections`), backups and restore tests, retention pruning | Filament pages and console commands |

**Added after the first research pass (Laravel commits 4–7 Dec 2026, checked 22 Dec 2026):**
- Super Admin module switches per business (`Subscription/Services/ModuleSwitches.php`): each module follows the plan unless switched on or off; a switch is an override without expiry, and setting it back to the plan ends it. A preset `whatsapp_booking` leaves only Booking + WhatsApp on. A set that leaves a module on without one it needs is refused.
- Storage: Cloudflare R2 or this server, per company; a per-clinic own bucket; a 3 GB R2 limit; upload compression; a backup folder.
- Super Admin pages: Backups (with restore), Server status, System logs, Storage & backups, System health, WhatsApp overview, AI connectors overview.
- WhatsApp: QR / Embedded Signup finds the number when Meta sends only the account id; links go out as buttons instead of bare URLs.
- Queues: the outbox and reports queues are worked by Horizon.

API check (22 Dec 2026): `php artisan route:list --path=api/v1` gives 543 routes in 118 groups; every group appears in the table above.

**Scheduled jobs** (`routes/console.php`):

| Command | Schedule |
|---|---|
| `outbox:dispatch` | every 1 min |
| `appointments:release-holds` | every 1 min |
| `inbox:retry` | every 5 min |
| `appointments:tick` (reminders, no-shows) | every 10 min |
| `abdm:sync-care-contexts` | every 10 min |
| `billing:sweep` (expire payment links) | every 15 min |
| `pharmacy:release-reservations` | every 15 min |
| `subscriptions:roll` | hourly |
| `backup:monitor` | hourly |
| `storage:measure` | hourly |
| `pharmacy:sweep` (expiry, low stock) | daily |
| `auth:prune-tokens` | daily |
| `fhir:prune-exports` | daily |
| `retention:prune` | daily |
| `db:partitions` | daily |
| `backup:run` | daily |
| `backup:restore-test` | weekly |

## 2. Database: final schema state

This is the state after all 54 migrations in `database/migrations`.

**Legend**
- `U` = ULID `char(26)` primary key; `B` = bigint auto-increment primary key.
- `→t` = foreign key to table t; `?` = nullable; `UQ` = unique; `=x` = default x.
- `org` = `organization_id →organizations` (required unless marked `?`).
- `ts` = `created_at` + `updated_at`.
- Strings show their length, e.g. `s40` is `varchar(40)`.
- `dec` = `decimal(12,2)` unless a precision is given.

### 2.1 Platform / infrastructure
- **cache, cache_locks, jobs, job_batches, failed_jobs, sessions, password_reset_tokens**: Laravel standard tables.
- **countries** (B): name UQ, code char2 UQ, country_code s8, flag_icon?, phone_validation json?, currency_code char3?, currency_symbol?, currency_name?, currency_decimals tinyint=2, currency_position s8='before', timezone?, is_active, sort_order, ts.
- **platform_admins** (U): name, email UQ, password, app_authentication_secret text?, app_authentication_recovery_codes text?, is_active, last_login_at?, remember_token, ts.
- **platform_settings**: key s100 PK, value json?, ts.
- **impersonation_sessions** (U): platform_admin_id→, org, clinic_id?→, user_id→, mode s20='read_only' (read_only|support_action), reason s500, code_hash char64 UQ, code_expires_at, code_used_at?, access_token_id bigint?, started_at?, expires_at?, ended_at?, ip, ua, ts.
- **number_sequences**: PK (organization_id→, key s60, scope s60='', period s20=''), next_value bigint=1, ts.
- **audit_logs** (U, partitioned, PK (id, created_at), no FKs, append-only): organization_id?, clinic_id?, actor_type s40?, actor_id?, acting_as_user_id?, impersonation_session_id?, event s80, auditable_type s80?, auditable_id?, before json?, after json?, meta json?, reason s500?, ip, ua, request_id s64?, created_at datetime(3).
- **access_logs** (U, same treatment): org?, clinic?, actor_*, access_type s20, subject_type s80, subject_id?, patient_id?, purpose s120?, break_glass bool, meta json?, ip, ua, request_id, created_at(3).
- **outbox_events** (U): organization_id?, type s120, payload json, idempotency_key s191? UQ, status s20='pending', attempts, available_at(3), locked_until(3)?, last_error?, processed_at(3)?, ts(3).
- **idempotency_keys** (B): scope s191, key s191 (UQ together), request_hash char64, status s20='processing', response_status?, response_body longtext?, response_headers json?, expires_at, ts.
- **webhook_inbox** (U): provider s20, external_id s120 (UQ together), event_type s80, account s26?, payload json, status s12='pending', attempts, last_error?, processed_at?, ts.
- **import_jobs** (U): org, clinic_id?, created_by→users, importer s60, status s20='uploaded', file_disk, file_path, original_name, headers/mapping/options json?, total_rows/valid_rows/invalid_rows/imported_rows, error?, started_at?, finished_at?, ts.
- **import_rows** (B): import_job_id→, row_number (UQ with job), data json, status s20, errors json?, result_type?, result_id?.
- **data_exports** (U): org, requested_by→users, datasets json, status (queued|running|ready|failed|expired), file_disk?, file_path?, file_size?, error?, expires_at?, ts.
- **backup_runs** (U): kind s16, status s12, disk?, path?, size?, checksum?, row_counts json?, backup_run_id?, error?, started_at, finished_at?, ts.
- **storage_connections** (U): key s64 UQ, organization_id? UQ→, enabled bool, mode s16?, credentials text? (encrypted), verified_at?, last_error?, ts.
- **personal_access_tokens** (B, Sanctum): tokenable (ULID morph), name, token s64 UQ, abilities?, last_used_at?, expires_at?, ts.
- **refresh_tokens** (U): user_id→, family_id ulid, token_hash char64 UQ, access_token_id?, device_name?, ip, ua, expires_at, used_at?, revoked_at?, replaced_by_id?, ts.

### 2.2 Subscription
- **features** (B): key s40 UQ, name, description?, is_core, sort_order, ts.
- **feature_dependencies** (B): feature_id→, requires_feature_id→features, group s40; UQ(feature, requires).
- **plans** (U): code s40 UQ, name, description?, billing_interval s10='month', base_price dec, currency='INR', trial_days, is_public, is_custom, status, sort_order, ts.
- **plan_features**: PK (plan_id→, feature_id→).
- **plan_role_limits** (B): plan_id→, role_key s40, seats? (null = unlimited); UQ(plan, role_key).
- **plan_usage_limits** (B): plan_id→, metric s40, limit bigint? (null = unlimited); UQ.
- **addons** (U): code UQ, name, description?, type (feature|metric|seats), feature_key?, metric?, role_key?, quantity, price dec, currency, billing_interval, is_active, ts.
- **subscriptions** (U): org, plan_id→, status s20='active', billing_interval, base_price, currency, trial_ends_at?, current_period_start, current_period_end, cancel_at?, cancelled_at?, overage_policy s20='grace', grace_percent tinyint=10, ts.
- **subscription_addons** (U): subscription_id→, addon_id→, quantity, unit_price dec, starts_at, ends_at?, ts.
- **subscription_entitlements** (B): subscription_id→, kind s10, key s40, value bigint?; UQ(sub, kind, key).
- **subscription_usage** (B): org, metric, period_start date, value; UQ(org, metric, period).
- **usage_alerts** (B): org, metric, period_start, threshold (80|90|100); UQ.
- **organization_feature_overrides** (B): org, kind (feature|metric|seat), key, value?, reason s500, expires_at?, created_by ulid?, ts.
- **subscription_changes** (U): org, subscription_id→, to_plan_id→plans, addons json?, status (requested|scheduled|applied|rejected), effective_at?, price_difference dec, requested_by?, note?, ts.
- **platform_invoices** (U): org, subscription_id?→, number s40 UQ, period_start, period_end, lines json, total dec, currency, status (open|paid|void), due_at, paid_at?, payment_reference?, ts.

### 2.3 Organization, identity, access
- **organizations** (U): code s16 UQ, public_slug s60? UQ, name, legal_name?, country_id→countries, logo_path?, address json?, phone_country char2?, phone s20?, phone_e164 s20?, email?, tax_details json?, timezone s64, currency char3, locale s8='en', status s20='active', branding json?, ts.
- **organization_settings** (B): org, key s120, value json?; UQ(org, key). This holds the `numbering.*` formats, security and booking flags.
- **clinics** (U): org, code s16 (UQ per org), name, address json?, map_url s500?, phone_country/phone/phone_e164?, email?, timezone, working_hours json?, token_settings json?, booking_settings json?, lab_settings json?, radiology_settings json?, pharmacy_settings json?, status s24='active', closed_from?, closed_until?, ts.
- **departments** (U): org, clinic_id→, code s16 (UQ per clinic), name, status, ts.
- **rooms** (U): org, clinic_id→, department_id?→, name, floor s50?, status, ts.
- **users** (U): org, name, email UQ (global), phone_country/phone/phone_e164?, password, status s20, locale?, mfa_secret text?, mfa_enabled_at?, email_verified_at?, last_login_at?, remember_token, ts.
- **user_clinics**: PK (user_id→, clinic_id→), org, is_default, ts.
- **permissions** (B): name s120 UQ, module s40, description?, ts.
- **roles** (U): org, key s60 (UQ per org), seat_type s40?, name, description?, is_system, ts.
- **role_permissions**: PK (role_id→, permission_id→).
- **user_roles** (U): org, user_id→, role_id→, clinic_id?→ (null = whole organization), clinic_key generated = coalesce(clinic_id, ''); UQ(user, role, clinic_key).
- **break_glass_grants** (U): org, user_id→, patient_id→, reason s500, expires_at, revoked_at?, revoked_by?→users, ts.

### 2.4 Patient
- **documents** (U, **soft deletes**): org, clinic_id?→, disk s32, path s500, original_name, mime s120, size, checksum char64, classification s20='administrative', uploaded_by?→users, ts, deleted_at.
- **patients** (U): org, mrn s40 (UQ per org), fhir_id uuid UQ, given_name s120?, family_name s120?, full_name (generated), name_status s10='known', gender s10?, birth_date?, birth_date_estimated, phone_country/phone/phone_e164? (not unique), email?, address json?, preferred_language s8='en', status s12='active', merged_into_id?→patients, registered_clinic_id?→clinics, created_by?→users, deceased_at?, no_known_allergies_at?, ts. Indexed on org plus each of phone_e164, full_name, family_name, birth_date, status.
- **patient_identifiers** (U): org, patient_id→, system s60 (`mrn` | `abha_number` | `abha_address` | others), value s120, is_primary; UQ(org, system, value).
- **patient_clinics** (U): org, patient_id→, clinic_id→ (UQ together), first_visit_at, last_visit_at, local_file_no s40?, ts.
- **patient_contacts** (U): org, patient_id→, type s12, value, value_e164?, label s60?, is_primary, ts.
- **patient_relationships** (U): org, patient_id→, related_patient_id?→patients, related_name?, related_phone_country/phone/phone_e164?, relationship s12, shares_phone, is_emergency_contact, ts.
- **contact_groups** (U): org, phone_e164 (UQ per org), label s120, ts. This is the family / shared-phone group.
- **patient_documents** (U): org, patient_id→, document_id→documents, category s30, title s160, document_date?, encounter_id ulid? (no FK), ts.
- **patient_merges** (U): org, source_id→patients, target_id→patients, performed_by?→users, reason s500, conflict_resolution json?, affected_counts json, reversed_at?, ts.

### 2.5 Booking / scheduling
- **practitioners** (U): org, user_id?→users (UQ per org), fhir_id uuid UQ, title s20?, name s160, qualification?, speciality?, registration_no s60?, registration_council?, gender?, phone_*?, email?, photo_path?, bio?, languages json?, status s12='active', ts.
- **practitioner_clinics** (U): org, practitioner_id→, clinic_id→ (UQ together), department_id?→, room_id?→, token_prefix s6?, consultation_fee dec?, follow_up_fee dec?, follow_up_days?, is_bookable_online=true, booking_window_days=30, is_active, ts.
- **practitioner_schedules** (U): org, practitioner_id→, clinic_id→, weekday tinyint (ISO 1–7), start_time time, end_time time, slot_minutes=15, capacity_per_slot=1, max_bookings?, booking_mode s8='slot' (slot|token), effective_from?, effective_to?, is_active, ts.
- **schedule_exceptions** (U): org, practitioner_id→, clinic_id?→, type s10, starts_at, ends_at, slot_minutes?, capacity_per_slot?, reason?, created_by?, ts.
- **time_off_requests** (U): org, practitioner_id→, clinic_id?→, type s10, starts_at, ends_at, reason?, status (pending|approved|rejected|cancelled), requested_by?, decided_by?, decided_at?, decision_note?, schedule_exception_id?→, ts.
- **clinic_closures** (U): org, clinic_id→, starts_at, ends_at, reason, notify_patients, created_by?, ts.
- **appointments** (U), with these columns:
  - Links: org, clinic_id→, department_id?→, practitioner_id→, patient_id→.
  - Numbers: appointment_no s40 (UQ per org), fhir_id uuid UQ.
  - Times: starts_at, ends_at (UTC datetime).
  - Token booking: token_number smallint?, token_session_starts_at?, token_marker s4?, token_session_ends_at?.
  - Status: status s16='booked', source s16, visit_type s12='new'.
  - Booking details: booked_by_user_id?, idempotency_key s100? (UQ per org), notes s500?, intake_answers json?.
  - Cancel and reschedule: cancellation_reason?, cancellation_batch_id?→appointment_cancellation_batches, rescheduled_from_id?→appointments.
  - counted_in_usage_period date?.
  - Lifecycle timestamps: confirmed_at?, cancelled_at?, hold_expires_at?, checked_in_at?, completed_at?, reminder_day_sent_at?, reminder_hour_sent_at?, ts.
  - Constraints: UQ(practitioner, token_session_starts_at, token_number).
- **appointment_status_history** (B): org, appointment_id→, from_status?, to_status, actor_user_id?, reason?, created_at.
- **slot_locks**: PK (practitioner_id→, starts_at), created_at.
- **token_session_counters** (U): org, practitioner_id→, clinic_id→, session_starts_at (UQ with practitioner), last_number, ts.
- **appointment_waitlist** (U): org, clinic_id→, practitioner_id?→, patient_id→, preferred_from, preferred_to, preferred_time s10='any', status (waiting|offered|booked|cancelled|expired), offered_starts_at?, offered_at?, appointment_id?→, notes?, created_by?, ts.
- **appointment_payments** (U): org, clinic_id→, appointment_id UQ→, gateway_transaction_id? UQ→payment_gateway_transactions, whatsapp_conversation_id?→, required bool, amount dec, status s12='waiting', paid_at?, ts.
- **appointment_cancellation_batches** (U): org, clinic_id→, practitioner_id?→, starts_at, ends_at, part s10, reason s120, note?, notify, block_time, schedule_exception_id?→, clinic_closure_id?→, cancelled_count, skipped_count, resends, created_by?, ts.
- **booking_requests** (U): org, clinic_id→, practitioner_id→, patient_id→, preferred_date, period s10, intake_answers json?, status s12='requested' (requested|confirmed|declined), appointment_id?→, follow_up_id?→, whatsapp_conversation_id?→, idempotency_key s80? (UQ per org), decline_reason?, handled_by?, handled_at?, ts.
- **public_booking_otps** (U): org, phone_e164, code_hash, attempts, expires_at, used_at?, ip, ts.
- **booking_forms** (U): org, clinic_id?→, name s80, blocks json, confirmation json?, published_version_id ulid?, draft_updated_at?, ts.
- **booking_form_versions** (U): org, booking_form_id→, version (UQ per form), blocks json, confirmation json?, published_by_user_id?, published_at, ts.

### 2.6 Reception / encounter / queue / devices
- **encounters** (U), with these columns:
  - Links: org, clinic_id→, department_id?→, practitioner_id?→, patient_id→, appointment_id? UQ→.
  - Numbers: encounter_no s40 (UQ per org), fhir_id uuid UQ.
  - Classification: class s12='ambulatory', type s12 (appointment|walk_in|follow_up|emergency), source s12='reception', status s12='planned', priority s10='normal'.
  - Dates and times: visit_date date, arrived_at?, started_at?, ended_at?.
  - Other: notes?, created_by?, idempotency_key? (UQ per org), ts.
- **encounter_status_history** (B): org, encounter_id→, from_status?, to_status, actor_user_id?, reason?, created_at.
- **visit_timestamps**: encounter_id PK→, org, arrived_at, checked_in_at, token_issued_at, nurse_started_at/finished_at, doctor_started_at/finished_at, lab_started_at/finished_at, radiology_started_at/finished_at, pharmacy_started_at/finished_at, checked_out_at (all nullable), ts.
- **queues** (U), with these columns:
  - Links: org, clinic_id→, practitioner_id?→, department_id?→.
  - Queue definition: type s12, date, prefix s6, status s8='open', max_tokens?, avg_service_seconds?, last_sequence.
  - Doctor live state: doctor_status s16='available', delay_minutes?, status_note s120?, current_token_id ulid?.
  - owner_key: generated as `type:coalesce(practitioner, department, clinic)`.
  - Constraints: UQ(clinic, date, owner_key).
- **queue_tokens** (U), with these columns:
  - Links: org, queue_id→, encounter_id?→, appointment_id?→, patient_id→.
  - Numbering: token_no s16, sequence (UQ per queue).
  - State: priority s10='normal', status s16='waiting', source s12='reception'.
  - Timing: issued_at, called_at?, started_at?, completed_at?, called_count tinyint, called_by?→users, reason?.
  - idempotency_key? (UQ per org).
  - active_patient_key: generated; it is non-null while the token is active, and UQ(queue, active_patient_key) allows one live token per patient per queue.
- **queue_events** (B): org, queue_id→, token_id?→queue_tokens, type s20, actor_user_id?, payload json?, created_at.
- **app_notifications** (U): org, clinic_id?→, user_id→, type s60, priority s8='normal', title s160, body?, action_url?, data json?, read_at?, ts.
- **devices** (U): org, clinic_id→, type s20 (tv|kiosk|reception|pharmacy_scanner|lab_workstation), code s12 (UQ per org, e.g. TV-001), name, settings json?, status s10='pending' (pending|active|revoked), pairing_code_hash? UQ, pairing_expires_at?, paired_at?, last_seen_at?, last_ip?, user_agent?, created_by?, ts.
- **device_sessions** (U): org, device_id→, token_hash UQ, ip, ua, last_used_at?, revoked_at?, ts.
- **tv_screens** (U): org, clinic_id→, device_id? UQ→, department_id?→, name, layout s12='columns', settings json?, ts.
- **tv_screen_doctors** (B): org, tv_screen_id→, practitioner_id→ (UQ together), sort.
- **visit_feedback** (U): org, clinic_id→, encounter_id UQ→, patient_id→, practitioner_id?→, rating tinyint, comment?, channel s12, review_link_sent, ts.

### 2.7 Clinical (doctor and nurse)
- **drug_reference** (U, platform-wide, no org): generic_name, strength?, strength_value dec(12,3)?, strength_unit?, form, route?, drug_class?, max_daily_dose?, schedule s8?, is_active, search_label generated; UQ(generic, strength, form).
- **observations** (U): org, clinic_id?→, patient_id→, encounter_id?→, category s24='vital-signs', code s24 (local, e.g. `bp`), loinc s16?, value_quantity dec(12,3)?, unit s16? (UCUM), value_string?, components json? (blood pressure systolic/diastolic), interpretation s12?, status s20='final', effective_at, performer_user_id?, ts.
- **conditions** (U): org, patient_id→, encounter_id?→, code s20?, code_system s20? (ICD-10 / SNOMED), text s255, category s24='encounter-diagnosis' (or problem-list-item), clinical_status s12='active', verification_status s20='confirmed', is_primary, onset_date?, abatement_date?, note?, recorder_user_id?, ts.
- **allergies** (U): org, patient_id→, encounter_id?→, allergen s120, category s16='medication', drug_class?, criticality s20='low', reactions json?, clinical_status, verification_status, onset_date?, note?, recorder_user_id?, ts.
- **procedures** (U): org, patient_id→, encounter_id?→, code?, text, status s16='completed', performed_at, note?, performer_user_id?, ts.
- **form_templates** (U): org, specialty, name (UQ per org), fields json, is_active, sort, ts.
- **clinical_notes** (U): org, clinic→, patient→, encounter→, practitioner?→, author_user_id?, chief_complaint, history, examination, assessment, plan, advice, private_notes (text?), form_template_id?→, form_data json?, status s12='draft' (draft|final|superseded), version (UQ with encounter), lock_version, supersedes_id?, amendment_reason?, finalized_by?, finalized_at?, ts.
- **order_sets** (U): org, name (UQ per org), specialty?, description?, is_active, ts.
- **order_set_items** (B): org, order_set_id→, type s16, display, code?, details json?, sort.
- **clinical_orders** (U): org, clinic→, patient→, encounter?→, practitioner?→, requester_user_id?, order_no s40 (UQ per org), type s16 (lab|radiology|medication|referral|procedure), status s20='draft', priority s10='routine', code?, display s160, service_id?→, order_set_id?→, notes?, **fhir_resource s24** (ServiceRequest|MedicationRequest), placed_at?, cancel_reason?, ts.
- **prescriptions** (U): org, clinic→, patient→, encounter→ (UQ), practitioner?→, clinical_order_id?→, prescription_no? (UQ per org), status s12='draft' (draft|active…), issued_at?, ts.
- **prescription_items** (B): org, prescription_id→, drug_reference_id?→, medicine_name, strength?, form?, route?, dose_quantity dec(8,2)?, dose_unit?, frequency s12?, timing?, duration_days?, quantity dec(8,2)?, instructions?, warnings json?, override_reason?, sort.
- **prescription_favourites** (U): org, user_id→, name, diagnosis?, items json, ts.
- **referrals** (U): org, clinic→, patient→, encounter?→, clinical_order_id?→, from_practitioner_id?→, to_practitioner_id?→, to_external?, specialty?, reason s500, urgency='routine', status s12='sent', created_by?, ts.
- **follow_ups** (U): org, clinic→, patient→, encounter?→, practitioner?→, due_date, reason?, status s12='pending', appointment_id?→, reminded_at?, created_by?, ts.
- **tasks** (U): org, clinic_id?→, type s40, title s200, focus (nullable ULID morph), patient_id?→, owner_user_id?→, owner_permission s60?, status s12='requested', priority='routine', due_at?, completed_at?, created_by?, ts.
- **provenance_records** (B): org, target (ULID morph), activity s16, agent_user_id?, practitioner_id?, clinic_id?, source_app s24, reason?, recorded_at.
- **certificates** (U): org, clinic→, patient→, encounter?→, practitioner?→, certificate_no (UQ per org), type s20, from_date?, to_date?, diagnosis?, remarks?, issued_by?, issued_at, ts.
- **consents** (U): org, patient_id→, type s40, status s10, source s12, version s20, purpose?, patient_account_id?→, recorded_by?, granted_at?, revoked_at?, ts.

### 2.8 Laboratory
- **lab_test_categories** (U): org, name (UQ per org), sort, ts.
- **lab_tests** (U): org, category_id?→, service_id?→services, code s30 (UQ per org), name, loinc s16?, specimen_type s20='blood', container?, result_type s10='numeric', options json?, unit?, decimals, critical_low/high dec(12,3)?, method?, tat_hours=24, is_panel, is_orderable, is_active, sort, ts.
- **lab_test_ranges** (B): org, lab_test_id→, sex s8='any', age_min_days?, age_max_days?, low?, high?, text?, sort.
- **lab_panel_components** (B): org, panel_id→lab_tests, component_id→lab_tests (UQ together), sort.
- **referring_doctors** (U): org, name, qualification?, hospital?, phone_*?, commission_type s8='percent', commission_value dec, is_active, ts.
- **lab_orders** (U): org, clinic→, patient→, encounter?→, order_no (UQ per org), source s12, requester_practitioner_id?→, requester_user_id?, referring_doctor_id?→, referring_doctor_name?, prescription_document_id?→patient_documents, priority='routine', status s16, clinical_notes?, cancel_reason?, registered_by?, registered_at?, ts.
- **specimens** (U): org, clinic→, lab_order_id→, accession_no s30 (UQ per org), specimen_type, container?, status s10='collected', collected_at, collected_by?, received_at?, received_by?, rejected_at?, rejection_reason?, ts.
- **lab_order_items** (U): org, lab_order_id→, lab_test_id?→, clinical_order_id?→, specimen_id?→, invoice_item_id?→, display, status s12='pending', price dec, cancel_reason?, ts.
- **lab_results** (U): org, lab_order_id→, lab_order_item_id→, lab_test_id→ (UQ with item), observation_id?→observations, value_numeric dec(14,4)?, value_text?, unit?, ref_low?, ref_high?, ref_text?, flag s4?, comment?, status s10='entered', entered_by?, entered_at?, verified_by?, verified_at?, ts.
- **lab_reports** (U): org, clinic→, lab_order_id→, patient→, report_no, version (UQ with order), status s12='registered', conclusion?, snapshot json?, amendment_reason?, superseded_by_id?, released_at?, released_by?, ts.
- **referral_commissions** (U): org, clinic→, referring_doctor_id→, invoice_item_id UQ→, module, commission_type, commission_value, billed_amount, amount, status s10='earned' (earned|paid_out|clawback|recovered), payout_id?, recovery_payout_id?, earned_at, ts.

### 2.9 Radiology
- **radiology_services** (U): org, service_id?→, code s20 (UQ per org), name, modality s16, body_site?, preparation?, duration_minutes=15, contrast, report_template text?, is_active, ts.
- **scan_orders** (U): same shape as lab_orders (order_no, source, requester, referring doctor, prescription document, priority, status, …).
- **scan_exams** (U): org, clinic→, scan_order_id→, patient→, radiology_service_id?→, clinical_order_id?→, invoice_item_id?→, procedure_id?→procedures, accession_no s20? (UQ per org), display, modality?, status s12, price dec, room_id?→, scheduled_at?, duration_minutes, started_at?, started_by?, completed_at?, completed_by?, contrast_used, technician_notes?, cancel_reason?, ts.
- **scan_reports** (U): org, clinic→, scan_exam_id→, patient→, report_no, version (UQ with exam), status s12='draft', findings?, impression?, recommendation?, urgent, lock_version, author_user_id?, snapshot json?, amendment_reason?, superseded_by_id?, finalized_at?, finalized_by?, ts.
- **imaging_studies** (U): org, scan_exam_id UQ→, patient→, study_uid s64? (DICOM), modality?, series_count, instance_count, pacs_endpoint?, status s12='registered', started_at?, ts.
- **scan_images** (U): org, scan_exam_id→, patient_document_id→, sort, ts.

### 2.10 Pharmacy ERP
- **medicine_categories, manufacturers** (U): org, name (UQ per org), ts.
- **medicines** (U): org, category_id?→, manufacturer_id?→, drug_reference_id?→, code s30 (UQ per org), name, generic_name?, strength?, form s20='tablet', pack_size=1, unit s12='unit', hsn_code?, tax_rate dec(5,2), schedule s4='otc', requires_prescription, storage s12='normal', reorder_level, reorder_quantity, default_mrp?, is_active, search_label generated (fulltext), ts.
- **medicine_barcodes** (U): org, medicine_id→, barcode s64 (UQ per org), ts.
- **suppliers** (U): org, code s20 (UQ per org), name, gstin?, drug_license_no?, contact_person?, phone_*?, email?, address s500?, payment_terms_days=30, credit_limit dec(14,2)?, balance dec(14,2), is_active, ts.
- **supplier_ledger_entries** (U): org, supplier_id→, type s20, reference (nullable morph), document_no?, debit, credit, balance_after (dec14,2), entry_date, notes?, created_by?, ts.
- **warehouses** (U): org, clinic_id?→, code (UQ per org), name, type s16='clinic_store' (central or clinic store), is_active, ts.
- **inventory_locations** (U): org, warehouse_id→, code (UQ per warehouse), name, is_sellable, is_default, is_active, ts.
- **warehouse_stock_levels** (U): org, warehouse_id→, medicine_id→ (UQ together), reorder_level?, max_level?, ts.
- **stock_batches** (U): org, medicine_id→, batch_no s40, expiry_date, mrp dec, purchase_price dec, supplier_id?→, goods_receipt_item_id?, status s12='active' (active|expired); UQ(org, medicine, batch_no, expiry).
- **stock** (U): org, location_id→inventory_locations, batch_id→stock_batches (UQ together), medicine_id→, qty_available, qty_reserved, qty_damaged, qty_quarantine, qty_in_transit (int, CHECK ≥ 0), ts.
- **stock_movements** (U, partitioned, no FKs): org, location_id, batch_id, medicine_id, type s24 (see 4.6), bucket s12, quantity signed int, balance_after, reference morph?, reason?, user_id?, created_at.
- **medicine_demand_daily** (U): org, warehouse_id→, medicine_id→, day (UQ together), quantity, ts.
- **purchase_requests** (U): org, warehouse_id→, request_no (UQ), status s12='draft', notes?, requested_by?, decided_by?, decided_at?, decision_note?, purchase_order_id?, ts.
- **purchase_request_items** (U): org, purchase_request_id→, medicine_id→, quantity, note?, ts.
- **purchase_approval_policies** (U): org, min_amount, max_amount?, approver_role?, ts.
- **purchase_orders** (U): org, supplier_id→, warehouse_id→, po_no (UQ), status s20='draft', expected_date?, notes?, subtotal, tax_total, total (dec14,2), approver_role?, created_by?, approved_by?, submitted_at?, approved_at?, sent_at?, cancel_reason?, ts.
- **purchase_order_items** (U): org, purchase_order_id→, medicine_id→, quantity, received_quantity, pack_price, tax_rate, line_total, ts.
- **purchase_approvals** (U): org, purchase_order_id→, user_id?, decision s10, comment?, ts.
- **goods_receipts** (U): org, supplier_id→, purchase_order_id?→, location_id→, grn_no (UQ), supplier_invoice_no?, supplier_invoice_date?, status s10='draft' (draft|posted), subtotal, tax_total, total, notes?, created_by?, posted_by?, posted_at?, ts.
- **goods_receipt_items** (U): org, goods_receipt_id→, purchase_order_item_id?→, medicine_id→, batch_id?→, batch_no, expiry_date, quantity, free_quantity, pack_price, mrp, tax_rate, line_total, ts.
- **purchase_returns** (U): org, supplier_id→, location_id→, return_no (UQ), credit_note_no?, reason, total, created_by?, posted_at?, ts.
- **purchase_return_items** (U): org, purchase_return_id→, batch_id→, medicine_id→, bucket s12='available', quantity, pack_price, line_total, ts.
- **supplier_payments** (U): org, payment_account_id?→, supplier_id→, payment_no (UQ), amount dec(14,2), method s20, reference?, paid_on date, notes?, created_by?, ts.
- **stock_adjustments** (U): org, location_id→, batch_id→, medicine_id→, adjustment_no (UQ), kind s20, quantity int, reason, created_by?, ts.
- **stock_transfers** (U): org, from_location_id→, to_location_id→, transfer_no (UQ), status s12='requested', notes?, requested_by?, approved_by?, dispatched_by?, received_by?, approved_at?, dispatched_at?, received_at?, ts.
- **stock_transfer_items** (U): org, stock_transfer_id→, medicine_id→, batch_id?→, quantity, received_quantity?, ts.
- **pharmacy_orders** (U): org, clinic→, patient→, encounter?→, prescription_id UQ→, location_id→, status s20='pending', cancel_reason?, dispensed_at?, dispensed_by?, ts.
- **pharmacy_order_items** (U): org, pharmacy_order_id→, prescription_item_id bigint?, medicine_id?→, display s200, directions?, quantity, dispensed_quantity, status s12='pending', ts.
- **stock_reservations** (U): org, location_id→, batch_id→, medicine_id→, source (ULID morph), quantity, status s10='active' (active|released|consumed), override_reason?, expires_at?, created_by?, ts.
- **medication_dispenses** (U): org, clinic→, patient→, pharmacy_order_item_id→, medicine_id→, batch_id→, quantity, unit_price dec, dispensed_by?, dispensed_at, ts.
- **sales** (U): org, clinic→, location_id→, patient_id?→, sale_no (UQ), customer_name?, customer_phone?, prescriber_name?, prescription_document_id?→, status s20='completed', subtotal, tax_total, total, invoice_id?→invoices, sold_by?, ts.
- **sale_items** (U): org, sale_id→, medicine_id→, batch_id→, quantity, returned_quantity, unit_price, tax_rate, line_total, override_reason?, ts.
- **sales_returns** (U): org, sale_id→, return_no (UQ), reason, total, payment_id?→, created_by?, ts.
- **sale_return_items** (U): org, sales_return_id→, sale_item_id→, quantity, restock bool, line_total, ts.

### 2.11 Billing
- **services** (U): org, code s40 (UQ per org), name, category s20, module s20 (booking|reception|doctor|laboratory|radiology|pharmacy|billing), department_id?→, duration_minutes?, default_price dec, tax_rate dec(5,2), hsn_sac s12?, is_active, ts.
- **service_prices** (U): org, service_id→, clinic_id→ (UQ together), price, tax_rate?, is_active, ts.
- **payment_accounts** (U): org, name (UQ per org), kind s10='cash' (cash|bank|upi…), details?, opening_balance dec(14,2), is_default, is_active, sort_order, ts.
- **payment_methods** (U): org, code s20 (UQ per org), name, type s12, payment_account_id?→, requires_reference, charge_percent dec(5,2), charge_fixed dec, charge_bearer s8='clinic', is_active, sort_order, ts.
- **collection_points** (U): org, clinic→, code (UQ per clinic), name, module, scope s10='own', enabled, allowed_methods json?, allow_discount, allow_refund, ts.
- **payment_policies** (U): org, clinic_id?→, module, stage s40, policy s12='pay_later' (pay_later|pay_before); UQ(org, clinic, module, stage).
- **cash_shifts** (U): org, clinic→, collection_point_id→, user_id→, status s8='open', opened_at, opening_float, closed_at?, expected_cash?, counted_cash?, difference?, difference_reason?, open_user_id generated UQ (one open shift per user), ts.
- **invoices** (U), with these columns:
  - Links: org, clinic→, patient_id?→ (nullable for anonymous counter sales), credit_account_id?→.
  - Number: invoice_no (UQ per org).
  - Source: source_module s20, source_type?, source_id?, encounter_id ulid?.
  - Dates and status: visit_date, due_date?, status s16='issued', currency char3.
  - Amounts: subtotal, discount_total, tax_total, rounding dec(6,2), total, amount_paid, amount_refunded, balance.
  - Other: discount_reason?, notes?, issued_at?, voided_at?, void_reason?, created_by?, ts.
- **invoice_items** (U): org, invoice_id→, service_id?→, practitioner_id?→, health_package_id?→, description, quantity dec(10,3), unit_price, discount, tax_rate, tax_amount, total, ts.
- **payments** (U), with these columns:
  - Links: org, payment_account_id?→, clinic→, patient_id?→, credit_account_id?→.
  - Number: receipt_no (UQ per org).
  - Method: payment_method_id→, method_code.
  - Amounts: amount, amount_refunded, charge_amount.
  - Other: reference?, status s20='completed', collected_by_user_id?, collection_point_id?→, cash_shift_id?→, gateway_transaction_id ulid?, idempotency_key? (UQ per org), notes?, paid_at, ts.
- **payment_allocations** (U): org, payment_id→, invoice_id→, amount, refunded_amount, ts.
- **refunds** (U): org, payment_account_id?→, clinic→, payment_id→, refund_no (UQ), amount, method_code, reason, refunded_by?, cash_shift_id?→, allocations json, ts.
- **refund_approvals** (U): org, clinic→, payment_id→, collection_point_id→, amount, reason, close_invoices, status s12='pending', requested_by→users, decided_by?, decided_at?, decision_note?, refund_id?→, ts.
- **expense_categories** (U): org, name (UQ), is_active, ts.
- **expenses** (U): org, payment_account_id?→, clinic→, cash_shift_id?→, expense_category_id→, amount, paid_to?, notes?, spent_at, recorded_by?, ts.
- **credit_accounts** (U): org, code (UQ), name, type s12, contact_name?, phone_*?, email?, gstin?, address json?, credit_limit, credit_days=30, notes?, is_active, ts.
- **health_packages** (U): org, code (UQ), name, description?, price, tax_rate, clinic_ids json?, is_active, ts.
- **health_package_items** (U): org, health_package_id→, service_id→ (UQ together), quantity, sort.
- **practitioner_fee_rules** (U): org, practitioner_id→, service_id?→, clinic_id?→, share_type s8 (percent|fixed), value, effective_from, effective_to?, ts.
- **practitioner_earnings** (U): org, practitioner_id→, clinic→, invoice_item_id UQ→, fee_rule_id?→, billed_amount, amount, status s12='earned', payout_id?, recovery_payout_id?, earned_at, ts.
- **payouts** (U): org, payment_account_id?→, clinic_id?→, payout_no (UQ), payee_type s20, payee_id s26, period_to, gross, recovered, amount, items_count, method, reference?, notes?, paid_at, created_by?, ts.
- **gateway_accounts** (U): org, provider s20 (UQ per org), mode s8='test', key_id?, key_secret text?, webhook_secret text?, is_active, ts.
- **payment_gateway_transactions** (U): org, purpose s20='patient_dues', clinic_id?→, patient_id?→, collection_point_id?→, platform_invoice_id?→, provider, kind s12 (link|qr), external_id? (UQ with provider), short_url?, qr_image_url?, upi_uri?, amount, currency, invoices json?, status s12='created', provider_payment_id?, amount_received?, excess_amount, payment_id?→, expires_at?, paid_at?, created_by?, ts.

### 2.12 Portal / notifications
- **otp_challenges** (U): org, phone_e164, purpose s20, channel s12='sms', code_hash, attempts, expires_at, used_at?, ip, ts.
- **patient_accounts** (U): org, phone_country, phone_e164 (UQ per org), status, locale?, quiet_start time?, quiet_end time?, verified_at?, last_login_at?, ts.
- **patient_account_links** (U): org, patient_account_id→, patient_id→ (UQ together), linked_via s12='phone', ts.
- **portal_sessions** (U): org, patient_account_id→, token_hash char64 UQ, device_label?, ua, last_ip?, last_used_at?, expires_at, revoked_at?, ts.
- **portal_notifications** (U): org, patient_id→, type s60, category s20, priority s8, title, body?, action_url?, data json?, dedupe_key s191? UQ, read_at?, ts.
- **notification_deliveries** (U): org, event_type, dedupe_key, channel s12, recipient_type, recipient_id s26 (UQ with dedupe_key and channel), status s12='created', provider?, provider_message_id?, error?, attempts, sent_at?, delivered_at?, clicked_at?, ts.
- **notification_preferences** (B): org, owner_type, owner_id, category, channel (UQ together), enabled, ts.
- **notification_policies** (B): org, event_type (UQ per org), channels json, fallback, enabled, ts.
- **push_subscriptions** (U): org, owner_type, owner_id, endpoint text, endpoint_hash UQ, p256dh, auth_secret, content_encoding='aes128gcm', device_label?, ua, failures, last_used_at?, revoked_at?, ts.

### 2.13 WhatsApp
- **whatsapp_business_accounts** (U): org, provider s16='meta' (meta|quikpair), waba_id s40 UQ, business_id?, name?, access_token text, webhook_secret text?, webhook_endpoint_id?, webhook_error?, status s16='connected', connected_via s12='embedded', signup_data json?, subscribed_at?, ts.
- **whatsapp_phone_numbers** (U): org, whatsapp_business_account_id→, phone_number_id s40 UQ, display_phone_number, verified_name?, quality_rating?, status, onboarding_type s12='new', bot_scope s12='all', payment_configuration s60?, greeting s8='menu', is_active, last_webhook_at?, contacts_sync_requested_at?, history_sync_requested_at?, contacts_synced_at?, history_synced_at?, sync_error?, last_app_echo_at?, flows_key_uploaded_at?, ts.
- **whatsapp_clinic_mappings** (B): org, whatsapp_phone_number_id→, clinic_id→ (UQ together), ts.
- **whatsapp_conversations** (U): org, whatsapp_phone_number_id→, wa_id s20 (UQ with number), contact_name?, state s8='bot' (bot|human), assigned_user_id?, clinic_id?, patient_id?, last_inbound_at?, last_message_at?, last_message_preview?, unread, handoff_at?, resolved_at?, bot_paused_until?, ts.
- **whatsapp_messages** (U): org, whatsapp_conversation_id→, direction s3 (in|out), source s16='cloud', wamid s191? UQ, type s20, body text?, payload json?, template_name?, event_type?, status s12, error?, sent_by_user_id?, status_at?, ts.
- **whatsapp_message_statuses** (B): org, whatsapp_message_id→, status (UQ with message), error json?, occurred_at.
- **whatsapp_templates** (U): org, whatsapp_business_account_id→, meta_template_id?, name, language (UQ with account and name), category, components json, status, event_key s60?, ts.
- **whatsapp_workflow_sessions** (U): org, whatsapp_conversation_id→, flow s20, step s40, context json, version, expires_at, completed_at?, ts.
- **whatsapp_flows** (U): org, whatsapp_phone_number_id→, booking_form_version_id→ (UQ together), meta_flow_id?, status s20='pending', last_error?, published_at?, ts.
- **booking_form_submissions** (U): org, clinic_id?→, whatsapp_conversation_id→, whatsapp_flow_id→, booking_form_version_id→, answers json?, status s20='open', appointment_id?→, confirmation_sent_at?, expires_at, ts.

### 2.14 FHIR / terminology / ABDM
- **fhir_resource_references** (B): org, resource_type s40, local_type s60, local_id char26, system s120, external_id s191; UQ(org, system, resource_type, local_id). Links local records to resources in outside systems.
- **fhir_resource_snapshots** (U): org, resource_type, resource_id s64, version_id (UQ with org, type and id), hash char64, resource json (the FHIR JSON that was exchanged), reason s40, created_at.
- **fhir_export_jobs** (U): org, requested_by?, level s12 (system|patient), patient_id?→, resource_types json, since?, status s12='queued', output json?, error?, started_at?, completed_at?, ts.
- **code_systems** (U): organization_id? (null = platform-wide), key s40, url s191 (UQ with org), name, version?, content s12='fragment', description?, ts.
- **concepts** (B): code_system_id→, code s64 (UQ with system), display, definition?, parent_code?, properties json?, is_active, ts.
- **value_sets** (U): organization_id?, key s60 (UQ with org), url, name, purpose?, ts.
- **value_set_concepts** (B): value_set_id→, concept_id→ (UQ together), sort.
- **concept_maps** (B): organization_id?, map s60, source_system, source_code, target_system, target_code, target_display?, equivalence s20='equivalent'.
- **abdm_connections** (U): organization_id UQ→, environment s12='sandbox', client_id, client_secret text, hip_id?, hiu_id?, facilities json?, status s16='configured', last_error?, verified_at?, ts.
- **abdm_care_contexts** (U): org, patient→, encounter_id UQ→, reference s64, display, abha_address, hi_types json, status s12='pending', last_error?, linked_at?, ts.
- **abdm_consent_records** (U): org, patient_id?→, consent_id s64 UQ, abha_address?, purpose?, hi_types json?, care_contexts json?, status, date_from?, date_to?, erase_at?, requester?, artefact json?, ts.
- **abdm_exchange_logs** (U): org, direction s3, operation s60, request_id?, status s8, http_status?, consent_record_id?→, summary json?, error?, created_at.

### 2.15 AI connectors
- **ai_clients** (B, platform): client_id s80 UQ, client_secret_hash?, name, redirect_uris json, client_uri?, logo_uri?, token_endpoint_auth_method='none', registration_ip?, ts.
- **ai_auth_codes** (B): code_hash UQ, ai_client_id→, org, user_id→, clinic_id?→, redirect_uri, code_challenge s128 (PKCE), access s10, resource?, expires_at, used_at?, ts.
- **ai_connections** (U): org, user_id→, clinic_id?→, ai_client_id?→, name, type s10='oauth' (oauth|token), access s10='read' (read|write), token_prefix, access_token_hash UQ, access_expires_at?, refresh_token_hash? UQ, previous_refresh_token_hash?, refresh_expires_at?, refresh_rotated_at?, last_used_at?, last_ip?, last_user_agent?, calls_count, revoked_at?, revoked_by?, ts.
- **ai_tool_calls** (B): ai_connection_id→, organization_id, user_id, tool s60, http_method?, path?, status?, is_error, error?, duration_ms, created_at.

### 2.16 Tables named in SPEC §179 but never created
- `doctor_queue_states`: the doctor's live state is on the `queues` row instead.
- `supplier_contacts`; `supplier_ledgers`: replaced by `supplier_ledger_entries`.
- `pricing_components`, `plan_pricing_components`, `pricing_versions`, `subscription_items`.
- `whatsapp_webhook_events`: replaced by the shared `webhook_inbox`.
- `notifications`: replaced by `app_notifications` and `portal_notifications`.
- `lab_order_items` and `specimens` do exist.

## 3. FHIR: how much is FHIR-shaped?

### Overall approach
The database is a **FHIR-aligned relational model, not a FHIR store**.
- SPEC §60 says not to make a generic FHIR JSON / EAV database the source of truth.
- ADR-0008 (`docs/decisions/0008-fhir-aligned-relational-model.md`) and `docs/fhir.md` say: "The relational tables stay the source of truth. FHIR R4 (4.0.1) is a view over them, produced only by the mappers in `app/Domain/FHIR/R4/Mappers`."
- There is no `resource_type` column on domain tables. The only places it appears are `fhir_resource_references`, `fhir_resource_snapshots` and `clinical_orders.fhir_resource`.

### Version abstraction
- `FhirAdapterInterface` is implemented by `R4Adapter` (`app/Domain/FHIR/Contracts`, `app/Domain/FHIR/R4`).
- Validation lives in `app/Domain/FHIR/Validation`:
  - `StructureValidator`
  - `DocumentProfileValidator` (NRCeS / ABDM document profiles: OPConsultRecord, PrescriptionRecord, DiagnosticReportRecord, DocumentBundle)
  - `Hl7Validator`, an optional HL7 validator jar.
- Golden test files are in `tests/Fixtures/fhir/*.json`.

### Table → resource mapping (one mapper each, in `app/Domain/FHIR/R4/Mappers/*`)

| FHIR resource | Source table(s) | Notes |
|---|---|---|
| Patient | patients + patient_identifiers | MRN is the `official` identifier, system `urn:clinicflow:{orgcode}:mrn`. ABHA number and address use the ABDM systems (`https://healthid.ndhm.gov.in`, `https://healthid.abdm.gov.in`). A merged patient gets `link.replaced-by`. |
| RelatedPerson | patient_relationships | HL7 v3 RoleCode |
| Organization | organizations (the tenant) | |
| Location | clinics | Rooms are not mapped yet. |
| HealthcareService | departments | |
| Practitioner | practitioners | registration_no is the identifier |
| PractitionerRole | practitioner_clinics | |
| Schedule | practitioner_clinics + practitioner_schedules | Slots are computed, not stored. |
| Appointment | appointments | Uses fhir_id |
| Encounter | encounters | Uses fhir_id. Class AMB/EMER. Status: planned/arrived/triaged/in-progress/finished/cancelled (these map 1:1 to FHIR). |
| Observation | observations; lab_results become Observations when verified (lab_results.observation_id) | LOINC + UCUM; blood pressure as components |
| Condition | conditions | ICD-10 (`http://hl7.org/fhir/sid/icd-10`) or SNOMED (`http://snomed.info/sct`) depending on `code_system`; otherwise a local system or text only. Uses FHIR clinical and verification status codes. |
| AllergyIntolerance | allergies | FHIR clinical and verification codes |
| Procedure | procedures | |
| ServiceRequest | clinical_orders (lab, radiology, procedure, referral; not drafts) | |
| MedicationRequest | prescription_items of issued prescriptions | |
| Medication | medicines | |
| MedicationDispense | medication_dispenses | |
| Specimen | specimens | |
| DiagnosticReport | released lab_reports (LAB) and signed scan_reports (RAD) | Superseded versions are hidden. |
| ImagingStudy | imaging_studies | DICOM study UID |
| DocumentReference | patient_documents | |
| Composition | finalized clinical_notes | OP consult record |
| Consent | consents | |
| Provenance | provenance_records | |
| AuditEvent | access_logs | |
| Task | tasks | |

Not implemented, although SPEC §62 lists them: Slot, FamilyMemberHistory, CarePlan, Goal, CommunicationRequest, MedicationStatement, Binary.

### Where the schema itself follows FHIR
- **Column names and value sets copied from FHIR:**
  - Encounter `class` and `status`.
  - Observation `category`, `status`, `value_quantity`, `components`, `interpretation`, `effective_at`.
  - Condition `clinical_status`, `verification_status`, `category` (encounter-diagnosis | problem-list-item).
  - AllergyIntolerance `category`, `criticality`, `clinical_status`, `verification_status`.
  - Clinical order status (`draft`/`active`/`on_hold`/`completed`/`revoked`/`entered_in_error`), which mirrors ServiceRequest status.
  - Lab report status, which mirrors DiagnosticReport status (registered, partial, preliminary, final, amended, plus cancelled and superseded).
  - `tasks.focus` and `owner`.
  - `provenance_records.target`, `activity` and `agent`.
- **Not FHIR-shaped:**
  - Everything operational: pharmacy ERP (stock, batches, purchasing, sales), billing (invoices, payments, cash shifts, payouts), queues and tokens, devices and TV, WhatsApp, subscription.
  - SPEC §75 says not to force pharmacy ERP into FHIR.
  - Invoice and ChargeItem are not mapped at all. Billing is purely relational.

### Code systems
- **LOINC:**
  - `observations.loinc` and `lab_tests.loinc`.
  - Vital-sign LOINC codes are hard-coded in `app/Domain/Clinical/Enums/VitalSign.php`: bp 85354-9, pulse 8867-4, temp 8310-5, SpO2 59408-5, resp 9279-1, weight 29463-7, height 8302-2, BMI 39156-5, glucose 2339-0, pain 72514-3.
  - Units are UCUM (`http://unitsofmeasure.org`).
- **ICD-10 / SNOMED:** through `conditions.code_system` + `code` (free string, s20).
- **SNOMED** is also used for document and section types (Composition).
- **DICOM DCM** for imaging.
- **Many HL7 `terminology.hl7.org` code systems** in the mappers.
- **Terminology tables** (`code_systems`, `concepts`, `value_sets`, `value_set_concepts`, `concept_maps`):
  - Seeded by `database/seeders/TerminologySeeder.php` with a fragment of LOINC, ICD-10, SNOMED CT, UCUM and HL7.
  - Value sets: `vital-signs`, `lab-tests`, `conditions`, `document-sections`, `units`, `administrative-gender`, `encounter-class`.
  - Concept map: `local-vitals-to-loinc`.
  - Organizations can add their own (org-scoped rows).

### Identifier rules
- Major entities have three identifiers: a ULID primary key, a FHIR id, and a business number.
- The FHIR id is the `fhir_id` UUID for Patient, Practitioner, Appointment and Encounter, and the ULID for everything else (`app/Domain/FHIR/Services/FhirIds.php`).
- Business-number identifier systems are `urn:clinicflow:{org code}:{kind}` (`R4/Mapper.php::system()`).

### JSON columns
JSON is used for:
- address, settings, branding
- observation components, allergy reactions, prescription warnings
- form_data and form template fields
- lab and scan report `snapshot` (the frozen report)
- intake answers, booking form blocks
- FHIR snapshots
- ABDM artefacts

Core clinical values are real columns, as SPEC §69 requires.

### FHIR API and ABDM
- API: see feature row 27. Responses are `application/fhir+json`, and every error is an OperationOutcome. Bulk export writes NDJSON to the organization's storage disk.
- ABDM: `app/Domain/ABDM`, `docs/abdm.md`. It covers care contexts per finished encounter, consent artefacts, HIP data push of FHIR documents built by `DocumentBuilder` (NRCeS profiles), and an exchange log.

## 4. Number series and state machines

### 4.1 Number series (`app/Support/Sequences/SequenceService.php`)
- `number_sequences` has the composite primary key `(organization_id, key, scope, period)`.
- `next()` must run inside a transaction. It does an atomic `INSERT … ON DUPLICATE KEY UPDATE next_value = LAST_INSERT_ID(next_value+1)`, so it never uses COUNT+1.
- Template tokens:
  - `{SEQ:n}` = the number zero-padded to n digits.
  - `{YYYY}`, `{YY}`, `{MM}`, `{DD}` = date parts.
  - `{ORG}` = organization code; `{CLINIC}` = clinic code.
  - Dates use the clinic's timezone.
- Each format can be overridden per organization in `organization_settings`, under the key `numbering.{key}`.

| key | Default format | Scope / reset period |
|---|---|---|
| mrn | `{ORG}-{SEQ:6}` (e.g. ABC-000245) | org, never resets (`OrganizationSettings::DEFAULTS`) |
| appointment | `{CLINIC}-{YY}{MM}{DD}-{SEQ:3}` | clinic, daily |
| encounter | `{CLINIC}/V/{YY}{MM}{DD}/{SEQ:3}` | clinic, daily |
| clinical_order | `{CLINIC}/OR/{YY}{MM}/{SEQ:5}` | clinic, monthly |
| prescription | `{CLINIC}/RX/{YY}{MM}/{SEQ:4}` | clinic, monthly |
| certificate | `{CLINIC}/MC/{YY}/{SEQ:4}` | clinic, yearly |
| lab_order | `{CLINIC}/LAB/{YY}{MM}{DD}/{SEQ:3}` | clinic, daily; lab report_no = order_no |
| specimen (accession) | `{CLINIC}{YY}{MM}{DD}{SEQ:4}` | clinic, daily, not configurable |
| scan_order | `{CLINIC}/RAD/{YY}{MM}{DD}/{SEQ:3}` | clinic, daily |
| scan_exam (accession) | `{CLINIC}R{YY}{MM}{DD}{SEQ:3}` | clinic, daily; scan report_no = accession_no |
| invoice | `{CLINIC}/INV/{YY}{MM}/{SEQ:5}` | clinic, monthly |
| receipt (payment) | `{CLINIC}/RC/{YY}{MM}/{SEQ:5}` | clinic, monthly |
| refund | `{CLINIC}/RF/{YY}{MM}/{SEQ:5}` | clinic, monthly |
| payout | `{ORG}/PO/{YY}{MM}/{SEQ:4}` | org, monthly |
| purchase_request | `{ORG}/PR/{YY}{MM}/{SEQ:4}` | org, monthly |
| purchase_order | `{ORG}/PO/{YY}{MM}/{SEQ:4}` | org, monthly. This is the same pattern as payout, but under a different sequence key. |
| goods_receipt | `{ORG}/GRN/{YY}{MM}/{SEQ:4}` | org, monthly |
| purchase_return | `{ORG}/PRT/{YY}{MM}/{SEQ:4}` | org, monthly |
| supplier_payment | `{ORG}/SPAY/{YY}{MM}/{SEQ:4}` | org, monthly |
| stock_adjustment | `{ORG}/ADJ/{YY}{MM}/{SEQ:4}` | org, monthly |
| stock_transfer | `{ORG}/TRF/{YY}{MM}/{SEQ:4}` | org, monthly |
| sale | `{CLINIC}/S/{YY}{MM}{DD}/{SEQ:4}` | clinic, daily |
| sales_return | `{CLINIC}/SR/{YY}{MM}/{SEQ:4}` | clinic, monthly |
| platform_invoice | `CF-{ORG}-{YYYY}{MM}-{SEQ:4}` | org |
| device | plain number per device type, e.g. `TV-001` | org |

Templates come from:
- `app/Domain/Pharmacy/Services/PharmacyNumbers.php`
- `app/Domain/Billing/Services/BillingNumbers.php`
- `app/Domain/Booking/Actions/CreateAppointment.php`
- `app/Domain/Reception/Actions/StartEncounter.php`
- `app/Domain/Clinical/Services/Consultations.php` and `ClinicalRecords.php`
- `app/Domain/Laboratory/Services/LabOrders.php`
- `app/Domain/Radiology/Services/ScanOrders.php`

**Queue tokens** (`app/Domain/Queue/Services/TokenIssuer.php`) do not use number_sequences:
- There is one `queues` row per (clinic, date, owner_key), where the owner is a doctor, department or clinic.
- The number is `queues.last_sequence + 1`, issued under a `FOR UPDATE` lock.
- `token_no` = `{prefix}-{number padded}`. The prefix is `practitioner_clinics.token_prefix`, or else the doctor's initials, or else `D`. The pad comes from `clinics.token_settings.pad` (default 2), e.g. `AK-07`.
- Token-mode sessions (`practitioner_schedules.booking_mode = token`) number tokens at booking time through `token_session_counters`. They are stored on `appointments.token_number` with `token_marker` (e.g. `ST-M07`) and kept when the patient arrives.
- Numbering continues after a queue reset, so a number is never reused on the same day.
- One live token per patient per queue, enforced by the generated `active_patient_key` unique index.

### 4.2 Appointment (`app/Domain/Booking/Enums/AppointmentStatus.php`, explicit transitions)
- pending_payment → booked | confirmed | cancelled. The slot is held until `hold_expires_at`, and `appointments:release-holds` cancels expired holds.
- booked → confirmed | checked_in | cancelled | no_show | rescheduled
- confirmed → checked_in | cancelled | no_show | rescheduled
- checked_in → waiting | in_consultation | completed | cancelled
- waiting → in_consultation | completed | cancelled
- in_consultation → completed
- completed, cancelled, no_show and rescheduled are terminal. A reschedule creates a new appointment with `rescheduled_from_id`.
- These statuses hold the slot: pending_payment, booked, confirmed, checked_in, waiting, in_consultation, completed.
- Every transition is written to `appointment_status_history`.
- Usage is counted once per appointment, at creation (`counted_in_usage_period`).
- Sources: public_web, patient_portal, reception, whatsapp, api, mobile.
- Visit types: new, follow-up and others (`VisitType`).

### 4.3 Encounter (`EncounterStatus`, FHIR-aligned)
- planned → arrived (check-in or walk-in) → triaged (first vitals) → in_progress (token start or consultation start) → finished (token complete or consultation finalize) | cancelled (token cancel).
- Active states: planned, arrived, triaged, in_progress.
- History goes to `encounter_status_history`, and stage times to `visit_timestamps`.
- Types: appointment, walk_in, follow_up, emergency.
- Priority: normal, priority, emergency.

### 4.4 Queue token (`TokenAction`, `docs/queue.md`)

| Action | Allowed from | Result |
|---|---|---|
| call | waiting, skipped | called |
| recall | called, acknowledged | same status; `called_count` + 1 |
| acknowledge | called | acknowledged |
| start | waiting, skipped, called, acknowledged | in_consultation; encounter → in_progress |
| complete | called, acknowledged, in_consultation | completed; encounter → finished |
| skip | waiting, called, acknowledged | skipped |
| requeue | skipped, absent | waiting |
| absent | called, acknowledged, skipped | absent |
| cancel (reason required) | waiting, skipped, called, acknowledged | cancelled; encounter → cancelled |

- `recalled` also exists as a status value.
- **Call-next order:**
  1. Priority: emergency, then priority, then normal.
  2. Then `clinics.token_settings.call_order`: `booked` (by token number) or `arrival`.
- Calling or starting a new patient releases the current one: a patient in consultation is completed, and a called patient who never came in is skipped.
- Queue status: open, paused, closed (resume and reset also exist).
- Doctor status: available, in_consultation, break, delayed, away.

### 4.5 Laboratory
- **Lab order** (`LabOrderStatus`):
  - requested (doctor order) → registered (accept or walk-in; billed here) → collected (specimens) → in_process (received, results entered) → to_verify → verified → reported (release), or cancelled.
  - Pay-first stages: `before_sample_collection` and `before_report_release`.
  - Optionally a second verifier must verify.
- **Specimen:** collected → received | rejected. A rejected specimen sends its tests back to pending.
- **Lab order item:** pending → … → cancelled (voided on the bill).
- **Lab result:** entered → verified (then locked).
- **Lab report:** registered → partial → preliminary → final → amended. superseded (old versions) and cancelled also exist. Released means final or amended. An amendment creates version + 1.
- Result flags are in `ResultFlag` (e.g. L/H/critical/`A` for abnormal text).

### 4.6 Radiology
- **Scan order:** requested → active → completed | cancelled.
- **Scan exam:** requested → registered → scheduled → in_progress → completed → reported, or cancelled. It can start from registered or scheduled.
- **Scan report:** draft → final → amended; superseded and cancelled also exist.
- **ImagingStudy:** registered → …

### 4.7 Clinical
- **Clinical order:** draft → active (placed on finalize) → completed | on_hold | revoked | entered_in_error.
- **Clinical note:** draft → final → superseded (an amendment creates version + 1).
- **Prescription:** draft → active (issued on finalize, gets a number and creates a medication `clinical_order`).
- **Referral:** sent → …
- **Follow-up:** pending → booked/done.
- **Task:** requested → completed.

### 4.8 Pharmacy (`docs/pharmacy.md`)
- **Pharmacy order (dispensing):**
  - pending → reserved → dispensed, or cancelled.
  - Reserve: FEFO reservation of each line (available → reserved bucket).
  - Dispense: the pay-first rule `before_handover` applies (override with a reason); reserved stock leaves the bucket and a `medication_dispenses` row is written.
  - Release: stock goes back and an unpaid bill is voided.
  - Reservations: active → released | consumed. Expired reservations are released every 15 minutes.
- **Purchase request:** draft/submitted → approved | rejected → converted (into a draft PO).
- **Purchase order:** draft → submitted → approved (approval bands by amount in `purchase_approval_policies`) → sent → partially_received → received, or cancelled before goods arrive.
- **GRN:** draft → posted (creates or updates `stock_batches` and stock).
- **Stock transfer / requisition:** requested → approved → dispatched (stock moves to the in_transit bucket) → received (shortages recorded as `transfer_shortage`), or cancelled before dispatch.
- **Stock buckets:** available, reserved, damaged, quarantine, in_transit.
- **Movement types:** opening_stock, purchase_receipt, purchase_return, sale, sale_return, reserve, release, dispense, adjustment, transfer_out, transfer_in, transfer_shortage, expiry.
- **Batch:** active → expired.
- **Sale:** completed (returns are separate rows).

### 4.9 Billing / payments
- **Invoice:** draft → issued → partially_paid → paid, or void (unpaid only), or refunded. Open means issued or partially_paid.
- **Payment:** completed → partially_refunded → refunded. A refund reverses allocations newest first.
- **Refund approval:** pending → approved → completed, or rejected / cancelled.
- **Cash shift:** open → closed. Closing records expected, counted and difference.
- **Gateway transaction (link or QR):** created → paid, or expired (`billing:sweep`) / cancelled. A payment that arrives late is still honoured.
- **Appointment payment:** waiting → paid / …
- **Practitioner earnings and referral commissions:** earned → paid_out, with clawback and recovered for refunds after payout.
- **Pay-first policy:** `payment_policies` (module × stage), either pay_later or pay_before. The stages are before_token, before_check_in, before_consultation, before_sample_collection, before_report_release, before_procedure, before_handover, before_void. If unpaid it returns `402 PAYMENT_REQUIRED`, unless overridden with a reason.
- **Platform invoice:** open → paid | void.

### 4.10 Other
- Waitlist: waiting → offered → booked | cancelled | expired.
- Time-off request: pending → approved (creates a `schedule_exception`) | rejected | cancelled.
- Booking request: requested → confirmed (creates an appointment) | declined.
- Device: pending → active → revoked.
- Subscription change: requested → scheduled → applied | rejected.
- Data export: queued → running → ready | failed | expired.
- FHIR export: queued → running → completed | failed.
- ABDM care context: pending → linked.
- WhatsApp conversation: state bot ↔ human (take-over, release, resolve).
- Outbox event: pending → processing → processed | failed (retries).

## Notes for the Rust port
- Keep these as they are:
  - ULID `char(26)` keys.
  - `organization_id` on every tenant row.
  - The `number_sequences` upsert pattern.
  - Generated columns used as partial unique indexes.
  - The append-only, partitioned logs.
- If you move to Postgres, real partial unique indexes and `numeric(12,2)` can replace the generated-column tricks.
- The FHIR layer is a read-only mapping. It can be ported as serializers over the same tables; nothing in the core schema needs to be stored as FHIR JSON.
