//! A clinic PC's licence (doc 02, 6): ClinicFlow online signs what the company may use on that PC and until when.
//! Every sync round brings a new one, so a PC that reaches the internet never notices. One that does not works for
//! [`DAYS`] days; after that it shows everything and changes nothing until it has synced once.
//!
//! The signing key (Ed25519) is made on first use and sealed in the control database. The PC keeps the public half
//! from the moment it is connected and takes no licence signed by another.

use crate::{Db, Result, StoreError, Tenant, Tenants, now_ms, sync};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

/// How long a PC works without reaching ClinicFlow online.
pub const DAYS: i64 = 30;
/// From when everybody at the PC is told.
const TELL: i64 = 10;
const DAY: i64 = 86_400_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Licence {
    pub company: String,
    pub device: String,
    pub modules: String,
    pub made_at: i64,
    pub until: i64,
}

/// As it travels: the text that was signed, and the signature.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Signed {
    pub body: String,
    pub sig: String,
    /// Kept by the PC the first time only.
    pub key: String,
}

fn bad(what: &str) -> StoreError {
    StoreError::Seal(format!("licence key: {what}"))
}

async fn pair(tenants: &Tenants) -> Result<Ed25519KeyPair> {
    let db = tenants.control();
    let read = "SELECT private_sealed FROM push_keys WHERE id = 'licence'";
    let mut sealed: Option<String> = sqlx::query_scalar(read).fetch_optional(db.pool()).await?;
    if sealed.is_none() {
        let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| bad("not made"))?;
        let public = B64.encode(Ed25519KeyPair::from_pkcs8(made.as_ref()).map_err(|_| bad("not made"))?.public_key().as_ref());
        let q = db.sql("INSERT INTO push_keys (id, public_key, private_sealed, created_at) VALUES ('licence', ?, ?, ?) ON CONFLICT (id) DO NOTHING");
        let private = tenants.sealer().seal(&B64.encode(made.as_ref()))?;
        sqlx::query(&q).bind(public).bind(private).bind(now_ms()).execute(db.pool()).await?;
        // Read again: another request may have been first.
        sealed = sqlx::query_scalar(read).fetch_optional(db.pool()).await?;
    }
    let private = B64.decode(tenants.sealer().open(&sealed.ok_or_else(|| bad("none"))?)?).map_err(|_| bad("unreadable"))?;
    Ed25519KeyPair::from_pkcs8(&private).map_err(|_| bad("unreadable"))
}

/// Cloud: a licence for one PC, from now.
pub async fn sign(tenants: &Tenants, t: &Tenant, device: &str, now: i64) -> Result<Signed> {
    let pair = pair(tenants).await?;
    let l = Licence { company: t.slug.clone(), device: device.to_owned(), modules: t.modules.clone(), made_at: now, until: now + DAYS * DAY };
    let body = serde_json::to_string(&l).map_err(|_| bad("not written"))?;
    let sig = B64.encode(pair.sign(body.as_bytes()).as_ref());
    Ok(Signed { body, sig, key: B64.encode(pair.public_key().as_ref()) })
}

/// The licence, if this key signed it for this company on this computer.
fn read(key: &str, s: &Signed, company: &str, device: &str) -> Option<Licence> {
    let (key, sig) = (B64.decode(key).ok()?, B64.decode(&s.sig).ok()?);
    UnparsedPublicKey::new(&ED25519, key).verify(s.body.as_bytes(), &sig).ok()?;
    let l: Licence = serde_json::from_str(&s.body).ok()?;
    (l.company == company && l.device == device).then_some(l)
}

const KEY: &str = "licence.key";
const KEPT: &str = "licence";

/// PC: keep the licence a round brought.
pub async fn keep(db: &Db, company: &str, s: &Signed) -> Result<()> {
    let known = sync::state(db, KEY).await?.filter(|k| !k.is_empty());
    let key = known.clone().unwrap_or_else(|| s.key.clone());
    let l = read(&key, s, company, db.device_id())
        .ok_or_else(|| StoreError::Conflict("ClinicFlow online sent a licence this PC does not know. An admin can connect this PC again.".into()))?;
    if known.is_none() {
        sync::set_state(db, KEY, &key).await?;
    }
    // Every 20 seconds is more often than it needs writing.
    let fresh = kept(db, company).await?.is_some_and(|old| old.modules == l.modules && l.made_at - old.made_at < 3_600_000 && l.made_at >= old.made_at);
    if !fresh {
        sync::set_state(db, KEPT, &serde_json::to_string(s).unwrap_or_default()).await?;
    }
    Ok(())
}

async fn kept(db: &Db, company: &str) -> Result<Option<Licence>> {
    let (Some(key), Some(text)) = (sync::state(db, KEY).await?, sync::state(db, KEPT).await?) else { return Ok(None) };
    Ok(serde_json::from_str::<Signed>(&text).ok().and_then(|s| read(&key, &s, company, db.device_id())))
}

/// PC: connected anew, perhaps to a server with another key.
pub async fn forget(db: &Db) -> Result<()> {
    sync::set_state(db, KEY, "").await?;
    sync::set_state(db, KEPT, "").await
}

/// Until when this PC may change things. None: no limit (a PC that keeps its clinic by itself, or the server online).
pub async fn until(db: &Db, company: &str) -> Result<Option<i64>> {
    if !sync::is_node(db).await? {
        return Ok(None);
    }
    if let Some(l) = kept(db, company).await? {
        return Ok(Some(l.until));
    }
    // Connected before there were licences, or the kept one was changed by hand: from the last good round.
    let last = sync::state(db, "last.ok_at").await?.and_then(|s| s.parse::<i64>().ok());
    Ok(last.map(|at| at + DAYS * DAY))
}

/// The time here, never before the newest thing written: putting the clock back gives no more days.
fn time_here(db: &Db) -> i64 {
    now_ms().max(db.clock_now() >> 16)
}

pub const ENDED: &str =
    "This PC has been without ClinicFlow online for 30 days, so it only shows. Connect it to the internet and press Sync now in Settings, Cloud sync.";

pub async fn ended(db: &Db, company: &str) -> Result<bool> {
    let now = time_here(db);
    Ok(until(db, company).await?.is_some_and(|u| now > u))
}

/// For everybody at the PC, in the last days.
pub async fn notice(db: &Db, company: &str) -> Result<Option<String>> {
    let Some(left) = until(db, company).await?.map(|u| u - time_here(db)) else { return Ok(None) };
    Ok(match left {
        l if l < 0 => Some(ENDED.into()),
        l if l < TELL * DAY => {
            let days = l / DAY + 1;
            Some(format!(
                "This PC has to reach ClinicFlow online within {days} day{}. After that it only shows. Connect it to the internet.",
                if days == 1 { "" } else { "s" }
            ))
        }
        _ => None,
    })
}
