use crate::matcher::{normalize_artist, normalize_title, split_artists};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomTrackDto {
    pub artist: String,
    pub title: String,
}

#[derive(Debug, Clone)]
struct CustomTrack {
    artist: String,
    title: String,
    norm_title: String,
    norm_artists: Vec<String>,
}

impl CustomTrack {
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
        let target_title = normalize_title(title);
        if target_title.is_empty() || self.norm_title != target_title {
            return false;
        }
        let query_artists = split_artists(artist);
        let full_query = normalize_artist(artist);
        if query_artists.is_empty() && full_query.is_empty() {
            return false;
        }
        self.norm_artists
            .iter()
            .any(|ea| query_artists.iter().any(|qa| qa == ea))
            || (!full_query.is_empty() && self.norm_artists.join(" ") == full_query)
    }
}

pub struct CustomTrackList {
    path: PathBuf,
    tracks: RwLock<Vec<CustomTrack>>,
}

impl CustomTrackList {
    pub fn load(path: PathBuf) -> Self {
        let tracks = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<CustomTrackDto>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.artist.trim().is_empty() && !t.title.trim().is_empty())
            .map(|t| CustomTrack::new(t.artist, t.title))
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

    pub async fn list(&self) -> Vec<CustomTrackDto> {
        self.tracks
            .read()
            .await
            .iter()
            .map(|t| CustomTrackDto {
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

        guard.push(CustomTrack::new(artist, title));
        self.persist(&guard).await?;
        Ok((true, guard.len()))
    }

    pub async fn remove(&self, artist: &str, title: &str) -> Result<(bool, usize), String> {
        let mut guard = self.tracks.write().await;
        let before = guard.len();
        guard.retain(|t| !t.matches(artist, title));
        let removed = guard.len() < before;
        if removed {
            self.persist(&guard).await?;
        }
        Ok((removed, guard.len()))
    }

    async fn persist(&self, items: &[CustomTrack]) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| format!("failed to create custom list dir: {e}"))?;
            }
        }

        let dtos: Vec<CustomTrackDto> = items
            .iter()
            .map(|t| CustomTrackDto {
                artist: t.artist.clone(),
                title: t.title.clone(),
            })
            .collect();

        let json = serde_json::to_string_pretty(&dtos)
            .map_err(|e| format!("failed to serialize custom list: {e}"))?;

        let tmp_path = self.path.with_extension("json.tmp");
        tokio::fs::write(&tmp_path, json)
            .await
            .map_err(|e| format!("failed to write temp custom list: {e}"))?;
        tokio::fs::rename(&tmp_path, &self.path)
            .await
            .map_err(|e| format!("failed to save custom list: {e}"))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn adds_matches_deduplicates_persists_and_removes() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_custom_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("custom_tracks.json");

        let list = CustomTrackList::load(path.clone());
        assert!(!list.contains("ЛСП", "Звёзды").await);

        let (added1, count1) = list
            .add("ЛСП, Feduk".to_string(), "Звёзды".to_string())
            .await
            .expect("add first");
        assert!(added1);
        assert_eq!(count1, 1);

        let (added2, count2) = list
            .add("ЛСП".to_string(), "Звезды (Explicit)".to_string())
            .await
            .expect("dedupe");
        assert!(!added2);
        assert_eq!(count2, 1);

        assert!(list.contains("ЛСП", "Звезды").await);

        let reloaded = CustomTrackList::load(path.clone());
        assert!(reloaded.contains("ЛСП", "Звёзды").await);
        assert_eq!(reloaded.list().await.len(), 1);

        let (removed, count3) = reloaded.remove("ЛСП", "Звезды").await.expect("remove");
        assert!(removed);
        assert_eq!(count3, 0);
        assert!(!reloaded.contains("ЛСП", "Звёзды").await);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
