# 03 — Hybrid online / offline and sync

Goal: **the clinic never stops because the internet stopped.** Bookings, check-in, tokens, consultation and bills
all keep working. When the internet comes back, everything syncs by itself.

## 1. Local-first

- The desktop app (Windows, Mac) has its own **PostgreSQL**, shipped inside the app and started with it (D-10), and runs the
  same Rust services against it. Phones and tablets keep no database of their own: they use the clinic hub or the cloud.
- The UI always reads and writes the **local** database → instant screens, no spinners, same speed online or offline.
- A background sync task moves changes to and from the tenant's cloud DB (or the hub).

## 2. Which data lives on which device (sync scopes)

Patient data on phones must be limited.

| Device | Gets |
|---|---|
| Hub PC | Everything of the tenant (or of its clinic, for large tenants) |
| Counter PC | Its clinic: masters + last 90 days of appointments/bills + today's queue; patient records on demand |
| Doctor mobile | Own schedule ± 7 days, own patients' recent visits; others on demand (online) |
| Display (TV) | Today's queue only, no names unless the clinic allows |
| PWA | Nothing stored except a short read cache |

Scopes are rules in `sync::scopes`, evaluated on the server; a device can never pull rows outside its scope.

## 3. The change log

Every synced table has: `id (UUIDv7)`, `clinic_id`, `version (i64)`, `updated_at (HLC)`, `updated_by_device`,
`deleted_at`. Each write appends to `change_log(seq, table, row_id, op, fields_changed, hlc, device_id)` in the same
transaction.

- **Push:** the device sends its unsent log entries in batches; the server applies them in one transaction per batch
  and answers with accepted / adjusted / refused per entry.
- **Pull:** the device asks "changes since cursor N for my scope"; the server streams them.
- Online: push immediately after a write + pull on a WebSocket nudge (`tenant:changed`), fallback poll every 30 s.
- **HLC** (hybrid logical clock) orders changes even when PC clocks are wrong.

## 4. Conflict rules (per kind of data)

| Kind | Examples | Rule |
|---|---|---|
| Append-only records | visit notes, vitals, prescriptions, payments, bill lines, audit | Never conflict — both kept |
| Owned documents | a bill, an encounter | Belongs to the device that created it; others request edits (lease), as Billing app docs/18 §7g |
| Master data | patient details, doctors, services, price list | Field-level last-writer-wins by HLC; both values kept in history |
| Scarce resources | appointment slots, token numbers | Server decides; loser is flagged, never silently dropped (§6) |
| Duplicates | same patient registered on two PCs offline | "Possible duplicate" list → merge screen (phone + name + DOB match) |

A **Sync issues** screen (Reception › Sync, and Super admin health board) lists anything that needs a person.

## 5. Numbers made offline

MRN, bill numbers and token numbers can't wait for the server. Each device has a **node code** (`S1`, `S2`, `M3`…):

- Bill no.: `INV/26-27/S1/0042` — unique without asking anyone.
- MRN: global UUID internally; the printed MRN is `CLN-S1-000123`, or reserved blocks of numbers handed to each device
  while online (block of 200), so printed MRNs stay short. Tenant chooses.
- Tokens: per clinic per day; the hub owns the counter. Without a hub, each device takes its own range (A-1…, B-1…).

## 6. Bookings while offline

- Public booking (link / widget / WhatsApp / API) always books **in the cloud**, so it is the truth for online slots.
- A counter PC offline can still book; the slot is marked "pending". On sync, if the cloud already gave that slot away,
  the clinic sees **Double booked — 10:30 Dr. Anu** with *Move*, *Keep both (overbook)* or *Call patient*.
- Clinics can keep some slots "walk-in / desk only" so the two channels rarely collide.

## 7. Clinic hub and LAN

- One desktop install can be switched to **Hub** (Settings › This PC › Make this the clinic hub). It runs the embedded
  Axum server on the LAN (default port 7420, TLS with a self-signed cert pinned at pairing).
- Other devices find it by **mDNS** (`_clinicflow._tcp`) or a typed IP, pair once with a 6-digit code shown on the hub.
- Device order of preference: **Cloud** → **Hub** (if cloud unreachable) → **Own local copy**. The status bar shows
  which one is in use: `● Online` · `◐ Hub (internet down)` · `○ Offline — 12 changes waiting`.
- Hub ↔ cloud uses the same protocol as device ↔ cloud. Devices synced through the hub don't sync twice.

### 7a. One machine serves the whole clinic (same as the Billing app's offline hub)

Yes — install once on one machine in the clinic and everyone on the same Wi-Fi / network uses it:

| Who | How they connect to the hub |
|---|---|
| Other clinic PCs (Windows / Mac) | Our desktop app, set to *Use the clinic hub* — finds it by itself |
| Tablets and phones (Android / iOS) | Our mobile app, same choice; or just a browser |
| **Any device with a browser, no install** | `http://clinic.local:7420` (or the hub's IP) — the hub serves the same Leptos app as a PWA, can be "added to home screen" |
| Token TV screen | Browser on the TV / mini PC, `…/display` |

- **What the hub can be:** a normal clinic PC with the desktop app (Windows or Mac), **or a small local server**
  (mini PC / Linux box) running the headless `clinicflow-server --hub` as a system service, with no screen needed.
- **Hub database:** PostgreSQL inside the desktop app (or on the local server). The app sets it up; nobody types SQL.
- **Needs:** the hub machine switched on and on the same network; a fixed IP or the `clinic.local` name; the installer
  adds the firewall rule; the hub never sleeps while the app runs. If the hub restarts, the other devices keep working on
  their own copy and catch up when it is back.
- **Internet:** not needed for any of this. With internet, the hub also syncs to the cloud (setup *Cloud + hub*) so
  the owner sees everything from home, WhatsApp and online booking work, and backups go off-site.
- **Printers, barcode scanners, X-ray machine images:** connected to any PC; the hub routes print jobs and receives
  images from the scan room PC (DICOM import later).

## 8. Offline-only tenants

No cloud DB. The hub is the server for everything. Off-PC safety comes from backups (doc 04 §6): Google Drive / S3 /
USB, scheduled, encrypted, and "waiting for internet" when there is none. Later the tenant can connect a cloud DB and
the hub uploads its data (go hybrid).

## 9. What must be designed in from day one (even before sync ships)

UUIDv7 ids, `version`/`updated_at`/`deleted_at` columns, the change log written in the same transaction, node codes in
numbering, no server-only defaults (no `SERIAL` business numbers, no DB triggers that the SQLite side can't mirror).

## 10. What is built (slice 10, 2026-12-23)

- **Connecting a PC.** First run of the desktop app offers *New clinic* or *Connect online*. A clinic
  admin signs in with the online address, account, email and password. The cloud gives the PC a code (`S1`, `S2`…, in
  `sync_nodes`) and a token (only its hash is kept online; the PC keeps it sealed in `sync_state`). The whole company is
  copied to the PC before the first sign-in; staff then sign in on the PC with their usual password.
- **Rounds.** Every 20 s, and on *Sync now*: push the rows this PC changed, pull the rows changed elsewhere, top up
  reserved MRNs. Each round starts 2 minutes back so a slow transaction is never missed; rows already here are skipped.
  Progress is saved after every batch, so a round cut short by the internet carries on where it stopped.
- **Rows are copied whole** (`crates/store/src/sync.rs`). The newer `updated_at` (HLC) wins, ties go to the larger
  device id, so both sides end with the same row. `synced_at` marks when a row arrived, so the cloud passes a late
  change on to other PCs. A PC may only push rows it changed itself. Both sides must have the same migrations, or the
  older one is asked to update.
- **Clashes** (a unique code, number or day's queue made on both sides while apart) are kept in `sync_issues` and listed
  under *Cloud sync › Needs a person*; nothing is dropped.
- **Numbers (D-4).** MRNs come from a block of 200 the cloud reserves for the PC (a new one when fewer than 50 are
  left); the cloud's own MRNs carry on after the block. When a PC runs out offline, MRNs carry its code
  (`ASC-S1-000001`). Visits, bills, prescriptions, receipts and sales made on a PC carry its code
  (`PMN/V/261223/S1/001`) and count on their own. Tokens continue after the last token the queue already has.
- **Cloud sync page** (admins). On a PC: in step or not, last sync, PC code, patient numbers left, *Sync now*, rows that
  need a person. Online: the PCs connected to the account, with *Disconnect* (its token stops working at once).
- **Activity (2026-12-30).** Every round sends the PC's change log lines too, so Settings › Activity online shows who did
  what on a PC. Lines about pay and staff papers stay on the PC.
- **On the clinic network (2026-12-30).** Settings › This PC › Let them use this PC; it answers to `_clinicflow._tcp` and
  other PCs find it from their sign-in screen. Tablets and phones type the address shown there.
- **Not yet:** per-device scopes (§2; a PC gets the whole company), pairing with a code and a certificate on the clinic
  network (§7), WhatsApp messages sent from a
  PC (they are queued on the PC; sending stays online), merging a standalone PC's data into an online account.

**Stock counts (2026-12-24).** The `stock` table is not copied. Each `stock_movements` row that arrives is added to the
count on the receiving side, so a sale at the counter and one online during an outage both come off. When both sold the
same units the count goes below zero and one sync issue asks staff to count the shelf; it closes by itself once the
count is right again.
