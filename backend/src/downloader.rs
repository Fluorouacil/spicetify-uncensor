use crate::config::Config;
use crate::matcher::{
    exact_track_matches, has_uncensored_tag, sanitize_filename, uncensored_reupload_matches,
};
use crate::proxy::ProxyManager;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, Tag};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{info, warn};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SoundCloudCandidate {
    url: Option<String>,
    webpage_url: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) uploader: Option<String>,
    #[serde(default)]
    artists: Vec<String>,
    pub(crate) view_count: Option<u64>,
    like_count: Option<u64>,
}

impl SoundCloudCandidate {
    pub(crate) fn target_url(&self) -> Option<&str> {
        self.webpage_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.url.as_deref().filter(|s| !s.trim().is_empty()))
    }

    fn popularity(&self, allow_reupload: bool) -> (bool, u64, u64) {
        let uncensored_bonus =
            allow_reupload && has_uncensored_tag(self.title.as_deref().unwrap_or(""));
        (
            uncensored_bonus,
            self.view_count.unwrap_or(0),
            self.like_count.unwrap_or(0),
        )
    }
}

fn select_soundcloud_candidates<'a>(
    candidates: &'a [SoundCloudCandidate],
    artist: &str,
    title: &str,
    allow_reupload: bool,
) -> Vec<&'a SoundCloudCandidate> {
    let mut list: Vec<&'a SoundCloudCandidate> = candidates
        .iter()
        .filter(|c| {
            if c.target_url().is_none() {
                return false;
            }
            let cand_title = c.title.as_deref().unwrap_or("");
            if allow_reupload {
                uncensored_reupload_matches(
                    artist,
                    title,
                    cand_title,
                    c.uploader.as_deref(),
                    &c.artists,
                )
            } else {
                exact_track_matches(
                    artist,
                    title,
                    cand_title,
                    c.uploader.as_deref(),
                    &c.artists,
                )
            }
        })
        .collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.popularity(allow_reupload)));
    list
}

#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub override_url: Option<String>,
}

pub struct Downloader {
    config: Arc<Config>,
    proxy: Arc<ProxyManager>,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Downloader {
    pub fn new(config: Arc<Config>, proxy: Arc<ProxyManager>) -> Self {
        Self {
            config,
            proxy,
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

        let ext = &self.config.audio_format;
        let temp_stem = format!(".uncensor_{stem}");
        let temp_template = self
            .config
            .output_dir
            .join(format!("{temp_stem}.%(ext)s"));
        let temp_audio = self.config.output_dir.join(format!("{temp_stem}.{ext}"));
        let final_audio = self.config.output_dir.join(format!("{stem}.{ext}"));

        if temp_audio.exists() {
            let _ = tokio::fs::remove_file(&temp_audio).await;
        }

        let mut downloaded = false;
        let mut tried_urls = HashSet::new();
        let proxy_url = self.proxy.effective_url().await;
        let mut last_err = if let Some(ref ov_url) = req.override_url {
            info!(
                "downloading manual SoundCloud override for '{} - {}': {}",
                req.artist.trim(),
                req.title.trim(),
                ov_url
            );
            match self.run_yt_dlp(ov_url, &temp_template, proxy_url.as_deref()).await {
                Ok(()) if temp_audio.is_file() => {
                    downloaded = true;
                    None
                }
                Ok(()) => {
                    let _ = tokio::fs::remove_file(&temp_audio).await;
                    return Err("yt-dlp finished without creating output audio file for override URL".to_string());
                }
                Err(err) => {
                    let _ = tokio::fs::remove_file(&temp_audio).await;
                    return Err(format!("override download failed: {err}"));
                }
            }
        } else {
            let primary_query = format!("scsearch20:{} - {}", req.artist.trim(), req.title.trim());

            match search_soundcloud_candidates(
                &self.config.yt_dlp_path,
                &primary_query,
                proxy_url.as_deref(),
            )
            .await
            {
                Ok(candidates) => {
                    self.try_download_candidates(
                        &candidates,
                        &req,
                        &temp_template,
                        &temp_audio,
                        proxy_url.as_deref(),
                        &mut tried_urls,
                        &mut downloaded,
                    )
                    .await
                }
                Err(err) => {
                    warn!("SoundCloud search failed ({err})");
                    Some(err)
                }
            }
        };

        if !downloaded {
            let q_unc = format!(
                "scsearch15:{} - {} uncensored",
                req.artist.trim(),
                req.title.trim()
            );
            let q_rus = format!(
                "scsearch15:{} - {} без цензуры",
                req.artist.trim(),
                req.title.trim()
            );
            let (res_a, res_b) = tokio::join!(
                search_soundcloud_candidates(&self.config.yt_dlp_path, &q_unc, proxy_url.as_deref()),
                search_soundcloud_candidates(&self.config.yt_dlp_path, &q_rus, proxy_url.as_deref()),
            );

            let mut secondary = Vec::new();
            for res in [res_a, res_b] {
                match res {
                    Ok(list) => secondary.extend(list),
                    Err(err) => last_err = Some(err),
                }
            }

            if !secondary.is_empty() {
                if let Some(err) = self
                    .try_download_candidates(
                        &secondary,
                        &req,
                        &temp_template,
                        &temp_audio,
                        proxy_url.as_deref(),
                        &mut tried_urls,
                        &mut downloaded,
                    )
                    .await
                {
                    last_err = Some(err);
                }
            }
        }

        if !downloaded || !temp_audio.is_file() {
            let _ = tokio::fs::remove_file(&temp_audio).await;
            return Err(last_err.unwrap_or_else(|| {
                format!(
                    "no playable SoundCloud track found for '{} - {}' (DRM or unavailable)",
                    req.artist.trim(),
                    req.title.trim()
                )
            }));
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

    async fn try_download_candidates(
        &self,
        candidates: &[SoundCloudCandidate],
        req: &DownloadRequest,
        temp_template: &Path,
        temp_audio: &Path,
        proxy_url: Option<&str>,
        tried_urls: &mut HashSet<String>,
        downloaded: &mut bool,
    ) -> Option<String> {
        let mut last_err = None;
        for allow_reupload in [false, true] {
            for best in select_soundcloud_candidates(candidates, &req.artist, &req.title, allow_reupload)
            {
                let Some(target_url) = best.target_url() else {
                    continue;
                };
                if !tried_urls.insert(target_url.to_string()) {
                    continue;
                }
                info!(
                    "selected SoundCloud track: '{}' by '{}' (plays: {})",
                    best.title.as_deref().unwrap_or(""),
                    best.uploader.as_deref().unwrap_or("unknown"),
                    best.view_count.unwrap_or(0)
                );
                match self.run_yt_dlp(target_url, temp_template, proxy_url).await {
                    Ok(()) if temp_audio.is_file() => {
                        *downloaded = true;
                        return None;
                    }
                    Ok(()) => {
                        last_err = Some("yt-dlp finished without creating output audio file".to_string());
                    }
                    Err(err) => {
                        warn!("SoundCloud download failed ({err}), trying next candidate");
                        let _ = tokio::fs::remove_file(temp_audio).await;
                        last_err = Some(err);
                    }
                }
            }
        }
        last_err
    }

    async fn run_yt_dlp(
        &self,
        search_query: &str,
        output_template: &Path,
        proxy_url: Option<&str>,
    ) -> Result<(), String> {
        let mut cmd = Command::new(&self.config.yt_dlp_path);
        cmd.arg("--no-playlist")
            .arg("--extract-audio")
            .arg("--audio-format")
            .arg(&self.config.audio_format)
            .arg("--audio-quality")
            .arg("0")
            .arg("--no-warnings")
            .arg("--quiet")
            .arg("-o")
            .arg(output_template);

        if let Some(p) = proxy_url {
            cmd.arg("--proxy").arg(p);
        }

        if let Some(parent) = Path::new(&self.config.ffmpeg_path).parent() {
            if !parent.as_os_str().is_empty() {
                cmd.arg("--ffmpeg-location").arg(parent);
            }
        }

        cmd.arg(search_query);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let output = cmd
            .output()
            .await
            .map_err(|e| format!("failed to spawn yt-dlp ({}): {e}", self.config.yt_dlp_path))?;

        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("exit {}: {}", output.status, stderr.trim()))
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
        let resp = self.proxy.general_client().await.get(url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.bytes().await.ok().map(|b| b.to_vec())
    }
}

pub(crate) async fn search_soundcloud_candidates(
    yt_dlp_path: &str,
    query: &str,
    proxy_url: Option<&str>,
) -> Result<Vec<SoundCloudCandidate>, String> {
    let mut cmd = Command::new(yt_dlp_path);
    cmd.arg("--dump-json")
        .arg("--flat-playlist")
        .arg("--no-warnings")
        .arg("--quiet")
        .arg("--ignore-errors");

    if let Some(p) = proxy_url {
        cmd.arg("--proxy").arg(p);
    }

    cmd.arg(query);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("failed to spawn yt-dlp ({yt_dlp_path}): {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let candidates: Vec<SoundCloudCandidate> = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_str::<SoundCloudCandidate>(line).ok())
        .collect();

    if candidates.is_empty() && !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("exit {}: {}", output.status, stderr.trim()));
    }

    Ok(candidates)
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

    fn cand(
        title: &str,
        uploader: &str,
        view_count: Option<u64>,
        like_count: Option<u64>,
        url: &str,
    ) -> SoundCloudCandidate {
        SoundCloudCandidate {
            url: Some(url.to_string()),
            webpage_url: Some(url.to_string()),
            title: Some(title.to_string()),
            uploader: Some(uploader.to_string()),
            artists: Vec::new(),
            view_count,
            like_count,
        }
    }

    #[test]
    fn selects_most_popular_exact_match_and_ignores_variants() {
        let candidates = vec![
            cand(
                "ты уебалась головой (sped up)",
                "CUPSIZE",
                Some(9_000_000),
                Some(500_000),
                "https://soundcloud.com/cupsize/spedup",
            ),
            cand(
                "ты уебалась головой",
                "CUPSIZE",
                Some(150_000),
                Some(12_000),
                "https://soundcloud.com/cupsize/orig-low",
            ),
            cand(
                "ты уебалась головой",
                "CUPSIZE",
                Some(1_200_000),
                Some(50_000),
                "https://soundcloud.com/cupsize/orig-top",
            ),
        ];

        let ranked = select_soundcloud_candidates(&candidates, "CUPSIZE", "ты уебалась головой", false);
        let best = ranked.first().expect("expected exact match");
        assert_eq!(
            best.target_url(),
            Some("https://soundcloud.com/cupsize/orig-top")
        );
    }

    #[test]
    fn tiebreaks_by_like_count_when_views_equal() {
        let candidates = vec![
            cand(
                "Я люблю лин",
                "uglystephan",
                Some(500_000),
                Some(10_000),
                "https://soundcloud.com/u/1",
            ),
            cand(
                "uglystephan - Я люблю лин",
                "reup",
                Some(500_000),
                Some(25_000),
                "https://soundcloud.com/u/2",
            ),
        ];

        let ranked = select_soundcloud_candidates(&candidates, "uglystephan", "Я люблю лин", false);
        let best = ranked.first().expect("expected exact match");
        assert_eq!(best.target_url(), Some("https://soundcloud.com/u/2"));
    }
}
