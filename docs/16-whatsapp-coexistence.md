# 16 — WhatsApp: Embedded Signup and coexistence (Rust)

Same behaviour as today's ClinicFlow (`Clinic-Backend/docs/whatsapp.md`, `Onboarding.php`, `Coexistence.php`,
`CoexistenceSyncHandler.php`, `MetaCloudClient.php`), rebuilt in Rust. We are a Meta **Tech Provider**: one Meta app
(**QuikPair ClinicFlow**), one webhook URL for every tenant. Each clinic connects its own WhatsApp Business Account.

## 1. Where the code lives

| Part | Crate / file |
|---|---|
| Webhook signature check, payload parsing, coexistence rules (no I/O) | `crates/domain/src/whatsapp.rs` |
| Tables (accounts, numbers, conversations, messages, inbox, outbox) | `crates/store/migrations/0003_whatsapp.sql` |
| Meta Graph client (`MetaClient`) and the test double (`FakeClient`) | `crates/notify/src/meta.rs` |
| Onboarding, coexistence handling, sending, outbox worker | `crates/notify/src/whatsapp.rs` |
| HTTP routes: setup, numbers, inbox, webhooks | `crates/api/src/routes/whatsapp.rs` |
| Settings → WhatsApp screen with the Embedded Signup popup | `apps/clinic-ui/src/pages/whatsapp.rs` |

## 2. Connecting a number

Settings → WhatsApp → **Connect WhatsApp**. Two buttons:

- **Keep using the WhatsApp Business app (recommended)** — coexistence. Opens Embedded Signup with
  `featureType: "whatsapp_business_app_onboarding"`. The clinic scans a QR in the app. Meta's popup ends with
  `FINISH_WHATSAPP_BUSINESS_APP_ONBOARDING` and gives only the business account id.
- **New number (API only)** — normal Embedded Signup; the number is registered with a two-step PIN.

The browser posts `{code, waba_id, phone_number_id?, business_id?, pin?, coexistence}` to
`POST /api/whatsapp/onboarding/complete`. The server then:

1. checks the plan allows another number (`whatsapp_numbers` limit);
2. exchanges the code for the business token (`GET /oauth/access_token`) — stored **sealed**, never returned or logged;
3. finds the number when the popup did not say (for coexistence, the only number with `is_on_biz_app`);
4. refuses a number or account already connected to another tenant (409);
5. subscribes our app to the account's webhooks (`POST /{waba}/subscribed_apps`, with `override_callback_uri` only
   if `WHATSAPP_WEBHOOK_OVERRIDE_URL` is set);
6. **coexistence: does not register** the number (the phone app owns it); otherwise registers with the PIN;
7. reads display number, verified name and quality rating;
8. saves account + number, writes the change log, maps the number to the clinic when the tenant has only one, and
   for coexistence queues two outbox jobs: contacts (`smb_app_state_sync`) and chat history (`history`);
9. adds the number to the control-plane directory so webhooks find the tenant.

The outbox worker sends `POST /{phone_number_id}/smb_app_data {sync_type}` once each. Meta accepts these only within
**24 hours** of signup; later or refused requests are saved in `sync_error` and shown on the number card.

## 3. Webhooks

- `GET /webhooks/whatsapp` — returns `hub.challenge` when `hub.verify_token` matches `WHATSAPP_VERIFY_TOKEN`.
- `POST /webhooks/whatsapp` — `X-Hub-Signature-256` must equal HMAC-SHA256(raw body, `WHATSAPP_APP_SECRET`),
  compared in constant time; otherwise 401. Each item is stored in the tenant's `webhook_inbox` with a unique external
  id (wamid, wamid+status, or a hash of a history/contacts chunk), so Meta's retries are dropped. Then 200 at once;
  processing happens in the worker.

Subscribe the app to `messages`, `smb_message_echoes`, `history`, `smb_app_state_sync`.

| Webhook | What we do |
|---|---|
| `messages` | Store inbound; bot or staff inbox, as today |
| `statuses` | Update the sent message (sent → delivered → read / failed) |
| `smb_message_echoes` (staff typed in the phone app) | Store as outbound, `source = business_app` ("From the phone"); close any open bot flow; bot stays quiet in that chat for `WHATSAPP_COEXISTENCE_PAUSE_HOURS` (default 4). Typing `#bot` in the app hands the chat back |
| `history` (old chats at signup) | Store at their original time, `source = history`; no bot, no notifications; new chats start `closed`; `history_synced_at` set at progress 100 |
| `smb_app_state_sync` (phone contacts) | Fill `contact_name` on chats with no name; never creates chats or patients |

## 4. Sending

All sends go through the outbox in the same transaction as the business change (booking, bill, report). Free text
only within 24 hours of the patient's last message; otherwise an approved template (409 otherwise). Rate: 20/s per
number. Bot scope per number: `all`, `booking`, `off`.

## 5. Settings (server environment)

`WHATSAPP_DRIVER` (`meta` | `fake`), `WHATSAPP_GRAPH_URL`, `WHATSAPP_GRAPH_VERSION` (v21.0), `WHATSAPP_APP_ID`,
`WHATSAPP_APP_SECRET`, `WHATSAPP_VERIFY_TOKEN`, `WHATSAPP_EMBEDDED_SIGNUP_CONFIG_ID`, `WHATSAPP_WEBHOOK_OVERRIDE_URL`,
`WHATSAPP_COEXISTENCE_PAUSE_HOURS`. Same names as today, so the existing Meta app and its review carry over: only the
webhook URL changes when a clinic moves to version 2.

## 6. Offline

WhatsApp needs the internet, so webhooks and sends run on the **cloud** server only. The clinic hub queues outgoing
messages in its own outbox and they go out when the hub syncs. Inbox messages reach devices through normal sync.
