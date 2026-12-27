use crate::matcher::{
    entry_matches_artist, normalize_artist, normalize_exact, normalize_title, split_artists,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::RwLock;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExcludedTrackDto {
    pub artist: String,
    pub title: String,
}

#[derive(Debug, Clone)]
struct ExcludedTrack {
    artist: String,
    title: String,
    norm_title: String,
    norm_artists: Vec<String>,
}

impl ExcludedTrack {
    fn new(artist: String, title: String) -> Self {
        let norm_title = normalize_title(&title);
        let norm_artists = split_artists(&artist);
        Self {
            artist,
            title,
            norm_title,
            norm_artists,
        }
    }

    fn matches(&self, artist: &str, title: &str) -> bool {
        matches_key(&self.norm_title, &self.norm_artists, artist, title)
    }
}

pub struct ExcludedTrackList {
    path: PathBuf,
    tracks: RwLock<Vec<ExcludedTrack>>,
}

impl ExcludedTrackList {
    pub fn load(path: PathBuf) -> Self {
        let tracks = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<ExcludedTrackDto>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.artist.trim().is_empty() && !t.title.trim().is_empty())
            .map(|t| ExcludedTrack::new(t.artist, t.title))
            .collect();

        Self {
            path,
            tracks: RwLock::new(tracks),
        }
    }

    pub async fn contains(&self, artist: &str, title: &str) -> bool {
        self.tracks
            .read()
            .await
            .iter()
            .any(|t| t.matches(artist, title))
    }

    pub async fn len(&self) -> usize {
        self.tracks.read().await.len()
    }

    pub async fn list(&self) -> Vec<ExcludedTrackDto> {
        self.tracks
            .read()
            .await
            .iter()
            .map(|t| ExcludedTrackDto {
                artist: t.artist.clone(),
                title: t.title.clone(),
            })
            .collect()
    }

    pub async fn add(&self, artist: String, title: String) -> Result<(bool, usize), String> {
        let artist = artist.trim().to_string();
        let title = title.trim().to_string();
        if artist.is_empty() || title.is_empty() {
            return Err("artist and title must not be empty".to_string());
        }

        let mut guard = self.tracks.write().await;
        if guard.iter().any(|t| t.matches(&artist, &title)) {
            return Ok((false, guard.len()));
        }

        guard.push(ExcludedTrack::new(artist, title));
        let dtos: Vec<ExcludedTrackDto> = guard
            .iter()
            .map(|t| ExcludedTrackDto {
                artist: t.artist.clone(),
                title: t.title.clone(),
            })
            .collect();
        persist_json(&self.path, &dtos).await?;
        Ok((true, guard.len()))
    }

    pub async fn remove(&self, artist: &str, title: &str) -> Result<(bool, usize), String> {
        let mut guard = self.tracks.write().await;
        let before = guard.len();
        guard.retain(|t| !t.matches(artist, title));
        let removed = guard.len() < before;
        if removed {
            let dtos: Vec<ExcludedTrackDto> = guard
                .iter()
                .map(|t| ExcludedTrackDto {
                    artist: t.artist.clone(),
                    title: t.title.clone(),
                })
                .collect();
            persist_json(&self.path, &dtos).await?;
        }
        Ok((removed, guard.len()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrackOverrideDto {
    pub artist: String,
    pub title: String,
    pub soundcloud_url: String,
    #[serde(default)]
    pub sc_title: Option<String>,
    #[serde(default)]
    pub sc_artist: Option<String>,
}

#[derive(Debug, Clone)]
struct TrackOverride {
    dto: TrackOverrideDto,
    exact_title: String,
    exact_artist: String,
    norm_title: String,
    norm_artists: Vec<String>,
    sorted_artists: Vec<String>,
}

impl TrackOverride {
    fn new(dto: TrackOverrideDto) -> Self {
        let exact_title = normalize_exact(&dto.title);
        let exact_artist = normalize_exact(&dto.artist);
        let norm_title = normalize_title(&dto.title);
        let norm_artists = split_artists(&dto.artist);
        let mut sorted_artists = norm_artists.clone();
        sorted_artists.sort();
        sorted_artists.dedup();
        Self {
            dto,
            exact_title,
            exact_artist,
            norm_title,
            norm_artists,
            sorted_artists,
        }
    }

    fn matches_exact(&self, artist: &str, title: &str) -> bool {
        let target_title = normalize_exact(title);
        if target_title.is_empty() || self.exact_title != target_title {
            return false;
        }
        let target_artist = normalize_exact(artist);
        if !target_artist.is_empty() && self.exact_artist == target_artist {
            return true;
        }
        let mut q_artists = split_artists(artist);
        if q_artists.is_empty() || self.sorted_artists.is_empty() {
            return false;
        }
        q_artists.sort();
        q_artists.dedup();
        self.sorted_artists == q_artists
    }

    fn matches_loose(&self, artist: &str, title: &str) -> bool {
        matches_key(&self.norm_title, &self.norm_artists, artist, title)
            && !title_variant_conflicts(&self.dto.title, title)
    }
}

pub struct TrackOverrideList {
    path: PathBuf,
    items: RwLock<Vec<TrackOverride>>,
}

impl TrackOverrideList {
    pub fn load(path: PathBuf) -> Self {
        let items = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<TrackOverrideDto>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut t| {
                if t.artist.trim().is_empty() || t.title.trim().is_empty() {
                    return None;
                }
                t.soundcloud_url = normalize_soundcloud_url(&t.soundcloud_url)?;
                Some(TrackOverride::new(t))
            })
            .collect();

        Self {
            path,
            items: RwLock::new(items),
        }
    }

    pub async fn get(&self, artist: &str, title: &str) -> Option<TrackOverrideDto> {
        let guard = self.items.read().await;
        if let Some(exact) = guard.iter().find(|t| t.matches_exact(artist, title)) {
            return Some(exact.dto.clone());
        }
        guard
            .iter()
            .find(|t| t.matches_loose(artist, title))
            .map(|t| t.dto.clone())
    }

    pub async fn len(&self) -> usize {
        self.items.read().await.len()
    }

    pub async fn list(&self) -> Vec<TrackOverrideDto> {
        self.items
            .read()
            .await
            .iter()
            .map(|t| t.dto.clone())
            .collect()
    }

    pub async fn set(&self, mut dto: TrackOverrideDto) -> Result<usize, String> {
        dto.artist = dto.artist.trim().to_string();
        dto.title = dto.title.trim().to_string();
        if dto.artist.is_empty() || dto.title.is_empty() {
            return Err("artist and title must not be empty".to_string());
        }
        dto.soundcloud_url = normalize_soundcloud_url(&dto.soundcloud_url).ok_or_else(|| {
            "soundcloud_url must be a valid https://soundcloud.com/... link".to_string()
        })?;

        let mut guard = self.items.write().await;
        guard.retain(|t| !t.matches_exact(&dto.artist, &dto.title));
        guard.push(TrackOverride::new(dto));

        let dtos: Vec<TrackOverrideDto> = guard.iter().map(|t| t.dto.clone()).collect();
        persist_json(&self.path, &dtos).await?;
        Ok(guard.len())
    }

    pub async fn remove(&self, artist: &str, title: &str) -> Result<(bool, usize), String> {
        let mut guard = self.items.write().await;
        let before = guard.len();
        guard.retain(|t| !t.matches_exact(artist, title));
        if guard.len() == before {
            guard.retain(|t| !t.matches_loose(artist, title));
        }
        let removed = guard.len() < before;
        if removed {
            let dtos: Vec<TrackOverrideDto> = guard.iter().map(|t| t.dto.clone()).collect();
            persist_json(&self.path, &dtos).await?;
        }
        Ok((removed, guard.len()))
    }
}

const OVERRIDE_VARIANT_MARKERS: &[&str] = &[
    "remix",
    "rmx",
    "slowed",
    "speed up",
    "sped up",
    "nightcore",
    "reverb",
    "acoustic",
    "live",
    "cover",
    "кавер",
    "instrumental",
    "инструментал",
    "minus",
    "минус",
    "karaoke",
    "vip",
    "edit",
    "radio",
    "demo",
    "version",
    "версия",
];

fn title_variant_conflicts(a: &str, b: &str) -> bool {
    let norm_a = format!(" {} ", normalize_exact(a));
    let norm_b = format!(" {} ", normalize_exact(b));
    OVERRIDE_VARIANT_MARKERS.iter().any(|marker| {
        let needle = format!(" {marker} ");
        norm_a.contains(&needle) != norm_b.contains(&needle)
    })
}

pub fn normalize_soundcloud_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "https" && scheme_lower != "http" {
        return None;
    }

    // Strip query string and fragment
    let without_frag = rest.split('#').next().unwrap_or(rest);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let (host_raw, path_raw) = without_query.split_once('/')?;

    let host_lower = host_raw.to_ascii_lowercase();
    let canonical_host = match host_lower.as_str() {
        "soundcloud.com" | "www.soundcloud.com" => "soundcloud.com",
        "m.soundcloud.com" => "m.soundcloud.com",
        "on.soundcloud.com" => "on.soundcloud.com",
        _ => return None,
    };

    let path = path_raw.trim_matches('/');
    if path.is_empty() {
        return None;
    }

    Some(format!("https://{canonical_host}/{path}"))
}

pub fn is_valid_soundcloud_url(raw: &str) -> bool {
    normalize_soundcloud_url(raw).is_some()
}

fn matches_key(norm_title: &str, norm_artists: &[String], artist: &str, title: &str) -> bool {
    let target_title = normalize_title(title);
    if target_title.is_empty() || norm_title != target_title {
        return false;
    }
    let query_artists = split_artists(artist);
    let full_query = normalize_artist(artist);
    if query_artists.is_empty() && full_query.is_empty() {
        return false;
    }
    entry_matches_artist(norm_artists, &query_artists, &full_query)
}

async fn persist_json<T: Serialize>(path: &Path, items: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("failed to create directory: {e}"))?;
        }
    }

    let json = serde_json::to_string_pretty(items)
        .map_err(|e| format!("failed to serialize json: {e}"))?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), seq));
    tokio::fs::write(&tmp, json)
        .await
        .map_err(|e| format!("failed to write temp json: {e}"))?;
    tokio::fs::rename(&tmp, path)
        .await
        .map_err(|e| format!("failed to save json: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn excluded_tracks_add_persist_and_remove() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_excl_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("excluded_tracks.json");

        let list = ExcludedTrackList::load(path.clone());
        let (added, count) = list
            .add("CUPSIZE".to_string(), "ты уебалась головой".to_string())
            .await
            .expect("add");
        assert!(added);
        assert_eq!(count, 1);

        let reloaded = ExcludedTrackList::load(path.clone());
        assert!(reloaded.contains("CUPSIZE", "ты уебалась головой").await);
        assert_eq!(reloaded.len().await, 1);

        let (removed, count_after) = reloaded
            .remove("CUPSIZE", "ты уебалась головой")
            .await
            .expect("remove");
        assert!(removed);
        assert_eq!(count_after, 0);
        assert!(!reloaded.contains("CUPSIZE", "ты уебалась головой").await);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn overrides_validate_url_persist_and_replace() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_ovr_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("track_overrides.json");

        let list = TrackOverrideList::load(path.clone());
        assert!(list
            .set(TrackOverrideDto {
                artist: "Artist".into(),
                title: "Track".into(),
                soundcloud_url: "https://youtube.com/watch?v=123".into(),
                sc_title: None,
                sc_artist: None,
            })
            .await
            .is_err());

        let count = list
            .set(TrackOverrideDto {
                artist: "ЛСП".into(),
                title: "Звёзды".into(),
                soundcloud_url: "https://soundcloud.com/lsp/zvezdy".into(),
                sc_title: Some("Звёзды (Оригинал)".into()),
                sc_artist: Some("reup".into()),
            })
            .await
            .expect("set override");
        assert_eq!(count, 1);

        let reloaded = TrackOverrideList::load(path.clone());
        let got = reloaded.get("ЛСП", "Звезды").await.expect("get override");
        assert_eq!(got.soundcloud_url, "https://soundcloud.com/lsp/zvezdy");

        let (removed, _) = reloaded.remove("ЛСП", "Звёзды").await.expect("remove");
        assert!(removed);
        assert!(reloaded.get("ЛСП", "Звёзды").await.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_soundcloud_urls() {
        assert_eq!(
            normalize_soundcloud_url("http://www.soundcloud.com/artist/track/?si=abc&utm_source=x#t=10"),
            Some("https://soundcloud.com/artist/track".to_string())
        );
        assert_eq!(
            normalize_soundcloud_url("HTTPS://M.SOUNDCLOUD.COM/artist/track/"),
            Some("https://m.soundcloud.com/artist/track".to_string())
        );
        assert_eq!(
            normalize_soundcloud_url("https://on.soundcloud.com/AbCdE?si=123"),
            Some("https://on.soundcloud.com/AbCdE".to_string())
        );
        assert_eq!(normalize_soundcloud_url("https://soundcloud.com/"), None);
        assert_eq!(normalize_soundcloud_url("https://youtube.com/watch?v=1"), None);
        assert_eq!(normalize_soundcloud_url("https://soundcloud.com/a b"), None);
        assert!(is_valid_soundcloud_url("https://www.soundcloud.com/user/song"));
    }

    #[tokio::test]
    async fn overrides_distinguish_remix_from_original() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_ovr_remix_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("track_overrides.json");

        let list = TrackOverrideList::load(path);
        list.set(TrackOverrideDto {
            artist: "Artist".into(),
            title: "Song".into(),
            soundcloud_url: "https://www.soundcloud.com/a/song?si=111".into(),
            sc_title: None,
            sc_artist: None,
        })
        .await
        .expect("set original");

        list.set(TrackOverrideDto {
            artist: "Artist".into(),
            title: "Song (Remix)".into(),
            soundcloud_url: "https://soundcloud.com/a/song-remix".into(),
            sc_title: None,
            sc_artist: None,
        })
        .await
        .expect("set remix");

        assert_eq!(list.len().await, 2);
        assert_eq!(
            list.get("Artist", "Song").await.map(|o| o.soundcloud_url),
            Some("https://soundcloud.com/a/song".to_string())
        );
        assert_eq!(
            list.get("Artist", "Song (Remix)").await.map(|o| o.soundcloud_url),
            Some("https://soundcloud.com/a/song-remix".to_string())
        );
        assert_eq!(
            list.get("Artist", "Song (Slowed)").await.map(|o| o.soundcloud_url),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
