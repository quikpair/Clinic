# 10 — Staff roles: sign-in and each person's own dashboard

Mock-up: [mockups/roles.html](mockups/roles.html). Pick a person at the top (or tap a name on the sign-in screen),
then Desktop / Tablet / Phone.

## 1. Rules for every role screen

- **One sign-in screen for everyone.** The account decides the role, so each person lands on **their own dashboard**
  with **their own sidebar and menus**. Nobody sees screens they don't use (a nurse never sees Billing).
- **Same shape everywhere**, so staff who change desks feel at home:
  greeting → a few **count tiles** (what's waiting) → **list on the left** → the selected person's **work in the
  middle** → helpful facts on the right.
- **One clear green button** finishes the job ("Save and send to Dr. Anu", "Approve and send report", "Sign and send").
  The next person in the chain sees the work at once.
- Plain words, big touch targets, red only for something that needs care (high BP, allergy, urgent).
- Desktop: three columns. Tablet: list + work, facts under the work. Phone: list, tap → work full screen, *Back to list*.
- Modules switch screens off too: a Booking-only clinic has only Reception and Clinic admin.

## 2. Signing in

- **Tap your name + 4-digit PIN** on shared clinic PCs and tablets (fast switch between staff; auto-lock after idle).
- **Phone or email + password** on personal devices and the first time on a PC.
- Works offline on a PC that has signed in before (doc 03).
- "Switch user" is always in the sidebar and in the avatar button.

## 3. The roles

| Role | Dashboard shows | Main job on the screen | Finish button sends to |
|---|---|---|---|
| **Receptionist** | Booked, arrived, waiting, with doctor, no-show | Check in and give token, book, reschedule, bill; *Now calling* | Queue → nurse / doctor |
| **Nurse** | Waiting for vitals, done today, high BP today | Vitals with automatic flags (BP, sugar, SpO₂, BMI), note for doctor | Doctor's list |
| **Doctor** | Waiting, seen, reports to see | Problem, diagnosis, medicines from sets (1-0-1), tests, come-back date | Pharmacy / lab / scan room / reception (bill), patient on WhatsApp |
| **Lab** | Take sample, testing, check and send, sent | Scan sample barcode, enter results with normal ranges and High/Low flags | Doctor + patient (WhatsApp) |
| **Scan room** (technician) | Waiting, scanning, done — per machine (X-ray, ultrasound) | Call, safety checklist, take images (from the machine or upload) | Radiologist |
| **Radiologist** | To report, urgent, reported, average time — across clinics | Image viewer (zoom, brightness, measure, compare old), report from a template | Doctor + patient |
| **Clinic admin** (owner/manager) | Patients, collection, online share, no-shows | Doctors today, needs-attention list, booking sources, staff on duty, plan | — |
| Pharmacist, Billing | When those modules are on (later mock-ups) | | |

**In-charge roles.** Each department can have an in-charge (Lab in-charge, Chief radiologist, Head nurse) — the same
screen plus approval rights (e.g. only the lab in-charge can approve reports, or approve after a junior enters them)
and that department's settings (tests and ranges, report templates, machines). Clinic admin manages staff and roles
for the whole clinic; Super admin manages tenants and modules (doc 02).

## 4. Permissions behind the screens (doc 02 §5)

| Role | Key permissions |
|---|---|
| Receptionist | `booking.*`, `reception.checkin`, `reception.token`, `patients.create/edit`, `billing.create` |
| Nurse | `emr.vitals.write`, `patients.read` |
| Doctor | `emr.consult.write`, `emr.prescribe`, `orders.create`, `reports.read` |
| Lab | `lab.sample`, `lab.result.write`; in-charge adds `lab.result.approve`, `lab.settings` |
| Scan room | `radiology.worklist`, `radiology.images.upload` |
| Radiologist | `radiology.report.write`, `radiology.report.sign` (can be across clinics of the tenant) |
| Clinic admin | `staff.*`, `settings.*`, `reports.*`, all read |

## 5. Next mock-ups

Pharmacy counter, billing counter, patient portal (phone), token TV screen, consultation print-out (prescription).

Patient page for doctor, reception, nurse and lab: one tabs layout, see [mockups/patient.html](mockups/patient.html) and doc 06 §2b.
