use crate::models::UsageSnapshot;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

struct CacheEntry {
    snapshot: UsageSnapshot,
    expires_at: Instant,
}

#[derive(Default)]
pub struct UsageCache {
    entries: RwLock<HashMap<String, CacheEntry>>,
}

impl UsageCache {
    pub async fn get(&self, account_id: &str) -> Option<UsageSnapshot> {
        let guard = self.entries.read().await;
        let entry = guard.get(account_id)?;
        if Instant::now() < entry.expires_at {
            let mut snap = entry.snapshot.clone();
            snap.cached = true;
            Some(snap)
        } else {
            None
        }
    }

    pub async fn put(&self, account_id: String, snapshot: UsageSnapshot, ttl_secs: u64) {
        if ttl_secs == 0 {
            return;
        }
        let mut guard = self.entries.write().await;
        guard.insert(
            account_id,
            CacheEntry {
                snapshot,
                expires_at: Instant::now() + Duration::from_secs(ttl_secs),
            },
        );
    }

    pub async fn invalidate(&self, account_id: &str) {
        let mut guard = self.entries.write().await;
        guard.remove(account_id);
    }
}
