//! Application configuration (port of `app/config.py`).

use std::path::PathBuf;

const DEFAULT_DATABASE_URL: &str = "postgresql://user:password@localhost:5432/data_visualizer";

#[derive(Debug, Clone)]
pub struct Settings {
    pub database_url: String,
    pub host: String,
    pub port: u16,
    pub debug: bool,
    pub app_name: String,
    pub app_version: String,
    pub app_description: String,
    pub redis_url: Option<String>,
    pub redis_ttl_seconds: u64,
    pub ui_auth_token: Option<String>,
    pub auth_disabled: bool,
    pub freshness_webhook: Option<String>,
    pub cors_origins: Vec<String>,
    pub trusted_hosts: Vec<String>,
    pub static_dir: PathBuf,
    pub db_pool_size: u32,
    pub db_pool_timeout_secs: u64,
}

fn non_empty(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.is_empty())
}

impl Settings {
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(&|k| std::env::var(k).ok())
    }

    /// Build settings from an arbitrary lookup (keeps tests independent of the process env).
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let int = |name: &str, default: i64| -> Result<i64, String> {
            match get(name) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("invalid literal for int() in {name}: {v:?}")),
            }
        };
        let port = int("PORT", 8000)?;
        let port = u16::try_from(port).map_err(|_| format!("PORT out of range: {port}"))?;
        let list = |name: &str, default: &str| -> Vec<String> {
            get(name)
                .unwrap_or_else(|| default.to_string())
                .split(',')
                .map(String::from)
                .collect()
        };
        Ok(Settings {
            database_url: get("DATABASE_URL").unwrap_or_else(|| DEFAULT_DATABASE_URL.into()),
            host: get("HOST").unwrap_or_else(|| "127.0.0.1".into()),
            port,
            debug: get("DEBUG")
                .unwrap_or_else(|| "False".into())
                .to_lowercase()
                == "true",
            app_name: "Data Visualizer".into(),
            app_version: "2.0.0".into(),
            app_description: "PostgreSQL-backed data visualization and exploration platform".into(),
            redis_url: non_empty(get("REDIS_URL")),
            redis_ttl_seconds: int("REDIS_TTL_SECONDS", 30)?.max(0) as u64,
            ui_auth_token: non_empty(get("UI_AUTH_TOKEN")),
            auth_disabled: get("AUTH_DISABLED")
                .unwrap_or_else(|| "false".into())
                .to_lowercase()
                == "true",
            freshness_webhook: non_empty(get("FRESHNESS_WEBHOOK")),
            cors_origins: list(
                "CORS_ORIGINS",
                "http://localhost,http://localhost:8000,http://127.0.0.1,http://127.0.0.1:8000",
            ),
            trusted_hosts: list("TRUSTED_HOSTS", "localhost,127.0.0.1"),
            static_dir: PathBuf::from(get("STATIC_DIR").unwrap_or_else(|| "static".into())),
            db_pool_size: int("DB_POOL_SIZE", 10)?.max(1) as u32,
            db_pool_timeout_secs: int("DB_POOL_TIMEOUT", 30)?.max(1) as u64,
        })
    }

    pub fn is_loopback(&self) -> bool {
        matches!(self.host.trim(), "127.0.0.1" | "localhost" | "::1")
    }

    /// Secure bind check (#48): refuse a non-loopback bind while auth is
    /// disabled, or while `UI_AUTH_TOKEN` is unset (the auth gate is then
    /// inactive, so the UI and API, including the SQL runner, would be open
    /// to the network).
    pub fn check_bind(&self) -> Result<(), String> {
        if self.is_loopback() {
            return Ok(());
        }
        if self.auth_disabled {
            return Err(format!(
                "Refusing to bind HOST={} with AUTH_DISABLED=true. Set UI_AUTH_TOKEN and \
                 AUTH_DISABLED=false, or use HOST=127.0.0.1.",
                self.host.trim()
            ));
        }
        if self.ui_auth_token.is_none() {
            return Err(format!(
                "Refusing to bind HOST={} with UI_AUTH_TOKEN unset: the UI and API would be \
                 open to the network. Set UI_AUTH_TOKEN, or use HOST=127.0.0.1.",
                self.host.trim()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_loopback_auth_on() {
        // #48: no HOST / AUTH_DISABLED in the environment => loopback, auth enabled
        let s = Settings::from_lookup(&|_| None).unwrap();
        assert_eq!(s.host, "127.0.0.1");
        assert!(!s.auth_disabled);
        assert!(s.check_bind().is_ok());
    }

    #[test]
    fn refuses_public_bind_with_auth_disabled() {
        let env = |k: &str| match k {
            "HOST" => Some("0.0.0.0".to_string()),
            "AUTH_DISABLED" => Some("TRUE".to_string()),
            _ => None,
        };
        let s = Settings::from_lookup(&env).unwrap();
        assert!(s.auth_disabled);
        assert!(s.check_bind().is_err());
        let env2 = |k: &str| match k {
            "HOST" => Some("0.0.0.0".to_string()),
            "UI_AUTH_TOKEN" => Some("t".to_string()),
            _ => None,
        };
        assert!(Settings::from_lookup(&env2).unwrap().check_bind().is_ok());
        let env3 = |k: &str| match k {
            "HOST" => Some(" localhost ".to_string()),
            "AUTH_DISABLED" => Some("true".to_string()),
            _ => None,
        };
        assert!(Settings::from_lookup(&env3).unwrap().check_bind().is_ok());
    }

    #[test]
    fn refuses_public_bind_without_a_token() {
        for host in ["0.0.0.0", "192.168.1.5", "::"] {
            let env = |k: &str| (k == "HOST").then(|| host.to_string());
            let s = Settings::from_lookup(&env).unwrap();
            assert!(s.ui_auth_token.is_none() && !s.auth_disabled);
            let err = s.check_bind().unwrap_err();
            assert!(err.contains("UI_AUTH_TOKEN unset"), "{err}");
        }
        // An empty token counts as unset.
        let env = |k: &str| match k {
            "HOST" => Some("0.0.0.0".to_string()),
            "UI_AUTH_TOKEN" => Some(String::new()),
            _ => None,
        };
        assert!(Settings::from_lookup(&env).unwrap().check_bind().is_err());
        // Loopback without a token stays allowed.
        for host in ["127.0.0.1", "localhost", "::1"] {
            let env = |k: &str| (k == "HOST").then(|| host.to_string());
            assert!(Settings::from_lookup(&env).unwrap().check_bind().is_ok());
        }
    }

    #[test]
    fn empty_token_is_none_and_bad_port_errors() {
        let env = |k: &str| match k {
            "UI_AUTH_TOKEN" => Some(String::new()),
            "PORT" => Some("nope".into()),
            _ => None,
        };
        assert!(Settings::from_lookup(&env).is_err());
        let env = |k: &str| (k == "UI_AUTH_TOKEN").then(String::new);
        assert!(Settings::from_lookup(&env).unwrap().ui_auth_token.is_none());
    }
}
