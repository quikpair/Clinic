# 04 — File storage (many accounts, priority, caps, fallback) and backups

## 1. What clinics store

Patient photos, ID scans, reports (lab/radiology PDFs), X-ray/scan images, prescriptions PDFs, bills, consent forms,
WhatsApp media, exports. Mostly write-once, read-rarely, a few MB each; imaging can be large.

## 2. Storage accounts

A tenant (or the platform default) has a **list** of storage accounts:

```
storage_accounts
  id, owner(platform | tenant_id), label             "R2 – account 1"
  provider   r2 | s3 | supabase | b2 | wasabi | spaces | minio | gcs | azure | local | gdrive
  endpoint, region, bucket, prefix, credentials_sealed
  priority   1, 2, 3 …                                (lower = used first)
  cap_bytes  e.g. 9.5 GB for an R2 free bucket        (null = no cap)
  used_bytes (tracked by us)  · reconciled_at
  role       primary | spill | replica | archive
  status     active | full | read_only | failing | disabled
  is_default (one per tenant)
```

Super admin (and the tenant owner, unless locked by Super admin) can add many accounts — e.g. two Cloudflare R2
accounts, one Supabase bucket, one AWS S3, the hub's local disk — then drag them into order.

## 3. Where a new file goes (the router)

```
write(file):
  for account in accounts.ordered_by(priority) where role in (primary, spill) and status == active:
     if account.cap_bytes and account.used_bytes + file.size > account.cap_bytes * 0.98: mark full, continue
     try put(account, key) with timeout + 2 retries
        ok   → record files row {account_id, key, size, sha256}; used_bytes += size; break
        fail → mark failing (circuit breaker 5 min), continue        ← fallback
  if no account took it:
     offline/hub → keep in local outbox folder, upload later ("waiting for storage")
     cloud      → error to user + alert Super admin
  if a replica account exists → enqueue copy job
```

- **Every file row remembers its account**, so reads always go to the right place, even after the order changes.
- **"Fill up to X, then the next"** = `cap_bytes` per account. R2 account 1 fills to 9.5 GB → status `full` → new
  files go to R2 account 2 automatically; Super admin gets a notice at 80 % and 95 %.
- **Fallback** = if the first account errors, the next one is used and the failure is shown on the health board.
- **Replica** (optional) = a second copy of every file in another account (e.g. local hub disk + R2).
- **Archive** (later) = move files older than N months to a cheap account (e.g. B2) — tiering.
- **Local storage**: the hub's disk is a normal account (`provider = local`). Offline-only tenants use it as primary
  with a cloud account as replica that uploads when online.
- Reads: signed URLs (S3-style, 5–15 min) for cloud accounts; the hub streams local files over the LAN.
- `used_bytes` is updated on every write/delete and reconciled nightly by listing the bucket.
- Moving files between accounts: background job with progress, files stay readable during the move.

Implementation: Rust `object_store` crate covers S3/R2/Supabase(S3 API)/B2/Wasabi/Spaces/MinIO/GCS/Azure/local.
Google Drive gets its own driver (OAuth refresh token) — fine for backups, not recommended as file primary (rate limits).

> **Note on stacking free tiers.** The router works with any number of accounts, paid or free. Opening several
> Cloudflare accounts *only* to stay under the free 10 GB may break Cloudflare's terms; check the provider's terms per
> tenant. R2 storage past 10 GB is cheap (≈ $0.015/GB-month, no egress fees), so one paid account is often simpler.

## 4. Settings screens

- Super admin › Tenant › **Files & backups**: list of accounts with a usage bar each (`6.1 / 9.5 GB`), drag to reorder,
  *Add account* (preset picker), *Test*, *Set default*, *Lock for tenant*.
- Tenant Settings › Storage: same list (read-only when locked: "Managed by your provider").

## 5. Database backups

| Tenant DB | How |
|---|---|
| Cloud (ours / own PG / Supabase) | `pg_dump --format=custom` by the server job |
| Hub / offline-only | SQLite online backup API (consistent copy while running) |

Pipeline: dump → **zstd** → **encrypt** (`age`, passphrase or key; shown once) → upload to each destination → verify
checksum → record `backup_runs`.

**Destinations** (many per tenant, same idea as storage accounts):
`google_drive` (OAuth, a folder), `s3`-compatible (R2, S3, Supabase, B2 …), `local_folder` (this PC / USB / network
share / a "Google Drive for desktop" folder), `platform` (our bucket).

- Schedule: daily at a set time (tenant time zone) + optional second time + on app close (max 1/hour).
- Keep: N daily, N monthly (grandfather-father-son).
- **Offline:** backup is made locally at once; copies to cloud destinations wait and go up when online
  (status: *Waiting for internet*).
- **Test restore** button: restores the latest backup into a throw-away DB, checks row counts, deletes it.
- **Restore:** full restore (owner + Super admin), or "restore as new tenant" for checking old data.
- Health board turns red when no backup has left the clinic in 48 h.

Same as Billing app docs/31 and docs/38, so code and UX can follow what already works there.

## A clinic PC's own backup (built 2026-12-30)

For a clinic kept only on a PC (`crates/store/src/backup.rs`, Settings › This PC). One file, `clinicflow-<account>-<time>.cfbackup`:
every table as rows of plain values, then every uploaded file, sealed in pieces with XChaCha20-Poly1305 under a key from
the password (Argon2id). A file cut short or changed does not open. Secrets locked with the PC's own key are opened into
the backup and locked again with the new PC's key. Sign-ins are left out. The file is read back once before it gets its
name. Restore: only on a PC without a clinic; a backup from an older ClinicFlow is brought up to date, one from a newer is
refused. A PC connected to ClinicFlow online needs none: connect another PC instead.
