# 15 — Notifications: every hand-over tells the next person

Mock-up: [mockups/notifications.html](mockups/notifications.html) (Doctor / Lab in-charge / Clinic admin, Desktop / Tablet / Phone).

Rule: **when work moves from one person to another, the next person is told at once**, and the item stays in their
list until it is done. Nobody has to keep checking a screen to find out that something is waiting.

## 1. Where a notification shows

| Channel | When | Notes |
|---|---|---|
| **Bell in the app** (count + list) | Always | Top bar on every screen; unread count; tap → opens the exact patient/report/request |
| **Pop-up (toast)** inside the app | When the app is open | 5 s, with one action ("Open report"); urgent ones stay until closed, with a sound |
| **Push** (desktop + Android/iOS, even in background) | If the person allows it | Tauri notification plugin on desktop; FCM / APNs on mobile; tapping opens the item |
| **WhatsApp** | Urgent and chosen items only | Approved templates (doc 11); never patient details in the message, a link + PIN |
| **Token TV / sound** | Queue calls | "Token A-15, Room 2" (doc 06 §6) |

**Works offline:** inside the clinic, notifications travel over the clinic network through the hub (WebSocket), so
the bell and pop-ups work when the internet is down. Push to phones outside the clinic and WhatsApp wait for internet.

## 2. Who is told, when (the clinic flow)

| Event | Told | Priority |
|---|---|---|
| Patient checked in / token given | The doctor (and nurse if vitals are needed) | Normal |
| Reception adds notes for the doctor | The doctor | Normal |
| Nurse finishes vitals → *Send to doctor* | The doctor | Normal; **urgent if a value is critical** (BP ≥ 180/110, SpO₂ < 92, sugar < 70 or > 400 — clinic can change) |
| Doctor orders a lab test | Lab (worklist + bell) | Normal / urgent if marked |
| Doctor orders a scan | Scan room for that machine | Normal / urgent if marked |
| Sample taken / scan done | Lab in-charge to approve / radiologist to report | Normal |
| Scan marked urgent | Radiologist (push + WhatsApp) | Urgent |
| **Lab report approved / radiology report signed** | **The doctor who ordered it** (+ patient on WhatsApp if the clinic allows) | Normal; **urgent if a result is flagged critical** |
| Report waiting longer than the clinic's limit (e.g. 2 h) | Lab in-charge / chief radiologist, then clinic admin | Reminder |
| Doctor writes a prescription | Pharmacy (*Prescriptions waiting*) | Normal |
| Doctor finishes → bill due | Reception / billing | Normal |
| Follow-up date set | Reception (to book) and patient reminder the day before | Normal |
| New online / WhatsApp booking, cancellation, reschedule | Reception; the doctor if it is today | Normal |
| Doctor running late / on leave | Reception (to move bookings); patients told by WhatsApp | Normal |
| Leave request, expense above limit | Clinic admin (approve in app or WhatsApp) | Normal |
| Approved / rejected | The person who asked | Normal |
| Medicine below reorder level, expiring in 30 days | Pharmacist, clinic admin | Daily digest |
| Staff licence expiring (doc 13) | The person + clinic admin | Reminder |
| Backup missed, storage nearly full, PC not synced | Clinic admin; Super admin | Urgent after 48 h |
| Sync conflict needs a person (doc 03 §4) | Reception / clinic admin | Normal |

## 3. Rules that keep it useful (not noisy)

- **Tasks, not just messages.** A notification for work ("Approve L-231") clears by itself when the work is done, on
  every device of everyone who got it. Pure information ("Report ready") clears when opened.
- **Right person only.** Goes to the person assigned (the ordering doctor, the machine's scan room), not to everyone
  with the role. If nobody is assigned, to everyone on duty in that department (HRM roster, doc 13).
- **Not on duty → next on duty.** If the doctor is off, the report goes to the doctor covering, and to the ordering
  doctor's list for later.
- **Escalation.** Urgent and unread after N minutes → in-charge → clinic admin.
- **Group and quiet.** Same kind within 5 minutes are grouped ("3 reports ready"); quiet hours for push/WhatsApp
  per person (urgent still comes).
- **Each person chooses** per kind: bell only / + push / + WhatsApp. Clinic admin sets what cannot be turned off
  (critical results).
- Every notification and its reading is recorded (who saw a critical result and when) — part of the audit log.

## 4. How it is built

```
service writes the event in the same transaction  →  notifications table (recipient, kind, priority, link, task_id, read_at, done_at)
                                                  →  outbox → delivery workers: in-app (WebSocket), push (FCM/APNs/desktop), WhatsApp
```

- One `notify` crate: an event → rule table (who, which channels, priority) → rows. Rules are data, editable per clinic.
- `notifications` is a synced table (doc 03), so a hub delivers in-app notifications offline and the cloud catches up.
- Same permission check as the screen: a person is never told about a patient they cannot open.
