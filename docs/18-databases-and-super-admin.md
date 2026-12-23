# 18 — Databases and super admin

Decision D-9 (2026-12-23). Built on the Billing app's design (its docs/20), with one change: companies in the common
database each get their own Postgres **schema** instead of a `business_id` column on every row. Today's tables and
queries stay as they are, companies cannot see each other's rows, and moving a company out is a straight table copy.

## The databases

```
 super admin ──▶ CONTROL database (CONTROL_DATABASE_URL)
                 companies · where each company's data lives (sealed address) · super admin logins · audit
                        │
        ┌───────────────┼─────────────────────────────┬──────────────────────────────┐
        ▼               ▼                             ▼                              ▼
 COMMON database (SHARED_DATABASE_URL)        Own database on our server      Own database supplied
 schema t_alshifa  · schema t_care  · …       (TENANT_DATABASE_SERVER)        (own Postgres, Supabase)
 (same tables in each schema)                 clinicflow_t_<slug>             connection address, sealed
```

| Where a company's data lives | `database_kind` | How it is reached |
|---|---|---|
| Common database | `shared` | `SHARED_DATABASE_URL`, `search_path` set to the company's schema `t_<slug>` |
| Own database on our server | `own` | database `clinicflow_t_<slug>` created on `TENANT_DATABASE_SERVER` |
| Own database, supplied | `own` | the connection address typed in super admin (sealed, shown without the password) |
| Clinic hub / desktop | `own` | a SQLite file (`sqlite://…`), as before |

Every company database (schema or database) has the same tables and its own migration record, so migrations run per
company on first use after a deploy, exactly as for separate databases.

## Super admin (its own app, its own navigation — T-9)

Open `/platform`. Sign-in is separate from clinic staff: `platform_admins` in the control database (Argon2id,
sessions stored as SHA-256 hashes, every action written to `platform_audit`). The first super admin comes from
`SUPER_ADMIN_EMAIL` / `SUPER_ADMIN_PASSWORD` when the server starts and none exists yet; there is no default password.

Screens:
- **Overview** — number of companies by where their data lives, the common database (configured or not, version).
- **Companies** — the list: name, account (slug), where the data lives, status, modules.
- **New company** — company and first clinic, owner login, modules, and **Data**: Common database · Own database on
  our server · Own database (paste a connection address, with **Check**).
- **Company** — details, where the data lives (host shown, never the password), modules, Pause / Resume,
  **Move to its own database**, **Remove old copy** after a move.

## Creating a company
1. Check the account name (a–z, 0–9, `-`, 3–30 characters, not taken, not reserved).
2. Prepare the data place: create schema `t_<slug>` in the common database, or create `clinicflow_t_<slug>` on our
   server, or **check** the supplied address: PostgreSQL 15 or newer, the login can create tables, and the database is
   empty or already ours. Supabase's transaction pooler (port 6543) is refused: use the session pooler or the direct
   connection (port 5432).
3. Save the company as "setting up", run the migrations, create the first clinic, the company admin (owner) login and
   the number-series settings.
4. Mark it active. If a step fails, the company row is removed, and a schema or database we created in this step is
   dropped. A supplied database is never dropped.

## Moving a company to its own database
1. The company is paused ("moving"): staff see "Your clinic's data is being moved. Try again in a minute."
2. The new database is prepared and migrated (as when creating).
3. Every table of the company's schema is copied in one transaction (all columns are TEXT or BIGINT; there are no
   foreign keys, so order does not matter).
4. Row counts are compared table by table.
5. The company is switched to the new database and made active again. Its schema stays in the common database as
   the **old copy** until **Remove old copy**.
On any failure the company stays in the common database and is made active again; the error is shown.

## Settings (server)
| Setting | Meaning |
|---|---|
| `CONTROL_DATABASE_URL` | Super admin database (default: SQLite in the data folder) |
| `SHARED_DATABASE_URL` | Common company database (Postgres). Without it, "Common database" is not offered |
| `TENANT_DATABASE_SERVER` | Postgres server where "own database on our server" is created |
| `SUPER_ADMIN_EMAIL`, `SUPER_ADMIN_PASSWORD` | First super admin, created once |

## Not yet
Plans and billing of companies, devices and licences, storage, backups and health pages (T-9's other sections);
moving a company back into the common database; two-step sign-in for super admin.
