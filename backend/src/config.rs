use serde::Deserialize;
use std::path::PathBuf;

const DEFAULT_DATA_URL: &str =
    "https://raw.githubusercontent.com/Hazzz895/FckCensorData/main/README.md";

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub output_dir: PathBuf,
    pub yt_dlp_path: String,
    pub ffmpeg_path: String,
    pub audio_format: String,
    pub data_url: String,
    pub refresh_interval_secs: u64,
    pub target_lufs: f32,
    pub custom_list_path: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileConfig {
    host: Option<String>,
    port: Option<u16>,
    output_dir: Option<PathBuf>,
    yt_dlp_path: Option<String>,
    ffmpeg_path: Option<String>,
    audio_format: Option<String>,
    data_url: Option<String>,
    refresh_interval_secs: Option<u64>,
    target_lufs: Option<f32>,
    custom_list_path: Option<PathBuf>,
}

impl Config {
    pub fn load() -> Self {
        let file_cfg = load_file_config();

        let host = file_cfg.host.unwrap_or_else(|| "127.0.0.1".to_string());

        let port = env_non_empty("UNCENSOR_PORT")
            .and_then(|v| v.parse::<u16>().ok())
            .or(file_cfg.port)
            .unwrap_or(18492);

        let output_dir = env_non_empty("UNCENSOR_OUTPUT_DIR")
            .map(PathBuf::from)
            .or(file_cfg.output_dir)
            .unwrap_or_else(default_output_dir);

        let yt_dlp_path = env_non_empty("UNCENSOR_YTDLP_PATH")
            .or(file_cfg.yt_dlp_path)
            .unwrap_or_else(|| resolve_binary("yt-dlp"));

        let ffmpeg_path = env_non_empty("UNCENSOR_FFMPEG_PATH")
            .or(file_cfg.ffmpeg_path)
            .unwrap_or_else(|| resolve_binary("ffmpeg"));

        let audio_format = env_non_empty("UNCENSOR_AUDIO_FORMAT")
            .or(file_cfg.audio_format)
            .map(|f| normalize_format(&f))
            .unwrap_or_else(|| "mp3".to_string());

        let data_url = env_non_empty("UNCENSOR_DATA_URL")
            .or(file_cfg.data_url)
            .unwrap_or_else(|| DEFAULT_DATA_URL.to_string());

        let refresh_interval_secs = file_cfg.refresh_interval_secs.unwrap_or(43_200);

        let target_lufs = env_non_empty("UNCENSOR_TARGET_LUFS")
            .and_then(|v| v.parse::<f32>().ok())
            .or(file_cfg.target_lufs)
            .unwrap_or(-14.0)
            .clamp(-30.0, -5.0);

        let custom_list_path = env_non_empty("UNCENSOR_CUSTOM_LIST_PATH")
            .map(PathBuf::from)
            .or(file_cfg.custom_list_path)
            .unwrap_or_else(default_custom_list_path);

        Self {
            host,
            port,
            output_dir,
            yt_dlp_path,
            ffmpeg_path,
            audio_format,
            data_url,
            refresh_interval_secs,
            target_lufs,
            custom_list_path,
        }
    }

    pub fn loudnorm_filter(&self) -> String {
        format!("loudnorm=I={:.1}:TP=-1.5:LRA=11", self.target_lufs)
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn load_file_config() -> FileConfig {
    let Some(exe) = std::env::current_exe().ok() else {
        return FileConfig::default();
    };
    let Some(dir) = exe.parent() else {
        return FileConfig::default();
    };
    let path = dir.join("config.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return FileConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn default_custom_list_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("custom_tracks.json");
        }
    }
    PathBuf::from("custom_tracks.json")
}

fn default_output_dir() -> PathBuf {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    };

    home.map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Music")
        .join("SpotifyUncensored")
}

fn resolve_binary(name: &str) -> String {
    let file_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(&file_name);
            if sibling.is_file() {
                return sibling.to_string_lossy().into_owned();
            }
        }
    }

    name.to_string()
}

fn normalize_format(fmt: &str) -> String {
    match fmt.trim().to_ascii_lowercase().as_str() {
        "m4a" => "m4a".to_string(),
        _ => "mp3".to_string(),
    }
}
