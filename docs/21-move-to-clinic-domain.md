# 21 — Moving ClinicFlow 2 to clinic.quikpair.com

Today `clinic.quikpair.com` is the old web app, hosted on Cloudflare Pages (project `clinicflow-frontend`). The old
system also stays at `https://clinic-portal.quikpair.com` the whole time, so staff can still open it and we can go back.

**Data:** only WhatsApp chats are copied. Patients, bills and everything else stay in the old app (decided 2026-12-25).

`clinic-dev.quikpair.com` must keep working after the move: the desktop and phone apps already installed use it.

## Before the day

1. Newest version deployed (it has the legal pages and WhatsApp through Quikpair).
2. Copy the scripts to the server:
   `scp deploy/move-domain.sh deploy/nginx-clinic.conf deploy/whatsapp-history.sh clinicflow-vps:/var/www/clinicflow2/shared/`
3. The real company exists in super admin, with the WhatsApp module, and its staff can sign in.
4. In `/var/www/clinicflow2/shared/clinicflow2.env`: take `--demo` out of `CLINICFLOW_ARGS` (the demo passwords are in our
   docs) and suspend the demo company in super admin. Then `systemctl restart clinicflow2`.

## The address

1. On the server: `/var/www/clinicflow2/shared/move-domain.sh prepare`. It tries the site on the server only.
2. Cloudflare → Workers & Pages → `clinicflow-frontend` → Custom domains: remove `clinic.quikpair.com`.
3. Cloudflare → DNS: type `A`, name `clinic`, the VPS address, proxied, the same as `clinic-dev`. The address may show an
   error for a minute or two. Then Caching → purge `https://clinic.quikpair.com/sw.js`.
4. On the server: `/var/www/clinicflow2/shared/move-domain.sh finish` (certificate, `PUBLIC_URL`, checks).
5. Open `/`, `/privacy`, `/terms`, `/data-deletion` and `/platform`. A browser that used the old app may show it once more;
   reload the page.

The Meta app already allows both addresses, and its legal links stay the same.

## The WhatsApp number

The live number is connected through **Quikpair**, so it needs its Quikpair API key, not the Meta app secret. One number
must be answered by one app only.

1. ClinicFlow 2 must be allowed to reach Quikpair: real Meta mode does that (doc 20), or add
   `QUIKPAIR_WHATSAPP_API_URL=https://backend.quikpair.com/api/v1/whatsapp` to the env file and restart.
   After the move, turn Meta mode on with `PUBLIC=https://clinic.quikpair.com whatsapp-meta.sh on`.
2. Old app → Settings → WhatsApp: disconnect the number. From here until step 3 nobody answers it.
3. ClinicFlow 2 → Settings → WhatsApp: connect through Quikpair with the API key.
4. Copy the chats, first as a trial, then for real:
   `/var/www/clinicflow2/shared/whatsapp-history.sh <company account>` and again with `--save`.
5. Send "Hi" from another phone: one answer comes, and the old chats are in the inbox.

Templates and booking forms are not copied; ClinicFlow 2 checks the approved templates when the number connects.
Files sent in chats are not copied either.

## Going back

1. ClinicFlow 2: disconnect the number. Old app: connect it again with the API key.
2. `/var/www/clinicflow2/shared/move-domain.sh back`
3. Cloudflare: delete the `A` record and add `clinic.quikpair.com` to the Pages project again.
