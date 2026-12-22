# 06 — UI: a real desktop app, simple for staff

Mock-up: [mockups/desktop.html](mockups/desktop.html) (open in a browser; switch between the clinic app and Super
admin, and between Desktop, Tablet and Phone; click the status bar to see the offline state; *Call next* moves the queue).

## 1. What makes it feel like a desktop app (not a website)

| Desktop habit | How we do it |
|---|---|
| Native window and **menu bar** | Tauri native menus (File, Edit, View, Patients, Booking, Queue, Billing, Window, Help), shortcuts shown in menus |
| **Document tabs** | Open several patients / bills / schedules as tabs, like a browser or IDE; Ctrl+W close, Ctrl+Tab switch, restore on restart |
| **Panes** | Three-pane screens (list · work area · inspector), resizable splitters, sizes remembered |
| **Status bar** | Always visible: online / hub / offline + waiting changes, clinic, printer, signed-in user |
| **Keyboard first** | F2 new walk-in, F3 book, F6 bill, F9 call next, Ctrl+K command palette, Ctrl+F find, Esc closes; every list works with arrows + Enter |
| **Command palette** | Ctrl+K: search patients by name/phone/MRN, jump to any screen, run actions ("Bill Fathima") |
| **Dense but calm** | 14 px base, 32 px rows, no card-everything; tables with resizable, sortable columns |
| **Instant** | Reads from the local DB → no page loads, no spinners |
| **Multi-window** | Pop a tab out to a second monitor (doctor's screen, queue board) |
| **Right-click menus** | On rows, calendar slots, tabs |
| **Silent printing** | Token slips, bills, prescriptions go straight to the chosen printer |

## 2a. One app, three layouts

The layout follows the **width the app has** (CSS container queries), not the device name — so a small desktop window
gets the tablet layout and a big tablet in landscape can get the desktop layout. The mock-up's *Screen* buttons show all three.

| | Desktop (≥ 1100 px) | Tablet (700–1099 px) | Phone (< 700 px) |
|---|---|---|---|
| Top | Title bar + menu bar | App bar: clinic name, sync chip, search, + | App bar: clinic name, sync chip, search |
| Navigation | Left rail | Left rail (bigger touch targets) | Bottom tabs |
| Document tabs | Yes | No | No |
| Today screen | Queue · schedule · patient (3 panes) | Queue · schedule; patient slides in from the right | Queue **or** schedule (switch at top); patient opens full screen |
| Schedule | All doctors side by side | Doctors side by side, scroll sideways | Same, narrower columns |
| Status bar | Yes | Sync state in the app bar chip | Sync state in the app bar chip |
| Shortcuts shown | Yes (F2, F9, Ctrl+K) | No | No |
| Super admin | Tenant list + detail | Narrow list + detail in one column | List **or** detail, with "All tenants" back link |

**Super admin is a different app**, with its own navigation: Overview, Tenants, Plans, Devices, Storage, Backups,
Health, Settings. It never shows clinic screens (Doctor, Billing, Patients). Its colour is a deep violet rail so
nobody mistakes it for a clinic's app.

## 2b. Patient page: steps, fixed action bar, history sheet

Mock-up: [mockups/patient.html](mockups/patient.html) (Doctor / Receptionist, Desktop / Tablet / Phone).

- **New patient** button on the patients list and in the top bar. Phone number first; people already using that phone
  are shown so nobody is registered twice; then name, age, sex → *Save and add to queue*.
- Opening a patient: on tablet and phone the patient's name stays in the top bar (tap it to jump to **General**), and
  a row of **tabs** sits right under it, scrolling sideways. The rest of the screen is the open tab. Desktop keeps the
  patient column on the left with the same tabs as a list.
  - Doctor tabs: General → Problem → Check (BP, sugar…) → Diagnosis → Medicines → Tests → Finish.
  - Nurse tabs: General → Vitals → Note → Send to the doctor.
  - Lab tabs: General (tests ordered, fasting, note from the doctor) → Sample (label, tube, taken / not fasting) →
    Results (high/low marked by themselves) → Check and send (in-charge approves; technicians send for approval).
  - Pharmacy tabs: General (prescription, who wrote it, last bought here) → Medicines (quantity from dose × days,
    batch that expires first, change batch; a medicine the doctor wrote as typed is matched to a stocked one or marked
    Not giving) → Bill (MRP with GST included, discount, Cash / UPI / Card / patient's account, print and WhatsApp).
  - Scan room tabs: General (scan ordered, urgent, doctor's question, safety) → Prepare (tick list, machine) → Images
    (arrive from the machine; retake) → Send to the radiologist (who, how soon).
  - Radiologist tabs: General (doctor's question, earlier scans) → Images (zoom, brightness, measure, compare old) →
    Report (template, what I see, conclusion) → Sign and send (tell the doctor now for an important finding).
  - Clinic admin opens a patient's record, not a visit: General (details, possible duplicate with Compare / Merge /
    Not the same, money paid and due) → Visits → Bills (payment link, refund with a reason, statement) → Who opened
    (every view and change, unusual ones marked, export for audit). Last button: Save changes.
  - Receptionist tabs: General → Problem → Check → Send to the doctor. What reception writes shows on the doctor's
    General tab as "From reception" before the patient walks in.
  - **General** = everything basic on one page: phone and address, flags (diabetic, allergies), today's BP/sugar/pulse/
    weight, medicines taken now, last visit, reports.
- **Medicines:** one search box. Typing shows matches from the medicine list with *In pharmacy / Not in stock*;
  suggestions come from the diagnosis picked (e.g. Hypertension → Telmisartan, Amlodipine) plus *Same as last visit*.
  **Any medicine can be typed freely** — if it is not in the list it is added as written, marked "Written as typed",
  and prints exactly like that (pharmacy sees it as not linked to stock).
- **Reception's Today's patients** has a doctor filter at the top (All doctors, Dr. Anu, Dr. Hari… with counts), and
  every card shows the doctor's name under the patient's name.
- **Fixed action bar** at the bottom, always visible: *Back* · *History* · *Save* · **Next: (step name)**; on the last
  step it turns green (*Finish and print*, *Send to Dr. Anu*). Nobody hunts for a button.
- **History:** a column on the right on desktop; on tablet and phone the *History* button opens a **bottom sheet**
  (BP/sugar/weight trend, past visits that open on tap, reports, medicines taken now). Close by tapping outside.
- Medicines as cards with Morning / Noon / Night and After food buttons and a days counter — no typing "1-0-1".
- Notification bell: [mockups/notifications.html](mockups/notifications.html) (doc 15).

## 2b-2. Billing counters (pharmacy and reception)

Both counters share one layout, taken from the Billing app's counter: a top bar with a sidebar button and count (F6),
one search box (F3), drawer status and bills kept for later; a sidebar of who is waiting (a drawer on tablet and
phone); bill lines in the middle; money and **Keep for later (F8)** / **Pay (F9)** on the right (bottom on tablet and
phone); the same collect-payment sheet. Tablet adds tiles on the right for fast tapping.

- The screens as built (sign-in, Today and Check in, both counters, WhatsApp), drawn with the app's own stylesheet
  `crates/ui-kit/style.css`: [mockups/staff-app.html](mockups/staff-app.html). Serve the repo folder and open it; the
  buttons switch screen and width.
- Pharmacy: [mockups/pharmacy-counter.html](mockups/pharmacy-counter.html). Sidebar = doctors' prescriptions.
- Reception: [mockups/reception-billing.html](mockups/reception-billing.html). Sidebar = patients ready to bill,
  with a doctor filter: doctor finished, tests or scans to pay before they start, bookings to pay before check-in.
  Lines carry the doctor (for the doctor's share). Bill to patient, insurance or company (credit account). Earlier
  dues can be collected on the same payment. Paying tells the lab, scan room or check-in at once.

## 2c. Rules every screen must pass (from the design check, 2026-12-22)

- Visible focus ring on every control, including inputs inside styled boxes (use `:focus-within` on the box; never
  `outline:0` without a replacement).
- Touch targets at least 44 × 44 px on tablet and phone (dose buttons, − / + counters, close buttons).
- Every input has a real label (`<label for>`), number fields open the number keyboard (`inputmode`).
- Icon-only buttons have a name (`aria-label`). Dialogs are `aria-modal` and keep focus inside.
- Lists that open a record are buttons or links, reachable with Tab and Enter (not clickable `<li>`).
- Status uses colour **and** words (High, Normal, Urgent); text contrast at least 4.5 : 1.
- Motion only to show what changed (sheet opens, step moves); none when the system asks for reduced motion.
- Bell with count in the top bar on every screen (doc 15).

## 2. Design system

- **Built with:** Leptos components from `crates/ui-kit`, plain CSS tokens.
- **Type:** Atkinson Hyperlegible (made for low-vision legibility — good for busy staff and older doctors) and its Mono
  for token numbers, times and money.
- **Colour:** porcelain `#F4F6F5` base, white panels, ink `#1B2430` (rail, "now calling"), kingfisher blue `#1767A8`
  for actions, haldi `#E3A21A` for waiting/tokens, green `#2E7D57` done, red `#B93D2A` no-show/allergy. Dark theme later.
- **One loud element per screen.** On reception it is the *Now calling* token; everything else is quiet.
- **Words staff use:** Book, Check in, Call next, Bill, Pay, Done, No-show. Never "encounter", "entity", "tenant" in the clinic app.
- Status always in colour **and** text (colour-blind safe). Visible focus ring. Respects reduced motion.
- Components (headless, styled by us): button, input, select/combobox with quick-create, date/time picker, data grid
  (virtualised), scheduler (day/week/resource columns), tabs, splitter, dialog, toast, command palette, menu, pill, toggle.

## 3. Screens (clinic app)

| Area | Screens |
|---|---|
| **Today** (home) | Queue + day schedule + patient inspector (mock-up). Per role: reception sees queue; doctor sees own list |
| **Booking** | Calendar (day/week/resource), list, doctor schedules & leave, booking link/widget/QR settings, waitlist |
| **Patients** | Search, register (duplicate check), profile with timeline (visits, bills, files), merge duplicates |
| **Doctor** | My queue, consultation (vitals, complaints, diagnosis, prescription with templates, orders, follow-up), history |
| **Billing** | New bill (services, packages, discounts), payments (cash/UPI/card), refunds, day close, dues |
| **Pharmacy / Lab / Radiology** | When their modules are on (from today's ClinicFlow spec) |
| **Reports** | Daily collection, appointments by source, no-show rate, doctor workload |
| **Settings** | Clinic, users & roles, services & prices, print templates, storage, backups, this PC (hub, printers), sync issues |

## 4. Mobile app (same UI code, phone layout)

- Bottom tabs: **Today**, **Book**, **Patients**, **More**. One column, big touch targets, swipe actions on rows.
- Doctor focus: my queue, start consultation, dictate notes (voice-to-text), prescription from templates, sign.
- Owner focus: today's numbers, bookings, collection, alerts (backup missed, storage full).
- Push notifications (new booking, patient arrived), biometric unlock, works offline on its scoped copy.
- Tablet: two-pane layout (list + detail) — good for doctor's desk and reception.

## 5. PWA

Same app in the browser for staff without the installer, and for the **patient portal**. Install prompt, push
notifications, read cache, small offline queue (doc 03 §2).

## 6. Other surfaces

- **Token TV display:** full-screen, large tokens per room, voice call ("Token A-15, Room 2") in English/Malayalam audio
  clips, runs in a browser, Android TV or a Tauri kiosk build.
- **Kiosk check-in:** tablet at the door; scan booking QR or enter phone → token printed.
- **Booking page/widget:** separate tiny bundle with the clinic's logo and colour.

## 7. Process

Mock-ups first (HTML in `docs/mockups/`, each with desktop, tablet and phone), agreed, then code in Leptos — as in the Billing app. Next mock-ups to make:
consultation screen, new bill, booking settings (link/widget/WhatsApp), mobile Today, Super admin new-tenant wizard.
