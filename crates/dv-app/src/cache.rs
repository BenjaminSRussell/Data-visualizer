//! Optional Redis cache for dataset queries (port of `app/cache.py`, #26).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::pyfmt::py_dumps;

enum Conn {
    Uninit,
    Ready(redis::Connection),
    Failed,
}

pub struct Cache {
    url: Option<String>,
    ttl: u64,
    conn: Mutex<Conn>,
    hits: AtomicU64,
    misses: AtomicU64,
}

/// `dv:{prefix}:{sha256(json.dumps(payload, sort_keys=True))[:24]}`
pub fn cache_key(prefix: &str, payload: &Value) -> String {
    let raw = py_dumps(payload, true);
    let digest = Sha256::digest(raw.as_bytes());
    format!("dv:{prefix}:{}", &hex::encode(digest)[..24])
}

impl Cache {
    pub fn new(url: Option<String>, ttl: u64) -> Arc<Cache> {
        Arc::new(Cache {
            url,
            ttl,
            conn: Mutex::new(Conn::Uninit),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        })
    }

    pub fn configured(&self) -> bool {
        self.url.is_some()
    }

    pub fn stats(&self) -> Value {
        json!({"hits": self.hits.load(Ordering::Relaxed), "misses": self.misses.load(Ordering::Relaxed)})
    }

    /// Run `f` against the (lazily connected) Redis connection; `None` when unavailable.
    fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut redis::Connection) -> redis::RedisResult<T>,
    ) -> Option<redis::RedisResult<T>> {
        let url = self.url.as_ref()?;
        let mut g = self.conn.lock().ok()?;
        if matches!(*g, Conn::Uninit) {
            let made = redis::Client::open(url.as_str()).and_then(|c| {
                let mut conn = c.get_connection()?;
                redis::cmd("PING").query::<String>(&mut conn)?;
                Ok(conn)
            });
            *g = match made {
                Ok(c) => Conn::Ready(c),
                Err(e) => {
                    tracing::warn!("Redis unavailable: {e}");
                    Conn::Failed
                }
            };
        }
        match &mut *g {
            Conn::Ready(c) => Some(f(c)),
            _ => None,
        }
    }

    pub fn get_json_blocking(&self, key: &str) -> Option<Value> {
        if self.url.is_none() {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let got = self.with_conn(|c| redis::cmd("GET").arg(key).query::<Option<String>>(c));
        match got {
            Some(Ok(Some(s))) => match serde_json::from_str(&s) {
                Ok(v) => {
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    Some(v)
                }
                Err(_) => {
                    self.misses.fetch_add(1, Ordering::Relaxed);
                    None
                }
            },
            _ => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn set_json_blocking(&self, key: &str, value: &Value) {
        let ttl = if self.ttl == 0 { 30 } else { self.ttl };
        let body = value.to_string();
        if let Some(Err(e)) = self.with_conn(|c| {
            redis::cmd("SETEX")
                .arg(key)
                .arg(ttl)
                .arg(&body)
                .query::<()>(c)
        }) {
            tracing::warn!("Redis set failed: {e}");
        }
    }

    pub async fn get_json(self: &Arc<Self>, key: String) -> Option<Value> {
        if self.url.is_none() {
            return self.get_json_blocking(&key);
        }
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.get_json_blocking(&key))
            .await
            .ok()
            .flatten()
    }

    pub async fn set_json(self: &Arc<Self>, key: String, value: Value) {
        if self.url.is_none() {
            return;
        }
        let me = self.clone();
        let _ = tokio::task::spawn_blocking(move || me.set_json_blocking(&key, &value)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_stable_and_prefixed() {
        let p = json!({"name": "urls", "limit": 100, "offset": 0, "filters": {}});
        let k = cache_key("dataset", &p);
        assert!(k.starts_with("dv:dataset:"));
        assert_eq!(k.len(), "dv:dataset:".len() + 24);
        // key order of the payload must not matter (sort_keys=True)
        let p2 = json!({"filters": {}, "offset": 0, "limit": 100, "name": "urls"});
        assert_eq!(k, cache_key("dataset", &p2));
        // sha256 of the python-style dump
        let digest =
            Sha256::digest(br#"{"filters": {}, "limit": 100, "name": "urls", "offset": 0}"#);
        assert_eq!(&k["dv:dataset:".len()..], &hex::encode(digest)[..24]);
    }

    #[tokio::test]
    async fn disabled_cache_counts_misses() {
        let c = Cache::new(None, 30);
        assert!(c.get_json("k".into()).await.is_none());
        c.set_json("k".into(), json!(1)).await;
        assert!(c.get_json("k".into()).await.is_none());
        assert_eq!(c.stats(), json!({"hits": 0, "misses": 2}));
        assert!(!c.configured());
    }

    #[tokio::test]
    async fn unreachable_redis_degrades_to_miss() {
        let c = Cache::new(Some("redis://127.0.0.1:1/".into()), 30);
        assert!(c.get_json("k".into()).await.is_none());
        c.set_json("k".into(), json!(1)).await;
        assert_eq!(c.stats()["misses"], 1);
    }
}
