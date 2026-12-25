# 20 — First real Meta test of WhatsApp Embedded Signup (clinic-dev)

Goal: connect one **spare** WhatsApp number to a test company on https://clinic-dev.quikpair.com through real Meta, and
see messages go both ways. Until now only the stand-in for Meta was used (doc 16).

Meta app: **QuikPair ClinicFlow**, app id `1140098885575454`. The app's own webhook address stays as it is. Accounts
connected here send their webhooks to clinic-dev through `WHATSAPP_WEBHOOK_OVERRIDE_URL`.

## 1. Meta dashboard

| Where | What |
|---|---|
| Facebook Login for Business → Settings → Allowed domains for the JavaScript SDK | add `https://clinic-dev.quikpair.com` |
| Same page → Valid OAuth redirect URIs | add `https://clinic-dev.quikpair.com/` |
| App settings → Basic → App domains | `quikpair.com` is there |
| WhatsApp → Configuration → Webhook fields | `messages`, `smb_message_echoes`, `history`, `smb_app_state_sync` are on |
| App roles | the Facebook account used in the popup is an admin, developer or tester |
| Publish | the app is published: an unpublished app gets no real messages, not even from testers |

Until App Review is approved, only people with a role on the app can finish the popup.

## 2. A test company

Do not use the `demo` company: its logins are written in our docs, so anyone who knows them could read the chats.
In super admin (`/platform`) make a company with the WhatsApp module, a limit of 1 number and a strong password.

## 3. Switch the server to real Meta

```bash
ssh -t clinicflow-vps /var/www/clinicflow2/shared/whatsapp-meta.sh on
```

It asks for the app secret, checks it with Meta, restarts ClinicFlow 2 and checks the webhook address. If anything
fails, the old settings are put back. While it is on, the demo's booking page and patient portal no longer show their
codes on the page.

## 4. Connect and check

1. Sign in to the test company → Settings → WhatsApp → Connect WhatsApp.
   *Keep using the WhatsApp Business app* needs a number already in that app; *New number* needs one that is not
   on WhatsApp.
2. The number shows as connected, with its name.
3. From another phone send "Hi" to it: the chat appears in the WhatsApp inbox.
4. Reply from ClinicFlow: it arrives, then shows delivered and read.
5. Business app number only: a reply typed on the phone shows in ClinicFlow as "From the phone", and contacts and old
   chats arrive (Meta allows asking for them only in the first 24 hours).

Server messages: `journalctl -u clinicflow2 -f`.

## 5. Go back

Disconnect the number in Settings → WhatsApp first, then:

```bash
ssh -t clinicflow-vps /var/www/clinicflow2/shared/whatsapp-meta.sh off
```
