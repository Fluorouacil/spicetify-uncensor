use crate::hls_proxy::HlsProxy;
use crate::matcher::normalize_exact;
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::{watch, Mutex};
use tracing::warn;

const MAX_CACHE_ENTRIES: usize = 512;

pub struct LoudnessAnalyzer {
    ffmpeg_path: String,
    hls: Arc<HlsProxy>,
    cache: Mutex<HashMap<String, f32>>,
    inflight: Mutex<HashMap<String, watch::Receiver<bool>>>,
}

impl LoudnessAnalyzer {
    pub fn new(ffmpeg_path: String, hls: Arc<HlsProxy>) -> Self {
        Self {
            ffmpeg_path,
            hls,
            cache: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
        }
    }

    pub fn track_key(artist: &str, title: &str) -> String {
        format!(
            "{}::{}",
            normalize_exact(artist),
            normalize_exact(title)
        )
    }

    pub async fn get_cached(&self, key: &str) -> Option<f32> {
        self.cache.lock().await.get(key).copied()
    }

    pub async fn insert_cached(&self, key: String, lufs: f32) {
        if !lufs.is_finite() || !(-45.0..=0.0).contains(&lufs) {
            return;
        }
        let mut cache = self.cache.lock().await;
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, lufs);
    }

    pub async fn invalidate(&self, key: &str) {
        self.cache.lock().await.remove(key);
    }

    pub async fn clear_cache(&self) {
        self.cache.lock().await.clear();
    }

    pub async fn measure_bytes(&self, key: &str, bytes: bytes::Bytes) -> Result<f32, String> {
        if bytes.is_empty() {
            return Err("audio bytes empty".to_string());
        }
        self.run_deduped(key, || async move {
            self.analyze_bytes_with_ffmpeg(bytes.to_vec()).await
        })
        .await
    }

    pub async fn measure_hls(
        &self,
        key: &str,
        upstream_url: &str,
        base_url: &str,
    ) -> Result<f32, String> {
        self.run_deduped(key, || async {
            let info = self.hls.get_manifest(upstream_url, base_url).await?;
            let indices = pick_sample_indices(info.segment_ids.len());
            if indices.is_empty() {
                return Err("HLS manifest has no media segments".to_string());
            }

            let mut target_ids = Vec::with_capacity(1 + indices.len());
            if let Some(init_id) = info.init_id {
                target_ids.push(init_id);
            }
            for idx in indices {
                target_ids.push(info.segment_ids[idx].clone());
            }

            let mut handles = Vec::with_capacity(target_ids.len());
            for id in target_ids {
                let hls = self.hls.clone();
                handles.push(tokio::spawn(async move { hls.get_segment(&id).await }));
            }

            let mut combined = Vec::new();
            for handle in handles {
                let (bytes, _) = handle
                    .await
                    .map_err(|e| format!("segment fetch join error: {e}"))?
                    .map_err(|(_, msg)| msg)?;
                combined.extend_from_slice(&bytes);
            }

            if combined.is_empty() {
                return Err("sampled HLS audio is empty".to_string());
            }

            self.analyze_bytes_with_ffmpeg(combined).await
        })
        .await
    }

    pub async fn measure_file(&self, key: &str, path: &Path) -> Result<f32, String> {
        let path_owned = path.to_path_buf();
        self.run_deduped(key, || async move {
            let mut cmd = self.base_ffmpeg_cmd();
            cmd.stdin(Stdio::null())
                .arg("-i")
                .arg(&path_owned)
                .arg("-af")
                .arg("ebur128=framelog=quiet")
                .arg("-f")
                .arg("null")
                .arg("-");

            let output = cmd
                .output()
                .await
                .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", self.ffmpeg_path))?;
            let stderr = String::from_utf8_lossy(&output.stderr);
            parse_integrated_lufs(&stderr).ok_or_else(|| {
                format!(
                    "failed to parse LUFS for {} (exit {})",
                    path_owned.display(),
                    output.status
                )
            })
        })
        .await
    }

    pub fn prefetch_hls(
        self: Arc<Self>,
        key: String,
        upstream_url: String,
        base_url: String,
    ) {
        tokio::spawn(async move {
            if let Err(err) = self.measure_hls(&key, &upstream_url, &base_url).await {
                warn!("background loudness measurement skipped for {key}: {err}");
            }
        });
    }

    async fn run_deduped<F, Fut>(&self, key: &str, work: F) -> Result<f32, String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<f32, String>>,
    {
        if let Some(cached) = self.get_cached(key).await {
            return Ok(cached);
        }

        let (tx, maybe_rx) = {
            let mut inflight = self.inflight.lock().await;
            if let Some(cached) = self.get_cached(key).await {
                return Ok(cached);
            }
            if let Some(rx) = inflight.get(key) {
                (None, Some(rx.clone()))
            } else {
                let (tx, rx) = watch::channel(false);
                inflight.insert(key.to_string(), rx);
                (Some(tx), None)
            }
        };

        if let Some(mut rx) = maybe_rx {
            let _ = rx.wait_for(|done| *done).await;
            if let Some(cached) = self.get_cached(key).await {
                return Ok(cached);
            }
            return Err("concurrent loudness measurement failed".to_string());
        }

        let tx = tx.expect("inflight sender initialized");

        let result = work().await;
        if let Ok(lufs) = result {
            let mut cache = self.cache.lock().await;
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(key.to_string(), lufs);
        }

        self.inflight.lock().await.remove(key);
        let _ = tx.send(true);

        result
    }

    fn base_ffmpeg_cmd(&self) -> Command {
        let mut cmd = Command::new(&self.ffmpeg_path);
        cmd.arg("-hide_banner")
            .arg("-nostats")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        cmd
    }

    async fn analyze_bytes_with_ffmpeg(&self, bytes: Vec<u8>) -> Result<f32, String> {
        let mut cmd = self.base_ffmpeg_cmd();
        cmd.stdin(Stdio::piped())
            .arg("-i")
            .arg("pipe:0")
            .arg("-af")
            .arg("ebur128=framelog=quiet")
            .arg("-f")
            .arg("null")
            .arg("-");

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", self.ffmpeg_path))?;

        let writer_handle = if let Some(mut stdin) = child.stdin.take() {
            Some(tokio::spawn(async move {
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            }))
        } else {
            None
        };

        let output = child
            .wait_with_output()
            .await
            .map_err(|e| format!("ffmpeg ebur128 wait failed: {e}"))?;

        if let Some(handle) = writer_handle {
            let _ = handle.await;
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        parse_integrated_lufs(&stderr).ok_or_else(|| {
            format!(
                "failed to parse LUFS from ffmpeg output (exit {})",
                output.status
            )
        })
    }
}

pub fn pick_sample_indices(len: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    if len <= 3 {
        return (0..len).collect();
    }
    let mut indices = vec![len / 4, len / 2, (3 * len) / 4];
    indices.sort_unstable();
    indices.dedup();
    indices
}

pub fn parse_integrated_lufs(stderr: &str) -> Option<f32> {
    let section_idx = stderr.rfind("Integrated loudness:")?;
    let after = &stderr[section_idx..];
    for line in after.lines().skip(1) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("I:") {
            let val_str = rest.split_whitespace().next()?;
            let val: f32 = val_str.parse().ok()?;
            if val.is_finite() && (-45.0..=0.0).contains(&val) {
                return Some(val);
            }
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_expected_sample_indices() {
        assert_eq!(pick_sample_indices(0), Vec::<usize>::new());
        assert_eq!(pick_sample_indices(1), vec![0]);
        assert_eq!(pick_sample_indices(3), vec![0, 1, 2]);
        assert_eq!(pick_sample_indices(4), vec![1, 2, 3]);
        assert_eq!(pick_sample_indices(10), vec![2, 5, 7]);
    }

    #[test]
    fn parses_ebur128_integrated_loudness() {
        let log = "\
[Parsed_ebur128_0 @ 000001] Summary:

  Integrated loudness:
    I:          -7.7 LUFS
    Threshold: -17.8 LUFS

  Loudness range:
    LRA:         2.0 LU
";
        assert_eq!(parse_integrated_lufs(log), Some(-7.7));
    }

    #[test]
    fn rejects_out_of_range_or_missing_lufs() {
        let missing = "no summary here";
        assert_eq!(parse_integrated_lufs(missing), None);

        let invalid = "  Integrated loudness:\n    I:          -70.0 LUFS\n";
        assert_eq!(parse_integrated_lufs(invalid), None);
    }
}
