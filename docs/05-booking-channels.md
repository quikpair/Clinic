# 05 — Booking: one engine, many front doors

A tenant with only the **Booking** module still gets every channel. All channels call the same **slot engine**
(`crates/booking`) in the cloud, so they never disagree.

## 1. Slot engine

- Doctor schedules: weekly pattern per clinic, breaks, leave, special days, slot length, max per slot, online/desk quota.
- Slot **holds**: choosing a slot holds it for 5 minutes (prevents two people grabbing it); confirm turns it into an appointment.
- Rules: book from / until (e.g. 30 days ahead, until 2 h before), cancellation window, deposit required (optional).
- Plan capacity (appointments per month, from current ClinicFlow spec §22–24) enforced here.
- Waitlist: when a slot frees, offer it to the waitlist by WhatsApp ("Reply 1 to take 4:30 PM").

## 2. Channels

| Channel | What the clinic gets | Notes |
|---|---|---|
| **Booking link** | `book.clinicflow.app/<clinic-slug>` (or custom domain) — mobile-first page, clinic logo/colours | QR code poster to print; Instagram / Google profile link |
| **Embeddable widget** | `<script src=".../widget.js" data-clinic="slug"></script>` → button + popup, or inline iframe | For clinics with their own website; < 40 KB |
| **WhatsApp** | Bot on the clinic's number (Meta Cloud API or Quikpair): pick doctor → date → slot → confirm; also WhatsApp Flows form | Reminders, reschedule, cancel by reply |
| **Public Booking API** | REST + OpenAPI docs, API keys per tenant, webhooks (`appointment.created/cancelled`) | For agencies building custom sites/apps |
| **Desk** | Reception calendar in the app (works offline, doc 03 §6) | |
| **Phone/AI receptionist** (later) | Voice agent that books through the API | Matches the "AI receptionist" ad idea |

## 3. Public Booking API (sketch)

```
GET  /v1/clinics/{slug}                         clinic, doctors, services
GET  /v1/clinics/{slug}/slots?doctor=&date=     free slots
POST /v1/holds                {slot}            → hold_id (5 min)
POST /v1/appointments         {hold_id, patient{name, phone}, notes}   → appointment + manage link
POST /v1/appointments/{id}/cancel
Webhooks: appointment.created | rescheduled | cancelled | checked_in
Auth: Bearer API key (scoped: read / book), rate limited per key; OTP on phone optional
```

## 4. Patient side

- Confirmation on WhatsApp/SMS with a **manage link** (reschedule/cancel, add to calendar).
- Reminders: day before + 2 h before (configurable). Follow-up reminders created by the doctor ("review after 7 days").
- Patient portal (module) adds history, reports, bills.

## 5. Booking-only clinic flow

Super admin creates tenant → modules: Booking (+ WhatsApp) → adds doctors and schedules → shares the link/QR and widget
code → reception sees bookings in the desktop or mobile app, marks arrived / no-show. No EMR, no billing screens shown.
