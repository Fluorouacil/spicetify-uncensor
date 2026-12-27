use crate::matcher::{exact_track_matches, has_uncensored_tag, uncensored_reupload_matches};
use crate::overrides::normalize_soundcloud_url;
use crate::proxy::{ProxyManager, CHROME_UA};
use crate::streamer::ResolvedStream;
use bytes::Bytes;
use reqwest::header::{ACCEPT, CONTENT_TYPE, ORIGIN, RANGE, REFERER};
use reqwest::{Response as ReqwestResponse, StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};
use tracing::{info, warn};

const SESSION_TTL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone)]
struct ScSession {
    client_id: String,
    app_version: Option<String>,
    fetched_at: Instant,
}

pub struct SoundCloudClient {
    proxy: Arc<ProxyManager>,
    session: RwLock<Option<ScSession>>,
    refresh_lock: Mutex<()>,
}

impl SoundCloudClient {
    pub fn new(proxy: Arc<ProxyManager>) -> Self {
        Self {
            proxy,
            session: RwLock::new(None),
            refresh_lock: Mutex::new(()),
        }
    }

    pub async fn clear_session(&self) {
        *self.session.write().await = None;
    }

    pub fn spawn_warmup(self: Arc<Self>) {
        tokio::spawn(async move {
            match self.warm_up().await {
                Ok(cid) => info!("SoundCloud session warmed up (client_id: {}...)", &cid[..6.min(cid.len())]),
                Err(err) => warn!("SoundCloud warmup failed: {err}"),
            }
        });
    }

    pub async fn warm_up(&self) -> Result<String, String> {
        let session = self.ensure_session(true).await?;
        Ok(session.client_id)
    }

    pub async fn fetch_text(&self, url: &str) -> Result<String, String> {
        let resp = self
            .proxy
            .sc_client()
            .await
            .get(url)
            .header(ACCEPT, "*/*")
            .header(ORIGIN, "https://soundcloud.com")
            .header(REFERER, "https://soundcloud.com/")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .map_err(|e| format!("failed to fetch manifest: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("manifest returned status {}", resp.status()));
        }

        resp.text()
            .await
            .map_err(|e| format!("failed to read manifest text: {e}"))
    }

    pub async fn fetch_bytes(&self, url: &str) -> Result<(Bytes, Option<String>), String> {
        let resp = self
            .proxy
            .sc_client()
            .await
            .get(url)
            .header(ACCEPT, "*/*")
            .header(ORIGIN, "https://soundcloud.com")
            .header(REFERER, "https://soundcloud.com/")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .map_err(|e| format!("failed to fetch segment: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("segment returned status {}", resp.status()));
        }

        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("failed to read segment bytes: {e}"))?;

        Ok((bytes, content_type))
    }

    pub async fn proxy_stream(
        &self,
        url: &str,
        range: Option<&str>,
        extra_headers: &HashMap<String, String>,
    ) -> Result<ReqwestResponse, String> {
        let client = self.proxy.sc_client().await;
        let mut req = client.get(url).header(ACCEPT, "*/*");

        if let Some(r) = range {
            req = req.header(RANGE, r);
        }

        for (k, v) in extra_headers {
            if matches!(
                k.to_ascii_lowercase().as_str(),
                "referer" | "origin" | "cookie" | "authorization"
            ) {
                req = req.header(k.as_str(), v.as_str());
            }
        }

        req.send()
            .await
            .map_err(|e| format!("upstream proxy request failed: {e}"))
    }

    pub async fn search_and_resolve(
        &self,
        artist: &str,
        title: &str,
        expected_duration_ms: Option<u64>,
    ) -> Result<Option<ResolvedStream>, String> {
        let mut session = self.ensure_session(false).await?;
        let primary_query = format!("{} - {}", artist.trim(), title.trim());

        let search_res = match self.query_search(&primary_query, &session).await {
            Ok(col) => col,
            Err(SearchErr::Auth) => {
                session = self.ensure_session(true).await?;
                self.query_search(&primary_query, &session)
                    .await
                    .map_err(|e| e.into_string())?
            }
            Err(SearchErr::Other(msg)) => return Err(msg),
        };

        let mut tried_ids = HashSet::new();
        let exact_p1 = rank_candidates(&search_res, artist, title, false, expected_duration_ms);
        if let Some(stream) = self
            .try_resolve_candidates(&exact_p1, title, &mut tried_ids, &mut session)
            .await
        {
            return Ok(Some(stream));
        }

        let reupload_p1 = rank_candidates(&search_res, artist, title, true, expected_duration_ms);
        if let Some(stream) = self
            .try_resolve_candidates(&reupload_p1, title, &mut tried_ids, &mut session)
            .await
        {
            return Ok(Some(stream));
        }

        let merged = self
            .query_secondary_searches(artist, title, &mut session)
            .await;

        if merged.is_empty() {
            return Ok(None);
        }

        let exact_p2 = rank_candidates(&merged, artist, title, false, expected_duration_ms);
        if let Some(stream) = self
            .try_resolve_candidates(&exact_p2, title, &mut tried_ids, &mut session)
            .await
        {
            return Ok(Some(stream));
        }

        let reupload_p2 = rank_candidates(&merged, artist, title, true, expected_duration_ms);
        Ok(self
            .try_resolve_candidates(&reupload_p2, title, &mut tried_ids, &mut session)
            .await)
    }

    pub async fn search_candidates(
        &self,
        artist: &str,
        title: &str,
        expected_duration_ms: Option<u64>,
        limit: usize,
    ) -> Result<Vec<ScCandidateDto>, String> {
        let mut session = self.ensure_session(false).await?;
        let primary_query = format!("{} - {}", artist.trim(), title.trim());
        let mut pool = match self.query_search(&primary_query, &session).await {
            Ok(col) => col,
            Err(SearchErr::Auth) => {
                session = self.ensure_session(true).await?;
                self.query_search(&primary_query, &session)
                    .await
                    .map_err(|e| e.into_string())?
            }
            Err(SearchErr::Other(msg)) => return Err(msg),
        };

        let matched_primary = collect_ranked_dtos(&pool, artist, title, expected_duration_ms, limit);
        if matched_primary.len() >= limit.min(4) {
            return Ok(matched_primary);
        }

        let secondary = self
            .query_secondary_searches(artist, title, &mut session)
            .await;
        let mut seen: HashSet<u64> = pool.iter().filter_map(|t| t.id).collect();
        for t in secondary {
            if t.id.is_none_or(|id| seen.insert(id)) {
                pool.push(t);
            }
        }

        Ok(collect_ranked_dtos(&pool, artist, title, expected_duration_ms, limit))
    }

    pub async fn resolve_by_url(&self, permalink_url: &str) -> Result<ResolvedStream, String> {
        let normalized_input = normalize_soundcloud_url(permalink_url)
            .unwrap_or_else(|| permalink_url.trim().to_string());
        let mut session = self.ensure_session(false).await?;
        let track = match self.query_resolve_url(&normalized_input, &session).await {
            Ok(t) => t,
            Err(SearchErr::Auth) => {
                session = self.ensure_session(true).await?;
                self.query_resolve_url(&normalized_input, &session)
                    .await
                    .map_err(|e| e.into_string())?
            }
            Err(SearchErr::Other(msg)) => return Err(msg),
        };

        if track.policy.as_deref() == Some("BLOCK") {
            return Err("SoundCloud track is geo-blocked".to_string());
        }

        let fallback = track.title.clone().unwrap_or_else(|| "track".to_string());
        let mut stream = self
            .resolve_track_stream(&track, &fallback, "soundcloud-override", &mut session)
            .await
            .ok_or_else(|| {
                "selected SoundCloud track has only DRM-encrypted or unavailable streams".to_string()
            })?;
        stream.requested_url = Some(normalized_input.clone());
        if stream.permalink_url.is_none() {
            stream.permalink_url = Some(normalized_input);
        }
        Ok(stream)
    }

    async fn query_secondary_searches(
        &self,
        artist: &str,
        title: &str,
        session: &mut ScSession,
    ) -> Vec<ScTrack> {
        let q_uncensored = format!("{} - {} uncensored", artist.trim(), title.trim());
        let q_rus = format!("{} - {} без цензуры", artist.trim(), title.trim());
        let (mut res_a, mut res_b) = tokio::join!(
            self.query_search(&q_uncensored, session),
            self.query_search(&q_rus, session),
        );

        if matches!(res_a, Err(SearchErr::Auth)) || matches!(res_b, Err(SearchErr::Auth)) {
            if let Ok(fresh) = self.ensure_session(true).await {
                *session = fresh;
                if matches!(res_a, Err(SearchErr::Auth)) {
                    res_a = self.query_search(&q_uncensored, session).await;
                }
                if matches!(res_b, Err(SearchErr::Auth)) {
                    res_b = self.query_search(&q_rus, session).await;
                }
            }
        }

        let mut merged = Vec::new();
        let mut seen_merge = HashSet::new();
        for res in [res_a, res_b] {
            if let Ok(col) = res {
                for track in col {
                    if track.id.is_none_or(|id| seen_merge.insert(id)) {
                        merged.push(track);
                    }
                }
            }
        }
        merged
    }

    async fn try_resolve_candidates(
        &self,
        candidates: &[&ScTrack],
        fallback_title: &str,
        tried_ids: &mut HashSet<u64>,
        session: &mut ScSession,
    ) -> Option<ResolvedStream> {
        for track in candidates {
            if let Some(id) = track.id {
                if !tried_ids.insert(id) {
                    continue;
                }
            }

            if let Some(stream) = self
                .resolve_track_stream(track, fallback_title, "soundcloud", session)
                .await
            {
                return Some(stream);
            }
        }
        None
    }

    async fn resolve_track_stream(
        &self,
        track: &ScTrack,
        fallback_title: &str,
        source: &str,
        session: &mut ScSession,
    ) -> Option<ResolvedStream> {
        let track_title = track.title.as_deref().unwrap_or("");
        let track_user = track
            .user
            .as_ref()
            .and_then(|u| u.username.as_deref())
            .unwrap_or("unknown");

        for tc in playable_transcodings_sorted(&track.media.transcodings) {
            let resolved_url = match self
                .resolve_transcoding(&tc.url, track.track_authorization.as_deref(), session)
                .await
            {
                Ok(url) => Some(url),
                Err(SearchErr::Auth) => match self.ensure_session(true).await {
                    Ok(fresh) => {
                        *session = fresh;
                        self.resolve_transcoding(
                            &tc.url,
                            track.track_authorization.as_deref(),
                            session,
                        )
                        .await
                        .ok()
                    }
                    Err(_) => None,
                },
                Err(SearchErr::Other(msg)) => {
                    warn!("SoundCloud transcoding failed for '{track_title}' ({msg}), trying next");
                    None
                }
            };

            if let Some(stream_url) = resolved_url {
                info!(
                    "resolved SoundCloud API track: '{}' by '{}' (plays: {})",
                    track_title,
                    track_user,
                    track.playback_count.unwrap_or(0)
                );

                let mut http_headers = HashMap::new();
                http_headers.insert("User-Agent".to_string(), CHROME_UA.to_string());
                http_headers.insert("Referer".to_string(), "https://soundcloud.com/".to_string());

                return Some(ResolvedStream {
                    url: stream_url,
                    http_headers,
                    title: if track_title.is_empty() {
                        fallback_title.to_string()
                    } else {
                        track_title.to_string()
                    },
                    permalink_url: track
                        .permalink_url
                        .as_deref()
                        .and_then(normalize_soundcloud_url)
                        .or_else(|| track.permalink_url.clone()),
                    requested_url: None,
                    snipped: tc.snipped,
                    source: source.to_string(),
                    resolved_at: Instant::now(),
                });
            }
        }
        None
    }

    async fn ensure_session(&self, force_refresh: bool) -> Result<ScSession, String> {
        if !force_refresh {
            let guard = self.session.read().await;
            if let Some(s) = guard.as_ref() {
                if s.fetched_at.elapsed() < SESSION_TTL {
                    return Ok(s.clone());
                }
            }
        }

        let _lock = self.refresh_lock.lock().await;
        if !force_refresh {
            let guard = self.session.read().await;
            if let Some(s) = guard.as_ref() {
                if s.fetched_at.elapsed() < SESSION_TTL {
                    return Ok(s.clone());
                }
            }
        }

        let fresh = self.fetch_session().await?;
        *self.session.write().await = Some(fresh.clone());
        Ok(fresh)
    }

    async fn fetch_session(&self) -> Result<ScSession, String> {
        let client = self.proxy.sc_client().await;
        let html_resp = client
            .get("https://soundcloud.com")
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
            )
            .header("Sec-Fetch-Dest", "document")
            .header("Sec-Fetch-Mode", "navigate")
            .header("Sec-Fetch-Site", "none")
            .header("Sec-Fetch-User", "?1")
            .header("Upgrade-Insecure-Requests", "1")
            .send()
            .await
            .map_err(|e| format!("failed to fetch soundcloud.com: {e}"))?;

        if !html_resp.status().is_success() {
            return Err(format!("soundcloud.com returned {}", html_resp.status()));
        }

        let html = html_resp
            .text()
            .await
            .map_err(|e| format!("failed to read soundcloud.com HTML: {e}"))?;

        let app_version = extract_app_version(&html);
        let scripts = extract_script_urls(&html);
        if scripts.is_empty() {
            return Err("no SoundCloud asset script URLs found".to_string());
        }

        for script_url in scripts.into_iter().rev() {
            let Ok(resp) = client
                .get(&script_url)
                .header(ACCEPT, "*/*")
                .header(REFERER, "https://soundcloud.com/")
                .header("Sec-Fetch-Dest", "script")
                .header("Sec-Fetch-Mode", "no-cors")
                .header("Sec-Fetch-Site", "cross-site")
                .send()
                .await
            else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(js) = resp.text().await else {
                continue;
            };
            if let Some(client_id) = extract_client_id(&js) {
                return Ok(ScSession {
                    client_id,
                    app_version,
                    fetched_at: Instant::now(),
                });
            }
        }

        Err("failed to locate SoundCloud client_id in JS assets".to_string())
    }

    async fn query_search(
        &self,
        query: &str,
        session: &ScSession,
    ) -> Result<Vec<ScTrack>, SearchErr> {
        let client = self.proxy.sc_client().await;
        let mut req = client
            .get("https://api-v2.soundcloud.com/search/tracks")
            .query(&[
                ("q", query),
                ("client_id", session.client_id.as_str()),
                ("limit", "25"),
                ("offset", "0"),
                ("linked_partitioning", "1"),
                ("app_locale", "en"),
            ]);

        if let Some(ver) = session.app_version.as_deref() {
            req = req.query(&[("app_version", ver)]);
        }

        let resp = req
            .header(ACCEPT, "application/json, text/javascript, */*; q=0.01")
            .header(ORIGIN, "https://soundcloud.com")
            .header(REFERER, "https://soundcloud.com/")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-site")
            .send()
            .await
            .map_err(|e| SearchErr::Other(format!("SoundCloud search failed: {e}")))?;

        if matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(SearchErr::Auth);
        }
        if !resp.status().is_success() {
            return Err(SearchErr::Other(format!(
                "SoundCloud search returned {}",
                resp.status()
            )));
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| SearchErr::Other(format!("failed to read SoundCloud search body: {e}")))?;
        let parsed: ScSearchResponse = serde_json::from_slice(&bytes)
            .map_err(|e| SearchErr::Other(format!("invalid SoundCloud search JSON: {e}")))?;
        Ok(parsed.collection)
    }

    async fn query_resolve_url(
        &self,
        permalink_url: &str,
        session: &ScSession,
    ) -> Result<ScTrack, SearchErr> {
        let client = self.proxy.sc_client().await;
        let mut req = client
            .get("https://api-v2.soundcloud.com/resolve")
            .query(&[
                ("url", permalink_url),
                ("client_id", session.client_id.as_str()),
                ("app_locale", "en"),
            ]);
        if let Some(ver) = session.app_version.as_deref() {
            req = req.query(&[("app_version", ver)]);
        }

        let resp = req
            .header(ACCEPT, "application/json, text/javascript, */*; q=0.01")
            .header(ORIGIN, "https://soundcloud.com")
            .header(REFERER, "https://soundcloud.com/")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-site")
            .send()
            .await
            .map_err(|e| SearchErr::Other(format!("SoundCloud resolve request failed: {e}")))?;

        if matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(SearchErr::Auth);
        }
        if !resp.status().is_success() {
            return Err(SearchErr::Other(format!(
                "SoundCloud resolve returned {}",
                resp.status()
            )));
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| SearchErr::Other(format!("failed to read SoundCloud resolve body: {e}")))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| SearchErr::Other(format!("invalid SoundCloud track JSON: {e}")))
    }

    async fn resolve_transcoding(
        &self,
        url: &str,
        track_auth: Option<&str>,
        session: &ScSession,
    ) -> Result<String, SearchErr> {
        let client = self.proxy.sc_client().await;
        let mut req = client.get(url).query(&[
            ("client_id", session.client_id.as_str()),
            ("app_locale", "en"),
        ]);
        if let Some(auth) = track_auth.filter(|s| !s.is_empty()) {
            req = req.query(&[("track_authorization", auth)]);
        }
        if let Some(ver) = session.app_version.as_deref() {
            req = req.query(&[("app_version", ver)]);
        }

        let resp = req
            .header(ACCEPT, "application/json, text/javascript, */*; q=0.01")
            .header(ORIGIN, "https://soundcloud.com")
            .header(REFERER, "https://soundcloud.com/")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-site")
            .send()
            .await
            .map_err(|e| SearchErr::Other(format!("SoundCloud transcoding request failed: {e}")))?;

        if matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(SearchErr::Auth);
        }
        if !resp.status().is_success() {
            return Err(SearchErr::Other(format!(
                "SoundCloud transcoding returned {}",
                resp.status()
            )));
        }

        let bytes = resp
            .bytes()
            .await
            .map_err(|e| SearchErr::Other(format!("failed to read SoundCloud stream body: {e}")))?;
        let parsed: ScStreamUrlResponse = serde_json::from_slice(&bytes)
            .map_err(|e| SearchErr::Other(format!("invalid SoundCloud stream JSON: {e}")))?;

        if parsed.url.trim().is_empty() {
            return Err(SearchErr::Other(
                "SoundCloud returned empty stream URL".to_string(),
            ));
        }

        Ok(parsed.url)
    }
}

enum SearchErr {
    Auth,
    Other(String),
}

impl SearchErr {
    fn into_string(self) -> String {
        match self {
            Self::Auth => "SoundCloud returned 401/403 after refresh".to_string(),
            Self::Other(msg) => msg,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ScSearchResponse {
    #[serde(default)]
    collection: Vec<ScTrack>,
}

#[derive(Debug, Deserialize)]
struct ScUser {
    username: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ScFormat {
    protocol: Option<String>,
    mime_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ScTranscoding {
    url: String,
    preset: Option<String>,
    #[serde(default)]
    snipped: bool,
    format: Option<ScFormat>,
}

#[derive(Debug, Default, Deserialize)]
struct ScMedia {
    #[serde(default)]
    transcodings: Vec<ScTranscoding>,
}

#[derive(Debug, Deserialize)]
struct ScPublisherMetadata {
    artist: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScCandidateDto {
    pub id: u64,
    pub title: String,
    pub uploader: String,
    pub permalink_url: String,
    pub duration_ms: Option<u64>,
    pub duration_diff_ms: Option<i64>,
    pub playback_count: u64,
    pub likes_count: u64,
    pub artwork_url: Option<String>,
    pub is_exact: bool,
    pub has_uncensored_tag: bool,
    pub snipped: bool,
}

#[derive(Debug, Deserialize)]
struct ScTrack {
    id: Option<u64>,
    title: Option<String>,
    user: Option<ScUser>,
    publisher_metadata: Option<ScPublisherMetadata>,
    duration: Option<u64>,
    full_duration: Option<u64>,
    permalink_url: Option<String>,
    artwork_url: Option<String>,
    playback_count: Option<u64>,
    likes_count: Option<u64>,
    policy: Option<String>,
    track_authorization: Option<String>,
    #[serde(default)]
    media: ScMedia,
}

#[derive(Debug, Deserialize)]
struct ScStreamUrlResponse {
    url: String,
}

fn is_playable_transcoding(tc: &ScTranscoding) -> bool {
    if tc.url.trim().is_empty() {
        return false;
    }
    let protocol = tc
        .format
        .as_ref()
        .and_then(|f| f.protocol.as_deref())
        .unwrap_or("");
    !protocol.contains("encrypted") && matches!(protocol, "hls" | "progressive")
}

fn transcoding_priority(tc: &ScTranscoding) -> (bool, u8) {
    let protocol = tc
        .format
        .as_ref()
        .and_then(|f| f.protocol.as_deref())
        .unwrap_or("");
    let mime = tc
        .format
        .as_ref()
        .and_then(|f| f.mime_type.as_deref())
        .unwrap_or("");
    let preset = tc.preset.as_deref().unwrap_or("");

    let non_snip = !tc.snipped;
    let is_hls_master = mime == "audio/mpegurl";
    let is_mp3 = !is_hls_master && (preset.contains("mp3") || mime.contains("audio/mpeg"));

    let tier = if protocol == "progressive" {
        5
    } else if protocol == "hls" && is_mp3 {
        4
    } else if protocol == "hls" && !is_hls_master && preset.contains("160") {
        3
    } else if protocol == "hls" && !is_hls_master {
        2
    } else if protocol == "hls" {
        1
    } else {
        0
    };

    (non_snip, tier)
}

fn playable_transcodings_sorted(transcodings: &[ScTranscoding]) -> Vec<&ScTranscoding> {
    let mut list: Vec<&ScTranscoding> = transcodings
        .iter()
        .filter(|tc| is_playable_transcoding(tc))
        .collect();
    list.sort_by_key(|tc| std::cmp::Reverse(transcoding_priority(tc)));
    list
}

fn duration_diff(track: &ScTrack, expected_duration_ms: Option<u64>) -> Option<i64> {
    let exp = expected_duration_ms?;
    let cand = track.duration.or(track.full_duration)?;
    Some(cand as i64 - exp as i64)
}

fn duration_acceptable(track: &ScTrack, expected_duration_ms: Option<u64>) -> bool {
    let Some(exp) = expected_duration_ms.filter(|&d| d >= 15_000) else {
        return true;
    };
    let Some(cand) = track.duration.or(track.full_duration).filter(|&d| d > 0) else {
        return true;
    };
    let max_diff = (exp / 4).max(20_000);
    cand.abs_diff(exp) <= max_diff
}

fn duration_tier(track: &ScTrack, expected_duration_ms: Option<u64>) -> u8 {
    let Some(exp) = expected_duration_ms.filter(|&d| d >= 15_000) else {
        return 0;
    };
    let Some(cand) = track.duration.or(track.full_duration).filter(|&d| d > 0) else {
        return 0;
    };
    let diff = cand.abs_diff(exp);
    if diff <= 6_000 {
        2
    } else if diff <= 15_000 {
        1
    } else {
        0
    }
}

fn rank_candidates<'a>(
    tracks: &'a [ScTrack],
    artist: &str,
    title: &str,
    allow_reupload: bool,
    expected_duration_ms: Option<u64>,
) -> Vec<&'a ScTrack> {
    let mut matches: Vec<&ScTrack> = tracks
        .iter()
        .filter(|t| {
            if t.policy.as_deref() == Some("BLOCK") {
                return false;
            }
            if !t.media.transcodings.iter().any(is_playable_transcoding) {
                return false;
            }
            if !duration_acceptable(t, expected_duration_ms) {
                return false;
            }
            let cand_title = t.title.as_deref().unwrap_or("");
            let cand_uploader = t.user.as_ref().and_then(|u| u.username.as_deref());
            let cand_artists: Vec<String> = t
                .publisher_metadata
                .as_ref()
                .and_then(|pm| pm.artist.as_ref())
                .cloned()
                .into_iter()
                .collect();
            if allow_reupload {
                uncensored_reupload_matches(artist, title, cand_title, cand_uploader, &cand_artists)
            } else {
                exact_track_matches(artist, title, cand_title, cand_uploader, &cand_artists)
            }
        })
        .collect();

    matches.sort_by_key(|t| {
        let has_full = t
            .media
            .transcodings
            .iter()
            .any(|tc| is_playable_transcoding(tc) && !tc.snipped);
        let dur_tier = duration_tier(t, expected_duration_ms);
        let uncensored_bonus =
            allow_reupload && has_uncensored_tag(t.title.as_deref().unwrap_or(""));
        std::cmp::Reverse((
            has_full,
            dur_tier,
            uncensored_bonus,
            t.playback_count.unwrap_or(0),
            t.likes_count.unwrap_or(0),
        ))
    });

    matches
}

fn collect_ranked_dtos(
    tracks: &[ScTrack],
    artist: &str,
    title: &str,
    expected_duration_ms: Option<u64>,
    limit: usize,
) -> Vec<ScCandidateDto> {
    let exact = rank_candidates(tracks, artist, title, false, expected_duration_ms);
    let reupload = rank_candidates(tracks, artist, title, true, expected_duration_ms);

    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_urls = HashSet::new();

    let mut push_track = |t: &ScTrack, is_exact: bool| {
        if out.len() >= limit {
            return;
        }
        let Some(url) = t.permalink_url.as_deref().filter(|s| !s.trim().is_empty()) else {
            return;
        };
        if let Some(id) = t.id {
            if !seen_ids.insert(id) {
                return;
            }
        }
        if !seen_urls.insert(url.to_string()) {
            return;
        }
        let cand_title = t.title.clone().unwrap_or_default();
        let snipped = !t
            .media
            .transcodings
            .iter()
            .any(|tc| is_playable_transcoding(tc) && !tc.snipped);
        out.push(ScCandidateDto {
            id: t.id.unwrap_or(0),
            has_uncensored_tag: has_uncensored_tag(&cand_title),
            title: cand_title,
            uploader: t
                .user
                .as_ref()
                .and_then(|u| u.username.clone())
                .unwrap_or_else(|| "SoundCloud".to_string()),
            permalink_url: url.to_string(),
            duration_ms: t.duration.or(t.full_duration),
            duration_diff_ms: duration_diff(t, expected_duration_ms),
            playback_count: t.playback_count.unwrap_or(0),
            likes_count: t.likes_count.unwrap_or(0),
            artwork_url: t.artwork_url.clone(),
            is_exact,
            snipped,
        });
    };

    for t in exact {
        push_track(t, true);
    }
    for t in reupload {
        push_track(t, false);
    }
    out
}

fn extract_app_version(html: &str) -> Option<String> {
    let marker = "window.__sc_version=\"";
    let (_, rest) = html.split_once(marker)?;
    let (ver, _) = rest.split_once('"')?;
    if ver.is_empty() {
        None
    } else {
        Some(ver.to_string())
    }
}

fn extract_script_urls(html: &str) -> Vec<String> {
    let prefix = "https://a-v2.sndcdn.com/assets/";
    let mut urls = Vec::new();
    let mut pos = 0;

    while let Some(rel) = html[pos..].find(prefix) {
        let start = pos + rel;
        let rest = &html[start..];
        let Some(end_rel) = rest.find('"') else {
            break;
        };
        let candidate = &rest[..end_rel];
        if candidate.ends_with(".js") {
            urls.push(candidate.to_string());
        }
        pos = start + end_rel;
    }

    urls
}

fn extract_client_id(js: &str) -> Option<String> {
    for pattern in ["client_id:\"", "client_id=\"", "client_id:'"] {
        let mut pos = 0;
        while let Some(rel) = js[pos..].find(pattern) {
            let start = pos + rel + pattern.len();
            let rest = &js[start..];
            if rest.len() >= 32 {
                let id = &rest[..32];
                let next_char = rest.as_bytes().get(32).copied();
                if id.bytes().all(|b| b.is_ascii_alphanumeric())
                    && matches!(next_char, Some(b'"' | b'\'' | b'&'))
                {
                    return Some(id.to_string());
                }
            }
            pos = start;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_app_version_scripts_and_client_id() {
        let html = r#"<script>window.__sc_version="1797237378"</script>
            <script src="https://a-v2.sndcdn.com/assets/0-111.js"></script>
            <script src="https://a-v2.sndcdn.com/assets/50-222.js"></script>"#;
        assert_eq!(extract_app_version(html).as_deref(), Some("1797237378"));
        assert_eq!(
            extract_script_urls(html),
            vec![
                "https://a-v2.sndcdn.com/assets/0-111.js",
                "https://a-v2.sndcdn.com/assets/50-222.js"
            ]
        );

        let js = r#"var x={client_id:"AIHZZjzO6rIdedSyW65nc3VZfwnq6n8n"};"#;
        assert_eq!(
            extract_client_id(js).as_deref(),
            Some("AIHZZjzO6rIdedSyW65nc3VZfwnq6n8n")
        );
    }

    #[test]
    fn skips_drm_encrypted_and_picks_non_snipped_best_transcoding() {
        let tcs = vec![
            ScTranscoding {
                url: "https://api/cbc".into(),
                preset: Some("aac_160k".into()),
                snipped: false,
                format: Some(ScFormat {
                    protocol: Some("cbc-encrypted-hls".into()),
                    mime_type: Some("audio/mp4".into()),
                }),
            },
            ScTranscoding {
                url: "https://api/ctr".into(),
                preset: Some("aac_160k".into()),
                snipped: false,
                format: Some(ScFormat {
                    protocol: Some("ctr-encrypted-hls".into()),
                    mime_type: Some("audio/mp4".into()),
                }),
            },
            ScTranscoding {
                url: "https://api/abr".into(),
                preset: Some("abr_sq".into()),
                snipped: false,
                format: Some(ScFormat {
                    protocol: Some("hls".into()),
                    mime_type: Some("audio/mpegurl".into()),
                }),
            },
            ScTranscoding {
                url: "https://api/96".into(),
                preset: Some("aac_96k".into()),
                snipped: false,
                format: Some(ScFormat {
                    protocol: Some("hls".into()),
                    mime_type: Some("audio/mp4".into()),
                }),
            },
            ScTranscoding {
                url: "https://api/160".into(),
                preset: Some("aac_160k".into()),
                snipped: false,
                format: Some(ScFormat {
                    protocol: Some("hls".into()),
                    mime_type: Some("audio/mp4".into()),
                }),
            },
            ScTranscoding {
                url: "https://api/prog-snip".into(),
                preset: Some("mp3_0_0".into()),
                snipped: true,
                format: Some(ScFormat {
                    protocol: Some("progressive".into()),
                    mime_type: Some("audio/mpeg".into()),
                }),
            },
        ];

        let sorted = playable_transcodings_sorted(&tcs);
        assert_eq!(sorted.first().map(|t| t.url.as_str()), Some("https://api/160"));
        assert!(!sorted.iter().any(|t| t.url.contains("cbc") || t.url.contains("ctr")));
    }

    #[test]
    fn prioritizes_mp3_hls_above_aac_160_and_progressive_above_hls() {
        let hls_aac_160 = ScTranscoding {
            url: "https://api/hls-aac-160".into(),
            preset: Some("aac_160k".into()),
            snipped: false,
            format: Some(ScFormat {
                protocol: Some("hls".into()),
                mime_type: Some("audio/mp4; codecs=\"mp4a.40.2\"".into()),
            }),
        };
        let hls_mp3 = ScTranscoding {
            url: "https://api/hls-mp3".into(),
            preset: Some("mp3_0_0".into()),
            snipped: false,
            format: Some(ScFormat {
                protocol: Some("hls".into()),
                mime_type: Some("audio/mpeg".into()),
            }),
        };
        let prog_mp3 = ScTranscoding {
            url: "https://api/prog-mp3".into(),
            preset: Some("mp3_0_0".into()),
            snipped: false,
            format: Some(ScFormat {
                protocol: Some("progressive".into()),
                mime_type: Some("audio/mpeg".into()),
            }),
        };

        let with_prog = vec![hls_aac_160, hls_mp3, prog_mp3];
        let sorted_hls = playable_transcodings_sorted(&with_prog[..2]);
        assert_eq!(
            sorted_hls.first().map(|t| t.url.as_str()),
            Some("https://api/hls-mp3")
        );

        let sorted_all = playable_transcodings_sorted(&with_prog);
        assert_eq!(
            sorted_all.first().map(|t| t.url.as_str()),
            Some("https://api/prog-mp3")
        );
    }

    #[test]
    fn skips_drm_track_for_uncensored_reupload_and_rejects_variants() {
        let tracks = vec![
            ScTrack {
                id: Some(1),
                title: Some("AUDIODRAG".into()),
                user: Some(ScUser {
                    username: Some("Pepel Nahudi".into()),
                }),
                publisher_metadata: Some(ScPublisherMetadata {
                    artist: Some("Pepel Nahudi".into()),
                }),
                duration: Some(145_000),
                full_duration: None,
                permalink_url: Some("https://soundcloud.com/pepel/1".into()),
                artwork_url: None,
                playback_count: Some(2_759),
                likes_count: Some(100),
                policy: Some("MONETIZE".into()),
                track_authorization: None,
                media: ScMedia {
                    transcodings: vec![ScTranscoding {
                        url: "https://api/drm".into(),
                        preset: Some("aac_160k".into()),
                        snipped: false,
                        format: Some(ScFormat {
                            protocol: Some("cbc-encrypted-hls".into()),
                            mime_type: Some("audio/mp4".into()),
                        }),
                    }],
                },
            },
            ScTrack {
                id: Some(2),
                title: Some("Pepel Nahudi - Audiodrag Speed Up".into()),
                user: Some(ScUser {
                    username: Some("kantri666".into()),
                }),
                publisher_metadata: None,
                duration: Some(120_000),
                full_duration: None,
                permalink_url: Some("https://soundcloud.com/kantri/2".into()),
                artwork_url: None,
                playback_count: Some(50_000),
                likes_count: Some(1_000),
                policy: Some("MONETIZE".into()),
                track_authorization: None,
                media: ScMedia {
                    transcodings: vec![ScTranscoding {
                        url: "https://api/speedup".into(),
                        preset: Some("aac_160k".into()),
                        snipped: false,
                        format: Some(ScFormat {
                            protocol: Some("hls".into()),
                            mime_type: Some("audio/mp4".into()),
                        }),
                    }],
                },
            },
            ScTrack {
                id: Some(3),
                title: Some("AUDIODRAG (Cover)".into()),
                user: Some(ScUser {
                    username: Some("Pepel Nahudi".into()),
                }),
                publisher_metadata: None,
                duration: Some(145_000),
                full_duration: None,
                permalink_url: Some("https://soundcloud.com/pepel/3".into()),
                artwork_url: None,
                playback_count: Some(9_000),
                likes_count: Some(100),
                policy: Some("MONETIZE".into()),
                track_authorization: None,
                media: ScMedia {
                    transcodings: vec![ScTranscoding {
                        url: "https://api/cover".into(),
                        preset: Some("aac_160k".into()),
                        snipped: false,
                        format: Some(ScFormat {
                            protocol: Some("hls".into()),
                            mime_type: Some("audio/mp4".into()),
                        }),
                    }],
                },
            },
            ScTrack {
                id: Some(4),
                title: Some("Pepel Nahudi - AUDIODRAG [без цензуры]".into()),
                user: Some(ScUser {
                    username: Some("reup".into()),
                }),
                publisher_metadata: None,
                duration: Some(144_000),
                full_duration: None,
                permalink_url: Some("https://soundcloud.com/reup/4".into()),
                artwork_url: None,
                playback_count: Some(1_200),
                likes_count: Some(80),
                policy: Some("MONETIZE".into()),
                track_authorization: None,
                media: ScMedia {
                    transcodings: vec![ScTranscoding {
                        url: "https://api/uncens".into(),
                        preset: Some("aac_160k".into()),
                        snipped: false,
                        format: Some(ScFormat {
                            protocol: Some("hls".into()),
                            mime_type: Some("audio/mp4".into()),
                        }),
                    }],
                },
            },
        ];

        assert!(rank_candidates(&tracks, "Pepel Nahudi", "AUDIODRAG", false, Some(145_000)).is_empty());
        let tier2 = rank_candidates(&tracks, "Pepel Nahudi", "AUDIODRAG", true, Some(145_000));
        assert_eq!(tier2.len(), 1);
        assert_eq!(tier2[0].id, Some(4));
    }

    #[test]
    fn rejects_snippets_and_prefers_matching_duration() {
        let make_track = |id: u64, dur: u64, plays: u64| ScTrack {
            id: Some(id),
            title: Some("Отключили свет".into()),
            user: Some(ScUser {
                username: Some("ZOVetik".into()),
            }),
            publisher_metadata: None,
            duration: Some(dur),
            full_duration: None,
            permalink_url: Some(format!("https://soundcloud.com/z/{id}")),
            artwork_url: None,
            playback_count: Some(plays),
            likes_count: Some(10),
            policy: Some("ALLOW".into()),
            track_authorization: None,
            media: ScMedia {
                transcodings: vec![ScTranscoding {
                    url: format!("https://api/{id}"),
                    preset: Some("mp3_0_0".into()),
                    snipped: false,
                    format: Some(ScFormat {
                        protocol: Some("progressive".into()),
                        mime_type: Some("audio/mpeg".into()),
                    }),
                }],
            },
        };

        let tracks = vec![
            make_track(1, 30_000, 999_999),  // 30s snippet -> rejected
            make_track(2, 165_000, 50_000),  // 15s off -> tier 1
            make_track(3, 151_000, 10_000),  // 1s off -> tier 2
        ];

        let ranked = rank_candidates(&tracks, "ZOVetik", "Отключили свет", false, Some(150_000));
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].id, Some(3));
        assert_eq!(ranked[1].id, Some(2));
    }
}
