use crate::matcher::{entry_matches_artist, normalize_artist, normalize_title, split_artists};
use crate::proxy::ProxyManager;
use reqwest::header::{ETAG, IF_NONE_MATCH};
use reqwest::StatusCode;
use scraper::{Html, Selector};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use tokio::time::{interval, Duration};
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct TrackEntry {
    pub yandex_id: String,
    #[allow(dead_code)]
    pub title: String,
    #[allow(dead_code)]
    pub artists: Vec<String>,
    pub cover_url: Option<String>,
    pub norm_title: String,
    pub norm_artists: Vec<String>,
}

#[derive(Default)]
struct DbStore {
    tracks: Vec<TrackEntry>,
    by_title: HashMap<String, Vec<usize>>,
    etag: Option<String>,
    last_refreshed_unix: Option<u64>,
}

impl DbStore {
    fn replace(&mut self, tracks: Vec<TrackEntry>, etag: Option<String>) {
        let mut by_title: HashMap<String, Vec<usize>> = HashMap::with_capacity(tracks.len());
        for (idx, entry) in tracks.iter().enumerate() {
            if !entry.norm_title.is_empty() {
                by_title
                    .entry(entry.norm_title.clone())
                    .or_default()
                    .push(idx);
            }
        }
        self.tracks = tracks;
        self.by_title = by_title;
        if etag.is_some() {
            self.etag = etag;
        }
        self.last_refreshed_unix = Some(unix_now());
    }
}

pub struct TrackDatabase {
    store: RwLock<DbStore>,
    proxy: Arc<ProxyManager>,
    data_url: String,
    cache_path: PathBuf,
}

impl TrackDatabase {
    pub fn new(proxy: Arc<ProxyManager>, data_url: String, cache_path: PathBuf) -> Self {
        Self {
            store: RwLock::new(DbStore::default()),
            proxy,
            data_url,
            cache_path,
        }
    }

    pub async fn load_from_disk(&self) -> usize {
        let Ok(body) = tokio::fs::read_to_string(&self.cache_path).await else {
            return 0;
        };
        let parsed = parse_html(&body);
        if parsed.is_empty() {
            return 0;
        }
        let etag = tokio::fs::read_to_string(etag_path(&self.cache_path))
            .await
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let count = parsed.len();
        self.store.write().await.replace(parsed, etag);
        count
    }

    pub async fn refresh(&self, force: bool) -> Result<usize, String> {
        let current_etag = if force {
            None
        } else {
            let guard = self.store.read().await;
            if guard.tracks.is_empty() {
                None
            } else {
                guard.etag.clone()
            }
        };

        let client = self.proxy.general_client().await;
        let mut req = client.get(&self.data_url);
        if let Some(etag) = current_etag.as_deref() {
            req = req.header(IF_NONE_MATCH, etag);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("failed to fetch track database: {e}"))?;

        if resp.status() == StatusCode::NOT_MODIFIED {
            let mut guard = self.store.write().await;
            guard.last_refreshed_unix = Some(unix_now());
            return Ok(guard.tracks.len());
        }

        if !resp.status().is_success() {
            return Err(format!("database fetch returned status {}", resp.status()));
        }

        let new_etag = resp
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let body = resp
            .text()
            .await
            .map_err(|e| format!("failed to read database body: {e}"))?;

        let parsed = parse_html(&body);
        if parsed.is_empty() {
            return Err("parsed 0 tracks from database".to_string());
        }

        let count = parsed.len();
        self.store.write().await.replace(parsed, new_etag.clone());
        let _ = persist_disk_cache(&self.cache_path, &body, new_etag.as_deref()).await;
        Ok(count)
    }

    pub fn spawn_refresh_task(self: Arc<Self>, interval_secs: u64) {
        let secs = interval_secs.max(60);
        tokio::spawn(async move {
            let mut ticker = interval(Duration::from_secs(secs));
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match self.refresh(false).await {
                    Ok(count) => info!("refreshed track database: {count} tracks"),
                    Err(err) => warn!("scheduled database refresh failed: {err}"),
                }
            }
        });
    }

    pub async fn len(&self) -> usize {
        self.store.read().await.tracks.len()
    }

    pub async fn last_refreshed_unix(&self) -> Option<u64> {
        self.store.read().await.last_refreshed_unix
    }

    pub async fn find(&self, artist: &str, title: &str) -> Option<TrackEntry> {
        let target_title = normalize_title(title);
        if target_title.is_empty() {
            return None;
        }
        let query_artists = split_artists(artist);
        let full_query_artist = normalize_artist(artist);
        if query_artists.is_empty() && full_query_artist.is_empty() {
            return None;
        }

        let guard = self.store.read().await;
        let indices = guard.by_title.get(&target_title)?;
        for &idx in indices {
            if let Some(entry) = guard.tracks.get(idx) {
                if entry_matches_artist(&entry.norm_artists, &query_artists, &full_query_artist) {
                    return Some(entry.clone());
                }
            }
        }
        None
    }
}

fn etag_path(cache_path: &Path) -> PathBuf {
    let mut os = cache_path.as_os_str().to_os_string();
    os.push(".etag");
    PathBuf::from(os)
}

async fn persist_disk_cache(cache_path: &Path, html: &str, etag: Option<&str>) -> Result<(), String> {
    if let Some(parent) = cache_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("failed to create db cache dir: {e}"))?;
        }
    }
    let tmp = cache_path.with_extension("html.tmp");
    tokio::fs::write(&tmp, html)
        .await
        .map_err(|e| format!("failed to write temp db cache: {e}"))?;
    tokio::fs::rename(&tmp, cache_path)
        .await
        .map_err(|e| format!("failed to save db cache: {e}"))?;

    let ep = etag_path(cache_path);
    if let Some(tag) = etag {
        let _ = tokio::fs::write(&ep, tag).await;
    } else {
        let _ = tokio::fs::remove_file(&ep).await;
    }
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn parse_html(html: &str) -> Vec<TrackEntry> {
    let document = Html::parse_document(html);
    let tr_sel = Selector::parse("tr").expect("valid tr selector");
    let td_sel = Selector::parse("td").expect("valid td selector");
    let img_sel = Selector::parse("img").expect("valid img selector");
    let a_sel = Selector::parse("a").expect("valid a selector");

    let mut entries = Vec::new();

    for row in document.select(&tr_sel) {
        let cells: Vec<_> = row.select(&td_sel).collect();
        if cells.len() < 3 {
            continue;
        }

        let Some(track_link) = cells[1].select(&a_sel).next() else {
            continue;
        };
        let Some(href) = track_link.value().attr("href") else {
            continue;
        };
        let Some(yandex_id) = extract_track_id(href) else {
            continue;
        };

        let title = track_link.text().collect::<String>().trim().to_string();
        if title.is_empty() {
            continue;
        }

        let cover_url = cells[0]
            .select(&img_sel)
            .next()
            .and_then(|img| img.value().attr("src"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let artists: Vec<String> = cells[2]
            .select(&a_sel)
            .map(|a| a.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        if artists.is_empty() {
            continue;
        }

        let norm_title = normalize_title(&title);
        let norm_artists = artists
            .iter()
            .map(|a| normalize_artist(a))
            .filter(|s| !s.is_empty())
            .collect();

        entries.push(TrackEntry {
            yandex_id,
            title,
            artists,
            cover_url,
            norm_title,
            norm_artists,
        });
    }

    entries
}

fn extract_track_id(href: &str) -> Option<String> {
    let (_, rest) = href.split_once("/track/")?;
    let id = rest.split(['/', '?', '#']).next()?.trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tracks_and_ignores_artist_and_album_tables() {
        let sample = r#"
        <table><tbody>
            <tr>
                <td><img src="https://avatars.yandex.net/1/100x100"></td>
                <td><a href="https://music.yandex.ru/track/63104735">Отключили свет</a></td>
                <td><a href="https://music.yandex.ru/artist/1">ZOVetik</a>, <a href="https://music.yandex.ru/artist/2">Nemichieff</a></td>
            </tr>
            <tr>
                <td><img src="https://avatars.yandex.net/2/100x100"></td>
                <td><a href="https://music.yandex.ru/artist/7081546">zavet</a></td>
            </tr>
            <tr>
                <td><img src="https://avatars.yandex.net/3/100x100"></td>
                <td><a href="https://music.yandex.ru/album/24720439">Еби меня, малышка</a></td>
                <td><a href="https://music.yandex.ru/artist/10946087">CUPSIZE</a></td>
            </tr>
        </tbody></table>
        "#;

        let parsed = parse_html(sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].yandex_id, "63104735");
        assert_eq!(parsed[0].title, "Отключили свет");
        assert_eq!(parsed[0].artists, vec!["ZOVetik", "Nemichieff"]);
        assert_eq!(
            parsed[0].cover_url.as_deref(),
            Some("https://avatars.yandex.net/1/100x100")
        );
    }

    #[tokio::test]
    async fn persists_and_loads_offline_disk_cache_with_index() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_db_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cache_path = dir.join("fckcensor_cache.html");

        let sample = r#"
        <table><tbody>
            <tr>
                <td><img src="https://avatars.yandex.net/1/100x100"></td>
                <td><a href="https://music.yandex.ru/track/63104735">Отключили свет</a></td>
                <td><a href="https://music.yandex.ru/artist/1">ZOVetik</a>, <a href="https://music.yandex.ru/artist/2">Nemichieff</a></td>
            </tr>
        </tbody></table>
        "#;

        persist_disk_cache(&cache_path, sample, Some("W/\"abc123\""))
            .await
            .expect("persist db cache");

        let proxy = Arc::new(ProxyManager::load(dir.join("proxy.json"), None));
        let db = TrackDatabase::new(
            proxy,
            "https://example.invalid/README.md".to_string(),
            cache_path.clone(),
        );
        let loaded = db.load_from_disk().await;
        assert_eq!(loaded, 1);
        assert_eq!(db.len().await, 1);
        assert!(db.last_refreshed_unix().await.is_some());
        let hit = db.find("ZOVetik", "Отключили свет").await;
        assert_eq!(hit.as_ref().map(|h| h.yandex_id.as_str()), Some("63104735"));
        assert!(db.find("Other", "Отключили свет").await.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
