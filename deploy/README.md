# Deploying ClinicFlow 2 to the clinic VPS

ClinicFlow 2 runs on the same Hostinger VPS as today's ClinicFlow, in its own folder, at
**https://clinic-dev.quikpair.com**. Today's app (`/var/www/clinicflow`, clinic-portal.quikpair.com) is not touched.

## Release

Push a tag; `.github/workflows/deploy.yml` builds the web app and the Linux server, copies them over SSH and switches over.

```bash
git tag dev-2026-12-22.1 && git push origin dev-2026-12-22.1   # deploy only
git tag v2.0.0 && git push origin v2.0.0                        # deploy + installers (release.yml)
```

"Run workflow" on the Actions tab deploys by hand. If the new release fails its health check, the server goes back
to the previous one by itself.

## On the server

| What | Where |
|---|---|
| Releases (server binary + `dist/` web app), newest five kept | `/var/www/clinicflow2/releases/<tag>-<sha>/` |
| Live release | `/var/www/clinicflow2/current` (link) |
| Databases: Postgres 18 on this server (`clinicflow2_control`, one `clinicflow_t_<clinic>` per clinic), user `clinicflow2` signing in over the local socket (no password) | `sudo -u clinicflow2 psql -h /var/run/postgresql -d clinicflow2_control` |
| Sealing key, kept between releases | `/var/www/clinicflow2/data/` |
| Settings, not in git (`CONTROL_DATABASE_URL`, `SHARED_DATABASE_URL`, `TENANT_DATABASE_SERVER`, `SUPER_ADMIN_EMAIL` / `SUPER_ADMIN_PASSWORD`, `CLINICFLOW_ARGS`, …) | `/var/www/clinicflow2/shared/clinicflow2.env` |
| Service (user `clinicflow2`, port 127.0.0.1:7430) | `systemctl status clinicflow2`, `journalctl -u clinicflow2 -f` |
| nginx site | `/etc/nginx/sites-available/clinic-dev` |

The first deploy creates all of this (`deploy/install.sh`). It starts with `CLINICFLOW_ARGS=--demo`, so the demo
clinic is there to try: clinic `demo`, logins `reception@demo`, `pharmacy@demo`, `doctor@demo`, `admin@demo`.
Remove `--demo` in the settings file and restart when real clinics move in.

## One-time setup

1. **Repository secrets** (Settings → Secrets and variables → Actions on quikpair/Clinic), same names as the Laravel
   repository: `DEPLOY_HOST`, `DEPLOY_USER`, `DEPLOY_SSH_KEY` (a deploy key of its own), `DEPLOY_KNOWN_HOSTS`
   (`ssh-keyscan -t ed25519 <host>`).
2. **Cloudflare DNS** for quikpair.com: type `A`, name `clinic-dev`, IPv4 the VPS address, proxied (orange cloud), like
   `clinic-portal`.
3. **HTTPS**, once DNS answers, on the VPS: `certbot --nginx -d clinic-dev.quikpair.com` (as for clinic-portal).

## Super admin and the common database (doc 18)
- Super admin: `https://clinic-dev.quikpair.com/platform`. The first login comes from `SUPER_ADMIN_EMAIL` and
  `SUPER_ADMIN_PASSWORD` in the env file (used once, when no super admin exists). Read it on the server:
  `sudo grep SUPER_ADMIN /var/www/clinicflow2/shared/clinicflow2.env`.
- Common company database: `clinicflow2_shared` (owner `clinicflow2`), one schema `t_<account>` per company.
- Own databases on this server: `clinicflow_t_<account>`, created by super admin.

## SMS and email
Off until these are in the env file (then restart `clinicflow2`). The demo (`--demo`) never sends.
- SMS (MSG91): `MSG91_AUTH_KEY` and the approved template ids `MSG91_TEMPLATE_OTP`, `MSG91_TEMPLATE_APPOINTMENTS`,
  `MSG91_TEMPLATE_QUEUE`, `MSG91_TEMPLATE_REPORTS`, `MSG91_TEMPLATE_BILLING`.
- Email: run `/var/www/clinicflow2/shared/email.sh on` on the server. It offers Quikpair's mail service, sends a test
  email first, and changes nothing if that fails. The settings: `MAIL_HOST`, `MAIL_PORT` (587, or 465), `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_FROM_ADDRESS`.
- `PUBLIC_URL=https://clinic-dev.quikpair.com` for the portal link in both. Online payment needs it too, for the
  webhook address in Settings and to bring patients back to the portal after paying. The Razorpay keys are not here:
  each company enters its own in Settings › Online payment.

## Logs
The server writes a file for each day in `/var/www/clinicflow2/data/logs/` (14 days kept, not in the backups), shown in super
admin › Logs; phones, emails, passwords and keys are blacked out. Every answer carries its request number in `x-request-no`.

## Download page
`https://clinic-dev.quikpair.com/download` (no login) shows the newest Windows and Mac installers from the public
releases repository, [thamjeedpbr/Clinic-Flow-Release](https://github.com/thamjeedpbr/Clinic-Flow-Release); set
`RELEASES_REPO` in the env file to read another one. Links to share that always give the newest file:
`/download/windows`, `/download/mac` (Apple chip), `/download/mac-intel`; `/download/latest` is the same as JSON.
A new release shows within five minutes, without a deploy.

## Deployment from super admin

Super admin › Deployment shows what is new on GitHub and puts it live: get the code, build on this server, back up, restart.
It needs no GitHub Actions. If the new version does not answer within 20 seconds the one before comes back by itself.
**Go back** puts one of the five newest releases live again; the databases stay as they are, so go back soon after a
bad version, not weeks later.

The app never runs a command. It leaves `data/deploy-request`; `clinicflow2-deploy.path` starts `deploy.sh`, which
checks the request, builds as `clinicflow2-build` (a user that cannot read the settings or the data) and writes what the
page shows to `shared/deploy/`. The build gets one core at the lowest priority and at most 3.5 GB (with lighter compiler settings than a release from GitHub Actions), because Quikpair and
today's ClinicFlow run on the same server. The first build compiles everything; later ones are much quicker.

Set up once, after a release that has the page is live (the page says "not set up" until then):

1. `scp deploy/deploy-setup.sh clinicflow-vps:/root/` and `ssh clinicflow-vps bash /root/deploy-setup.sh git@github.com:quikpair/Clinic.git main`.
   It makes the build user, installs Rust and trunk for it, and prints a public key.
2. GitHub › the repository › Settings › Deploy keys › Add deploy key: paste the key. Leave "Allow write access" off.
3. Super admin › Deployment › Check GitHub.

Test the script without a server: `bash deploy/test-deploy.sh`. When a run fails, the page says why and Details has the log;
on the server: `journalctl -u clinicflow2-deploy`.

## Backups

`clinicflow2-backup.timer` runs `backup.sh` every night at 02:30 India time: every Postgres database owned by
`clinicflow2` (pg_dump) and the data folder (uploaded documents, sealing key), compressed and encrypted to
`backup-public.pem`. The 14 newest are kept in `/var/backups/clinicflow2/<time>/`; `history.log` lists each run.
Run one now: super admin › Backups, or `systemctl start clinicflow2-backup`. Super admin lists the runs from `shared/ops/`,
and Overview warns when one failed or did not run.

The server cannot read its own backups. The private key is on the owner's Mac at `~/.clinicflow/backup-private.pem`
(not in git) — keep a copy in a password manager: without it the backups cannot be opened. To restore, copy a backup
folder to that Mac and run `deploy/restore.sh <folder> <out>`; it prints the `pg_restore` command for each company.

A second copy goes to a storage bucket once `/var/www/clinicflow2/shared/backup-offsite.sh on` has been run on the server.
For Cloudflare R2: R2 › Create bucket (private); its Settings › Object lifecycle rules › delete objects after 90 days; then
R2 › Manage API tokens › a token with Object Read & Write for that bucket only. A copy that fails shows as a failed backup in
super admin, though the one on this server is there. To restore from it, download the folder `clinicflow2/<time>/`.

Try both scripts without a server: `bash deploy/test-setup.sh`.
