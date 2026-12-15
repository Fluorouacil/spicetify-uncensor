use crate::config::Config;
use crate::hls_proxy::{HlsProxy, ManifestInfo};
use crate::loudness::LoudnessAnalyzer;
use crate::soundcloud::SoundCloudClient;
use crate::streamer::ResolvedStream;
use bytes::Bytes;
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, watch, Mutex, RwLock, Semaphore};
use tokio::task::JoinHandle;
use tracing::{info, warn};

const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
const MAX_SINGLE_TRACK_BYTES: usize = 48 * 1024 * 1024;
const CONCURRENT_SEGMENTS: usize = 6;
const MAX_CONCURRENT_JOBS: usize = 2;
const TRANSCODE_BITRATE_BPS: u32 = 192_000;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct TrackCacheStatus {
    pub cached: bool,
    pub active: bool,
    pub buffered_bytes: usize,
    pub duration_sec: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheStats {
    pub ram_bytes: usize,
    pub ram_tracks: usize,
    pub ram_max_bytes: usize,
    pub disk_bytes: u64,
    pub disk_tracks: usize,
    pub disk_max_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DiskMeta {
    content_type: String,
    duration_sec: Option<f64>,
    bitrate_bps: u32,
    loudness_lufs: Option<f32>,
    last_used_unix: u64,
}

struct TrackBufferState {
    buf: Vec<u8>,
    frozen: Option<Bytes>,
    content_type: String,
    bitrate_bps: u32,
    duration_sec: Option<f64>,
    complete: bool,
    failed: Option<String>,
}

impl TrackBufferState {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            frozen: None,
            content_type: "audio/mpeg".to_string(),
            bitrate_bps: TRANSCODE_BITRATE_BPS,
            duration_sec: None,
            complete: false,
            failed: None,
        }
    }

    fn current_len(&self) -> usize {
        self.frozen.as_ref().map_or(self.buf.len(), Bytes::len)
    }

    fn slice_from(&self, offset: usize) -> Option<Bytes> {
        if let Some(frozen) = &self.frozen {
            if offset >= frozen.len() {
                return None;
            }
            return Some(frozen.slice(offset..));
        }
        if offset >= self.buf.len() {
            return None;
        }
        let end = (offset + STREAM_CHUNK_BYTES).min(self.buf.len());
        Some(Bytes::copy_from_slice(&self.buf[offset..end]))
    }
}

pub struct CachedTrackEntry {
    state: RwLock<TrackBufferState>,
    tx: watch::Sender<u64>,
}

impl CachedTrackEntry {
    fn new() -> Arc<Self> {
        let (tx, _rx) = watch::channel(0u64);
        Arc::new(Self {
            state: RwLock::new(TrackBufferState::new()),
            tx,
        })
    }

    fn bump(&self) {
        let next = self.tx.borrow().wrapping_add(1);
        let _ = self.tx.send(next);
    }

    pub async fn snapshot_completed(&self) -> Option<(Bytes, String, Option<f64>)> {
        let guard = self.state.read().await;
        if guard.complete && guard.failed.is_none() {
            if let Some(bytes) = &guard.frozen {
                return Some((bytes.clone(), guard.content_type.clone(), guard.duration_sec));
            }
        }
        None
    }

    pub async fn metadata(&self) -> (String, Option<f64>) {
        let guard = self.state.read().await;
        (guard.content_type.clone(), guard.duration_sec)
    }
}

struct TrackCacheStore {
    entries: HashMap<String, Arc<CachedTrackEntry>>,
    lru: VecDeque<String>,
    completed_bytes: HashMap<String, usize>,
    total_bytes: usize,
    max_bytes: usize,
}

impl TrackCacheStore {
    fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            lru: VecDeque::new(),
            completed_bytes: HashMap::new(),
            total_bytes: 0,
            max_bytes,
        }
    }

    fn touch_lru(&mut self, key: &str) {
        if let Some(pos) = self.lru.iter().position(|k| k == key) {
            self.lru.remove(pos);
        }
        self.lru.push_back(key.to_string());
    }

    fn remove_key(&mut self, key: &str) {
        self.entries.remove(key);
        if let Some(pos) = self.lru.iter().position(|k| k == key) {
            self.lru.remove(pos);
        }
        if let Some(sz) = self.completed_bytes.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(sz);
        }
    }

    fn record_completed(&mut self, key: &str, bytes_len: usize) {
        if let Some(prev) = self.completed_bytes.insert(key.to_string(), bytes_len) {
            self.total_bytes = self.total_bytes.saturating_sub(prev);
        }
        self.total_bytes += bytes_len;
        self.touch_lru(key);
        self.evict_if_over_budget(key);
    }

    fn evict_if_over_budget(&mut self, protected_key: &str) {
        while self.total_bytes > self.max_bytes {
            let candidate = self
                .lru
                .iter()
                .find(|k| k.as_str() != protected_key && self.completed_bytes.contains_key(k.as_str()))
                .cloned();
            let Some(evict_key) = candidate else {
                break;
            };
            self.remove_key(&evict_key);
        }
    }
}

pub struct TrackCache {
    config: Arc<Config>,
    sc: Arc<SoundCloudClient>,
    hls: Arc<HlsProxy>,
    loudness: Arc<LoudnessAnalyzer>,
    inner: Mutex<TrackCacheStore>,
    job_sem: Arc<Semaphore>,
}

impl TrackCache {
    pub fn new(
        config: Arc<Config>,
        sc: Arc<SoundCloudClient>,
        hls: Arc<HlsProxy>,
        loudness: Arc<LoudnessAnalyzer>,
    ) -> Self {
        Self {
            config,
            sc,
            hls,
            loudness,
            inner: Mutex::new(TrackCacheStore::new(MAX_CACHE_BYTES)),
            job_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_JOBS)),
        }
    }

    fn disk_enabled(&self) -> bool {
        self.config.disk_cache_enabled && self.config.disk_cache_max_mb > 0
    }

    fn disk_max_bytes(&self) -> u64 {
        self.config.disk_cache_max_mb.saturating_mul(1024 * 1024)
    }

    pub async fn status(&self, key: &str) -> TrackCacheStatus {
        let entry = {
            let guard = self.inner.lock().await;
            guard.entries.get(key).cloned()
        };
        if let Some(entry) = entry {
            let guard = entry.state.read().await;
            let failed = guard.failed.is_some();
            return TrackCacheStatus {
                cached: guard.complete && !failed,
                active: !guard.complete && !failed,
                buffered_bytes: guard.current_len(),
                duration_sec: guard.duration_sec,
            };
        }

        if self.disk_enabled() {
            if let Some((size, meta)) = probe_disk_entry(&self.config.disk_cache_dir, key).await {
                return TrackCacheStatus {
                    cached: true,
                    active: false,
                    buffered_bytes: size,
                    duration_sec: meta.duration_sec,
                };
            }
        }

        TrackCacheStatus {
            cached: false,
            active: false,
            buffered_bytes: 0,
            duration_sec: None,
        }
    }

    pub async fn get_completed(&self, key: &str) -> Option<Arc<CachedTrackEntry>> {
        let entry = {
            let mut guard = self.inner.lock().await;
            let entry = guard.entries.get(key).cloned();
            if entry.is_some() {
                guard.touch_lru(key);
            }
            entry
        };

        if let Some(entry) = entry {
            let state = entry.state.read().await;
            if state.complete && state.failed.is_none() {
                drop(state);
                return Some(entry);
            }
            return None;
        }

        if self.disk_enabled() {
            return self.load_from_disk_into_ram(key).await;
        }

        None
    }

    async fn load_from_disk_into_ram(&self, key: &str) -> Option<Arc<CachedTrackEntry>> {
        let (bytes, meta) = read_disk_entry(&self.config.disk_cache_dir, key).await?;
        let len = bytes.len();
        if len == 0 || len > MAX_SINGLE_TRACK_BYTES {
            return None;
        }

        if let Some(lufs) = meta.loudness_lufs {
            self.loudness.insert_cached(key.to_string(), lufs).await;
        }

        let entry = CachedTrackEntry::new();
        {
            let mut state = entry.state.write().await;
            state.frozen = Some(bytes);
            state.content_type = meta.content_type;
            state.duration_sec = meta.duration_sec;
            state.bitrate_bps = meta.bitrate_bps.max(32_000);
            state.complete = true;
        }
        entry.bump();

        let mut guard = self.inner.lock().await;
        if let Some(existing) = guard.entries.get(key).cloned() {
            guard.touch_lru(key);
            return Some(existing);
        }
        guard.entries.insert(key.to_string(), entry.clone());
        guard.record_completed(key, len);
        Some(entry)
    }

    pub async fn get_or_start(
        self: &Arc<Self>,
        key: String,
        resolved: ResolvedStream,
        base_url: String,
    ) -> Arc<CachedTrackEntry> {
        let existing = {
            let mut guard = self.inner.lock().await;
            if let Some(entry) = guard.entries.get(&key).cloned() {
                guard.touch_lru(&key);
                Some(entry)
            } else {
                None
            }
        };

        if let Some(entry) = existing {
            let is_failed = entry.state.read().await.failed.is_some();
            if !is_failed {
                return entry;
            }
        }

        if self.disk_enabled() {
            if let Some(entry) = self.load_from_disk_into_ram(&key).await {
                return entry;
            }
        }

        let entry = CachedTrackEntry::new();
        {
            let mut guard = self.inner.lock().await;
            guard.remove_key(&key);
            guard.entries.insert(key.clone(), entry.clone());
            guard.touch_lru(&key);
        }

        let this = self.clone();
        let entry_clone = entry.clone();
        tokio::spawn(async move {
            produce_track(this, key, entry_clone, resolved, base_url).await;
        });

        entry
    }

    pub fn prefetch(
        self: Arc<Self>,
        key: String,
        resolved: ResolvedStream,
        base_url: String,
    ) {
        tokio::spawn(async move {
            let _ = self.get_or_start(key, resolved, base_url).await;
        });
    }

    pub async fn invalidate(&self, key: &str) {
        {
            let mut guard = self.inner.lock().await;
            guard.remove_key(key);
        }
        if self.disk_enabled() {
            let (audio_p, meta_p) = disk_entry_paths(&self.config.disk_cache_dir, key);
            let _ = tokio::fs::remove_file(audio_p).await;
            let _ = tokio::fs::remove_file(meta_p).await;
        }
    }

    pub async fn clear_all(&self) {
        {
            let mut guard = self.inner.lock().await;
            guard.entries.clear();
            guard.lru.clear();
            guard.completed_bytes.clear();
            guard.total_bytes = 0;
        }
        if self.config.disk_cache_dir.is_dir() {
            if let Ok(mut rd) = tokio::fs::read_dir(&self.config.disk_cache_dir).await {
                while let Ok(Some(entry)) = rd.next_entry().await {
                    let path = entry.path();
                    if path.is_file() {
                        let _ = tokio::fs::remove_file(path).await;
                    }
                }
            }
        }
    }

    pub async fn stats(&self) -> CacheStats {
        let (ram_bytes, ram_tracks) = {
            let guard = self.inner.lock().await;
            (guard.total_bytes, guard.completed_bytes.len())
        };
        let (disk_bytes, disk_tracks) = if self.disk_enabled() {
            scan_disk_usage(&self.config.disk_cache_dir).await
        } else {
            (0, 0)
        };
        CacheStats {
            ram_bytes,
            ram_tracks,
            ram_max_bytes: MAX_CACHE_BYTES,
            disk_bytes,
            disk_tracks,
            disk_max_bytes: if self.disk_enabled() {
                self.disk_max_bytes()
            } else {
                0
            },
        }
    }

    async fn append_bytes(&self, entry: &CachedTrackEntry, chunk: &[u8]) -> Result<(), String> {
        if chunk.is_empty() {
            return Ok(());
        }
        {
            let mut state = entry.state.write().await;
            if state.buf.len() + chunk.len() > MAX_SINGLE_TRACK_BYTES {
                return Err("track exceeded max RAM cache size".to_string());
            }
            state.buf.extend_from_slice(chunk);
        }
        entry.bump();
        Ok(())
    }

    async fn finish_entry(self: &Arc<Self>, key: &str, entry: &Arc<CachedTrackEntry>) {
        let (len, frozen_opt, content_type, duration_sec, bitrate_bps) = {
            let mut state = entry.state.write().await;
            let raw = std::mem::take(&mut state.buf);
            let len = raw.len();
            let frozen = Bytes::from(raw);
            state.frozen = Some(frozen.clone());
            state.complete = true;
            if let Some(dur) = state.duration_sec {
                if dur > 0.0 && len > 0 {
                    let est = ((len as f64 * 8.0) / dur).round();
                    if est.is_finite() && est >= 32_000.0 && est <= 512_000.0 {
                        state.bitrate_bps = est as u32;
                    }
                }
            } else if state.bitrate_bps > 0 && len > 0 {
                state.duration_sec = Some((len as f64 * 8.0) / state.bitrate_bps as f64);
            }
            (
                len,
                Some(frozen),
                state.content_type.clone(),
                state.duration_sec,
                state.bitrate_bps,
            )
        };
        entry.bump();

        let still_current = {
            let mut guard = self.inner.lock().await;
            if guard
                .entries
                .get(key)
                .is_some_and(|e| Arc::ptr_eq(e, entry))
            {
                guard.record_completed(key, len);
                true
            } else {
                false
            }
        };

        if still_current {
            if let Some(frozen) = frozen_opt {
                let this = self.clone();
                let key_owned = key.to_string();
                tokio::spawn(async move {
                    let mut lufs = this.loudness.get_cached(&key_owned).await;
                    if lufs.is_none() {
                        lufs = this
                            .loudness
                            .measure_bytes(&key_owned, frozen.clone())
                            .await
                            .ok();
                    }
                    if this.disk_enabled() {
                        let meta = DiskMeta {
                            content_type,
                            duration_sec,
                            bitrate_bps,
                            loudness_lufs: lufs,
                            last_used_unix: unix_now(),
                        };
                        if let Err(err) = write_disk_entry(
                            &this.config.disk_cache_dir,
                            &key_owned,
                            &frozen,
                            &meta,
                            this.disk_max_bytes(),
                        )
                        .await
                        {
                            warn!("disk cache write failed for {key_owned}: {err}");
                        }
                    }
                });
            }
        }
    }

    async fn fail_entry(&self, key: &str, entry: &Arc<CachedTrackEntry>, err: String) {
        warn!("track cache failed for {key}: {err}");
        {
            let mut state = entry.state.write().await;
            state.buf.clear();
            state.buf.shrink_to_fit();
            state.failed = Some(err);
        }
        entry.bump();

        let mut guard = self.inner.lock().await;
        if guard
            .entries
            .get(key)
            .is_some_and(|e| Arc::ptr_eq(e, entry))
        {
            guard.remove_key(key);
        }
    }
}

async fn produce_track(
    cache: Arc<TrackCache>,
    key: String,
    entry: Arc<CachedTrackEntry>,
    resolved: ResolvedStream,
    base_url: String,
) {
    let Ok(_permit) = cache.job_sem.clone().acquire_owned().await else {
        cache
            .fail_entry(&key, &entry, "cache semaphore closed".to_string())
            .await;
        return;
    };

    let result = if resolved.url.contains(".m3u8") {
        produce_hls_track(&cache, &entry, &resolved.url, &base_url).await
    } else {
        produce_progressive_track(&cache, &entry, &resolved).await
    };

    match result {
        Ok(()) => {
            cache.finish_entry(&key, &entry).await;
            let len = entry.state.read().await.current_len();
            info!("track cached in RAM ({} bytes): {}", len, resolved.title);
        }
        Err(err) => {
            cache.fail_entry(&key, &entry, err).await;
        }
    }
}

async fn produce_hls_track(
    cache: &Arc<TrackCache>,
    entry: &Arc<CachedTrackEntry>,
    upstream_url: &str,
    base_url: &str,
) -> Result<(), String> {
    let info = cache.hls.get_manifest(upstream_url, base_url).await?;
    if info.segment_ids.is_empty() {
        return Err("HLS manifest has no segments".to_string());
    }

    {
        let mut state = entry.state.write().await;
        state.duration_sec = info.duration_sec;
    }

    let mut probed_first: Option<(Bytes, String)> = None;
    if info.init_id.is_none() {
        let first = cache
            .hls
            .get_segment(&info.segment_ids[0])
            .await
            .map_err(|(_, msg)| msg)?;
        if looks_like_mp3(&first.0, &first.1) {
            return produce_mp3_hls_passthrough(cache, entry, &info, first.0).await;
        }
        probed_first = Some(first);
    }

    produce_hls_transcoded(cache, entry, info, probed_first).await
}

async fn produce_mp3_hls_passthrough(
    cache: &Arc<TrackCache>,
    entry: &Arc<CachedTrackEntry>,
    info: &ManifestInfo,
    first_bytes: Bytes,
) -> Result<(), String> {
    cache.append_bytes(entry, &first_bytes).await?;

    let remaining = &info.segment_ids[1..];
    let mut pending: VecDeque<JoinHandle<Result<Bytes, String>>> = VecDeque::new();
    let mut next_idx = 0usize;

    while next_idx < remaining.len() || !pending.is_empty() {
        while pending.len() < CONCURRENT_SEGMENTS && next_idx < remaining.len() {
            let hls = cache.hls.clone();
            let id = remaining[next_idx].clone();
            next_idx += 1;
            pending.push_back(tokio::spawn(async move {
                hls.get_segment(&id)
                    .await
                    .map(|(b, _)| b)
                    .map_err(|(_, msg)| msg)
            }));
        }

        if let Some(handle) = pending.pop_front() {
            let bytes = handle
                .await
                .map_err(|e| format!("segment task join error: {e}"))??;
            let stripped = strip_id3v2_prefix(&bytes);
            cache.append_bytes(entry, stripped).await?;
        }
    }

    Ok(())
}

async fn produce_hls_transcoded(
    cache: &Arc<TrackCache>,
    entry: &Arc<CachedTrackEntry>,
    info: ManifestInfo,
    probed_first: Option<(Bytes, String)>,
) -> Result<(), String> {
    let mut cmd = Command::new(&cache.config.ffmpeg_path);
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
        .arg("-vn")
        .arg("-c:a")
        .arg("libmp3lame")
        .arg("-b:a")
        .arg("192k")
        .arg("-compression_level")
        .arg("7")
        .arg("-write_xing")
        .arg("0")
        .arg("-flush_packets")
        .arg("1")
        .arg("-f")
        .arg("mp3")
        .arg("pipe:1");

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", cache.config.ffmpeg_path))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "ffmpeg stdin was not piped".to_string())?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg stdout was not piped".to_string())?;

    let hls = cache.hls.clone();
    let writer_handle: JoinHandle<Result<(), String>> = tokio::spawn(async move {
        let mut queue_ids = VecDeque::new();
        if let Some(init_id) = info.init_id {
            queue_ids.push_back((init_id, None));
        }
        let mut first_opt = probed_first.map(|(b, _)| b);
        for seg_id in info.segment_ids {
            let preloaded = first_opt.take();
            queue_ids.push_back((seg_id, preloaded));
        }

        let mut inflight: VecDeque<JoinHandle<Result<Bytes, String>>> = VecDeque::new();
        while !queue_ids.is_empty() || !inflight.is_empty() {
            while inflight.len() < CONCURRENT_SEGMENTS {
                let Some((id, preloaded)) = queue_ids.pop_front() else {
                    break;
                };
                if let Some(bytes) = preloaded {
                    inflight.push_back(tokio::spawn(async move { Ok(bytes) }));
                } else {
                    let hls_ref = hls.clone();
                    inflight.push_back(tokio::spawn(async move {
                        hls_ref
                            .get_segment(&id)
                            .await
                            .map(|(b, _)| b)
                            .map_err(|(_, msg)| msg)
                    }));
                }
            }

            if let Some(handle) = inflight.pop_front() {
                let bytes = handle
                    .await
                    .map_err(|e| format!("segment fetch join error: {e}"))??;
                if let Err(err) = stdin.write_all(&bytes).await {
                    return Err(format!("ffmpeg stdin write error: {err}"));
                }
            }
        }

        let _ = stdin.shutdown().await;
        Ok(())
    });

    let mut buf = vec![0u8; 16 * 1024];
    let mut read_err: Option<String> = None;
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if let Err(err) = cache.append_bytes(entry, &buf[..n]).await {
                    read_err = Some(err);
                    break;
                }
            }
            Err(err) => {
                read_err = Some(format!("ffmpeg stdout read error: {err}"));
                break;
            }
        }
    }

    if let Some(err) = read_err {
        let _ = child.kill().await;
        writer_handle.abort();
        return Err(err);
    }

    let writer_res = writer_handle
        .await
        .map_err(|e| format!("writer join error: {e}"))?;
    let status = child
        .wait()
        .await
        .map_err(|e| format!("ffmpeg wait failed: {e}"))?;

    let produced = entry.state.read().await.current_len();
    if produced == 0 {
        return Err(writer_res
            .err()
            .unwrap_or_else(|| format!("ffmpeg produced 0 bytes (exit {status})")));
    }
    if let Err(err) = writer_res {
        return Err(err);
    }
    if !status.success() {
        return Err(format!("ffmpeg exited with status {status}"));
    }

    Ok(())
}

async fn produce_progressive_track(
    cache: &Arc<TrackCache>,
    entry: &Arc<CachedTrackEntry>,
    resolved: &ResolvedStream,
) -> Result<(), String> {
    let mut resp = cache
        .sc
        .proxy_stream(&resolved.url, None, &resolved.http_headers)
        .await?;

    if !resp.status().is_success() {
        return Err(format!("upstream stream returned {}", resp.status()));
    }

    if let Some(ct) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        let mut state = entry.state.write().await;
        state.content_type = ct.to_string();
    }

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("upstream chunk read error: {e}"))?
    {
        cache.append_bytes(entry, &chunk).await?;
    }

    if entry.state.read().await.current_len() == 0 {
        return Err("upstream progressive stream returned 0 bytes".to_string());
    }

    Ok(())
}

pub struct TrackChunkStream {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
}

impl Stream for TrackChunkStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

pub fn stream_entry(entry: Arc<CachedTrackEntry>, start_sec: f64) -> TrackChunkStream {
    let (mpsc_tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    tokio::spawn(async move {
        let mut watch_rx = entry.tx.subscribe();
        let mut offset = 0usize;

        if start_sec > 0.25 {
            let raw_byte = {
                let state = entry.state.read().await;
                let bytes_per_sec = (state.bitrate_bps.max(32_000) as f64) / 8.0;
                (start_sec * bytes_per_sec).floor() as usize
            };

            loop {
                {
                    let state = entry.state.read().await;
                    let len = state.current_len();
                    if let Some(err) = &state.failed {
                        let _ = mpsc_tx
                            .send(Err(std::io::Error::other(err.clone())))
                            .await;
                        return;
                    }
                    if len >= raw_byte + 4096 || state.complete {
                        offset = if raw_byte >= len {
                            len.saturating_sub(4096)
                        } else if let Some(frozen) = &state.frozen {
                            find_mp3_frame_sync(frozen, raw_byte)
                        } else {
                            find_mp3_frame_sync(&state.buf, raw_byte)
                        };
                        break;
                    }
                }
                if watch_rx.changed().await.is_err() {
                    return;
                }
            }
        }

        loop {
            let next_chunk = {
                let state = entry.state.read().await;
                if let Some(err) = &state.failed {
                    Err(err.clone())
                } else if let Some(chunk) = state.slice_from(offset) {
                    Ok(Some((chunk, false)))
                } else if state.complete {
                    Ok(None)
                } else {
                    Ok(Some((Bytes::new(), true)))
                }
            };

            match next_chunk {
                Err(err) => {
                    let _ = mpsc_tx.send(Err(std::io::Error::other(err))).await;
                    return;
                }
                Ok(None) => return,
                Ok(Some((chunk, need_wait))) => {
                    if !need_wait {
                        offset += chunk.len();
                        if mpsc_tx.send(Ok(chunk)).await.is_err() {
                            return;
                        }
                        continue;
                    }
                }
            }

            if watch_rx.changed().await.is_err() {
                return;
            }
        }
    });

    TrackChunkStream { rx }
}

pub fn parse_byte_range(header: &str, total: usize) -> Result<(usize, usize), ()> {
    if total == 0 {
        return Err(());
    }
    let spec = header.trim().strip_prefix("bytes=").ok_or(())?.trim();
    if spec.contains(',') {
        return Err(());
    }
    let (start_str, end_str) = spec.split_once('-').ok_or(())?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        let suffix: usize = end_str.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = total.saturating_sub(suffix);
        return Ok((start, total - 1));
    }

    let start: usize = start_str.parse().map_err(|_| ())?;
    if start >= total {
        return Err(());
    }

    let end = if end_str.is_empty() {
        total - 1
    } else {
        let parsed_end: usize = end_str.parse().map_err(|_| ())?;
        if parsed_end < start {
            return Err(());
        }
        parsed_end.min(total - 1)
    };

    Ok((start, end))
}

pub fn strip_id3v2_prefix(data: &[u8]) -> &[u8] {
    if data.len() < 10 || &data[0..3] != b"ID3" {
        return data;
    }
    let size = (((data[6] & 0x7f) as usize) << 21)
        | (((data[7] & 0x7f) as usize) << 14)
        | (((data[8] & 0x7f) as usize) << 7)
        | ((data[9] & 0x7f) as usize);
    let total = 10 + size;
    if total <= data.len() {
        &data[total..]
    } else {
        data
    }
}

pub fn find_mp3_frame_sync(data: &[u8], start: usize) -> usize {
    let end = (start + 4096).min(data.len());
    if start + 1 >= end {
        return start.min(data.len());
    }
    for idx in start..end - 1 {
        if data[idx] == 0xFF && (data[idx + 1] & 0xE0) == 0xE0 && (data[idx + 1] & 0x06) != 0 {
            return idx;
        }
    }
    start.min(data.len())
}

pub fn looks_like_mp3(data: &[u8], content_type: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("audio/mpeg") || ct.contains("audio/mp3") {
        return true;
    }
    if data.len() >= 3 && &data[0..3] == b"ID3" {
        return true;
    }
    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        return false;
    }
    data.len() >= 2 && data[0] == 0xFF && (data[1] & 0xE0) == 0xE0
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn hash_key(key: &str) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for b in key.as_bytes() {
        h1 ^= *b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 = h2.wrapping_mul(0x100000001b3);
        h2 ^= *b as u64;
    }
    format!("{h1:016x}{h2:016x}")
}

fn disk_entry_paths(dir: &Path, key: &str) -> (PathBuf, PathBuf) {
    let hash = hash_key(key);
    (dir.join(format!("{hash}.bin")), dir.join(format!("{hash}.meta.json")))
}

async fn probe_disk_entry(dir: &Path, key: &str) -> Option<(usize, DiskMeta)> {
    let (audio_p, meta_p) = disk_entry_paths(dir, key);
    let audio_meta = tokio::fs::metadata(&audio_p).await.ok()?;
    if !audio_meta.is_file() || audio_meta.len() == 0 {
        return None;
    }
    let raw_meta = tokio::fs::read_to_string(&meta_p).await.ok()?;
    let meta: DiskMeta = serde_json::from_str(&raw_meta).ok()?;
    Some((audio_meta.len() as usize, meta))
}

async fn read_disk_entry(dir: &Path, key: &str) -> Option<(Bytes, DiskMeta)> {
    let (audio_p, meta_p) = disk_entry_paths(dir, key);
    let raw_meta = tokio::fs::read_to_string(&meta_p).await.ok()?;
    let mut meta: DiskMeta = serde_json::from_str(&raw_meta).ok()?;
    let bytes = tokio::fs::read(&audio_p).await.ok()?;
    if bytes.is_empty() {
        return None;
    }
    meta.last_used_unix = unix_now();
    if let Ok(json) = serde_json::to_string(&meta) {
        let _ = tokio::fs::write(&meta_p, json).await;
    }
    Some((Bytes::from(bytes), meta))
}

async fn write_disk_entry(
    dir: &Path,
    key: &str,
    bytes: &[u8],
    meta: &DiskMeta,
    max_bytes: u64,
) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Ok(());
    }
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("create cache dir: {e}"))?;

    let (audio_p, meta_p) = disk_entry_paths(dir, key);
    let audio_tmp = audio_p.with_extension("bin.tmp");
    let meta_tmp = meta_p.with_extension("meta.tmp");

    tokio::fs::write(&audio_tmp, bytes)
        .await
        .map_err(|e| format!("write temp audio: {e}"))?;
    tokio::fs::rename(&audio_tmp, &audio_p)
        .await
        .map_err(|e| format!("commit audio: {e}"))?;

    let meta_json = serde_json::to_string(meta).map_err(|e| format!("serialize meta: {e}"))?;
    tokio::fs::write(&meta_tmp, meta_json)
        .await
        .map_err(|e| format!("write temp meta: {e}"))?;
    tokio::fs::rename(&meta_tmp, &meta_p)
        .await
        .map_err(|e| format!("commit meta: {e}"))?;

    prune_disk_cache(dir, max_bytes, &audio_p).await;
    Ok(())
}

async fn prune_disk_cache(dir: &Path, max_bytes: u64, protected_audio: &Path) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return;
    };
    let mut items: Vec<(u64, u64, PathBuf, PathBuf)> = Vec::new();
    let mut total: u64 = 0;

    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("bin") {
            continue;
        }
        let Ok(file_meta) = entry.metadata().await else {
            continue;
        };
        let size = file_meta.len();
        total = total.saturating_add(size);

        let meta_path = path.with_extension("meta.json");
        let last_used = tokio::fs::read_to_string(&meta_path)
            .await
            .ok()
            .and_then(|raw| serde_json::from_str::<DiskMeta>(&raw).ok())
            .map(|m| m.last_used_unix)
            .unwrap_or(0);
        items.push((last_used, size, path, meta_path));
    }

    if total <= max_bytes {
        return;
    }
    items.sort_by_key(|(ts, _, _, _)| *ts);
    for (_, size, audio_p, meta_p) in items {
        if total <= max_bytes {
            break;
        }
        if audio_p == protected_audio {
            continue;
        }
        let _ = tokio::fs::remove_file(&audio_p).await;
        let _ = tokio::fs::remove_file(&meta_p).await;
        total = total.saturating_sub(size);
    }
}

async fn scan_disk_usage(dir: &Path) -> (u64, usize) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return (0, 0);
    };
    let mut bytes: u64 = 0;
    let mut count: usize = 0;
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("bin") {
            if let Ok(meta) = entry.metadata().await {
                bytes = bytes.saturating_add(meta.len());
                count += 1;
            }
        }
    }
    (bytes, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_rejects_invalid_byte_ranges() {
        assert_eq!(parse_byte_range("bytes=0-99", 1000), Ok((0, 99)));
        assert_eq!(parse_byte_range("bytes=500-", 1000), Ok((500, 999)));
        assert_eq!(parse_byte_range("bytes=900-5000", 1000), Ok((900, 999)));
        assert_eq!(parse_byte_range("bytes=-100", 1000), Ok((900, 999)));
        assert_eq!(parse_byte_range("bytes=-2000", 1000), Ok((0, 999)));

        assert_eq!(parse_byte_range("bytes=1000-1001", 1000), Err(()));
        assert_eq!(parse_byte_range("bytes=50-40", 1000), Err(()));
        assert_eq!(parse_byte_range("bytes=-0", 1000), Err(()));
        assert_eq!(parse_byte_range("bytes=0-10", 0), Err(()));
        assert_eq!(parse_byte_range("items=0-10", 1000), Err(()));
    }

    #[test]
    fn strips_id3v2_header_from_mp3_segments() {
        let mut seg = vec![b'I', b'D', b'3', 4, 0, 0, 0, 0, 0, 4, 1, 2, 3, 4];
        seg.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        assert_eq!(strip_id3v2_prefix(&seg), &[0xFF, 0xFB, 0x90, 0x00]);

        let raw = [0xFF, 0xFB, 0x90, 0x00];
        assert_eq!(strip_id3v2_prefix(&raw), &raw);
    }

    #[test]
    fn finds_mp3_frame_sync_near_offset() {
        let data = [0x00, 0x11, 0x22, 0xFF, 0xFB, 0x90, 0x64];
        assert_eq!(find_mp3_frame_sync(&data, 1), 3);
        assert_eq!(find_mp3_frame_sync(&[0x00, 0x11, 0x22], 1), 1);
    }

    #[test]
    fn detects_mp3_vs_fmp4() {
        assert!(looks_like_mp3(&[b'I', b'D', b'3', 3, 0], "application/octet-stream"));
        assert!(looks_like_mp3(&[0xFF, 0xFB, 0x90], "application/octet-stream"));
        assert!(looks_like_mp3(&[], "audio/mpeg"));
        assert!(!looks_like_mp3(b"\x00\x00\x00\x18ftypiso5", "video/mp4"));
    }

    #[test]
    fn lru_eviction_skips_active_incomplete_entries() {
        let mut store = TrackCacheStore::new(100);
        let active = CachedTrackEntry::new();
        let old_done = CachedTrackEntry::new();
        let new_done = CachedTrackEntry::new();

        store.entries.insert("active".into(), active);
        store.touch_lru("active");

        store.entries.insert("old".into(), old_done);
        store.record_completed("old", 60);

        store.entries.insert("new".into(), new_done);
        store.record_completed("new", 60);

        assert!(store.entries.contains_key("active"));
        assert!(!store.entries.contains_key("old"));
        assert!(store.entries.contains_key("new"));
        assert_eq!(store.total_bytes, 60);
    }

    #[tokio::test]
    async fn disk_cache_writes_reads_and_evicts_oldest() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_disk_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let m1 = DiskMeta {
            content_type: "audio/mpeg".into(),
            duration_sec: Some(10.0),
            bitrate_bps: 192_000,
            loudness_lufs: Some(-9.5),
            last_used_unix: 100,
        };
        let m2 = DiskMeta {
            last_used_unix: 200,
            ..m1.clone()
        };

        write_disk_entry(&dir, "k1", &[1u8; 60], &m1, 100)
            .await
            .expect("write k1");
        write_disk_entry(&dir, "k2", &[2u8; 60], &m2, 100)
            .await
            .expect("write k2");

        assert!(probe_disk_entry(&dir, "k1").await.is_none());
        let (bytes, meta) = read_disk_entry(&dir, "k2").await.expect("read k2");
        assert_eq!(bytes.len(), 60);
        assert_eq!(meta.loudness_lufs, Some(-9.5));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
