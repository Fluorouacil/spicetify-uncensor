use crate::matcher::{entry_matches_artist, normalize_artist, normalize_title, split_artists};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::sync::RwLock;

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
    norm_title: String,
    norm_artists: Vec<String>,
}

impl TrackOverride {
    fn new(dto: TrackOverrideDto) -> Self {
        let norm_title = normalize_title(&dto.title);
        let norm_artists = split_artists(&dto.artist);
        Self {
            dto,
            norm_title,
            norm_artists,
        }
    }

    fn matches(&self, artist: &str, title: &str) -> bool {
        matches_key(&self.norm_title, &self.norm_artists, artist, title)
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
            .filter(|t| {
                !t.artist.trim().is_empty()
                    && !t.title.trim().is_empty()
                    && is_valid_soundcloud_url(&t.soundcloud_url)
            })
            .map(TrackOverride::new)
            .collect();

        Self {
            path,
            items: RwLock::new(items),
        }
    }

    pub async fn get(&self, artist: &str, title: &str) -> Option<TrackOverrideDto> {
        self.items
            .read()
            .await
            .iter()
            .find(|t| t.matches(artist, title))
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
        dto.soundcloud_url = dto.soundcloud_url.trim().to_string();
        if dto.artist.is_empty() || dto.title.is_empty() {
            return Err("artist and title must not be empty".to_string());
        }
        if !is_valid_soundcloud_url(&dto.soundcloud_url) {
            return Err("soundcloud_url must be a valid https://soundcloud.com/... link".to_string());
        }

        let mut guard = self.items.write().await;
        guard.retain(|t| !t.matches(&dto.artist, &dto.title));
        guard.push(TrackOverride::new(dto));

        let dtos: Vec<TrackOverrideDto> = guard.iter().map(|t| t.dto.clone()).collect();
        persist_json(&self.path, &dtos).await?;
        Ok(guard.len())
    }

    pub async fn remove(&self, artist: &str, title: &str) -> Result<(bool, usize), String> {
        let mut guard = self.items.write().await;
        let before = guard.len();
        guard.retain(|t| !t.matches(artist, title));
        let removed = guard.len() < before;
        if removed {
            let dtos: Vec<TrackOverrideDto> = guard.iter().map(|t| t.dto.clone()).collect();
            persist_json(&self.path, &dtos).await?;
        }
        Ok((removed, guard.len()))
    }
}

pub fn is_valid_soundcloud_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let valid_host = lower.starts_with("https://soundcloud.com/")
        || lower.starts_with("https://m.soundcloud.com/")
        || lower.starts_with("https://on.soundcloud.com/");
    valid_host && trimmed.len() > "https://soundcloud.com/".len()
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
    let tmp = path.with_extension("json.tmp");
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
}
