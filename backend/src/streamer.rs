use crate::config::Config;
use crate::hls_proxy::extract_first_variant_url;
use crate::loudness::LoudnessAnalyzer;
use crate::matcher::{entry_matches_artist, normalize_artist, normalize_title, split_artists};
use crate::overrides::normalize_soundcloud_url;
use crate::proxy::ProxyManager;
use crate::soundcloud::SoundCloudClient;
use bytes::Bytes;
use futures_core::Stream;
use std::collections::HashMap;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio_util::io::ReaderStream;
use tracing::warn;

const CACHE_TTL: Duration = Duration::from_secs(4 * 60);
const M3U8_TTL: Duration = Duration::from_secs(3 * 60);

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub url: String,
    pub http_headers: HashMap<String, String>,
    pub title: String,
    pub permalink_url: Option<String>,
    pub requested_url: Option<String>,
    pub snipped: bool,
    pub source: String,
    pub resolved_at: Instant,
}

impl ResolvedStream {
    pub fn canonical_source_url(&self) -> Option<String> {
        self.permalink_url
            .as_deref()
            .and_then(normalize_soundcloud_url)
            .or_else(|| self.permalink_url.clone())
            .or_else(|| {
                self.requested_url
                    .as_deref()
                    .and_then(normalize_soundcloud_url)
            })
            .or_else(|| self.requested_url.clone())
    }
}

pub struct ChildAudioStream {
    _child: Child,
    inner: ReaderStream<ChildStdout>,
}

impl Stream for ChildAudioStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(cx)
    }
}

pub struct Streamer {
    config: Arc<Config>,
    sc: Arc<SoundCloudClient>,
    proxy: Arc<ProxyManager>,
    cache: Mutex<HashMap<String, (String, String, ResolvedStream)>>,
    m3u8_cache: Mutex<HashMap<String, (String, Instant)>>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Streamer {
    pub fn new(config: Arc<Config>, sc: Arc<SoundCloudClient>, proxy: Arc<ProxyManager>) -> Self {
        Self {
            config,
            sc,
            proxy,
            cache: Mutex::new(HashMap::new()),
            m3u8_cache: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub async fn resolve(
        &self,
        artist: &str,
        title: &str,
        expected_duration_ms: Option<u64>,
    ) -> Result<ResolvedStream, String> {
        let key = LoudnessAnalyzer::track_key(artist, title);

        if let Some(cached) = self.get_cached(&key).await {
            return Ok(cached);
        }

        let lock = self.track_lock(&key).await;
        let _guard = lock.lock().await;

        if let Some(cached) = self.get_cached(&key).await {
            return Ok(cached);
        }

        let resolved = self
            .resolve_uncached(artist, title, expected_duration_ms)
            .await?;
        self.cache.lock().await.insert(
            key,
            (
                artist.trim().to_string(),
                title.trim().to_string(),
                resolved.clone(),
            ),
        );
        Ok(resolved)
    }

    pub async fn resolve_override_url(
        &self,
        artist: &str,
        title: &str,
        permalink_url: &str,
    ) -> Result<ResolvedStream, String> {
        let key = LoudnessAnalyzer::track_key(artist, title);
        let target_norm = normalize_soundcloud_url(permalink_url)
            .unwrap_or_else(|| permalink_url.trim().to_string());

        let matches_target = |cached: &ResolvedStream| -> bool {
            let p_match = cached
                .permalink_url
                .as_deref()
                .and_then(normalize_soundcloud_url)
                .as_deref()
                == Some(target_norm.as_str());
            let r_match = cached
                .requested_url
                .as_deref()
                .and_then(normalize_soundcloud_url)
                .as_deref()
                == Some(target_norm.as_str());
            p_match || r_match
        };

        if let Some(cached) = self.get_cached(&key).await {
            if matches_target(&cached) {
                return Ok(cached);
            }
        }

        let lock = self.track_lock(&key).await;
        let _guard = lock.lock().await;

        if let Some(cached) = self.get_cached(&key).await {
            if matches_target(&cached) {
                return Ok(cached);
            }
        }

        let resolved = self.sc.resolve_by_url(&target_norm).await?;
        self.cache.lock().await.insert(
            key,
            (
                artist.trim().to_string(),
                title.trim().to_string(),
                resolved.clone(),
            ),
        );
        Ok(resolved)
    }

    pub async fn invalidate(&self, artist: &str, title: &str) {
        let key = LoudnessAnalyzer::track_key(artist, title);
        let target_title = normalize_title(title);
        let q_artists = split_artists(artist);
        let full_q = normalize_artist(artist);
        let mut guard = self.cache.lock().await;
        guard.remove(&key);
        if !target_title.is_empty() && (!q_artists.is_empty() || !full_q.is_empty()) {
            guard.retain(|_, (c_artist, c_title, _)| {
                if normalize_title(c_title) != target_title {
                    return true;
                }
                let c_artists = split_artists(c_artist);
                !entry_matches_artist(&c_artists, &q_artists, &full_q)
            });
        }
    }

    pub async fn clear_cache(&self) {
        self.cache.lock().await.clear();
        self.m3u8_cache.lock().await.clear();
    }

    pub async fn open_preview_stream(&self, permalink_url: &str) -> Result<ChildAudioStream, String> {
        let resolved = self.sc.resolve_by_url(permalink_url).await?;
        let mut cmd = Command::new(&self.config.ffmpeg_path);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .arg("-probesize")
            .arg("65536")
            .arg("-analyzeduration")
            .arg("500000")
            .arg("-i")
            .arg("pipe:0")
            .arg("-t")
            .arg("25.0")
            .arg("-vn")
            .arg("-f")
            .arg("mp3")
            .arg("-b:a")
            .arg("128k")
            .arg("pipe:1");

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", self.config.ffmpeg_path))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "ffmpeg stdin was not piped".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout was not piped".to_string())?;

        let sc = self.sc.clone();
        tokio::spawn(async move {
            if resolved.url.contains(".m3u8") {
                if let Ok(urls) = collect_preview_hls_urls(&sc, &resolved.url).await {
                    for url in urls {
                        let Ok((bytes, _)) = sc.fetch_bytes(&url).await else {
                            break;
                        };
                        if stdin.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                }
            } else if let Ok(mut resp) = sc
                .proxy_stream(&resolved.url, None, &resolved.http_headers)
                .await
            {
                while let Ok(Some(chunk)) = resp.chunk().await {
                    if stdin.write_all(&chunk).await.is_err() {
                        break;
                    }
                }
            }
            let _ = stdin.shutdown().await;
        });

        Ok(ChildAudioStream {
            _child: child,
            inner: ReaderStream::new(stdout),
        })
    }

    pub async fn open_live_stream_for(
        &self,
        resolved: &ResolvedStream,
        start_sec: f64,
    ) -> Result<ChildAudioStream, String> {
        let is_hls = resolved.url.contains(".m3u8");
        let proxy_url = self.proxy.effective_url().await;
        let is_socks = proxy_url
            .as_deref()
            .is_some_and(|u| u.starts_with("socks5://") || u.starts_with("socks5h://"));

        // Unfold master HLS playlist if present so seeking & ffmpeg work consistently.
        let (effective_url, manifest_opt) = if is_hls {
            match self.get_manifest(&resolved.url).await {
                Ok(raw) => {
                    if !raw.contains("#EXTINF:") && raw.contains("#EXT-X-STREAM-INF") {
                        if let Some(variant) = extract_first_variant_url(&raw) {
                            match self.get_manifest(&variant).await {
                                Ok(v_manifest) => (variant, Some(v_manifest)),
                                Err(err) => {
                                    warn!("failed to fetch HLS variant ({err})");
                                    (variant, None)
                                }
                            }
                        } else {
                            (resolved.url.clone(), Some(raw))
                        }
                    } else {
                        (resolved.url.clone(), Some(raw))
                    }
                }
                Err(err) => {
                    warn!("failed to fetch m3u8 ({err}), using ffmpeg fallback");
                    (resolved.url.clone(), None)
                }
            }
        } else {
            (resolved.url.clone(), None)
        };

        if is_socks {
            return self
                .spawn_piped_stream_via_sc(
                    resolved,
                    &effective_url,
                    manifest_opt.as_deref(),
                    start_sec,
                )
                .await;
        }

        let sliced = if is_hls && start_sec > 0.25 {
            manifest_opt
                .as_deref()
                .and_then(|m| slice_m3u8(m, start_sec))
        } else {
            None
        };

        let mut effective_resolved = resolved.clone();
        effective_resolved.url = effective_url;
        self.spawn_ffmpeg_stream(&effective_resolved, start_sec, sliced, None)
            .await
    }

    async fn spawn_piped_stream_via_sc(
        &self,
        resolved: &ResolvedStream,
        effective_url: &str,
        manifest_opt: Option<&str>,
        start_sec: f64,
    ) -> Result<ChildAudioStream, String> {
        let is_hls = effective_url.contains(".m3u8");
        let (hls_urls, ss_after_input) = if is_hls {
            let manifest = match manifest_opt {
                Some(m) => m.to_string(),
                None => self.get_manifest(effective_url).await?,
            };
            let (urls, rem) = slice_m3u8_urls(&manifest, start_sec);
            (Some(urls), rem)
        } else {
            (None, start_sec.max(0.0))
        };

        let mut cmd = Command::new(&self.config.ffmpeg_path);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .arg("-probesize")
            .arg("65536")
            .arg("-analyzeduration")
            .arg("500000")
            .arg("-i")
            .arg("pipe:0");

        if ss_after_input > 0.15 {
            cmd.arg("-ss").arg(format!("{ss_after_input:.2}"));
        }

        cmd.arg("-vn")
            .arg("-f")
            .arg("mp3")
            .arg("-b:a")
            .arg("192k")
            .arg("pipe:1");

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", self.config.ffmpeg_path))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "ffmpeg stdin was not piped".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout was not piped".to_string())?;

        let sc = self.sc.clone();
        let url_owned = effective_url.to_string();
        let headers = resolved.http_headers.clone();
        tokio::spawn(async move {
            if let Some(urls) = hls_urls {
                for seg_url in urls {
                    let Ok((bytes, _)) = sc.fetch_bytes(&seg_url).await else {
                        break;
                    };
                    if stdin.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            } else if let Ok(mut resp) = sc.proxy_stream(&url_owned, None, &headers).await {
                while let Ok(Some(chunk)) = resp.chunk().await {
                    if stdin.write_all(&chunk).await.is_err() {
                        break;
                    }
                }
            }
            let _ = stdin.shutdown().await;
        });

        Ok(ChildAudioStream {
            _child: child,
            inner: ReaderStream::new(stdout),
        })
    }

    async fn spawn_ffmpeg_stream(
        &self,
        resolved: &ResolvedStream,
        start_sec: f64,
        sliced: Option<(String, f64)>,
        max_duration_sec: Option<f64>,
    ) -> Result<ChildAudioStream, String> {
        let is_hls = resolved.url.contains(".m3u8");
        let mut cmd = Command::new(&self.config.ffmpeg_path);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);

        if sliced.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        if sliced.is_none() {
            let mut headers = String::new();
            for (k, v) in &resolved.http_headers {
                if matches!(
                    k.to_ascii_lowercase().as_str(),
                    "user-agent" | "referer" | "cookie" | "authorization"
                ) {
                    headers.push_str(k);
                    headers.push_str(": ");
                    headers.push_str(v);
                    headers.push_str("\r\n");
                }
            }
            if !headers.is_empty() {
                cmd.arg("-headers").arg(headers);
            }
        }

        if let Some((_, remainder_sec)) = &sliced {
            cmd.arg("-protocol_whitelist")
                .arg("pipe,http,https,tcp,tls,crypto")
                .arg("-f")
                .arg("hls")
                .arg("-i")
                .arg("pipe:0");
            if *remainder_sec > 0.15 {
                cmd.arg("-ss").arg(format!("{remainder_sec:.2}"));
            }
        } else {
            if !is_hls {
                cmd.arg("-reconnect")
                    .arg("1")
                    .arg("-reconnect_streamed")
                    .arg("1")
                    .arg("-reconnect_delay_max")
                    .arg("2");
                if start_sec > 0.25 {
                    cmd.arg("-ss").arg(format!("{start_sec:.2}"));
                }
            }

            cmd.arg("-i").arg(&resolved.url);

            if is_hls && start_sec > 0.25 {
                cmd.arg("-ss").arg(format!("{start_sec:.2}"));
            }
        }

        if let Some(dur) = max_duration_sec {
            cmd.arg("-t").arg(format!("{dur:.1}"));
        }

        cmd.arg("-vn")
            .arg("-f")
            .arg("mp3")
            .arg("-b:a")
            .arg(if max_duration_sec.is_some() { "128k" } else { "192k" })
            .arg("pipe:1");

        if let Some(proxy_url) = self.proxy.effective_url().await {
            if proxy_url.starts_with("http://") || proxy_url.starts_with("https://") {
                cmd.env("http_proxy", &proxy_url)
                    .env("https_proxy", &proxy_url);
            }
        }

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", self.config.ffmpeg_path))?;

        if let Some((manifest_text, _)) = sliced {
            if let Some(mut stdin) = child.stdin.take() {
                tokio::spawn(async move {
                    let _ = stdin.write_all(manifest_text.as_bytes()).await;
                    let _ = stdin.shutdown().await;
                });
            }
        }

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout was not piped".to_string())?;

        Ok(ChildAudioStream {
            _child: child,
            inner: ReaderStream::new(stdout),
        })
    }

    async fn get_manifest(&self, url: &str) -> Result<String, String> {
        {
            let guard = self.m3u8_cache.lock().await;
            if let Some((text, fetched_at)) = guard.get(url) {
                if fetched_at.elapsed() < M3U8_TTL {
                    return Ok(text.clone());
                }
            }
        }

        let text = self.sc.fetch_text(url).await?;
        self.m3u8_cache
            .lock()
            .await
            .insert(url.to_string(), (text.clone(), Instant::now()));
        Ok(text)
    }

    async fn get_cached(&self, key: &str) -> Option<ResolvedStream> {
        let guard = self.cache.lock().await;
        guard
            .get(key)
            .map(|(_, _, entry)| entry)
            .filter(|entry| entry.resolved_at.elapsed() < CACHE_TTL)
            .cloned()
    }

    async fn track_lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().await;
        if map.len() > 128 {
            map.retain(|_, v| Arc::strong_count(v) > 1);
        }
        map.entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn resolve_uncached(
        &self,
        artist: &str,
        title: &str,
        expected_duration_ms: Option<u64>,
    ) -> Result<ResolvedStream, String> {
        match self
            .sc
            .search_and_resolve(artist, title, expected_duration_ms)
            .await
        {
            Ok(Some(stream)) => Ok(stream),
            Ok(None) => {
                let msg = format!(
                    "no playable SoundCloud track found for '{} - {}' (DRM or unavailable)",
                    artist.trim(),
                    title.trim()
                );
                warn!("{msg}");
                Err(msg)
            }
            Err(err) => {
                warn!("SoundCloud resolve failed ({err})");
                Err(format!("SoundCloud resolve failed: {err}"))
            }
        }
    }
}

async fn collect_preview_hls_urls(
    sc: &SoundCloudClient,
    manifest_url: &str,
) -> Result<Vec<String>, String> {
    let mut raw = sc.fetch_text(manifest_url).await?;
    if !raw.contains("#EXTINF:") && raw.contains("#EXT-X-STREAM-INF") {
        if let Some(variant) = extract_first_variant_url(&raw) {
            raw = sc.fetch_text(&variant).await?;
        }
    }

    let mut urls = Vec::new();
    let mut accumulated_sec = 0.0f64;
    let mut current_seg_dur = 0.0f64;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#EXT-X-MAP:") {
            if let Some((_, rest)) = line.split_once("URI=\"") {
                if let Some((uri, _)) = rest.split_once('"') {
                    urls.push(uri.to_string());
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("#EXTINF:") {
            current_seg_dur = rest
                .split(',')
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(5.0);
        } else if !trimmed.starts_with('#')
            && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        {
            urls.push(trimmed.to_string());
            accumulated_sec += current_seg_dur.max(1.0);
            if accumulated_sec >= 35.0 {
                break;
            }
        }
    }

    Ok(urls)
}

fn slice_m3u8(manifest: &str, start_sec: f64) -> Option<(String, f64)> {
    let lines: Vec<&str> = manifest.lines().collect();
    let mut header = Vec::new();
    let mut segments: Vec<(f64, Vec<&str>)> = Vec::new();
    let mut trailing = Vec::new();

    let mut i = 0usize;
    while i < lines.len() && !lines[i].starts_with("#EXTINF:") {
        header.push(lines[i]);
        i += 1;
    }

    while i < lines.len() {
        let line = lines[i];
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let dur_str = rest.split(',').next().unwrap_or("0").trim();
            let dur = dur_str.parse::<f64>().unwrap_or(0.0);
            let mut seg_lines = vec![line];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                if next.starts_with("#EXTINF:") || next.starts_with("#EXT-X-ENDLIST") {
                    break;
                }
                seg_lines.push(next);
                i += 1;
                if !next.trim().is_empty() && !next.starts_with('#') {
                    break;
                }
            }
            segments.push((dur, seg_lines));
        } else {
            trailing.push(line);
            i += 1;
        }
    }

    if segments.is_empty() {
        return None;
    }

    let mut elapsed = 0.0f64;
    let mut first_kept = None;
    for (idx, (dur, _)) in segments.iter().enumerate() {
        if elapsed + dur > start_sec {
            first_kept = Some(idx);
            break;
        }
        elapsed += dur;
    }

    let start_idx = first_kept?;
    let remainder = (start_sec - elapsed).max(0.0);

    let mut out = String::with_capacity(manifest.len());
    for h in header {
        out.push_str(h);
        out.push('\n');
    }
    for (_, seg_lines) in &segments[start_idx..] {
        for s in seg_lines {
            out.push_str(s);
            out.push('\n');
        }
    }
    for t in trailing {
        out.push_str(t);
        out.push('\n');
    }
    if !out.contains("#EXT-X-ENDLIST") {
        out.push_str("#EXT-X-ENDLIST\n");
    }

    Some((out, remainder))
}

fn slice_m3u8_urls(manifest: &str, start_sec: f64) -> (Vec<String>, f64) {
    let mut init_url: Option<String> = None;
    let mut segments: Vec<(f64, String)> = Vec::new();
    let mut current_dur: Option<f64> = None;

    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#EXT-X-MAP:") {
            if let Some((_, rest)) = line.split_once("URI=\"") {
                if let Some((uri, _)) = rest.split_once('"') {
                    init_url = Some(uri.to_string());
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("#EXTINF:") {
            current_dur = rest
                .split(',')
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok());
        } else if !trimmed.starts_with('#')
            && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        {
            segments.push((current_dur.take().unwrap_or(0.0), trimmed.to_string()));
        }
    }

    let mut urls = Vec::new();
    if let Some(init) = init_url {
        urls.push(init);
    }

    if start_sec <= 0.25 {
        for (_, u) in segments {
            urls.push(u);
        }
        return (urls, 0.0);
    }

    let mut elapsed = 0.0f64;
    let mut start_idx = 0usize;
    let mut found = false;
    for (idx, (dur, _)) in segments.iter().enumerate() {
        if elapsed + dur > start_sec {
            start_idx = idx;
            found = true;
            break;
        }
        elapsed += dur;
    }

    if !found {
        return (urls, 0.0);
    }

    let remainder = (start_sec - elapsed).max(0.0);
    for (_, u) in segments.into_iter().skip(start_idx) {
        urls.push(u);
    }
    (urls, remainder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_m3u8_preserving_map_and_remainder() {
        let m3u8 = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-TARGETDURATION:10
#EXT-X-MAP:URI=\"https://cdn/init.mp4\"
#EXTINF:10.0,
https://cdn/seg0.m4s
#EXTINF:10.0,
https://cdn/seg1.m4s
#EXTINF:10.0,
https://cdn/seg2.m4s
#EXT-X-ENDLIST
";
        let (sliced, rem) = slice_m3u8(m3u8, 23.5).expect("slice");
        assert!((rem - 3.5).abs() < 0.01);
        assert!(sliced.contains("#EXT-X-MAP:URI=\"https://cdn/init.mp4\""));
        assert!(!sliced.contains("seg0.m4s"));
        assert!(!sliced.contains("seg1.m4s"));
        assert!(sliced.contains("seg2.m4s"));
        assert!(sliced.contains("#EXT-X-ENDLIST"));
    }
}
