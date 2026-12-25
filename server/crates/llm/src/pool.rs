use crate::Client;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Hands out one client per address, key and protocol, so requests to one
/// server share their connections.
#[derive(Debug, Default)]
pub struct Pool(Mutex<HashMap<String, Arc<Client>>>);

/// The identity of a client. A changed address, key or protocol is another one.
pub fn key(base_url: &str, token: &str, protocol: &str) -> String {
    format!("{}\0{token}\0{protocol}", base_url.trim_end_matches('/'))
}

impl Pool {
    pub fn new() -> Self {
        Self::default()
    }

    fn clients(&self) -> MutexGuard<'_, HashMap<String, Arc<Client>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, base_url: &str, token: &str, protocol: &str) -> Arc<Client> {
        self.clients()
            .entry(key(base_url, token, protocol))
            .or_insert_with(|| Arc::new(Client::new(base_url, token, protocol)))
            .clone()
    }

    /// Drops every client whose key is not in the list, closing the
    /// connections it was holding.
    pub fn retain(&self, live: &[String]) {
        self.clients().retain(|k, c| {
            let keep = live.contains(k);
            if !keep {
                c.close_idle();
            }
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_a_client() {
        let p = Pool::new();
        let a = p.get("http://one.example", "k", "one");
        assert!(Arc::ptr_eq(&a, &p.get("http://one.example", "k", "one")));
        assert!(Arc::ptr_eq(&a, &p.get("http://one.example/", "k", "one")));
    }

    #[test]
    fn separates_addresses_and_keys() {
        let p = Pool::new();
        let base = p.get("http://one.example", "k", "one");
        for (url, token, protocol) in [
            ("http://two.example", "k", "one"),
            ("http://one.example", "other", "one"),
            ("http://one.example", "k", "two"),
        ] {
            assert!(!Arc::ptr_eq(&base, &p.get(url, token, protocol)));
        }
    }

    #[test]
    fn retain_drops() {
        let p = Pool::new();
        let kept = p.get("http://one.example", "", "one");
        p.get("http://two.example", "", "one");
        p.retain(&[key("http://one.example", "", "one")]);
        assert_eq!(p.clients().len(), 1);
        assert!(Arc::ptr_eq(&kept, &p.get("http://one.example", "", "one")));
    }
}
