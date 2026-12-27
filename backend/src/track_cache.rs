use crate::config::Config;
use crate::hls_proxy::{HlsProxy, ManifestInfo};
use crate::loudness::LoudnessAnalyzer;
use crate::matcher::{entry_matches_artist, normalize_artist, normalize_title, split_artists};
use crate::overrides::normalize_soundcloud_url;
use crate::soundcloud::SoundCloudClient;
use crate::streamer::ResolvedStream;
use bytes::Bytes;
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, watch, Mutex, RwLock, Semaphore};
use tokio::task::{AbortHandle, JoinHandle};
use tracing::{info, warn};

static DISK_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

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
    pub cache_version: Option<String>,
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
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

struct TrackBufferState {
    buf: Vec<u8>,
    frozen: Option<Bytes>,
    content_type: String,
    bitrate_bps: u32,
    duration_sec: Option<f64>,
    source_url: Option<String>,
    version: String,
    complete: bool,
    failed: Option<String>,
}

impl TrackBufferState {
    fn new(source_url: Option<String>, version: String) -> Self {
        Self {
            buf: Vec::new(),
            frozen: None,
            content_type: "audio/mpeg".to_string(),
            bitrate_bps: TRANSCODE_BITRATE_BPS,
            duration_sec: None,
            source_url,
            version,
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

pub fn compute_cache_version(source_url: Option<&str>, fallback_gen: u64) -> String {
    if let Some(u) = source_url.and_then(normalize_soundcloud_url).or_else(|| source_url.map(ToString::to_string)) {
        hash_key(&u)[..12].to_string()
    } else {
        format!("g{fallback_gen}")
    }
}

fn source_matches(actual: Option<&str>, expected: Option<&str>) -> bool {
    let Some(exp_raw) = expected else {
        return true;
    };
    let Some(act_raw) = actual else {
        return false;
    };
    let exp_norm = normalize_soundcloud_url(exp_raw).unwrap_or_else(|| exp_raw.trim().to_string());
    let act_norm = normalize_soundcloud_url(act_raw).unwrap_or_else(|| act_raw.trim().to_string());
    !exp_norm.is_empty() && exp_norm == act_norm
}

pub struct CachedTrackEntry {
    entry_gen: u64,
    cancelled: AtomicBool,
    state: RwLock<TrackBufferState>,
    tx: watch::Sender<u64>,
}

impl CachedTrackEntry {
    fn new(entry_gen: u64, source_url: Option<String>) -> Arc<Self> {
        let version = compute_cache_version(source_url.as_deref(), entry_gen);
        let (tx, _rx) = watch::channel(0u64);
        Arc::new(Self {
            entry_gen,
            cancelled: AtomicBool::new(false),
            state: RwLock::new(TrackBufferState::new(source_url, version)),
            tx,
        })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.bump();
    }

    pub async fn wait_completed(&self) -> Result<(Bytes, String), String> {
        let mut rx = self.tx.subscribe();
        loop {
            {
                let state = self.state.read().await;
                if let Some(err) = &state.failed {
                    return Err(err.clone());
                }
                if state.complete {
                    return state
                        .frozen
                        .clone()
                        .map(|b| (b, state.content_type.clone()))
                        .ok_or_else(|| "cached track completed with empty buffer".to_string());
                }
            }
            if self.cancelled.load(Ordering::SeqCst) {
                return Err("track download cancelled".to_string());
            }
            if rx.changed().await.is_err() {
                return Err("track cache channel closed".to_string());
            }
        }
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
    entry_meta: HashMap<String, (String, String)>,
    tasks: HashMap<String, (u64, AbortHandle)>,
    invalidated_gen: HashMap<String, u64>,
    global_clear_gen: u64,
    lru: VecDeque<String>,
    completed_bytes: HashMap<String, usize>,
    total_bytes: usize,
    max_bytes: usize,
}

impl TrackCacheStore {
    fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            entry_meta: HashMap::new(),
            tasks: HashMap::new(),
            invalidated_gen: HashMap::new(),
            global_clear_gen: 0,
            lru: VecDeque::new(),
            completed_bytes: HashMap::new(),
            total_bytes: 0,
            max_bytes,
        }
    }

    fn is_entry_valid(&self, key: &str, entry: &Arc<CachedTrackEntry>) -> bool {
        if entry.entry_gen <= self.global_clear_gen {
            return false;
        }
        if let Some(&inv_gen) = self.invalidated_gen.get(key) {
            if entry.entry_gen <= inv_gen {
                return false;
            }
        }
        self.entries.get(key).is_some_and(|e| Arc::ptr_eq(e, entry))
    }

    fn touch_lru(&mut self, key: &str) {
        if let Some(pos) = self.lru.iter().position(|k| k == key) {
            self.lru.remove(pos);
        }
        self.lru.push_back(key.to_string());
    }

    fn remove_key(&mut self, key: &str) {
        if let Some((_, handle)) = self.tasks.remove(key) {
            handle.abort();
            if let Some(entry) = self.entries.get(key) {
                entry.cancel();
            }
        }
        self.entries.remove(key);
        self.entry_meta.remove(key);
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
    next_gen: AtomicU64,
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
            next_gen: AtomicU64::new(1),
        }
    }

    fn alloc_gen(&self) -> u64 {
        self.next_gen.fetch_add(1, Ordering::SeqCst)
    }

    fn disk_enabled(&self) -> bool {
        self.config.disk_cache_enabled && self.config.disk_cache_max_mb > 0
    }

    fn disk_max_bytes(&self) -> u64 {
        self.config.disk_cache_max_mb.saturating_mul(1024 * 1024)
    }

    pub async fn status(&self, key: &str, expected_source_url: Option<&str>) -> TrackCacheStatus {
        let entry = {
            let guard = self.inner.lock().await;
            guard.entries.get(key).cloned()
        };
        if let Some(entry) = entry {
            let (cached, active, buffered_bytes, duration_sec, version, source_ok) = {
                let guard = entry.state.read().await;
                let failed = guard.failed.is_some();
                let ok = source_matches(guard.source_url.as_deref(), expected_source_url);
                (
                    guard.complete && !failed,
                    !guard.complete && !failed,
                    guard.current_len(),
                    guard.duration_sec,
                    guard.version.clone(),
                    ok,
                )
            };
            if source_ok {
                return TrackCacheStatus {
                    cached,
                    active,
                    buffered_bytes,
                    duration_sec,
                    cache_version: Some(version),
                };
            }
            self.invalidate(key).await;
            return TrackCacheStatus {
                cached: false,
                active: false,
                buffered_bytes: 0,
                duration_sec: None,
                cache_version: None,
            };
        }

        if self.disk_enabled() {
            if let Some((size, meta)) = probe_disk_entry(&self.config.disk_cache_dir, key).await {
                if source_matches(meta.source_url.as_deref(), expected_source_url) {
                    return TrackCacheStatus {
                        cached: true,
                        active: false,
                        buffered_bytes: size,
                        duration_sec: meta.duration_sec,
                        cache_version: Some(compute_cache_version(meta.source_url.as_deref(), 0)),
                    };
                }
                self.invalidate(key).await;
            }
        }

        TrackCacheStatus {
            cached: false,
            active: false,
            buffered_bytes: 0,
            duration_sec: None,
            cache_version: None,
        }
    }

    pub async fn get_completed(
        &self,
        key: &str,
        expected_source_url: Option<&str>,
    ) -> Option<Arc<CachedTrackEntry>> {
        let entry = {
            let mut guard = self.inner.lock().await;
            let entry = guard.entries.get(key).cloned();
            if entry.is_some() {
                guard.touch_lru(key);
            }
            entry
        };

        if let Some(entry) = entry {
            let (is_complete, source_ok) = {
                let state = entry.state.read().await;
                (
                    state.complete && state.failed.is_none(),
                    source_matches(state.source_url.as_deref(), expected_source_url),
                )
            };
            if !source_ok {
                self.invalidate(key).await;
                return None;
            }
            if is_complete {
                return Some(entry);
            }
            return None;
        }

        if self.disk_enabled() {
            return self.load_from_disk_into_ram(key, expected_source_url).await;
        }

        None
    }

    async fn load_from_disk_into_ram(
        &self,
        key: &str,
        expected_source_url: Option<&str>,
    ) -> Option<Arc<CachedTrackEntry>> {
        let (bytes, meta) = read_disk_entry(&self.config.disk_cache_dir, key).await?;
        if !source_matches(meta.source_url.as_deref(), expected_source_url) {
            self.invalidate(key).await;
            return None;
        }
        let len = bytes.len();
        if len == 0 || len > MAX_SINGLE_TRACK_BYTES {
            return None;
        }

        if let Some(lufs) = meta.loudness_lufs {
            self.loudness.insert_cached(key.to_string(), lufs).await;
        }

        let entry_gen = self.alloc_gen();
        let entry = CachedTrackEntry::new(entry_gen, meta.source_url.clone());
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
        if let (Some(a), Some(t)) = (meta.artist, meta.title) {
            guard.entry_meta.insert(key.to_string(), (a, t));
        }
        guard.record_completed(key, len);
        Some(entry)
    }

    pub async fn get_or_start(
        self: &Arc<Self>,
        key: String,
        artist: String,
        title: String,
        resolved: ResolvedStream,
        base_url: String,
    ) -> Arc<CachedTrackEntry> {
        let canonical_url = resolved.canonical_source_url();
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
            let (is_failed, source_ok) = {
                let state = entry.state.read().await;
                (
                    state.failed.is_some(),
                    source_matches(state.source_url.as_deref(), canonical_url.as_deref()),
                )
            };
            if !is_failed && source_ok {
                return entry;
            }
            if !source_ok {
                self.invalidate(&key).await;
            }
        }

        if self.disk_enabled() {
            if let Some(entry) = self
                .load_from_disk_into_ram(&key, canonical_url.as_deref())
                .await
            {
                return entry;
            }
        }

        let entry_gen = self.alloc_gen();
        let entry = CachedTrackEntry::new(entry_gen, canonical_url);
        {
            let mut guard = self.inner.lock().await;
            guard.remove_key(&key);
            guard.entries.insert(key.clone(), entry.clone());
            guard.entry_meta.insert(key.clone(), (artist.clone(), title.clone()));
            guard.touch_lru(&key);
        }

        let this = self.clone();
        let key_clone = key.clone();
        let entry_clone = entry.clone();
        let handle = tokio::spawn(async move {
            produce_track(this, key_clone, artist, title, entry_clone, resolved, base_url).await;
        });

        {
            let mut guard = self.inner.lock().await;
            if guard
                .entries
                .get(&key)
                .is_some_and(|e| Arc::ptr_eq(e, &entry))
            {
                guard.tasks.insert(key, (entry_gen, handle.abort_handle()));
            } else {
                handle.abort();
            }
        }

        entry
    }

    pub fn prefetch(
        self: Arc<Self>,
        key: String,
        artist: String,
        title: String,
        resolved: ResolvedStream,
        base_url: String,
    ) {
        tokio::spawn(async move {
            let _ = self
                .get_or_start(key, artist, title, resolved, base_url)
                .await;
        });
    }

    pub async fn invalidate(&self, key: &str) {
        let inv_gen = self.alloc_gen();
        {
            let mut guard = self.inner.lock().await;
            guard.invalidated_gen.insert(key.to_string(), inv_gen);
            if guard.invalidated_gen.len() > 1024 {
                guard.invalidated_gen.clear();
                guard.global_clear_gen = inv_gen;
            }
            guard.remove_key(key);
        }
        if self.disk_enabled() {
            let (audio_p, meta_p) = disk_entry_paths(&self.config.disk_cache_dir, key);
            let _ = tokio::fs::remove_file(audio_p).await;
            let _ = tokio::fs::remove_file(meta_p).await;
        }
    }

    pub async fn invalidate_matching(&self, artist: &str, title: &str) {
        let exact_key = LoudnessAnalyzer::track_key(artist, title);
        let target_title = normalize_title(title);
        let q_artists = split_artists(artist);
        let full_q = normalize_artist(artist);

        let mut keys_to_invalidate = vec![exact_key];
        if !target_title.is_empty() && (!q_artists.is_empty() || !full_q.is_empty()) {
            let guard = self.inner.lock().await;
            for (k, (e_artist, e_title)) in &guard.entry_meta {
                if normalize_title(e_title) == target_title {
                    let e_artists = split_artists(e_artist);
                    if entry_matches_artist(&e_artists, &q_artists, &full_q)
                        && !keys_to_invalidate.contains(k)
                    {
                        keys_to_invalidate.push(k.clone());
                    }
                }
            }
        }

        for k in keys_to_invalidate {
            self.invalidate(&k).await;
        }
    }

    pub async fn clear_all(&self) {
        let clear_gen = self.alloc_gen();
        {
            let mut guard = self.inner.lock().await;
            let drained_tasks: Vec<_> = guard.tasks.drain().collect();
            for (k, (_, handle)) in drained_tasks {
                handle.abort();
                if let Some(entry) = guard.entries.get(&k) {
                    entry.cancel();
                }
            }
            guard.global_clear_gen = clear_gen;
            guard.invalidated_gen.clear();
            guard.entries.clear();
            guard.entry_meta.clear();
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

    async fn finish_entry(
        self: &Arc<Self>,
        key: &str,
        artist: String,
        title: String,
        entry: &Arc<CachedTrackEntry>,
    ) {
        let (len, frozen_opt, content_type, duration_sec, bitrate_bps, source_url) = {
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
                state.source_url.clone(),
            )
        };
        entry.bump();

        let still_current = {
            let mut guard = self.inner.lock().await;
            guard.tasks.remove(key);
            if guard.is_entry_valid(key, entry) {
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
                let entry_ref = entry.clone();
                tokio::spawn(async move {
                    let mut lufs = this.loudness.get_cached(&key_owned).await;
                    if lufs.is_none() {
                        // Only persist loudness if entry is still valid before spending ffmpeg time.
                        let valid_before_lufs =
                            this.inner.lock().await.is_entry_valid(&key_owned, &entry_ref);
                        if !valid_before_lufs {
                            return;
                        }
                        lufs = this
                            .loudness
                            .measure_bytes(&key_owned, frozen.clone())
                            .await
                            .ok();
                    }
                    // Re-check right before disk commit so an invalidate() during LUFS never gets overwritten.
                    let valid_before_write =
                        this.inner.lock().await.is_entry_valid(&key_owned, &entry_ref);
                    if !valid_before_write {
                        return;
                    }
                    if this.disk_enabled() {
                        let meta = DiskMeta {
                            content_type,
                            duration_sec,
                            bitrate_bps,
                            loudness_lufs: lufs,
                            last_used_unix: unix_now(),
                            source_url,
                            artist: Some(artist),
                            title: Some(title),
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
    artist: String,
    title: String,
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
            cache.finish_entry(&key, artist, title, &entry).await;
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
    let stripped_first = strip_xing_or_info_frame(strip_id3v2_prefix(&first_bytes));
    if let Some(bps) = parse_mp3_frame_bitrate_bps(stripped_first) {
        let mut state = entry.state.write().await;
        state.bitrate_bps = bps;
    }
    cache.append_bytes(entry, stripped_first).await?;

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

pub fn parse_mp3_frame_bitrate_bps(data: &[u8]) -> Option<u32> {
    const MPEG1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const MPEG2_L3: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];
    let limit = data.len().min(4096);
    if limit < 4 {
        return None;
    }
    for idx in 0..limit - 3 {
        if data[idx] != 0xFF || (data[idx + 1] & 0xE0) != 0xE0 {
            continue;
        }
        let version_bits = (data[idx + 1] >> 3) & 0x03;
        let layer_bits = (data[idx + 1] >> 1) & 0x03;
        if version_bits == 1 || layer_bits != 1 {
            continue;
        }
        let bitrate_idx = ((data[idx + 2] >> 4) & 0x0F) as usize;
        let sr_idx = ((data[idx + 2] >> 2) & 0x03) as usize;
        if bitrate_idx == 0 || bitrate_idx == 15 || sr_idx == 3 {
            continue;
        }
        let kbps = if version_bits == 3 {
            MPEG1_L3[bitrate_idx]
        } else {
            MPEG2_L3[bitrate_idx]
        };
        if kbps > 0 {
            return Some(kbps * 1000);
        }
    }
    None
}

pub fn strip_xing_or_info_frame(data: &[u8]) -> &[u8] {
    const MPEG1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const MPEG2_L3: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];
    const MPEG1_SR: [u32; 3] = [44_100, 48_000, 32_000];
    const MPEG2_SR: [u32; 3] = [22_050, 24_000, 16_000];
    const MPEG25_SR: [u32; 3] = [11_025, 12_000, 8_000];

    let idx = find_mp3_frame_sync(data, 0);
    if idx + 4 > data.len() {
        return data;
    }
    let h1 = data[idx + 1];
    let h2 = data[idx + 2];
    let h3 = data[idx + 3];
    let version_bits = (h1 >> 3) & 0x03;
    let layer_bits = (h1 >> 1) & 0x03;
    if version_bits == 1 || layer_bits != 1 {
        return data;
    }
    let bitrate_idx = ((h2 >> 4) & 0x0F) as usize;
    let sr_idx = ((h2 >> 2) & 0x03) as usize;
    if bitrate_idx == 0 || bitrate_idx == 15 || sr_idx >= 3 {
        return data;
    }
    let is_mono = ((h3 >> 6) & 0x03) == 3;
    let xing_offset = match (version_bits == 3, is_mono) {
        (true, true) => 4 + 17,
        (true, false) => 4 + 32,
        (false, true) => 4 + 9,
        (false, false) => 4 + 17,
    };
    if idx + xing_offset + 4 > data.len() {
        return data;
    }
    let tag = &data[idx + xing_offset..idx + xing_offset + 4];
    if tag != b"Xing" && tag != b"Info" {
        return data;
    }

    let padding = ((h2 >> 1) & 0x01) as usize;
    let (bitrate_bps, sample_rate, coeff) = if version_bits == 3 {
        (MPEG1_L3[bitrate_idx] * 1000, MPEG1_SR[sr_idx], 144usize)
    } else if version_bits == 2 {
        (MPEG2_L3[bitrate_idx] * 1000, MPEG2_SR[sr_idx], 72usize)
    } else {
        (MPEG2_L3[bitrate_idx] * 1000, MPEG25_SR[sr_idx], 72usize)
    };
    let frame_len = (coeff * bitrate_bps as usize) / sample_rate as usize + padding;
    if frame_len > 0 && idx + frame_len <= data.len() {
        &data[idx + frame_len..]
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
        let seq = DISK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let meta_tmp = meta_p.with_extension(format!("meta.{}.{}.tmp", std::process::id(), seq));
        if tokio::fs::write(&meta_tmp, json).await.is_ok() {
            let _ = tokio::fs::rename(&meta_tmp, &meta_p).await;
        }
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
    let seq = DISK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let audio_tmp = audio_p.with_extension(format!("bin.{pid}.{seq}.tmp"));
    let meta_tmp = meta_p.with_extension(format!("meta.{pid}.{seq}.tmp"));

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
    fn parses_mp3_bitrate_and_strips_xing_frame() {
        // MPEG1 Layer III, 128 kbps (idx=9), 44100 Hz (idx=0), stereo (mode=0)
        // frame_len = 144 * 128000 / 44100 = 417 bytes
        let mut frame = vec![0u8; 417];
        frame[0] = 0xFF;
        frame[1] = 0xFB; // MPEG1, Layer III, no CRC
        frame[2] = 0x90; // 128 kbps, 44100 Hz, no padding
        frame[3] = 0x00; // stereo
        frame[36..40].copy_from_slice(b"Xing");
        let audio_tail = [0xFFu8, 0xFB, 0x90, 0x00, 0xAA, 0xBB];
        let mut combined = frame;
        combined.extend_from_slice(&audio_tail);

        assert_eq!(parse_mp3_frame_bitrate_bps(&combined), Some(128_000));
        assert_eq!(strip_xing_or_info_frame(&combined), &audio_tail);
        assert_eq!(strip_xing_or_info_frame(&audio_tail), &audio_tail);
    }

    #[test]
    fn source_url_matching_invalidates_stale_entries() {
        assert!(source_matches(Some("https://soundcloud.com/a/b"), None));
        assert!(source_matches(
            Some("https://soundcloud.com/a/b"),
            Some("https://www.soundcloud.com/a/b?si=123")
        ));
        assert!(!source_matches(
            Some("https://soundcloud.com/a/old"),
            Some("https://soundcloud.com/a/new")
        ));
        assert!(!source_matches(None, Some("https://soundcloud.com/a/new")));
    }

    #[test]
    fn lru_eviction_skips_active_incomplete_entries() {
        let mut store = TrackCacheStore::new(100);
        let active = CachedTrackEntry::new(1, None);
        let old_done = CachedTrackEntry::new(2, None);
        let new_done = CachedTrackEntry::new(3, None);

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
            source_url: Some("https://soundcloud.com/a/1".into()),
            artist: Some("A".into()),
            title: Some("1".into()),
        };
        let m2 = DiskMeta {
            last_used_unix: 200,
            source_url: Some("https://soundcloud.com/a/2".into()),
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
        assert_eq!(
            meta.source_url.as_deref(),
            Some("https://soundcloud.com/a/2")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn invalidated_entry_is_rejected_by_is_entry_valid() {
        let mut store = TrackCacheStore::new(1024);
        let e1 = CachedTrackEntry::new(1, Some("https://soundcloud.com/a/old".into()));
        store.entries.insert("k".into(), e1.clone());
        assert!(store.is_entry_valid("k", &e1));

        store.invalidated_gen.insert("k".into(), 2);
        store.remove_key("k");
        assert!(!store.is_entry_valid("k", &e1));

        let e2 = CachedTrackEntry::new(3, Some("https://soundcloud.com/a/new".into()));
        store.entries.insert("k".into(), e2.clone());
        assert!(!store.is_entry_valid("k", &e1));
        assert!(store.is_entry_valid("k", &e2));

        store.global_clear_gen = 4;
        assert!(!store.is_entry_valid("k", &e2));
    }
}
