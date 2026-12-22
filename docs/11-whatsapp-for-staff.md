# 11 — WhatsApp for staff (role-based menus)

Mock-up: [mockups/whatsapp-staff.html](mockups/whatsapp-staff.html).

The clinic's WhatsApp number (the same one patients use for booking, doc 05) recognises the sender's number:

- **Registered staff** (number saved on their user, verified once by a code) → that person's role menu.
- **Anyone else** → the patient booking menu.
- A person with two roles (doctor who is also clinic admin) gets *Switch role* in *More*.

## 1. Menus per role

WhatsApp allows up to 3 reply buttons or a list of up to 10 rows per message, so every menu fits that.

| Role | "Hi" shows | Menu | Actions from WhatsApp |
|---|---|---|---|
| **Doctor** | Today: booked, arrived, first time | Today's list · Reports ready · My schedule (tomorrow, week) · More | Patient summary (problem today, vitals, allergies, last visit, medicines); *I'm running late* (messages today's patients); block a slot / mark leave (asks reception to move bookings) |
| **Nurse** | Waiting for vitals | Waiting for vitals · High BP today · More | Enter vitals through a WhatsApp form (Flow): BP, pulse, temp, SpO₂, weight, sugar → goes to the doctor |
| **Receptionist** | Booked, arrived, waiting per doctor | Today per doctor · Book for a patient · More | Book (same steps as patients), check a booking, send a reminder again |
| **Lab** | Take sample, testing, waiting for approval | Waiting for approval · Samples to take · More | In-charge: approve and send a report; see values with flags |
| **Scan room** | Waiting per machine | Worklist · More | Mark patient called / done (images still come from the machine) |
| **Radiologist** | To report, urgent | To report · Today's count · More | Open images through a short-lived safe link; reports are written in the app |
| **Clinic admin** | Patients, collection, no-shows today | Today's summary · Needs attention · Staff on duty · More | Approve leave, approve expense (docs 13, 14) |
| **Pharmacist** | Prescriptions waiting | Waiting · Low stock · Near expiry | — |

**Alerts we send first** (only with approved WhatsApp templates, since a business can only start a chat with a template):
urgent scan to radiologist, report ready to doctor, high lab value to doctor, end-of-day summary to admin, leave/expense
waiting for approval.

## 2. Safety (patient data on WhatsApp)

- Only numbers saved on an **active** staff user get a staff menu. Deactivating a user stops it at once.
- **PIN once a day** (the same 4-digit PIN as the clinic PC) before any patient detail is shown.
- **Least data:** lists show name, age and the reason; full history only when asked, one patient at a time.
- **No report files or images in the chat** — images/report PDFs open through a link that lasts 15 minutes and asks
  for the PIN.
- Every staff request is written to the audit log (who, which patient, when), like a screen view.
- Clinic admin can switch staff WhatsApp off per role (e.g. allow doctors, not reception).
- Each tenant's own WhatsApp number and provider (Meta Cloud API or Quikpair), so data stays with that clinic.

## 3. How it works

```
WhatsApp → webhook (cloud server) → directory: phone → tenant + user + role
        → staff menu engine (crates/notify/whatsapp/staff) → services (same as the app, same permissions)
        → reply: text / buttons / list / Flow form
```

- Uses the same service layer and permission keys as the app (doc 10 §4), so WhatsApp can never do more than the
  person's role allows.
- Needs the cloud (WhatsApp only reaches the internet). For an **offline-only** clinic, staff WhatsApp works only if
  the hub has internet and the tenant connects a WhatsApp number; otherwise it is off.
- Sessions: a 24-hour window opens when the staff member writes; menus reply inside it at no template cost.
