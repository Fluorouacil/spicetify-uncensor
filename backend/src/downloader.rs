use crate::config::Config;
use crate::loudness::LoudnessAnalyzer;
use crate::matcher::sanitize_filename;
use crate::proxy::ProxyManager;
use crate::streamer::Streamer;
use crate::track_cache::TrackCache;
use bytes::Bytes;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, Tag};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::info;

#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub override_url: Option<String>,
    pub duration_ms: Option<u64>,
}

pub struct Downloader {
    config: Arc<Config>,
    proxy: Arc<ProxyManager>,
    streamer: Arc<Streamer>,
    track_cache: Arc<TrackCache>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Downloader {
    pub fn new(
        config: Arc<Config>,
        proxy: Arc<ProxyManager>,
        streamer: Arc<Streamer>,
        track_cache: Arc<TrackCache>,
    ) -> Self {
        Self {
            config,
            proxy,
            streamer,
            track_cache,
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub async fn download(&self, req: DownloadRequest) -> Result<PathBuf, String> {
        tokio::fs::create_dir_all(&self.config.output_dir)
            .await
            .map_err(|e| format!("failed to create output dir: {e}"))?;

        let stem = sanitize_filename(&req.artist, &req.title);
        let lock = self.track_lock(&stem).await;
        let _guard = lock.lock().await;

        if let Some(existing) = find_local_file(&self.config.output_dir, &req.artist, &req.title) {
            return Ok(existing);
        }

        let track_key = LoudnessAnalyzer::track_key(&req.artist, &req.title);
        let (audio_bytes, content_type) = self.fetch_audio_bytes(&track_key, &req).await?;

        let ext = &self.config.audio_format;
        let temp_audio = self
            .config
            .output_dir
            .join(format!(".uncensor_{stem}.{ext}"));
        let final_audio = self.config.output_dir.join(format!("{stem}.{ext}"));

        if temp_audio.exists() {
            let _ = tokio::fs::remove_file(&temp_audio).await;
        }

        if ext == "mp3" && is_mp3_audio(&audio_bytes, &content_type) {
            tokio::fs::write(&temp_audio, &audio_bytes)
                .await
                .map_err(|e| format!("failed to write audio file: {e}"))?;
        } else {
            let temp_src = self
                .config
                .output_dir
                .join(format!(".uncensor_src_{stem}.bin"));
            if let Err(err) = tokio::fs::write(&temp_src, &audio_bytes).await {
                let _ = tokio::fs::remove_file(&temp_src).await;
                return Err(format!("failed to write temporary source audio: {e}", e = err));
            }

            let transcode_res = self.transcode_with_ffmpeg(&temp_src, &temp_audio, ext).await;
            let _ = tokio::fs::remove_file(&temp_src).await;

            if let Err(err) = transcode_res {
                let _ = tokio::fs::remove_file(&temp_audio).await;
                return Err(err);
            }
            if !temp_audio.is_file() {
                let _ = tokio::fs::remove_file(&temp_audio).await;
                return Err("ffmpeg finished without creating output audio file".to_string());
            }
        }

        let cover_bytes = match req.cover_url.as_deref() {
            Some(url) if !url.trim().is_empty() => self.fetch_cover(url).await,
            _ => None,
        };

        let tag_path = temp_audio.clone();
        let req_clone = req.clone();
        let tag_res =
            tokio::task::spawn_blocking(move || write_tags(&tag_path, &req_clone, cover_bytes))
                .await
                .map_err(|e| format!("tag task join error: {e}"))?;

        if let Err(err) = tag_res {
            let _ = tokio::fs::remove_file(&temp_audio).await;
            return Err(err);
        }

        tokio::fs::rename(&temp_audio, &final_audio)
            .await
            .map_err(|e| {
                let path_to_remove = temp_audio.clone();
                tokio::spawn(async move {
                    let _ = tokio::fs::remove_file(path_to_remove).await;
                });
                format!("failed to finalize downloaded track: {e}")
            })?;

        Ok(final_audio)
    }

    async fn fetch_audio_bytes(
        &self,
        track_key: &str,
        req: &DownloadRequest,
    ) -> Result<(Bytes, String), String> {
        if let Some(entry) = self
            .track_cache
            .get_completed(track_key, req.override_url.as_deref())
            .await
        {
            if let Some((bytes, ct, _)) = entry.snapshot_completed().await {
                info!(
                    "reusing cached audio ({} bytes) for download: '{} - {}'",
                    bytes.len(),
                    req.artist.trim(),
                    req.title.trim()
                );
                return Ok((bytes, ct));
            }
        }

        let resolved = if let Some(ref ov_url) = req.override_url {
            info!(
                "resolving manual SoundCloud override for download '{} - {}': {}",
                req.artist.trim(),
                req.title.trim(),
                ov_url
            );
            self.streamer
                .resolve_override_url(&req.artist, &req.title, ov_url)
                .await?
        } else {
            self.streamer
                .resolve(&req.artist, &req.title, req.duration_ms)
                .await?
        };

        let base_url = format!("http://{}:{}", self.config.host, self.config.port);
        let entry = self
            .track_cache
            .get_or_start(
                track_key.to_string(),
                req.artist.clone(),
                req.title.clone(),
                resolved,
                base_url,
            )
            .await;

        tokio::time::timeout(Duration::from_secs(180), entry.wait_completed())
            .await
            .map_err(|_| "track download timed out after 180s".to_string())?
    }

    async fn transcode_with_ffmpeg(
        &self,
        input: &Path,
        output: &Path,
        ext: &str,
    ) -> Result<(), String> {
        let mut cmd = Command::new(&self.config.ffmpeg_path);
        cmd.arg("-y")
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-i")
            .arg(input)
            .arg("-vn")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if ext == "m4a" {
            cmd.arg("-c:a")
                .arg("aac")
                .arg("-b:a")
                .arg("192k")
                .arg("-movflags")
                .arg("+faststart");
        } else {
            cmd.arg("-c:a").arg("libmp3lame").arg("-b:a").arg("192k");
        }

        cmd.arg(output);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let out = cmd
            .output()
            .await
            .map_err(|e| format!("failed to spawn ffmpeg ({}): {e}", self.config.ffmpeg_path))?;

        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!("ffmpeg exit {}: {}", out.status, stderr.trim()))
        }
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

    async fn fetch_cover(&self, url: &str) -> Option<Vec<u8>> {
        let resp = self
            .proxy
            .general_client()
            .await
            .get(url)
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.bytes().await.ok().map(|b| b.to_vec())
    }
}

fn is_mp3_audio(bytes: &[u8], content_type: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("mpeg") || ct.contains("mp3") {
        return true;
    }
    if bytes.starts_with(b"ID3") {
        return true;
    }
    bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0
}

pub fn find_local_file(output_dir: &Path, artist: &str, title: &str) -> Option<PathBuf> {
    let stem = sanitize_filename(artist, title);
    for ext in ["mp3", "m4a"] {
        let candidate = output_dir.join(format!("{stem}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn write_tags(
    path: &Path,
    req: &DownloadRequest,
    cover_bytes: Option<Vec<u8>>,
) -> Result<(), String> {
    let mut tagged_file = Probe::open(path)
        .map_err(|e| format!("failed to open audio file for tagging: {e}"))?
        .guess_file_type()
        .map_err(|e| format!("failed to inspect audio file type: {e}"))?
        .read()
        .map_err(|e| format!("failed to parse audio tags: {e}"))?;

    let tag_type = tagged_file.primary_tag_type();
    if tagged_file.primary_tag().is_none() {
        tagged_file.insert_tag(Tag::new(tag_type));
    }

    let tag = tagged_file
        .primary_tag_mut()
        .ok_or_else(|| "audio format does not support tags".to_string())?;

    tag.set_title(req.title.trim().to_string());
    tag.set_artist(req.artist.trim().to_string());
    if let Some(album) = req.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        tag.set_album(album.to_string());
    }

    if let Some(bytes) = cover_bytes {
        if let Ok(mut pic) = Picture::from_reader(&mut Cursor::new(bytes)) {
            pic.set_pic_type(PictureType::CoverFront);
            tag.push_picture(pic);
        }
    }

    tagged_file
        .save_to_path(path, WriteOptions::default())
        .map_err(|e| format!("failed to write audio tags: {e}"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_mp3_by_content_type_and_magic_bytes() {
        assert!(is_mp3_audio(b"anything", "audio/mpeg"));
        assert!(is_mp3_audio(b"anything", "audio/mp3; charset=binary"));
        assert!(is_mp3_audio(b"ID3\x03\x00\x00\x00\x00\x00\x00", "application/octet-stream"));
        assert!(is_mp3_audio(&[0xFF, 0xFB, 0x90, 0x00], "application/octet-stream"));
        assert!(!is_mp3_audio(b"\x00\x00\x00\x18ftypM4A ", "audio/mp4"));
        assert!(!is_mp3_audio(b"OggS\x00\x02", "audio/ogg"));
    }

    #[test]
    fn finds_existing_local_file_with_supported_extensions() {
        let dir = std::env::temp_dir().join(format!(
            "spicetify_uncensor_dl_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let stem = sanitize_filename("Artist", "Track");
        let m4a = dir.join(format!("{stem}.m4a"));
        std::fs::write(&m4a, b"data").expect("write m4a");
        assert_eq!(find_local_file(&dir, "Artist", "Track"), Some(m4a));

        let mp3 = dir.join(format!("{stem}.mp3"));
        std::fs::write(&mp3, b"data").expect("write mp3");
        assert_eq!(find_local_file(&dir, "Artist", "Track"), Some(mp3));

        assert_eq!(find_local_file(&dir, "Other", "Missing"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
