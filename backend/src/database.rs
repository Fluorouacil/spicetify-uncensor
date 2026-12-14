use crate::matcher::{find_match, normalize_artist, normalize_title};
use reqwest::Client;
use scraper::{Html, Selector};
use std::sync::Arc;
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

pub struct TrackDatabase {
    tracks: RwLock<Vec<TrackEntry>>,
    client: Client,
    data_url: String,
}

impl TrackDatabase {
    pub fn new(client: Client, data_url: String) -> Self {
        Self {
            tracks: RwLock::new(Vec::new()),
            client,
            data_url,
        }
    }

    pub async fn refresh(&self) -> Result<usize, String> {
        let resp = self
            .client
            .get(&self.data_url)
            .send()
            .await
            .map_err(|e| format!("failed to fetch track database: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("database fetch returned status {}", resp.status()));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| format!("failed to read database body: {e}"))?;

        let parsed = parse_html(&body);
        if parsed.is_empty() {
            return Err("parsed 0 tracks from database".to_string());
        }

        let count = parsed.len();
        *self.tracks.write().await = parsed;
        Ok(count)
    }

    pub fn spawn_refresh_task(self: Arc<Self>, interval_secs: u64) {
        let secs = interval_secs.max(60);
        tokio::spawn(async move {
            let mut ticker = interval(Duration::from_secs(secs));
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match self.refresh().await {
                    Ok(count) => info!("refreshed track database: {count} tracks"),
                    Err(err) => warn!("scheduled database refresh failed: {err}"),
                }
            }
        });
    }

    pub async fn len(&self) -> usize {
        self.tracks.read().await.len()
    }

    pub async fn find(&self, artist: &str, title: &str) -> Option<TrackEntry> {
        let guard = self.tracks.read().await;
        find_match(&guard, artist, title).cloned()
    }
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
}
