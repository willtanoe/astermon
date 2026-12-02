//! Bounded in-memory nonce replay cache for verified ActionEnvelopes.

use std::collections::HashMap;

const MAX_NONCES: usize = 4096;

#[derive(Debug, Default)]
pub struct NonceCache {
    seen: HashMap<String, i64>,
}

impl NonceCache {
    pub fn new() -> Self {
        Self {
            seen: HashMap::new(),
        }
    }

    /// Returns `true` if `nonce` is fresh (not seen and not empty), inserting it until `expires_at_ms`.
    pub fn check_and_insert(&mut self, nonce: &str, expires_at_ms: i64, now_ms: i64) -> bool {
        if nonce.trim().is_empty() {
            return false;
        }
        self.prune(now_ms);
        if self.seen.contains_key(nonce) {
            return false;
        }
        if self.seen.len() >= MAX_NONCES {
            if let Some(oldest_key) = self
                .seen
                .iter()
                .min_by_key(|(_, exp)| *exp)
                .map(|(k, _)| k.clone())
            {
                self.seen.remove(&oldest_key);
            }
        }
        self.seen.insert(nonce.to_string(), expires_at_ms);
        true
    }

    fn prune(&mut self, now_ms: i64) {
        self.seen.retain(|_, exp| *exp > now_ms);
    }
}
