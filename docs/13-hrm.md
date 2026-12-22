# 13 — HRM module (staff, attendance, leave, payroll)

Module key `hrm`. Reference: Billing app `docs/32-hrm-payroll.md` (built there) — same decision: **staff and users are
the same people**; a staff member may or may not sign in.

## 1. What it covers
- **Staff profile:** role, department, clinic(s), join date, phone, address, ID, bank, emergency contact, photo.
- **Documents with expiry:** medical council registration, nursing council, lab technician licence, radiation safety
  (AERB) for scan staff, contracts. Reminders 30 days before expiry to the person and clinic admin.
- **Duty roster and shifts:** morning/evening shifts, night duty, weekly off. **A doctor's roster is their booking
  schedule** — one place to edit, booking slots follow it.
- **Attendance:** check in/out on the clinic PC with PIN (works offline), or from the phone app (optional location
  check), or a fingerprint device later. Late / early / overtime worked out.
- **Leave:** request in app or on WhatsApp → approve by clinic admin. **Doctor leave blocks their slots** and lists
  the bookings to move, with *Message all patients*.
- **Payroll:** monthly run — fixed salary, allowances, overtime, deductions (PF, ESI, professional tax, advances),
  leave without pay. **Doctor pay** can be fixed, per consultation, or a share of fees/procedures (e.g. 60 % of
  consultation fee), worked out from Billing. Payslips as PDF and on WhatsApp. Salary paid is posted to Expenses (doc 14).
- **Advances and loans** with monthly recovery.
- **My HR** (every staff member): my attendance, leave balance, payslips, documents.

## 2. Screens
HR dashboard: on duty now, on leave today, late today, documents expiring, payroll status. Staff list → profile.
Roster as a week grid. Payroll run as steps (check attendance → review → approve → pay → payslips), with the fixed
action bar.

## 3. Permissions
`hrm.staff`, `hrm.attendance`, `hrm.leave.approve`, `hrm.payroll`, `hrm.reports`; everyone has `hrm.self`.
