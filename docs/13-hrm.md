# 13 — Staff module (HRM): attendance, leave, salary

Module key `hrm`. In the menu: **Staff**. Reference: Billing app `docs/32-hrm-payroll.md` (built there). Same first
decision: **staff and users are the same people**; a staff member may or may not sign in.

## 0. What exists today (checked in the code, 2026-12-26)

| Need | Today |
|---|---|
| Staff list, roles, clinics each person works in | Yes (`users`, `user_roles`, `user_clinics`) |
| Doctors' share of fees and paying it out | Yes (`practitioner_fee_rules`, `practitioner_earnings`, `payouts`) |
| Doctors' weekly sessions, leave, clinic closed days | Yes (`practitioner_schedules`, `schedule_exceptions`, `clinic_closures`) |
| Petty cash from an open drawer | Yes (`expenses`), nothing wider (doc 14) |
| Attendance, geofence, shifts, staff leave | Built 2026-12-26 to 2026-12-29 (§9) |
| Salary, advances, payslips | Built 2026-12-29 (§9) |
| `hrm` and `expenses` in super admin's module list | The switch is there, but nothing is behind it |

## 1. Attendance

**Words.** Staff see **Check in** and **Check out**. This is separate from signing in to ClinicFlow: signing out of the
app, a lost session or a dead phone never checks anybody out. Signing out while checked in asks "Check out too?".

### 1.1 The clinic's place (geofence)

Settings › Clinics › *clinic* › **Attendance place**:

- **Latitude, longitude, radius in metres** (default 100, allowed 50 to 1,000) and **Attendance on / off**.
- Three ways to fill it: *Use my current location* (standing in the clinic), paste "11.25880, 75.78040", or type both.
- **Test here** says "You are 23 m from the centre, inside". A link opens the point in Google Maps.
- Each clinic has its own. Attendance cannot be turned on without a place. Changes show in Settings › Activity.

### 1.2 Checking in and out

One large button on Today and in **My attendance**.

1. The app asks the phone for a fresh position (high accuracy, at most 60 s old) and sends latitude, longitude, accuracy.
2. **The server decides**, never the app: it works out the distance and uses the server's clock.
3. The person must work in that clinic (`user_clinics`). With several clinics, the one they stand in is used; the
   nearest wins if two overlap.
4. Accepted when distance ≤ radius **and** accuracy is 100 m or better.

| Case | What the person sees |
|---|---|
| Outside | "You are 340 m from Al Shifa Clinic. Check in when you are inside." |
| Weak signal | "Your location is not exact enough. Go near a window and try again." |
| Location blocked | How to allow it on this phone |
| Already checked in | The check-in time and **Check out** |
| Cannot check out (already left, no signal) | **Ask for a correction**: time and reason, to the manager |

- Check out needs the same place check as check in.
- Several check-ins a day are normal (morning and evening sessions).
- One open check-in per person, over all clinics.
- Refused tries are kept (time, distance, reason), so a manager can settle a dispute.

### 1.3 Staff without a phone, and clinic PCs

A PC has no GPS; its browser guesses from Wi-Fi and can be far out. So the geofence is for phones. For cleaners and
others without a phone, an admin can pair one PC or tablet at the desk as an **attendance screen** (the pairing TVs and
kiosks already use): pick your name, type your PIN. It counts as inside because it stays in the clinic. A clinic has it
only once a screen is paired. Built 2026-12-30: Settings › Devices › Add attendance screen; the PIN is given in Staff ›
Shifts › the person. Five wrong PINs and it waits 10 minutes.

### 1.4 Forgotten check-out (force checkout)

| When | What happens |
|---|---|
| Shift end + 15 min | Notification: "Still at work?" with **Check out** and **Still working** |
| **Still working** (inside the place) | Moves the limit 2 hours on; time after the shift waits for approval as overtime |
| Shift end + 2 h (setting) | **Checked out by the system** |
| No shift set | The same, 12 h after check in (setting) |
| Manager presses **Check out now** | Closed at once, with a reason |

- The check-out time written is the **shift end**, not the time the job ran, so nobody earns hours for forgetting.
  Without a shift the end is left empty and the day counts 0 hours until a manager fills it in.
- The day is marked **Auto** and goes to **To review**. The person is told and can ask for a correction.
- A manager approves or changes the time, with a reason. The first record is never erased.
- **Payroll cannot be approved while a day in it is still to review.** No automatic fine: the monthly sheet shows how
  often each person forgot, and the manager decides.
- Shifts past midnight belong to the day they started.

### 1.5 Shifts and what a day becomes

- **Shift:** name, start, end, break, late after N minutes (default 10), half day under N hours. More than one part a
  day is allowed (09:00–13:00 and 16:00–20:00).
- **Roster:** a week grid of person × day; copy last week; weekly off. Doctors' booking sessions are not in the grid; they
  stay where they are today.
- Day status: Present, Late, Half day, Absent, Leave, Weekly off, Holiday, To review. Holidays are a list per clinic;
  a day the clinic is closed counts as closed by itself, also for pay.
- Late, early and overtime minutes are worked out. Overtime counts only when approved.

### 1.6 How far the geofence can be trusted

- A changed phone can send a false position, and neither a browser nor the Android app's web view can tell us so.
  Refusing positions the phone marks as mock needs a small Kotlin addition (not built).
- Signals for the manager: a phone they have not used before, two people on one phone. Shown, not blocked.
- A selfie at check in could be added later. Fingerprint devices later too.

### 1.7 Privacy

Location is read **only when the button is pressed**, never in the background. The screen says so beside the button.
Managers see the distance ("23 m, inside"), not a trail. Exact points are blanked after 90 days; distance stays.

## 2. Leave

- Types with days a year: Casual, Sick, Earned, Without pay (editable). Balance per person and year.
- Ask in the app → a manager approves → the roster and attendance fill by themselves.
- Approving a doctor's full-day leave writes the existing `schedule_exceptions`, so booking stops, and says how many
  bookings to move. For half a day nobody says which half, so booking goes on and the desk is told the number.

## 3. Staff record

Designation, department, join and leave dates, address, emergency contact, ID, bank details (sealed, shown masked),
documents with expiry and a reminder 30 days before (medical and nursing council, lab licence, AERB, contract).
**Staff who never sign in** can be added with *Can sign in* off; they do not use up the plan's staff limit. Built
2026-12-30: Settings › Staff › Can sign in; role Support staff.

## 4. Salary

- **Pay set-up:** monthly, daily or hourly; allowances; fixed deductions. Each change has a start date, so a raise
  never changes an old month.
- **Monthly run:** 1 Check attendance (nothing left to review) → 2 Work out → 3 Review, changes need a note →
  4 Approve (locks attendance for that month) → 5 Pay → 6 Payslips (PDF).
- Worked out: salary − days without pay + approved overtime + allowances − deductions − advance recovery. Whole paise,
  one rounding rule, tested in `crates/domain`.
- **Advances:** money out on the day it is given; recovered by an amount a month. It is not an expense twice.
- **Doctors' fee share stays in Payouts.** A run shows "₹ X waiting in Payouts" beside the doctor and never adds it.
- **PF, ESI, professional tax:** a fixed amount a month per person, as the clinic's accountant worked it out. Rules with
  rates and limits are step 5, not built. We do not file returns.
- **In the books:** each Pay writes one expense per clinic and account ("Salaries, December 2026, 8 people"), so
  profit is right and nobody reads a colleague's salary in the expenses list.
- Cancelling a paid run reverses its expense; the paid amount stays as an advance.

## 5. Screens

| Who | Screens |
|---|---|
| Everyone | **My attendance**: the button, this month, leave, corrections, payslips |
| Manager | **Staff › Today**: in now, late, not come, on leave, to review. **Month**: person × day, Excel. **Roster**, **Leave** |
| Owner, accountant | **Staff › Salary**: runs, advances, payslips |
| Admin | Settings › Clinics › Attendance place; Settings › Staff rules (shifts, late, force checkout, leave types, holidays) |

## 6. Permissions

| Key | Lets | By default |
|---|---|---|
| (none, own record only) | Own attendance, leave, payslips | Everyone, while the module is on |
| `hrm.attendance` | See and correct attendance, roster | Company and clinic admin |
| `hrm.leave` | Approve leave | Company and clinic admin |
| `hrm.staff` | Staff records and documents | Company and clinic admin |
| `hrm.payroll` | Salaries, runs, advances | **Company admin and accountant only** (H-3) |

Clinic admins are allowed everything in `Role::can` today, so `hrm.payroll` has to be taken out for them there. Nobody
approves their own correction, overtime or leave, except a company admin. AI assistants and data export get no salary
or location data.

## 7. Data

New tables, by the usual rules (UUIDv7, sync columns, paise, no triggers):

```
clinics               + geo_lat_e7, geo_lng_e7, geo_radius_m, attendance_on, attendance_since   (degrees × 10^7)
organization_settings attendance.rules: late, half day, ask, close, no shift, doctors (all clinics alike)
users                 + can_sign_in
staff_profiles, staff_documents
shifts, staff_shifts (who has which shift from which day, weekly off, checks in or not)      — step 1
roster_entries, holidays                                                                    — step 3
attendance_punches    user, clinic, day, kind in|out|stay|ask, at, source phone|screen|system|manager, distance_m, accuracy_m,
                      lat_e7, lng_e7, device, pairs_with, reason, by      — only added to, never changed
                      (one exception: the exact point is blanked after 90 days)
attendance_refusals   user, clinic, at, distance_m, accuracy_m, why
attendance_requests   correction or overtime: asked time, reason, status, decided_by
leave_types, leave_requests (what is left is worked out from the requests)
staff_pay, staff_advances, payroll_runs, payroll_lines
```

- **The day is worked out from the punches**, the way stock is from its movements. Two rules matter for clinic PCs:
  a real check-out always beats a system one, even if it arrives later by sync; and a manager's correction beats both.
  Plain "newest change wins" would let a system check-out wipe a real one made while the PC was offline.
- One open check-in is enforced in the service. Two made during an outage show under To review, not as a sync error.
- **Force checkout** is a sweep in the existing worker (`WhatsApp::tick`, every few minutes per company with `hrm`),
  only where `is_node` is false. Running it twice changes nothing.
- **Staff records and salary tables are not copied to clinic PCs**, and the change log names the row but never the amount.
  A connected PC says to open Salary online; a PC-only clinic keeps its own.
- Clinic time is IST in the code today (`day_of`), and this follows it. Outside India needs `clinics.timezone` first.

## 8. Phones

- Web address: browsers give location only over https, so clinic.quikpair.com works, on iPhone too. A clinic PC opened
  over Wi-Fi at `http://192.168…` cannot; use the web address or the attendance screen there.
- Android app: no plugin is needed. The web view asks for the phone's permission by itself once the manifest declares it
  (`android/prepare.sh`). It needs a new release. There is no iOS app build yet.
- Phones keep no data, so a check in needs internet. It is never saved on the phone for later: the time and place
  could not be trusted.

## 9. Build order

Mock-ups are agreed before each step. Each step can go live alone.

| Step | What | Done when |
|---|---|---|
| **1. Attendance** (built 2026-12-26, phones not tried yet) | Attendance place per clinic, Check in / out, force checkout, corrections, shifts, Staff › Today and Month, Excel, Android location | Outside is refused, inside works, on a real Android phone and iPhone; a forgotten check-out closes by itself and shows To review |
| **2. Expenses** (built 2026-12-29) | Doc 14: every clinic expense, bill photo, monthly bills, profit | December's profit agrees with the accounts by hand |
| **3. Leave and roster** (built 2026-12-29; the attendance screen with PIN and staff who never sign in on 2026-12-30) | Leave, holidays, week grid, attendance screen with PIN, staff who never sign in | A doctor's approved leave stops booking |
| **4. Salary** (built 2026-12-29, no real month tried yet) | Pay set-up, advances, monthly run, payslips, salaries into Expenses | One real month agrees with the clinic's own sheet |
| **5. Extras** | PF / ESI / tax rules, payslip on WhatsApp (needs a Meta template) | Checked by an accountant |

**Tests that must exist:** just inside and just outside the radius; weak accuracy; another clinic's staff; night shift;
two sessions a day; force checkout run twice; real check-out arriving after a system one; month locked after payroll;
pay for joiners, leavers and unpaid days; module off refuses every route.

## 10. Open questions (recommendation first)

| # | Question | Recommendation |
|---|---|---|
| H-1 | Staff without a phone | Allow one paired attendance screen per clinic, with a PIN |
| H-2 | Hours on a forgotten check-out | Up to the shift end, after a manager's review |
| H-3 | Who sees salaries | Company admin and accountant; the owner can add clinic admins |
| H-4 | Do doctors check in too | Off for doctors, can be turned on per person |
