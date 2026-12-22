# 06 — UI: a real desktop app, simple for staff

Mock-up: [mockups/desktop.html](mockups/desktop.html) (open in a browser; switch between the reception window and
Super admin; click the status bar to see the offline state; *Call next* moves the queue).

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

## 2. Design system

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

Mock-ups first (HTML in `docs/mockups/`), agreed, then code — as in the Billing app. Next mock-ups to make:
consultation screen, new bill, booking settings (link/widget/WhatsApp), mobile Today, Super admin new-tenant wizard.
