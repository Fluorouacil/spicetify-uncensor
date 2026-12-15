use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_LANGUAGE, USER_AGENT};
use reqwest::{Client, Proxy};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::warn;

pub const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
pub const SEC_CH_UA: &str = "\"Chromium\";v=\"134\", \"Not:A-Brand\";v=\"24\", \"Google Chrome\";v=\"134\"";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProxyFileSettings {
    #[serde(default)]
    proxy: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProxyTestResponse {
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

pub struct ProxyManager {
    path: PathBuf,
    current_url: RwLock<Option<String>>,
    general_client: RwLock<Client>,
    sc_client: RwLock<Client>,
}

impl ProxyManager {
    pub fn load(path: PathBuf, fallback_proxy: Option<String>) -> Self {
        let from_file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<ProxyFileSettings>(&raw).ok())
            .map(|s| s.proxy);

        let candidate = from_file.unwrap_or(fallback_proxy);
        let validated = match validate_and_normalize_proxy(candidate.as_deref()) {
            Ok(v) => v,
            Err(err) => {
                warn!("ignoring invalid saved proxy setting ({err}), falling back to direct");
                None
            }
        };

        let (general, sc) = match build_clients(validated.as_deref()) {
            Ok(pair) => pair,
            Err(err) => {
                warn!("failed to build proxy clients ({err}), falling back to direct");
                build_clients(None).expect("failed to build direct HTTP clients")
            }
        };

        Self {
            path,
            current_url: RwLock::new(validated),
            general_client: RwLock::new(general),
            sc_client: RwLock::new(sc),
        }
    }

    pub async fn get_url(&self) -> Option<String> {
        self.current_url.read().await.clone()
    }

    pub async fn effective_url(&self) -> Option<String> {
        self.current_url
            .read()
            .await
            .as_deref()
            .map(to_effective_proxy_url)
    }

    pub async fn general_client(&self) -> Client {
        self.general_client.read().await.clone()
    }

    pub async fn sc_client(&self) -> Client {
        self.sc_client.read().await.clone()
    }

    pub async fn set_proxy(&self, raw: Option<String>) -> Result<Option<String>, String> {
        let normalized = validate_and_normalize_proxy(raw.as_deref())?;
        let (general, sc) = build_clients(normalized.as_deref())?;
        persist_proxy_file(&self.path, normalized.as_deref()).await?;

        *self.current_url.write().await = normalized.clone();
        *self.general_client.write().await = general;
        *self.sc_client.write().await = sc;

        Ok(normalized)
    }

    pub async fn test_proxy(raw: Option<String>) -> Result<ProxyTestResponse, String> {
        let normalized = validate_and_normalize_proxy(raw.as_deref())?;
        let client = build_sc_client(normalized.as_deref(), Duration::from_secs(8))?;

        let started = Instant::now();
        let resp = client.get("https://soundcloud.com").send().await;
        let latency_ms = started.elapsed().as_millis() as u64;

        match resp {
            Ok(r) => {
                let code = r.status().as_u16();
                let ok = r.status().is_success() || r.status().is_redirection();
                Ok(ProxyTestResponse {
                    ok,
                    status: Some(code),
                    latency_ms,
                    error: if ok {
                        None
                    } else {
                        Some(format!("HTTP {code}"))
                    },
                })
            }
            Err(err) => Ok(ProxyTestResponse {
                ok: false,
                status: None,
                latency_ms,
                error: Some(err.to_string()),
            }),
        }
    }
}

pub fn validate_and_normalize_proxy(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };

    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(
            "прокси должен начинаться с http://, https://, socks5:// или socks5h://".to_string(),
        );
    };

    let scheme_lower = scheme.to_ascii_lowercase();
    if !matches!(
        scheme_lower.as_str(),
        "http" | "https" | "socks5" | "socks5h"
    ) {
        return Err(
            "поддерживаются только схемы http://, https://, socks5:// и socks5h://".to_string(),
        );
    }

    if rest.trim().is_empty() || rest.chars().any(char::is_whitespace) {
        return Err("некорректный адрес прокси".to_string());
    }

    let normalized = format!("{scheme_lower}://{rest}");
    let effective = to_effective_proxy_url(&normalized);
    Proxy::all(&effective).map_err(|e| format!("некорректный URL прокси: {e}"))?;
    Ok(Some(normalized))
}

pub fn to_effective_proxy_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("socks5://") {
        format!("socks5h://{rest}")
    } else {
        url.to_string()
    }
}

fn build_clients(proxy_url: Option<&str>) -> Result<(Client, Client), String> {
    let general = build_general_client(proxy_url, Duration::from_secs(30))?;
    let sc = build_sc_client(proxy_url, Duration::from_secs(15))?;
    Ok((general, sc))
}

fn apply_proxy(
    mut builder: reqwest::ClientBuilder,
    proxy_url: Option<&str>,
) -> Result<reqwest::ClientBuilder, String> {
    if let Some(url) = proxy_url {
        let effective = to_effective_proxy_url(url);
        let proxy = Proxy::all(&effective).map_err(|e| format!("invalid proxy '{url}': {e}"))?;
        builder = builder.proxy(proxy);
    }
    Ok(builder)
}

fn build_general_client(proxy_url: Option<&str>, timeout: Duration) -> Result<Client, String> {
    let builder = Client::builder()
        .timeout(timeout)
        .user_agent("spicetify-uncensor/0.1");
    apply_proxy(builder, proxy_url)?
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))
}

fn build_sc_client(proxy_url: Option<&str>, timeout: Duration) -> Result<Client, String> {
    let mut defaults = HeaderMap::new();
    defaults.insert(USER_AGENT, HeaderValue::from_static(CHROME_UA));
    defaults.insert(
        ACCEPT_LANGUAGE,
        HeaderValue::from_static("ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7"),
    );
    defaults.insert("Sec-Ch-Ua", HeaderValue::from_static(SEC_CH_UA));
    defaults.insert("Sec-Ch-Ua-Mobile", HeaderValue::from_static("?0"));
    defaults.insert(
        "Sec-Ch-Ua-Platform",
        HeaderValue::from_static("\"Windows\""),
    );

    let builder = Client::builder()
        .default_headers(defaults)
        .gzip(true)
        .deflate(true)
        .timeout(timeout);
    apply_proxy(builder, proxy_url)?
        .build()
        .map_err(|e| format!("failed to build SoundCloud HTTP client: {e}"))
}

async fn persist_proxy_file(path: &Path, proxy: Option<&str>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("failed to create proxy settings dir: {e}"))?;
        }
    }
    let payload = ProxyFileSettings {
        proxy: proxy.map(ToString::to_string),
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("failed to serialize proxy settings: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    tokio::fs::write(&tmp, json)
        .await
        .map_err(|e| format!("failed to write temp proxy settings: {e}"))?;
    tokio::fs::rename(&tmp, path)
        .await
        .map_err(|e| format!("failed to save proxy settings: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_http_https_and_socks5_urls() {
        assert_eq!(validate_and_normalize_proxy(None), Ok(None));
        assert_eq!(validate_and_normalize_proxy(Some("   ")), Ok(None));
        assert_eq!(
            validate_and_normalize_proxy(Some("HTTP://127.0.0.1:8080")),
            Ok(Some("http://127.0.0.1:8080".to_string()))
        );
        assert_eq!(
            validate_and_normalize_proxy(Some("socks5://user:pass@127.0.0.1:1080")),
            Ok(Some("socks5://user:pass@127.0.0.1:1080".to_string()))
        );
        assert_eq!(
            validate_and_normalize_proxy(Some("socks5h://127.0.0.1:9050")),
            Ok(Some("socks5h://127.0.0.1:9050".to_string()))
        );

        assert!(validate_and_normalize_proxy(Some("127.0.0.1:1080")).is_err());
        assert!(validate_and_normalize_proxy(Some("ftp://127.0.0.1:21")).is_err());
        assert!(validate_and_normalize_proxy(Some("socks5://")).is_err());
    }

    #[test]
    fn upgrades_socks5_to_socks5h_for_remote_dns() {
        assert_eq!(
            to_effective_proxy_url("socks5://127.0.0.1:1080"),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            to_effective_proxy_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080"
        );
    }

    #[tokio::test]
    async fn persists_and_reloads_proxy_settings() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_proxy_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("proxy_settings.json");

        let mgr = ProxyManager::load(path.clone(), None);
        assert_eq!(mgr.get_url().await, None);

        let saved = mgr
            .set_proxy(Some("socks5://127.0.0.1:1080".to_string()))
            .await
            .expect("set socks5 proxy");
        assert_eq!(saved.as_deref(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(
            mgr.effective_url().await.as_deref(),
            Some("socks5h://127.0.0.1:1080")
        );

        let reloaded = ProxyManager::load(path.clone(), None);
        assert_eq!(
            reloaded.get_url().await.as_deref(),
            Some("socks5://127.0.0.1:1080")
        );

        reloaded.set_proxy(None).await.expect("clear proxy");
        let reloaded_cleared = ProxyManager::load(path, Some("http://fallback:8080".into()));
        assert_eq!(reloaded_cleared.get_url().await, None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
