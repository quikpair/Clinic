//! Live updates: screens wait here for the next change instead of asking every few seconds. Each committed
//! transaction tells which tables it touched. Kept in memory for each open database; numbering starts from the clock,
//! so a screen that waited on an earlier run of the server is told to load everything again.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::watch;

/// Changes remembered for a screen that is between two questions.
const KEEP: usize = 500;

/// Everything may have changed.
pub const ALL: &str = "*";

pub struct Live {
    seq: watch::Sender<i64>,
    recent: Mutex<VecDeque<(i64, BTreeSet<String>)>>,
}

impl Live {
    pub fn new(start: i64) -> Live {
        Live { seq: watch::Sender::new(start), recent: Mutex::default() }
    }

    pub(crate) fn tell(&self, tables: BTreeSet<String>) {
        if tables.is_empty() {
            return;
        }
        // Under the lock, so the list and the number always agree.
        let Ok(mut r) = self.recent.lock() else { return };
        let next = *self.seq.borrow() + 1;
        r.push_back((next, tables));
        if r.len() > KEEP {
            r.pop_front();
        }
        self.seq.send_replace(next);
    }

    fn after(&self, since: i64) -> (i64, BTreeSet<String>) {
        let all = || BTreeSet::from([ALL.to_owned()]);
        let Ok(r) = self.recent.lock() else { return (since, all()) };
        let now = *self.seq.borrow();
        let first = r.front().map_or(now + 1, |c| c.0);
        if since > now || since < first - 1 {
            return (now, all());
        }
        (now, r.iter().filter(|c| c.0 > since).flat_map(|c| c.1.iter().cloned()).collect())
    }

    /// The tables changed after `since`, waiting up to `wait` for the first. Without `since`: where things stand now.
    pub async fn changed(&self, since: Option<i64>, wait: Duration) -> (i64, BTreeSet<String>) {
        let mut rx = self.seq.subscribe();
        let Some(since) = since else { return (*rx.borrow_and_update(), BTreeSet::new()) };
        rx.borrow_and_update();
        let (now, tables) = self.after(since);
        if !tables.is_empty() {
            return (now, tables);
        }
        let _ = tokio::time::timeout(wait, rx.changed()).await;
        self.after(since)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(t: &[&str]) -> BTreeSet<String> {
        t.iter().map(|s| (*s).to_owned()).collect()
    }

    #[tokio::test]
    async fn waits_and_catches_up() {
        let soon = Duration::from_millis(20);
        let l = std::sync::Arc::new(Live::new(1000));
        assert_eq!(l.changed(None, soon).await, (1000, set(&[])));
        assert_eq!(l.changed(Some(1000), soon).await, (1000, set(&[])), "nothing happened");
        l.tell(set(&[]));
        l.tell(set(&["queue_tokens"]));
        l.tell(set(&["queue_tokens", "encounters"]));
        assert_eq!(l.changed(Some(1000), soon).await, (1002, set(&["encounters", "queue_tokens"])));
        assert_eq!(l.changed(Some(1001), soon).await.0, 1002);
        // Wakes the one who waits.
        let w = l.clone();
        let waiting = tokio::spawn(async move { w.changed(Some(1002), Duration::from_secs(20)).await });
        tokio::time::sleep(soon).await;
        l.tell(set(&["lab_orders"]));
        assert_eq!(waiting.await.unwrap(), (1003, set(&["lab_orders"])));
        // From another run of the server, or too long ago.
        assert_eq!(l.changed(Some(5000), soon).await, (1003, set(&[ALL])));
        assert_eq!(l.changed(Some(12), soon).await, (1003, set(&[ALL])));
        for _ in 0..KEEP {
            l.tell(set(&["x"]));
        }
        assert_eq!(l.changed(Some(1002), soon).await.1, set(&[ALL]));
        assert_eq!(l.changed(Some(1003), soon).await.1, set(&["x"]));
    }
}
