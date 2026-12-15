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
    pub custom_list_path: PathBuf,
    pub excluded_list_path: PathBuf,
    pub overrides_path: PathBuf,
    pub db_cache_path: PathBuf,
    pub disk_cache_enabled: bool,
    pub disk_cache_dir: PathBuf,
    pub disk_cache_max_mb: u64,
    pub log_path: PathBuf,
    pub tray_enabled: bool,
    pub proxy: Option<String>,
    pub proxy_settings_path: PathBuf,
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
    custom_list_path: Option<PathBuf>,
    excluded_list_path: Option<PathBuf>,
    overrides_path: Option<PathBuf>,
    db_cache_path: Option<PathBuf>,
    disk_cache_enabled: Option<bool>,
    disk_cache_dir: Option<PathBuf>,
    disk_cache_max_mb: Option<u64>,
    log_path: Option<PathBuf>,
    tray_enabled: Option<bool>,
    proxy: Option<String>,
    proxy_settings_path: Option<PathBuf>,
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

        let custom_list_path = env_non_empty("UNCENSOR_CUSTOM_LIST_PATH")
            .map(PathBuf::from)
            .or(file_cfg.custom_list_path)
            .unwrap_or_else(|| default_exe_sibling("custom_tracks.json"));

        let excluded_list_path = env_non_empty("UNCENSOR_EXCLUDED_LIST_PATH")
            .map(PathBuf::from)
            .or(file_cfg.excluded_list_path)
            .unwrap_or_else(|| default_exe_sibling("excluded_tracks.json"));

        let overrides_path = env_non_empty("UNCENSOR_OVERRIDES_PATH")
            .map(PathBuf::from)
            .or(file_cfg.overrides_path)
            .unwrap_or_else(|| default_exe_sibling("track_overrides.json"));

        let db_cache_path = file_cfg
            .db_cache_path
            .unwrap_or_else(|| default_exe_sibling("fckcensor_cache.html"));

        let disk_cache_enabled = env_non_empty("UNCENSOR_DISK_CACHE")
            .and_then(|v| parse_bool(&v))
            .or(file_cfg.disk_cache_enabled)
            .unwrap_or(true);

        let disk_cache_dir = env_non_empty("UNCENSOR_DISK_CACHE_DIR")
            .map(PathBuf::from)
            .or(file_cfg.disk_cache_dir)
            .unwrap_or_else(|| default_exe_sibling("cache"));

        let disk_cache_max_mb = env_non_empty("UNCENSOR_DISK_CACHE_MAX_MB")
            .and_then(|v| v.parse::<u64>().ok())
            .or(file_cfg.disk_cache_max_mb)
            .unwrap_or(512)
            .min(16_384);

        let log_path = env_non_empty("UNCENSOR_LOG_PATH")
            .map(PathBuf::from)
            .or(file_cfg.log_path)
            .unwrap_or_else(|| default_exe_sibling("uncensor.log"));

        let tray_enabled = env_non_empty("UNCENSOR_TRAY")
            .and_then(|v| parse_bool(&v))
            .or(file_cfg.tray_enabled)
            .unwrap_or(true);

        let proxy = env_non_empty("UNCENSOR_PROXY")
            .or(file_cfg.proxy)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let proxy_settings_path = env_non_empty("UNCENSOR_PROXY_SETTINGS_PATH")
            .map(PathBuf::from)
            .or(file_cfg.proxy_settings_path)
            .unwrap_or_else(|| default_exe_sibling("proxy_settings.json"));

        Self {
            host,
            port,
            output_dir,
            yt_dlp_path,
            ffmpeg_path,
            audio_format,
            data_url,
            refresh_interval_secs,
            custom_list_path,
            excluded_list_path,
            overrides_path,
            db_cache_path,
            disk_cache_enabled,
            disk_cache_dir,
            disk_cache_max_mb,
            log_path,
            tray_enabled,
            proxy,
            proxy_settings_path,
        }
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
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

fn default_exe_sibling(name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join(name);
        }
    }
    PathBuf::from(name)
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
