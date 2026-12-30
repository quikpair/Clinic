//! A clinic PC's own backup (doc 04): everything of one company, its files included, in one file locked with a
//! password. Made and restored by this program alone, on PostgreSQL and SQLite alike.
//!
//! The file: `CFBK1\n`, a random salt, then pieces of at most [`PIECE`] bytes, each sealed with XChaCha20-Poly1305
//! under a key made from the password (Argon2id). A piece's nonce is its number and whether it is the last one, so a
//! file that was cut short, reordered or changed does not open. Inside are lines of JSON: the company, each table with
//! its rows, each file, and at the end how many there were.

use crate::platform::Place;
use crate::{Backend, Db, Result, Sealer, StoreError, Tenant, Tenants, now_ms, sync};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8] = b"CFBK1\n";
const PIECE: usize = 1 << 20;
/// Set on a piece's length when it is the last one.
const LAST: u32 = 1 << 31;
/// A line longer than this is not ours (a file is written in parts of [`FILE_PART`]).
const LINE_MAX: usize = 64 << 20;
const FILE_PART: usize = 512 << 10;
const ROWS: usize = 200;
/// Not in the backup: who is signed in, and what ties this computer to ClinicFlow online.
const LEFT_OUT: &[&str] = &["schema_migrations", "sessions", "sync_state"];
/// Backups made by themselves that are kept in the folder.
const KEEP: usize = 14;
pub const ENDING: &str = "cfbackup";

fn io(e: std::io::Error) -> StoreError {
    use std::io::ErrorKind as K;
    StoreError::Invalid(match e.kind() {
        K::NotFound => "The folder is not there. Is the disk plugged in?".into(),
        K::PermissionDenied | K::ReadOnlyFilesystem => "ClinicFlow may not write in this folder. Choose another one.".into(),
        K::StorageFull => "The disk is full".into(),
        _ => format!("The disk gave an error: {e}"),
    })
}

fn key(password: &str, salt: &[u8]) -> Result<XChaCha20Poly1305> {
    let mut k = [0u8; 32];
    argon2::Argon2::default().hash_password_into(password.as_bytes(), salt, &mut k).map_err(|e| StoreError::Seal(e.to_string()))?;
    Ok(XChaCha20Poly1305::new((&k).into()))
}

fn nonce(n: u64, last: bool) -> XNonce {
    let mut b = [0u8; 24];
    b[..8].copy_from_slice(&n.to_le_bytes());
    b[8] = u8::from(last);
    b.into()
}

struct Out {
    to: BufWriter<File>,
    key: XChaCha20Poly1305,
    n: u64,
    held: Vec<u8>,
}

impl Out {
    fn new(file: File, password: &str) -> Result<Out> {
        let mut salt = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        let mut to = BufWriter::new(file);
        to.write_all(MAGIC).and_then(|()| to.write_all(&salt)).map_err(io)?;
        Ok(Out { to, key: key(password, &salt)?, n: 0, held: Vec::with_capacity(PIECE) })
    }

    fn line(&mut self, v: &Value) -> Result<()> {
        self.held.extend_from_slice(v.to_string().as_bytes());
        self.held.push(b'\n');
        while self.held.len() > PIECE {
            let rest = self.held.split_off(PIECE);
            let piece = std::mem::replace(&mut self.held, rest);
            self.piece(&piece, false)?;
        }
        Ok(())
    }

    fn piece(&mut self, plain: &[u8], last: bool) -> Result<()> {
        let sealed = self.key.encrypt(&nonce(self.n, last), plain).map_err(|e| StoreError::Seal(e.to_string()))?;
        let len = sealed.len() as u32 | if last { LAST } else { 0 };
        self.to.write_all(&len.to_le_bytes()).and_then(|()| self.to.write_all(&sealed)).map_err(io)?;
        self.n += 1;
        Ok(())
    }

    /// On the disk for good.
    fn end(mut self) -> Result<()> {
        let rest = std::mem::take(&mut self.held);
        self.piece(&rest, true)?;
        self.to.into_inner().map_err(|e| io(e.into_error()))?.sync_all().map_err(io)
    }
}

fn damaged() -> StoreError {
    StoreError::Invalid("This backup file is damaged or not complete. Use another one.".into())
}

struct In {
    from: BufReader<File>,
    key: XChaCha20Poly1305,
    n: u64,
    held: Vec<u8>,
    at: usize,
    ended: bool,
}

impl In {
    fn new(path: &Path, password: &str) -> Result<In> {
        let mut from = BufReader::new(File::open(path).map_err(io)?);
        let (mut magic, mut salt) = ([0u8; 6], [0u8; 16]);
        let not = |_| StoreError::Invalid("This is not a ClinicFlow backup file".into());
        from.read_exact(&mut magic).map_err(not)?;
        if magic != MAGIC {
            return Err(StoreError::Invalid("This is not a ClinicFlow backup file".into()));
        }
        from.read_exact(&mut salt).map_err(not)?;
        let mut i = In { from, key: key(password, &salt)?, n: 0, held: vec![], at: 0, ended: false };
        // The first piece says whether the password is right.
        i.more().map_err(|_| StoreError::Invalid("Wrong backup password".into()))?;
        Ok(i)
    }

    fn more(&mut self) -> Result<()> {
        let mut len = [0u8; 4];
        self.from.read_exact(&mut len).map_err(|_| damaged())?;
        let len = u32::from_le_bytes(len);
        let (last, len) = (len & LAST != 0, (len & !LAST) as usize);
        if len > PIECE + 16 {
            return Err(damaged());
        }
        let mut sealed = vec![0u8; len];
        self.from.read_exact(&mut sealed).map_err(|_| damaged())?;
        let plain = self.key.decrypt(&nonce(self.n, last), sealed.as_slice()).map_err(|_| damaged())?;
        self.held.drain(..self.at);
        self.at = 0;
        self.held.extend(plain);
        self.n += 1;
        self.ended = last;
        Ok(())
    }

    fn line(&mut self) -> Result<Value> {
        let mut seen = self.at;
        loop {
            if let Some(i) = self.held[seen..].iter().position(|b| *b == b'\n') {
                let line = &self.held[self.at..seen + i];
                let v = serde_json::from_slice(line).map_err(|_| damaged())?;
                self.at = seen + i + 1;
                return Ok(v);
            }
            if self.ended || self.held.len() - self.at > LINE_MAX {
                return Err(damaged());
            }
            seen = self.held.len() - self.at;
            self.more()?;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Head {
    clinicflow_backup: i64,
    schema: i64,
    slug: String,
    name: String,
    modules: String,
    at: i64,
}

/// What a backup holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Held {
    pub rows: i64,
    pub files: i64,
}

fn secret(col: &str) -> bool {
    col == "sealed" || col.ends_with("_sealed")
}

async fn write_tables(db: &Db, sealer: &Sealer, out: &mut Out) -> Result<i64> {
    let tables = sync::every_table(db).await?;
    // One moment in time, while people go on working.
    let mut tx = db.pool().begin().await?;
    if db.backend() == Backend::Postgres {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ").execute(&mut *tx).await?;
    }
    let mut rows = 0i64;
    for (name, t) in &tables {
        if LEFT_OUT.contains(&name.as_str()) {
            continue;
        }
        let quoted = |cs: Vec<&String>| cs.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
        let cols = quoted(t.cols.iter().map(|(c, _)| c).collect());
        let order = if t.pk.is_empty() { cols.clone() } else { quoted(t.pk.iter().collect()) };
        out.line(&json!({"t": name, "c": t.cols.iter().map(|(c, _)| c).collect::<Vec<_>>()}))?;
        let q = db.sql(&format!("SELECT {cols} FROM \"{name}\" ORDER BY {order} LIMIT ? OFFSET ?"));
        let mut from = 0i64;
        loop {
            let found = sqlx::query(&q).bind(ROWS as i64).bind(from).fetch_all(&mut *tx).await?;
            let mut lot = Vec::with_capacity(found.len());
            for r in &found {
                let mut one = Vec::with_capacity(t.cols.len());
                for (i, (c, int)) in t.cols.iter().enumerate() {
                    one.push(if *int {
                        r.try_get::<Option<i64>, _>(i)?.map(Value::from).unwrap_or(Value::Null)
                    } else {
                        match r.try_get::<Option<String>, _>(i)? {
                            // Locked with this computer's own key, which another computer does not have.
                            Some(s) if secret(c) && !s.is_empty() => Value::from(sealer.open(&s).unwrap_or_default()),
                            v => v.map(Value::from).unwrap_or(Value::Null),
                        }
                    });
                }
                lot.push(Value::Array(one));
            }
            let n = lot.len();
            rows += n as i64;
            from += n as i64;
            if n > 0 {
                out.line(&json!({"r": lot}))?;
            }
            if n < ROWS {
                break;
            }
        }
    }
    tx.rollback().await?;
    Ok(rows)
}

/// Every file under `dir`, as a path from there.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let (mut out, mut look) = (vec![], vec![dir.to_owned()]);
    while let Some(d) = look.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => look.push(e.path()),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

fn write_files(files: &Path, slug: &str, out: &mut Out) -> Result<i64> {
    let mut n = 0;
    for path in files_under(&files.join(slug)) {
        let Ok(rel) = path.strip_prefix(files) else { continue };
        let name = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let mut f = File::open(&path).map_err(io)?;
        out.line(&json!({"f": name}))?;
        let mut part = vec![0u8; FILE_PART];
        loop {
            let got = f.read(&mut part).map_err(io)?;
            if got == 0 {
                break;
            }
            out.line(&json!({"d": B64.encode(&part[..got])}))?;
        }
        n += 1;
    }
    Ok(n)
}

/// Make a backup of the company in `folder`; the file's name comes back. Half-made ones are never left behind.
pub async fn make(tenants: &Tenants, t: &Tenant, files: &Path, folder: &Path, password: &str, by_itself: bool) -> Result<(String, Held)> {
    if !folder.is_dir() {
        return Err(StoreError::Invalid("The folder is not there. Is the disk plugged in?".into()));
    }
    let db = tenants.db(t).await?;
    let at = now_ms();
    let when = crate::local_stamp(at);
    let name = format!("clinicflow-{}-{}{when}.{ENDING}", t.slug, if by_itself { "daily-" } else { "" });
    let (half, done) = (folder.join(format!("{name}.part")), folder.join(&name));
    let work = async {
        let mut out = Out::new(File::create(&half).map_err(io)?, password)?;
        let head = Head { clinicflow_backup: 1, schema: sync::schema_version(), slug: t.slug.clone(), name: t.name.clone(), modules: t.modules.clone(), at };
        out.line(&serde_json::to_value(head).unwrap_or_default())?;
        let rows = write_tables(&db, tenants.sealer(), &mut out).await?;
        let held = Held { rows, files: write_files(files, &t.slug, &mut out)? };
        out.line(&json!({"end": held}))?;
        out.end()?;
        // Read it once more, as a restore would: a backup nobody can open is worse than none.
        if read_through(&half, password)? != held {
            return Err(damaged());
        }
        std::fs::rename(&half, &done).map_err(io)?;
        Ok(held)
    };
    match work.await {
        Ok(held) => {
            if by_itself {
                keep_newest(folder, &t.slug);
            }
            Ok((name, held))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&half);
            Err(e)
        }
    }
}

/// Only the daily ones this program made for this company; those made by hand stay.
fn keep_newest(folder: &Path, slug: &str) {
    let start = format!("clinicflow-{slug}-daily-");
    let mut old: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&start) && n.ends_with(&format!(".{ENDING}"))))
        .collect();
    old.sort();
    for p in old.iter().rev().skip(KEEP) {
        let _ = std::fs::remove_file(p);
    }
}

fn read_through(path: &Path, password: &str) -> Result<Held> {
    let mut from = In::new(path, password)?;
    let mut held = Held::default();
    loop {
        let v = from.line()?;
        if let Some(r) = v["r"].as_array() {
            held.rows += r.len() as i64;
        } else if v["f"].is_string() {
            held.files += 1;
        } else if v["end"].is_object() {
            let said: Held = serde_json::from_value(v["end"].clone()).map_err(|_| damaged())?;
            return if said == held { Ok(held) } else { Err(damaged()) };
        }
    }
}

/// Bring a company back from a backup, on a computer that does not have it. Nothing is left half-made.
pub async fn restore(tenants: &Tenants, files: &Path, backup: &Path, password: &str, place: &Place) -> Result<Tenant> {
    let mut from = In::new(backup, password)?;
    let head: Head = serde_json::from_value(from.line()?).map_err(|_| damaged())?;
    if head.clinicflow_backup != 1 || head.schema > sync::schema_version() {
        return Err(StoreError::Conflict("This backup was made with a newer ClinicFlow. Update the app, then restore it.".into()));
    }
    let home = files.join(&head.slug);
    if home.exists() {
        return Err(StoreError::Conflict(format!("Files of \"{}\" are already on this computer", head.slug)));
    }
    let sealer = tenants.sealer();
    let (schema, slug) = (head.schema, head.slug.as_str());
    let made =
        tenants.create_at(&head.slug, &head.name, &head.modules, 1, place, schema, |db| async move { read_in(&db, sealer, files, slug, from).await }).await;
    if made.is_err() {
        // Made by this restore alone: it was not there when it started.
        let _ = std::fs::remove_dir_all(&home);
    }
    made
}

async fn read_in(db: &Db, sealer: &Sealer, files: &Path, slug: &str, mut from: In) -> Result<()> {
    let tables = sync::every_table(db).await?;
    let mut tx = db.pool().begin().await?;
    // What the migrations themselves put in comes back with the backup.
    for name in tables.keys().filter(|n| *n != "schema_migrations") {
        sqlx::query(&format!("DELETE FROM \"{name}\"")).execute(&mut *tx).await?;
    }
    let mut now: Option<(String, Vec<bool>, Vec<bool>)> = None;
    let mut file: Option<File> = None;
    let mut held = Held::default();
    loop {
        let v = from.line()?;
        if let Some(name) = v["t"].as_str() {
            let t = tables.get(name).ok_or_else(damaged)?;
            let cols: Vec<String> = serde_json::from_value(v["c"].clone()).map_err(|_| damaged())?;
            let ints = cols.iter().map(|c| t.cols.iter().find(|(k, _)| k == c).map(|(_, i)| *i).ok_or_else(damaged)).collect::<Result<Vec<_>>>()?;
            let names = cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
            now = Some((format!("INSERT INTO \"{name}\" ({names}) VALUES "), ints, cols.iter().map(|c| secret(c)).collect()));
        } else if let Some(rows) = v["r"].as_array() {
            let (insert, ints, secrets) = now.as_ref().ok_or_else(damaged)?;
            // Under SQLite's limit of 32,766 values for one statement.
            for lot in rows.chunks((30_000 / ints.len().max(1)).clamp(1, ROWS)) {
                let one = format!("({})", vec!["?"; ints.len()].join(", "));
                let sql = db.sql(&format!("{insert}{}", vec![one.as_str(); lot.len()].join(", ")));
                let mut q = sqlx::query(&sql);
                for row in lot {
                    let row = row.as_array().filter(|r| r.len() == ints.len()).ok_or_else(damaged)?;
                    for ((v, int), hide) in row.iter().zip(ints).zip(secrets) {
                        q = match (v.as_str(), int) {
                            (_, true) => q.bind(v.as_i64()),
                            (Some(s), _) if *hide && !s.is_empty() => q.bind(Some(sealer.seal(s)?)),
                            (s, _) => q.bind(s.map(str::to_owned)),
                        };
                    }
                }
                q.execute(&mut *tx).await?;
            }
            held.rows += rows.len() as i64;
        } else if let Some(name) = v["f"].as_str() {
            // Only below this company's own folder.
            let parts: Vec<&str> = name.split('/').collect();
            if parts.len() < 2 || parts[0] != slug || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':'])) {
                return Err(damaged());
            }
            let path = parts.iter().fold(files.to_owned(), |p, c| p.join(c));
            std::fs::create_dir_all(path.parent().unwrap_or(files)).map_err(io)?;
            file = Some(File::create(&path).map_err(io)?);
            held.files += 1;
        } else if let Some(part) = v["d"].as_str() {
            let bytes = B64.decode(part).map_err(|_| damaged())?;
            file.as_mut().ok_or_else(damaged)?.write_all(&bytes).map_err(io)?;
        } else if v["end"].is_object() {
            let said: Held = serde_json::from_value(v["end"].clone()).map_err(|_| damaged())?;
            if said != held {
                return Err(damaged());
            }
            break;
        }
    }
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------- what the owner chose

/// Settings › Backup on this PC.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Plan {
    pub folder: String,
    pub daily: bool,
    pub has_password: bool,
    pub last_at: Option<i64>,
    pub last_file: Option<String>,
    pub error: Option<String>,
}

pub async fn plan(db: &Db) -> Result<Plan> {
    let get = async |k: &str| -> Result<Option<String>> { Ok(sync::state(db, k).await?.filter(|s| !s.is_empty())) };
    Ok(Plan {
        folder: get("backup.folder").await?.unwrap_or_default(),
        daily: get("backup.daily").await?.is_some(),
        has_password: get("backup.password").await?.is_some(),
        last_at: get("backup.at").await?.and_then(|s| s.parse().ok()),
        last_file: get("backup.file").await?,
        error: get("backup.error").await?,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanInput {
    pub folder: String,
    pub daily: bool,
    /// Empty: the one that is set.
    #[serde(default)]
    pub password: String,
}

pub async fn save_plan(db: &Db, sealer: &Sealer, p: &PlanInput) -> Result<Plan> {
    let folder = p.folder.trim();
    if !Path::new(folder).is_absolute() || !Path::new(folder).is_dir() {
        return Err(StoreError::Invalid("Type the whole path of a folder that is there, e.g. E:\\ClinicFlow backup".into()));
    }
    if !p.password.is_empty() {
        if p.password.chars().count() < 8 {
            return Err(StoreError::Invalid("The backup password needs at least 8 characters".into()));
        }
        sync::set_state(db, "backup.password", &sealer.seal(&p.password)?).await?;
    } else if !plan(db).await?.has_password {
        return Err(StoreError::Invalid("Choose a backup password".into()));
    }
    sync::set_state(db, "backup.folder", folder).await?;
    sync::set_state(db, "backup.daily", if p.daily { "1" } else { "" }).await?;
    plan(db).await
}

/// One at a time: a daily one and "Back up now" never write together.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Make one as chosen, and keep how it went.
pub async fn run(tenants: &Tenants, t: &Tenant, files: &Path, by_itself: bool) -> Result<Plan> {
    let _one = ONE_AT_A_TIME.lock().await;
    let db = tenants.db(t).await?;
    let p = plan(&db).await?;
    let sealed = sync::state(&db, "backup.password").await?.filter(|s| !s.is_empty());
    let Some(sealed) = sealed.filter(|_| !p.folder.is_empty()) else { return Err(StoreError::Invalid("Choose a folder and a password first".into())) };
    match make(tenants, t, files, Path::new(&p.folder), &tenants.sealer().open(&sealed)?, by_itself).await {
        Ok((name, held)) => {
            tracing::info!(company = %t.slug, rows = held.rows, files = held.files, "backup made on this PC");
            sync::set_state(&db, "backup.at", &now_ms().to_string()).await?;
            sync::set_state(&db, "backup.file", &name).await?;
            sync::set_state(&db, "backup.error", "").await?;
            plan(&db).await
        }
        Err(e) => {
            let told = match &e {
                StoreError::Invalid(m) | StoreError::Conflict(m) => m.clone(),
                _ => "The backup could not be made".into(),
            };
            sync::set_state(&db, "backup.error", &told).await?;
            Err(e)
        }
    }
}

/// Time for the daily one: none in the last 20 hours.
pub async fn due(db: &Db) -> Result<bool> {
    if sync::is_node(db).await? {
        return Ok(false);
    }
    let p = plan(db).await?;
    Ok(p.daily && p.last_at.is_none_or(|at| now_ms() - at > 20 * 3_600_000))
}

/// For everybody at a PC that keeps its only copy: the backup failed, or there has been none for a week.
pub async fn notice(db: &Db) -> Result<Option<String>> {
    if sync::is_node(db).await? {
        return Ok(None);
    }
    let p = plan(db).await?;
    if let Some(e) = p.error {
        return Ok(Some(format!("The last backup was not made: {e} An admin can look in Settings, This PC.")));
    }
    let old = p.last_at.is_some_and(|at| now_ms() - at > 7 * 86_400_000);
    Ok(old.then(|| "No backup for more than a week. An admin can make one in Settings, This PC.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A backup made before the last migrations opens with today's tables.
    #[tokio::test]
    async fn an_older_backup() {
        let Some(server) = crate::testing::postgres_server() else { return };
        let dir = std::env::temp_dir().join(format!("cf-old-backup-{}", clinicflow_domain::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let connect = async |name: &str| Db::connect(&crate::testing::database_url(&dir, name).await.unwrap(), "pc-old").await.unwrap();
        let control = connect("control").await;
        control.migrate_control().await.unwrap();
        let sealer = Sealer::from_base64(&Sealer::generate_base64()).unwrap();
        let tenants = Tenants::new(control, sealer.clone()).with_places(crate::Places { shared: None, server: Some(server) });

        let was = sync::schema_version() - 1;
        let old = connect("old").await;
        old.migrate_tenant_to(was).await.unwrap();
        sqlx::query("INSERT INTO clinics (id, code, name, timezone, status, created_at, version, updated_at, updated_by_device) VALUES ('c1', 'OLD', 'Old Town', 'Asia/Kolkata', 'active', 5, 1, 5, 'pc-old')")
            .execute(old.pool())
            .await
            .unwrap();
        let id = clinicflow_domain::new_id();
        let slug = format!("old{}", &id[id.len() - 12..]);
        let write = async |schema: i64| {
            let path = dir.join(format!("{schema}.{ENDING}"));
            let mut out = Out::new(File::create(&path).unwrap(), "long enough").unwrap();
            let head = Head { clinicflow_backup: 1, schema, slug: slug.clone(), name: "Old".into(), modules: "reception".into(), at: 1 };
            out.line(&serde_json::to_value(head).unwrap()).unwrap();
            let rows = write_tables(&old, &sealer, &mut out).await.unwrap();
            out.line(&json!({"end": Held { rows, files: 0 }})).unwrap();
            out.end().unwrap();
            path
        };
        let newer = write(was + 2).await;
        let no = restore(&tenants, &dir, &newer, "long enough", &Place::OurServer).await.unwrap_err();
        assert!(no.to_string().contains("newer ClinicFlow"), "{no}");
        let t = restore(&tenants, &dir, &write(was).await, "long enough", &Place::OurServer).await.unwrap();
        let db = tenants.db(&t).await.unwrap();
        let name: String = sqlx::query_scalar("SELECT name FROM clinics WHERE id = 'c1'").fetch_one(db.pool()).await.unwrap();
        let done: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schema_migrations").fetch_one(db.pool()).await.unwrap();
        assert_eq!((name.as_str(), done), ("Old Town", sync::schema_version()));
    }
}
