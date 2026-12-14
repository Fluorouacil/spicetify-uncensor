use crate::soundcloud::SoundCloudClient;
use axum::http::StatusCode;
use bytes::Bytes;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{watch, Mutex};

const MANIFEST_TTL: Duration = Duration::from_secs(3 * 60);
const SEG_URL_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;

struct SegByteCache {
    max_bytes: usize,
    total_bytes: usize,
    order: VecDeque<String>,
    entries: HashMap<String, (Bytes, String)>,
}

impl SegByteCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    fn get(&self, id: &str) -> Option<(Bytes, String)> {
        self.entries.get(id).cloned()
    }

    fn insert(&mut self, id: String, data: Bytes, content_type: String) {
        if data.len() > self.max_bytes {
            return;
        }
        if let Some((old, _)) = self.entries.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
        }
        while self.total_bytes + data.len() > self.max_bytes {
            let Some(evict_id) = self.order.pop_front() else {
                break;
            };
            if let Some((old, _)) = self.entries.remove(&evict_id) {
                self.total_bytes = self.total_bytes.saturating_sub(old.len());
            }
        }
        self.total_bytes += data.len();
        self.order.push_back(id.clone());
        self.entries.insert(id, (data, content_type));
    }
}

struct SegRegistry {
    next_id: u64,
    id_to_url: HashMap<String, (String, Instant)>,
    url_to_id: HashMap<String, String>,
}

impl SegRegistry {
    fn new() -> Self {
        Self {
            next_id: 1,
            id_to_url: HashMap::new(),
            url_to_id: HashMap::new(),
        }
    }

    fn register(&mut self, url: &str) -> String {
        if self.id_to_url.len() > 4096 {
            let now = Instant::now();
            self.id_to_url
                .retain(|_, (_, ts)| now.duration_since(*ts) < SEG_URL_TTL);
            let live_ids = &self.id_to_url;
            self.url_to_id.retain(|_, id| live_ids.contains_key(id));
        }

        if let Some(existing_id) = self.url_to_id.get(url) {
            if let Some(entry) = self.id_to_url.get_mut(existing_id) {
                entry.1 = Instant::now();
                return existing_id.clone();
            }
        }

        let id = format!("s{}", self.next_id);
        self.next_id += 1;
        self.id_to_url
            .insert(id.clone(), (url.to_string(), Instant::now()));
        self.url_to_id.insert(url.to_string(), id.clone());
        id
    }

    fn get_url(&self, id: &str) -> Option<String> {
        self.id_to_url
            .get(id)
            .filter(|(_, ts)| ts.elapsed() < SEG_URL_TTL)
            .map(|(url, _)| url.clone())
    }
}

#[derive(Clone)]
pub struct ManifestInfo {
    pub text: String,
    pub init_id: Option<String>,
    pub segment_ids: Vec<String>,
    pub duration_sec: Option<f64>,
}

pub struct HlsProxy {
    sc: Arc<SoundCloudClient>,
    manifest_cache: Mutex<HashMap<String, (ManifestInfo, Instant)>>,
    manifest_inflight: Mutex<HashMap<String, watch::Receiver<bool>>>,
    registry: Mutex<SegRegistry>,
    seg_cache: Mutex<SegByteCache>,
    inflight: Mutex<HashMap<String, watch::Receiver<bool>>>,
}

impl HlsProxy {
    pub fn new(sc: Arc<SoundCloudClient>) -> Self {
        Self {
            sc,
            manifest_cache: Mutex::new(HashMap::new()),
            manifest_inflight: Mutex::new(HashMap::new()),
            registry: Mutex::new(SegRegistry::new()),
            seg_cache: Mutex::new(SegByteCache::new(MAX_CACHE_BYTES)),
            inflight: Mutex::new(HashMap::new()),
        }
    }

    pub async fn get_manifest(
        &self,
        upstream_url: &str,
        base_url: &str,
    ) -> Result<ManifestInfo, String> {
        let mut waited = false;
        let tx = loop {
            {
                let guard = self.manifest_cache.lock().await;
                if let Some((info, ts)) = guard.get(upstream_url) {
                    if ts.elapsed() < MANIFEST_TTL {
                        return Ok(info.clone());
                    }
                }
            }

            let maybe_rx = {
                let mut inflight = self.manifest_inflight.lock().await;
                if let Some(info_cached) = self.manifest_cache.lock().await.get(upstream_url) {
                    if info_cached.1.elapsed() < MANIFEST_TTL {
                        return Ok(info_cached.0.clone());
                    }
                }
                if !waited {
                    if let Some(rx) = inflight.get(upstream_url) {
                        Some(rx.clone())
                    } else {
                        let (tx, rx) = watch::channel(false);
                        inflight.insert(upstream_url.to_string(), rx);
                        break tx;
                    }
                } else {
                    let (tx, rx) = watch::channel(false);
                    inflight.insert(upstream_url.to_string(), rx);
                    break tx;
                }
            };

            if let Some(mut rx) = maybe_rx {
                waited = true;
                let _ = rx.wait_for(|done| *done).await;
            }
        };

        let res = async {
            let mut raw = self.sc.fetch_text(upstream_url).await?;
            let mut info = {
                let mut reg = self.registry.lock().await;
                rewrite_manifest(&raw, base_url, |u| reg.register(u))
            };

            if info.segment_ids.is_empty() && raw.contains("#EXT-X-STREAM-INF") {
                if let Some(variant_url) = extract_first_variant_url(&raw) {
                    raw = self.sc.fetch_text(&variant_url).await?;
                    let mut reg = self.registry.lock().await;
                    info = rewrite_manifest(&raw, base_url, |u| reg.register(u));
                }
            }

            let mut cache = self.manifest_cache.lock().await;
            if cache.len() > 256 {
                cache.retain(|_, (_, ts)| ts.elapsed() < MANIFEST_TTL);
            }
            cache.insert(upstream_url.to_string(), (info.clone(), Instant::now()));

            Ok(info)
        }
        .await;

        self.manifest_inflight.lock().await.remove(upstream_url);
        let _ = tx.send(true);
        res
    }

    #[allow(dead_code)]
    pub fn prefetch_head(self: Arc<Self>, upstream_url: String, base_url: String) {
        tokio::spawn(async move {
            let Ok(info) = self.get_manifest(&upstream_url, &base_url).await else {
                return;
            };
            let mut targets = Vec::new();
            if let Some(init_id) = info.init_id {
                targets.push(init_id);
            }
            if let Some(first_seg) = info.segment_ids.into_iter().next() {
                targets.push(first_seg);
            }
            let mut handles = Vec::new();
            for id in targets {
                let this = self.clone();
                handles.push(tokio::spawn(async move {
                    let _ = this.get_segment(&id).await;
                }));
            }
            for h in handles {
                let _ = h.await;
            }
        });
    }

    pub async fn get_segment(&self, id: &str) -> Result<(Bytes, String), (StatusCode, String)> {
        if let Some(cached) = self.seg_cache.lock().await.get(id) {
            return Ok(cached);
        }

        let mut waited = false;
        let tx = loop {
            let maybe_rx = {
                let mut inflight = self.inflight.lock().await;
                if let Some(cached) = self.seg_cache.lock().await.get(id) {
                    return Ok(cached);
                }
                if !waited {
                    if let Some(rx) = inflight.get(id) {
                        Some(rx.clone())
                    } else {
                        let (tx, rx) = watch::channel(false);
                        inflight.insert(id.to_string(), rx);
                        break tx;
                    }
                } else {
                    let (tx, rx) = watch::channel(false);
                    inflight.insert(id.to_string(), rx);
                    break tx;
                }
            };

            if let Some(mut rx) = maybe_rx {
                waited = true;
                let _ = rx.wait_for(|done| *done).await;
                if let Some(cached) = self.seg_cache.lock().await.get(id) {
                    return Ok(cached);
                }
            }
        };

        self.fetch_and_cache_segment(id, tx).await
    }

    async fn fetch_and_cache_segment(
        &self,
        id: &str,
        tx: watch::Sender<bool>,
    ) -> Result<(Bytes, String), (StatusCode, String)> {
        let res = async {
            if let Some(cached) = self.seg_cache.lock().await.get(id) {
                return Ok(cached);
            }

            let upstream = self
                .registry
                .lock()
                .await
                .get_url(id)
                .ok_or_else(|| (StatusCode::NOT_FOUND, "segment expired or unknown".to_string()))?;

            let (bytes, content_type) = self
                .sc
                .fetch_bytes(&upstream)
                .await
                .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;

            let ct = content_type.unwrap_or_else(|| "video/mp4".to_string());
            self.seg_cache
                .lock()
                .await
                .insert(id.to_string(), bytes.clone(), ct.clone());

            Ok((bytes, ct))
        }
        .await;

        self.inflight.lock().await.remove(id);
        let _ = tx.send(true);
        res
    }
}

pub fn extract_first_variant_url(raw: &str) -> Option<String> {
    let mut expect_url = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("#EXT-X-STREAM-INF") {
            expect_url = true;
            continue;
        }
        if expect_url && !trimmed.starts_with('#') {
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                return Some(trimmed.to_string());
            }
            expect_url = false;
        }
    }
    None
}

pub fn rewrite_manifest(
    raw: &str,
    base_url: &str,
    mut register: impl FnMut(&str) -> String,
) -> ManifestInfo {
    let base = base_url.trim_end_matches('/');
    let mut out = String::with_capacity(raw.len());
    let mut init_id: Option<String> = None;
    let mut segment_ids = Vec::new();
    let mut total_duration = 0.0_f64;

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("#EXTINF:") {
            let dur_str = rest.split(',').next().unwrap_or("0").trim();
            if let Ok(dur) = dur_str.parse::<f64>() {
                if dur.is_finite() && dur > 0.0 {
                    total_duration += dur;
                }
            }
        }
        if trimmed.starts_with("#EXT-X-MAP:") {
            if let Some((prefix, rest)) = line.split_once("URI=\"") {
                if let Some((uri, suffix)) = rest.split_once('"') {
                    let id = register(uri);
                    init_id = Some(id.clone());
                    out.push_str(prefix);
                    out.push_str("URI=\"");
                    out.push_str(base);
                    out.push_str("/hls/seg/");
                    out.push_str(&id);
                    out.push('"');
                    out.push_str(suffix);
                    out.push('\n');
                    continue;
                }
            }
        } else if !trimmed.starts_with('#')
            && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        {
            let id = register(trimmed);
            segment_ids.push(id.clone());
            out.push_str(base);
            out.push_str("/hls/seg/");
            out.push_str(&id);
            out.push('\n');
            continue;
        }

        out.push_str(line);
        out.push('\n');
    }

    ManifestInfo {
        text: out,
        init_id,
        segment_ids,
        duration_sec: if total_duration > 0.0 {
            Some(total_duration)
        } else {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_map_and_segment_urls() {
        let m3u8 = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"https://cdn.example.com/init.mp4?sig=1\"
#EXTINF:10.0,
https://cdn.example.com/seg0.m4s?sig=2
#EXTINF:10.0,
https://cdn.example.com/seg1.m4s?sig=3
#EXT-X-ENDLIST
";
        let mut n = 0usize;
        let info = rewrite_manifest(m3u8, "http://127.0.0.1:18492", |_| {
            n += 1;
            format!("s{n}")
        });

        assert_eq!(info.init_id.as_deref(), Some("s1"));
        assert_eq!(info.segment_ids, vec!["s2", "s3"]);
        assert_eq!(info.duration_sec, Some(20.0));
        assert!(info.text.contains("#EXT-X-MAP:URI=\"http://127.0.0.1:18492/hls/seg/s1\""));
        assert!(info.text.contains("http://127.0.0.1:18492/hls/seg/s2"));
        assert!(info.text.contains("http://127.0.0.1:18492/hls/seg/s3"));
        assert!(!info.text.contains("https://cdn.example.com"));
    }

    #[test]
    fn extracts_first_variant_from_master_playlist() {
        let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\"
https://cdn.example.com/variant.m3u8
";
        assert_eq!(
            extract_first_variant_url(master).as_deref(),
            Some("https://cdn.example.com/variant.m3u8")
        );

        let media = "\
#EXTM3U
#EXTINF:10.0,
https://cdn.example.com/seg0.m4s
";
        assert_eq!(extract_first_variant_url(media), None);
    }

    #[test]
    fn evicts_oldest_segments_when_over_budget() {
        let mut cache = SegByteCache::new(10);
        cache.insert("s1".into(), Bytes::from_static(b"12345"), "video/mp4".into());
        cache.insert("s2".into(), Bytes::from_static(b"67890"), "video/mp4".into());
        assert!(cache.get("s1").is_some());
        assert!(cache.get("s2").is_some());

        cache.insert("s3".into(), Bytes::from_static(b"abcde"), "video/mp4".into());
        assert!(cache.get("s1").is_none());
        assert!(cache.get("s2").is_some());
        assert!(cache.get("s3").is_some());
        assert_eq!(cache.total_bytes, 10);
    }

    #[tokio::test]
    async fn watch_dedup_does_not_lose_wakeup_when_completed_before_await() {
        let (tx, mut rx) = watch::channel(false);
        let _ = tx.send(true);
        let res = tokio::time::timeout(Duration::from_millis(100), rx.wait_for(|done| *done)).await;
        assert!(res.is_ok());
    }
}
