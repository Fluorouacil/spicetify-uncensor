use crate::config::Config;
use crate::hls_proxy::{HlsProxy, ManifestInfo};
use crate::soundcloud::SoundCloudClient;
use crate::streamer::ResolvedStream;
use bytes::Bytes;
use futures_core::Stream;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};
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
    inner: Mutex<TrackCacheStore>,
    job_sem: Arc<Semaphore>,
}

impl TrackCache {
    pub fn new(config: Arc<Config>, sc: Arc<SoundCloudClient>, hls: Arc<HlsProxy>) -> Self {
        Self {
            config,
            sc,
            hls,
            inner: Mutex::new(TrackCacheStore::new(MAX_CACHE_BYTES)),
            job_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_JOBS)),
        }
    }

    pub async fn status(&self, key: &str) -> TrackCacheStatus {
        let entry = {
            let guard = self.inner.lock().await;
            guard.entries.get(key).cloned()
        };
        let Some(entry) = entry else {
            return TrackCacheStatus {
                cached: false,
                active: false,
                buffered_bytes: 0,
                duration_sec: None,
            };
        };

        let guard = entry.state.read().await;
        let failed = guard.failed.is_some();
        TrackCacheStatus {
            cached: guard.complete && !failed,
            active: !guard.complete && !failed,
            buffered_bytes: guard.current_len(),
            duration_sec: guard.duration_sec,
        }
    }

    pub async fn get_completed(&self, key: &str) -> Option<Arc<CachedTrackEntry>> {
        let entry = {
            let mut guard = self.inner.lock().await;
            let entry = guard.entries.get(key).cloned()?;
            guard.touch_lru(key);
            entry
        };

        let state = entry.state.read().await;
        if state.complete && state.failed.is_none() {
            drop(state);
            Some(entry)
        } else {
            None
        }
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

    async fn finish_entry(&self, key: &str, entry: &Arc<CachedTrackEntry>) {
        let len = {
            let mut state = entry.state.write().await;
            let raw = std::mem::take(&mut state.buf);
            let len = raw.len();
            state.frozen = Some(Bytes::from(raw));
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
            len
        };
        entry.bump();

        let mut guard = self.inner.lock().await;
        if guard
            .entries
            .get(key)
            .is_some_and(|e| Arc::ptr_eq(e, entry))
        {
            guard.record_completed(key, len);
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
}
