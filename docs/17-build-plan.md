# 17 — Build plan (what is built, in what order)

Started 2026-12-22. Open decisions D-2…D-7 (doc 09) follow their recommendations until told otherwise: keep the name
ClinicFlow, one database per tenant, reserved MRN blocks, keep today's app running for current customers.

## Can one Rust codebase really cover everything?

Yes. The same code ships as:

| Target | How |
|---|---|
| Windows, macOS, Linux desktop | `apps/clinic/src-tauri` (Tauri 2) showing `apps/clinic-ui` (Leptos → WebAssembly) |
| Android, iOS | the same Tauri 2 project (`cargo tauri android build`, `cargo tauri ios build`) |
| Browser / PWA | `apps/clinic-ui` built with Trunk, served by the server (`--ui dist`) |
| Cloud server | `apps/server` (Axum) on Postgres, one database per tenant |
| Clinic hub (offline) | the same server inside the desktop app, on SQLite, optionally reachable over the LAN |

Online, offline and hybrid come from the store running the **same SQL on Postgres and SQLite** (sqlx `Any`, portable
SQL, no triggers), UUIDv7 ids made on any device, and the change log that sync will replay (doc 03).

## Workspace

```
crates/domain    rules with no I/O: money, ids, HLC, numbering, billing totals, pharmacy FEFO,
                 visit states, roles, WhatsApp webhook parsing + signature + coexistence rules
crates/store     database: Postgres or SQLite pool, migrations, repositories, change log, outbox, tenant directory
crates/notify    WhatsApp: Meta Graph client (+ fake), Embedded Signup, coexistence, inbox and outbox workers
crates/api       Axum routes shared by the cloud server and the clinic hub
crates/ui-kit    Leptos building blocks + the mock-ups' look (desktop / tablet / phone by container width)
apps/server      server library + binary (cloud, hub, --demo)
apps/clinic-ui   Leptos staff app
apps/clinic      Tauri 2 shell (desktop runs the hub inside; phones connect to a hub or the cloud)
```

## Slices, in order

"Built" = in the repo, compiles, passes its tests. "Checked in a browser" = run against the demo server and used.
Nothing here is used by a clinic yet.

| # | Slice | State |
|---|---|---|
| 1 | Workspace, CI (fmt, clippy, tests, WASM check) | built; all checks pass locally, the first GitHub run is still to be watched |
| 2 | Domain rules + unit tests | built (19 tests) |
| 3 | Store: migrations, change log, outbox, tenant directory, sealed secrets | built; store and WhatsApp tests run on **SQLite and Postgres** (CI runs both; locally set `CF_TEST_POSTGRES`) |
| 4 | API: sign in, patients, check in + tokens, today's list with doctor filter, notifications | built; called over HTTP against the demo |
| 5 | Billing counter: ready to bill, services, bill + pay, earlier dues, bill to insurance / company | built; checked in a browser |
| 6 | Pharmacy counter: prescriptions queue, typed medicines, FEFO batches, schedule H rule, sale | built; checked in a browser (phone layout) |
| 7 | WhatsApp: Embedded Signup + coexistence, signed webhooks, inbox, bot hand-over, phone-app echoes, history, sending (doc 16) | built; end-to-end tests against a fake Meta; connect checked in a browser with the fake driver; **not yet tried against real Meta** |
| 8 | Leptos UI: shell, sign-in, Today, Check in, billing, pharmacy, WhatsApp | built; desktop / tablet / phone checked in a browser |
| 9 | Desktop app (Tauri) with PostgreSQL inside, first-run setup, quiet auto-update, Windows + Mac release workflow (D-10, doc 19) | built; run on this Mac (setup, sign-in, restart after a crash); installers are built on a `desktop-v*` tag |
| 10 | Sync between a clinic PC and ClinicFlow online: "Connect to ClinicFlow online" at first run, push/pull every 20 s and on Sync now, newest change wins, reserved MRN blocks and PC codes in numbers (D-4), Cloud sync page (doc 03 §10) | built; tested on SQLite and Postgres and with two servers on this Mac. Still to do: LAN discovery, per-device scopes, WhatsApp sending from a PC |
| 11 | Settings for admins (mock-up `admin-setup.html`): Organisation, Clinics with departments and rooms, Staff (roles at each clinic, first password, reset password, turn off access), Roles (permission changes kept in `role_permissions`), Plan (read-only, "Ask to change plan" goes to super admin's Activity), Cloud sync moved under Settings. Company admins see everything; clinic admins their own clinics, staff and roles. Demo login `owner@demo` is a company admin | built; store test on SQLite and Postgres (CI), checked in the browser at desktop, tablet and phone sizes |
| 12 | Patients and doctors (mock-up `patients-doctors.html`, port step 2): Patients in the rail — search by phone first (everyone on the number, with "Spouse of…"), Name or MRN (old file nos. and merged MRNs too), Continue without phone, Unknown patient; Register with "This person may already be registered" (phone, name, birth date, gender); the record with General (details, other numbers, possible duplicate: Compare / Merge / Not the same), Visits, Family (a patient or someone else, both sides kept, emergency contact), Documents (stored on the receiving server, clinical ones only for clinical staff, five-minute private links, every opening logged), Bills, Who opened (admins); Edit, Merge (choose what to keep, what moves, reason, confirm; the duplicate stays "merged" and its MRN still works), Archive. Settings › Doctors: Edit doctor (with their staff login), Clinics & fees, Hours (time slots or token sessions per weekday per clinic, Copy Monday to Mon–Sat, no overlap across clinics), Time off (leave, blocked, extra), requests Review → Approve / Decline with a note. Doctors get "Time off" (request, withdraw). New permissions: Merge duplicate patients, Open clinical documents | built; store tests on SQLite and Postgres (CI), checked in the browser at desktop, tablet and phone sizes. Not yet: copying document files between a clinic PC and ClinicFlow online (a file shows "On another computer, not copied yet"); bookings in a time-off period (step 3); revenue share (step 7) |
| 13 | Bookings (mock-up `bookings.html`, port step 3): free times from hours, time off and bookings (past times not offered); book by time slot or token session (M/E tokens, session limits); Confirm, Check in (makes the visit and queue token on Today, follow-up fee for follow-ups), Reschedule (same booking count), No-show, Cancel booking (offered to the first patient on the waitlist), history; Cancel bookings for a doctor's morning/afternoon/evening/day with "Stop new bookings"; waitlist; booking requests (Give a time / Decline); online booking at `/book/<company>` with a 6-digit phone code (10 min, 5 tries, 5 codes an hour), booking for anyone on the phone or someone new, cancel online; new permission "Book, move and cancel appointments"; demo doctors get hours | built; store test on SQLite and Postgres (CI); checked in a browser (desktop and phone). Not yet: codes and messages to patients by WhatsApp/SMS (step 8; online booking codes work only with the WhatsApp stand-in), payment holds (step 7), clinic closures, plan limit on monthly bookings (counted, not enforced) |
| 14 | Queue, TV display and kiosk (mock-up `queue-tv-kiosk.html`, port step 4): Queue page for reception, nurses and doctors with each doctor's tokens; Call next (urgent first, pay-first visits wait at billing), Recall, Not here (to the end once, then absent), Urgent, Cancel token; doctor status (available, break with back-time, running late, gone) with waiting time from the doctor's average today; doctors see their own queue with Start consultation; Settings › TVs and kiosks: add, 6-digit pairing code (10 min, once), new code, remove; TV at `/tv` with tokens only (no names), flash and two-note chime on a call; kiosk at `/kiosk`: phone, code, pick today's booking, check in, token and people ahead | built; store test on SQLite and Postgres (CI); checked in a browser (queue on phone, TV at 1280, kiosk check-in). Not yet: live push instead of polling (TV every 4 s, queue every 10 s), kiosk codes by WhatsApp/SMS (step 8), WhatsApp "your turn is near" (step 8), thermal token slips; browsers may mute the chime until someone taps the TV page once |
| 15 | Nurse vitals and doctor consultation (mock-up `vitals-consultation.html`, port step 5): Vitals page for nurses (waiting patients, those without vitals first; BP, pulse, temperature °F, SpO₂, weight, height, breathing rate, sugar; impossible numbers refused; BMI worked out; out-of-range in red; the complaint goes to the doctor's note); Consult page for doctors (their patients today; side panel with vitals, allergies or "No known allergies", long-term problems, last medicines, past visits; note that saves itself every 5 s; diagnoses with a main one, long-term ones join the problem list; medicines as morning-noon-night for N days; follow-up chips; allergy warning before Complete; Complete & next makes the note final, sends medicines and billing on, books the follow-up and calls the next patient; Amend keeps the old version with a reason); Start consultation on the doctor's queue opens it; new permission "Take vitals" (nurse, doctor); observations carry LOINC codes and UCUM units for FHIR later | built; store test on SQLite and Postgres (CI); checked in a browser (nurse on phone, doctor at 1280 and phone). Not yet: medicine search from the pharmacy's stock (step 7), diagnosis codes from a list (ICD-10 typed by hand for now), printing the prescription, lab and scan orders from the consultation (step 6) |
| 16 | Laboratory (mock-up `laboratory.html`, port step 6a): starter catalog of today's 28 tests and 5 panels with ranges by sex and age (values in thousandths, priced through billing services); Lab page with the work queue by stage (Collect sample, Enter results, Verify, Ready to give, Done today), barcode/order/MRN/name/phone search, the open order beside it; New lab order for walk-ins and outside doctors (billed at the lab, cash optional); collect makes one numbered sample per tube type; results flagged L/H, critical LL/HH (doctor and lab manager told) or abnormal for choices; second verifier on by default (setting `lab.require_second_verifier`); Give report freezes a numbered version and tells the doctor; Amend makes a new version with a reason, the old one kept; rejected samples send their tests back to Collect; the doctor picks tests in the consultation (charged on the visit's bill) and sees results in the side panel; new permissions "Lab work" and "Lab verify"; demo logins lab@demo and labhead@demo | built; store test on SQLite and Postgres (CI); checked in a browser (lab at 1280 and phone, lab manager, doctor). Not yet: pay-first rules before sample or report, referral commission (step 7), catalog editing and import, printed barcode labels and report PDF, results copied into observations for FHIR (step 9), WhatsApp to the patient on release (step 8) |
| 17 | Radiology (mock-up `radiology.html`, port step 6b): today's 15 starter scans (X-ray, ultrasound, CT, MRI, mammography) with room time, preparation and report templates, priced through billing services; three scan rooms per clinic; Scans page with the work queue by stage (To book, Today, Upcoming, Scanning, To report, Reported), slip-barcode/order/MRN/name/phone search, the open scan beside it; New scan for walk-ins and outside doctors (billed at the desk, cash optional); book a room and a free time 08:00–20:00 (a clash in the room is refused), move, cancel with a reason, start (walk-ins without booking), scan done opens the draft report from the template and tells the radiologists; sign needs an impression, freezes the version and tells the doctor (urgent when flagged); amend makes a new version with a reason, the old one kept; the doctor picks scans in the consultation (charged on the visit's bill) and sees them in the side panel; new permissions "Scans: register…", "start and finish", "write, sign and amend"; demo logins scan@demo and radiologist@demo | built; store test on SQLite and Postgres (CI); checked in a browser (radiologist at 1280, doctor). Not yet: images and DICOM (storage, step 9), printed slip and report PDF, pay-first before scan or report, editing the catalog, rooms and hours, the department's own day hours, referral commission (step 7), WhatsApp to the patient (step 8) |
| 18 | Pharmacy stock (mock-up `pharmacy-stock.html`, port step 7a): Stock page for the pharmacist and pharmacy manager — every medicine with what is on the clinic's shelf, value at cost and MRP, Low (at or under the reorder level) and Expiring (within 90 days); a medicine's batches (expiry, shelf, damaged, quarantine, cost, MRP, supplier) and movements (who, when, why); New medicine (form, pack size, schedule, GST, MRP per pack, reorder level); Receive goods from a supplier's bill (batch, expiry as on the strip, packs, free packs, cost and MRP per pack, GST; a batch already held is topped up; the same bill twice and expired batches are refused) adds the bill to what we owe; corrections with a reason (damaged, quarantine and release, stock count, write off damaged or expired), never below zero; suppliers with what we owe by age (oldest bills paid first), Pay supplier, Return to supplier at cost with their credit note; a clinic's Main shelf and Quarantine are made on first use; new permissions "Pharmacy: receive goods and correct stock" and "pay suppliers and return goods"; demo login pharmacyhead@demo | built; store test on SQLite and Postgres (CI); checked in a browser (manager at 1280 and phone, pharmacist). Not yet: purchase requests, orders and approval bands, transfers between stores and central warehouses, opening stock import, counter sale returns, reservations for prescriptions, nightly expiry sweep and low-stock alerts, pharmacy reports and GST report (all still to port) |
| 19 | Billing back office (mock-up `billing-desk.html`, port step 7b): Bills page for billing staff and the accountant — every bill (search by bill no., MRN, name, phone or account; dates; Due / Paid / Refunded / Void) with its lines, GST, payments and refunds; Void an unpaid bill with a reason; Refund part or all of what was paid (cash, UPI, card, bank transfer; reason required; newest payment first; `…/RF/…` numbers); Owed — insurance and company accounts and patients by age (0–30, 31–60, 61–90, 90+ days), and an account's payment recorded against its oldest bills; Collections for a day — received, given back, net, cash in hand, by method, department and staff. New permissions payments.refund, billing.reports, billing.credit; demo login accounts@demo. Not yet: cash drawers and shift close, doctor revenue share and payouts, referral commission, health packages, refund approval by a second person, pharmacy sale returns (pharmacy bills are not voided or refunded here) | done |
| 20 | Cash drawer and doctor payouts (mock-up `cash-and-payouts.html`, port step 7c): Drawer page for everyone who takes cash — open with the float, cash taken and given back while it is open counted in it, petty cash (more than the drawer holds is refused), close by counting (a difference needs a reason); the accountant sees every drawer of a day. Payouts page for the accountant — Shares (percent of the bill line after discount, before tax, or a fixed amount each; all services or one; from a date; the most specific and latest wins; Stop), Owed to doctors up to a day with each doctor's statement, Pay (bank, UPI or cash; `{ORG}/PO/…`), and Paid with each payout's lines. A share is earned when its bill is fully paid; a refund takes back the same part, from the next payout when the share was already paid. Not yet: requiring an open drawer for cash (a setting), drawers per counter, outside referring doctors' commission, health packages, refund approval by a second person, statement PDFs | done |
| 21 | Health packages and refund approvals (mock-up `packages-and-approvals.html`, port step 7d): Bills → Packages for billing staff and the accountant — services at one price (before GST), the editor showing how the price is shared by list price; stop or offer again. At the Billing counter a package adds one line per service (kept together, priced the same way as the server). Refund approvals: an administrator sets the amount above which a refund needs approval; above it billing staff Ask for approval, the accountant is notified and approves or rejects (with a reason; never their own request, administrators excepted), and the counter then gives the money back from its drawer, or withdraws the request. New permissions billing.packages, billing.approve_refunds; demo login billing@demo. Not yet: packages limited to some clinics, package bills ordering the lab and scan work, statement of account per patient, billing reports (GST, services, doctors, discounts), online payments (Razorpay) | done |
| 22 | Pharmacy returns and purchase orders (mock-up `pharmacy-returns-orders.html`, port step 7e): Pharmacy → Returns finds a sale of the last 30 days; each medicine comes back to the shelf or the damaged pile, never more than was sold; the bill gets negative "Returned" lines, the money comes off what was owed first and the rest is given back by the bill's last payment method (the last return takes the whole bill, round-off included). Stock → Orders: running-low list (on the shelf and on order against the reorder level, from the supplier the medicine last came from), purchase orders draft → sent → approved at once up to ₹25,000 (an administrator can change the amount) or waiting for the pharmacy manager (notified; never their own order, administrators excepted) → goods received against the order (the receive sheet fills in what is still to come) → part came / received; cancel with a reason before goods come. New permission pharmacy.approve_orders. Not yet: purchase requests, stock transfers between stores, nightly expiry sweep and reservations, pharmacy reports (stock, GST, moving), supplier ageing | done |
| 23 | Patient messages (mock-up `patient-messages.html`, port step 8a): one service every module calls inside its own transaction; the patient is told by the approved WhatsApp template for the event (today's names, so Meta approvals carry over; name, detail, clinic), once per event and subject, general wording only. Events: booking made, confirmed, moved, cancelled (desk and online); token given at check-in; turn is near (3 and 1 ahead) and it is your turn on Call next; visit summary; lab and scan report ready; payment received; refund given. The worker marks each message sent, not sent (with Meta's reason) or skipped (WhatsApp not connected, no phone, switched off). Settings › Patient messages: switches per event and the latest messages. Not yet: SMS, email and web push channels with fallback, quiet hours and patient preferences, the 24-hour window (plain messages with buttons), template sync and mapping from Meta, online-booking codes by WhatsApp, patient portal | done |
| 24 | Timed reminders (port step 8b): the worker looks every 5 minutes per clinic account; booked and confirmed visits are reminded a day before (09:00–19:00) and about 2 hours before, not when booked in the last 30 minutes; planned return visits 2 days before they are due (09:00–19:00), skipped when the patient already has a visit coming up; once each, through patient messages, with switches in Settings. Sent by the online server only, never by a clinic PC. Not yet: Confirm / Cancel / Change time and Book follow-up buttons, dues reminders, no-shows marked on a timer | done |
| 25 | Port of the rest of today's app (below) | after |

## Port of the whole current app

`docs/research-existing-app.md` lists every feature area (33), route (542 under `/api/v1`) and table of today's
Laravel app. Its database is **FHIR-aligned relational**, not a FHIR store: ordinary tables are the source of truth,
column names and statuses follow FHIR R4 where it fits (Encounter, Observation, Condition, AllergyIntolerance,
ServiceRequest, DiagnosticReport, MedicationRequest…), and FHIR JSON is produced by read-only mappers. Pharmacy ERP,
billing, queues and WhatsApp are plain relational.

The Rust rewrite keeps that model:

- **Same tables, columns, statuses and FHIR mappings** as today's app, so data can move over and the FHIR / ABDM
  output stays the same. The first tables written here (`visits`, `visit_charges`, `bills`, `bill_lines`, `batches`…)
  were a simpler draft and will be renamed and widened to match (`encounters`, `queue_tokens`, `invoices`,
  `invoice_items`, `payments`, `payment_allocations`, `medicines`, stock batches, `prescriptions`,
  `prescription_items`, `observations`, `conditions`, `allergies`, `clinical_orders`, `lab_*`, `scan_*`…).
- **Kept from this plan, because offline needs them:** UUIDv7 ids (today: ULID — both sort by time; ULIDs are kept as
  they are on import), the sync columns (`version`, `updated_at` HLC, `updated_by_device`, `deleted_at`), one
  database per tenant (today: one shared database with `organization_id`), number series by node (MRN, tokens, bills),
  no database triggers (today's append-only logs use MySQL triggers; here the service layer enforces it).
- Money stays in integer paise (today: `DECIMAL(12,2)`); converted on import.

Order of the port, each with its screens from the agreed mock-ups:

1. Organization, clinics, departments, rooms, users, roles and permissions, subscription and module gates.
2. Patients (contacts, relationships, documents, merge), practitioners and schedules.
3. Appointments and booking (slot / token, availability, waitlist, booking requests, public booking + OTP).
4. Reception, encounters, queues and tokens, TV display, kiosk.
5. Nurse vitals (Observations, LOINC / UCUM), doctor consultation (notes, diagnoses, allergies, prescriptions, orders,
   referrals, certificates, follow-ups).
6. Laboratory, radiology.
7. Pharmacy ERP (purchasing, GRN, returns, transfers, central warehouse); billing (refunds, cash shifts, expenses,
   credit accounts, packages, fee shares, payouts, online payments).
8. WhatsApp parts not yet ported (template sync, WhatsApp Flows booking forms, booking bot, feedback), patient portal,
   notifications and push.
9. FHIR R4 API (same mappers), ABDM, AI connectors, analytics and reports, imports / exports, storage and backups,
   super admin.

## Running it

```bash
cargo run -p clinicflow-server -- --demo        # SQLite in ./data, demo clinic, API on http://127.0.0.1:7420
cd apps/clinic-ui && trunk serve                 # web app on http://localhost:8080 (sends /api to :7420)
CONTROL_DATABASE_URL=postgres://… CLINICFLOW_SEAL_KEY=… cargo run -p clinicflow-server   # cloud
```

Demo sign-in (local only): clinic account `demo`; `reception@demo`, `pharmacy@demo`, `admin@demo` (clinic admin) or `owner@demo` (company admin); password
`demo1234`.

WhatsApp: set `WHATSAPP_DRIVER=meta` and the same `WHATSAPP_*` values as today's app (app id, app secret, verify token,
Embedded Signup configuration id). Without them the server uses a stand-in for Meta and says so on the WhatsApp page.
