use crate::config::Config;
use crate::custom_list::{CustomTrackDto, CustomTrackList};
use crate::database::TrackDatabase;
use crate::downloader::{find_local_file, DownloadRequest, Downloader};
use crate::hls_proxy::HlsProxy;
use crate::logging::read_log_tail;
use crate::loudness::LoudnessAnalyzer;
use crate::overrides::{
    is_valid_soundcloud_url, ExcludedTrackDto, ExcludedTrackList, TrackOverrideDto,
    TrackOverrideList,
};
use crate::proxy::{ProxyManager, ProxyTestResponse};
use crate::soundcloud::{ScCandidateDto, SoundCloudClient};
use crate::streamer::Streamer;
use crate::track_cache::{
    compute_cache_version, parse_byte_range, stream_entry, CacheStats, TrackCache,
    TrackCacheStatus,
};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::header::HeaderName;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{watch, Mutex};
use tower::ServiceExt;
use tower_http::services::ServeFile;
use tracing::info;

#[derive(Clone, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Arc<TrackDatabase>,
    pub downloader: Arc<Downloader>,
    pub streamer: Arc<Streamer>,
    pub hls: Arc<HlsProxy>,
    pub track_cache: Arc<TrackCache>,
    pub loudness: Arc<LoudnessAnalyzer>,
    pub sc: Arc<SoundCloudClient>,
    pub custom: Arc<CustomTrackList>,
    pub excluded: Arc<ExcludedTrackList>,
    pub overrides: Arc<TrackOverrideList>,
    pub proxy: Arc<ProxyManager>,
    pub update_cache: Arc<Mutex<Option<(UpdateInfo, Instant)>>>,
    pub shutdown_tx: watch::Sender<bool>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/check", post(check))
        .route("/check/batch", post(check_batch))
        .route("/custom", get(list_custom).post(add_custom).delete(remove_custom))
        .route("/excluded", get(list_excluded).post(add_excluded).delete(remove_excluded))
        .route("/overrides", get(list_overrides).post(set_override).delete(remove_override))
        .route("/resolve", post(resolve))
        .route("/candidates", post(candidates))
        .route("/candidates/preview", get(candidate_preview))
        .route("/audio", get(audio_stream))
        .route("/audio/status", get(audio_status))
        .route("/loudness", get(loudness))
        .route("/hls/manifest", get(hls_manifest))
        .route("/hls/seg/{id}", get(hls_segment))
        .route("/proxy", get(proxy))
        .route("/live", get(live))
        .route("/download", post(download))
        .route("/stream", get(stream))
        .route("/db/refresh", post(refresh_db))
        .route("/cache/clear", post(clear_cache))
        .route("/logs", get(get_logs))
        .route("/update", get(check_update))
        .route("/settings/proxy", get(get_proxy_settings).post(set_proxy_settings))
        .route("/settings/proxy/test", post(test_proxy_settings))
        .route("/shutdown", post(shutdown))
        .with_state(state)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    tracks_count: usize,
    last_db_refresh_unix: Option<u64>,
    custom_count: usize,
    excluded_count: usize,
    overrides_count: usize,
    cache: CacheStats,
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let (tracks_count, last_db_refresh_unix, custom_count, excluded_count, overrides_count, cache) = tokio::join!(
        state.db.len(),
        state.db.last_refreshed_unix(),
        state.custom.len(),
        state.excluded.len(),
        state.overrides.len(),
        state.track_cache.stats(),
    );
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        tracks_count,
        last_db_refresh_unix,
        custom_count,
        excluded_count,
        overrides_count,
        cache,
    })
}

#[derive(Deserialize)]
struct CheckRequest {
    artist: String,
    title: String,
}

#[derive(Serialize)]
struct CheckResponse {
    is_censored: bool,
    is_custom: bool,
    is_excluded: bool,
    has_override: bool,
    override_url: Option<String>,
    yandex_id: Option<String>,
    local_file_exists: bool,
}

async fn check(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Json<CheckResponse> {
    let matched = state.db.find(&payload.artist, &payload.title).await;
    let is_custom = state.custom.contains(&payload.artist, &payload.title).await;
    let is_excluded = state.excluded.contains(&payload.artist, &payload.title).await;
    let override_entry = state.overrides.get(&payload.artist, &payload.title).await;
    let has_override = override_entry.is_some();
    let local_file_exists =
        find_local_file(&state.config.output_dir, &payload.artist, &payload.title).is_some();

    Json(CheckResponse {
        is_censored: !is_excluded && (matched.is_some() || is_custom || has_override),
        is_custom,
        is_excluded,
        has_override,
        override_url: override_entry.map(|o| o.soundcloud_url),
        yandex_id: matched.map(|m| m.yandex_id),
        local_file_exists,
    })
}

#[derive(Deserialize)]
struct BatchCheckItem {
    id: String,
    artist: String,
    title: String,
}

#[derive(Deserialize)]
struct BatchCheckRequest {
    tracks: Vec<BatchCheckItem>,
}

#[derive(Serialize)]
struct BatchCheckResult {
    id: String,
    is_censored: bool,
    is_custom: bool,
    is_excluded: bool,
    has_override: bool,
    local_file_exists: bool,
}

#[derive(Serialize)]
struct BatchCheckResponse {
    results: Vec<BatchCheckResult>,
}

async fn check_batch(
    State(state): State<AppState>,
    Json(payload): Json<BatchCheckRequest>,
) -> Json<BatchCheckResponse> {
    let mut results = Vec::with_capacity(payload.tracks.len().min(200));
    for item in payload.tracks.into_iter().take(200) {
        let matched = state.db.find(&item.artist, &item.title).await;
        let is_custom = state.custom.contains(&item.artist, &item.title).await;
        let is_excluded = state.excluded.contains(&item.artist, &item.title).await;
        let has_override = state.overrides.get(&item.artist, &item.title).await.is_some();
        let local_file_exists =
            find_local_file(&state.config.output_dir, &item.artist, &item.title).is_some();
        results.push(BatchCheckResult {
            id: item.id,
            is_censored: !is_excluded && (matched.is_some() || is_custom || has_override),
            is_custom,
            is_excluded,
            has_override,
            local_file_exists,
        });
    }
    Json(BatchCheckResponse { results })
}

#[derive(Serialize)]
struct CustomListResponse {
    tracks: Vec<CustomTrackDto>,
}

#[derive(Serialize)]
struct CustomAddResponse {
    added: bool,
    count: usize,
}

#[derive(Serialize)]
struct CustomRemoveResponse {
    removed: bool,
    count: usize,
}

async fn list_custom(State(state): State<AppState>) -> Json<CustomListResponse> {
    Json(CustomListResponse {
        tracks: state.custom.list().await,
    })
}

async fn add_custom(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Result<Json<CustomAddResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state.custom.add(payload.artist, payload.title).await {
        Ok((added, count)) => Ok(Json(CustomAddResponse { added, count })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse { error: err }),
        )),
    }
}

async fn remove_custom(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Result<Json<CustomRemoveResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state.custom.remove(&payload.artist, &payload.title).await {
        Ok((removed, count)) => Ok(Json(CustomRemoveResponse { removed, count })),
        Err(err) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse { error: err }),
        )),
    }
}

#[derive(Deserialize)]
struct DownloadPayload {
    artist: String,
    title: String,
    album: Option<String>,
    cover_url: Option<String>,
    duration_ms: Option<u64>,
}

#[derive(Serialize)]
struct DownloadResponse {
    path: String,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

async fn download(
    State(state): State<AppState>,
    Json(payload): Json<DownloadPayload>,
) -> Result<Json<DownloadResponse>, (StatusCode, Json<ErrorResponse>)> {
    let cover_url = match payload.cover_url.filter(|u| !u.trim().is_empty()) {
        Some(url) => Some(url),
        None => state
            .db
            .find(&payload.artist, &payload.title)
            .await
            .and_then(|entry| entry.cover_url),
    };

    let req = DownloadRequest {
        artist: payload.artist.clone(),
        title: payload.title.clone(),
        album: payload.album,
        cover_url,
        override_url: state
            .overrides
            .get(&payload.artist, &payload.title)
            .await
            .map(|o| o.soundcloud_url),
        duration_ms: payload.duration_ms,
    };

    match state.downloader.download(req).await {
        Ok(path) => Ok(Json(DownloadResponse {
            path: path.to_string_lossy().into_owned(),
        })),
        Err(err) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse { error: err }),
        )),
    }
}

#[derive(Serialize)]
struct ExcludedListResponse {
    tracks: Vec<ExcludedTrackDto>,
}

async fn list_excluded(State(state): State<AppState>) -> Json<ExcludedListResponse> {
    Json(ExcludedListResponse {
        tracks: state.excluded.list().await,
    })
}

async fn add_excluded(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Result<Json<CustomAddResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state.excluded.add(payload.artist, payload.title).await {
        Ok((added, count)) => Ok(Json(CustomAddResponse { added, count })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse { error: err }),
        )),
    }
}

async fn remove_excluded(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Result<Json<CustomRemoveResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state.excluded.remove(&payload.artist, &payload.title).await {
        Ok((removed, count)) => Ok(Json(CustomRemoveResponse { removed, count })),
        Err(err) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse { error: err }),
        )),
    }
}

#[derive(Serialize)]
struct OverridesListResponse {
    overrides: Vec<TrackOverrideDto>,
}

#[derive(Serialize)]
struct OverrideSetResponse {
    count: usize,
}

async fn list_overrides(State(state): State<AppState>) -> Json<OverridesListResponse> {
    Json(OverridesListResponse {
        overrides: state.overrides.list().await,
    })
}

async fn set_override(
    State(state): State<AppState>,
    Json(payload): Json<TrackOverrideDto>,
) -> Result<Json<OverrideSetResponse>, (StatusCode, Json<ErrorResponse>)> {
    let artist = payload.artist.clone();
    let title = payload.title.clone();
    match state.overrides.set(payload).await {
        Ok(count) => {
            // Manual override un-excludes the track so the user's explicit choice actually plays.
            let _ = state.excluded.remove(&artist, &title).await;
            let track_key = LoudnessAnalyzer::track_key(&artist, &title);
            state.streamer.invalidate(&artist, &title).await;
            state.track_cache.invalidate_matching(&artist, &title).await;
            state.loudness.invalidate(&track_key).await;
            Ok(Json(OverrideSetResponse { count }))
        }
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse { error: err }),
        )),
    }
}

async fn remove_override(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Result<Json<CustomRemoveResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state.overrides.remove(&payload.artist, &payload.title).await {
        Ok((removed, count)) => {
            if removed {
                let track_key = LoudnessAnalyzer::track_key(&payload.artist, &payload.title);
                state.streamer.invalidate(&payload.artist, &payload.title).await;
                state
                    .track_cache
                    .invalidate_matching(&payload.artist, &payload.title)
                    .await;
                state.loudness.invalidate(&track_key).await;
            }
            Ok(Json(CustomRemoveResponse { removed, count }))
        }
        Err(err) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse { error: err }),
        )),
    }
}

#[derive(Deserialize)]
struct ResolveRequest {
    artist: String,
    title: String,
    duration_ms: Option<u64>,
}

#[derive(Serialize)]
struct ResolveResponse {
    ready: bool,
    source: String,
    title: String,
    url: Option<String>,
    is_hls: bool,
    cached: bool,
    is_override: bool,
    snipped: bool,
    cache_version: Option<String>,
    duration_sec: Option<f64>,
    loudness_lufs: Option<f32>,
}

#[derive(Serialize)]
struct CandidatesResponse {
    candidates: Vec<ScCandidateDto>,
}

#[derive(Deserialize)]
struct PreviewQuery {
    url: String,
}

#[derive(Deserialize)]
struct LoudnessQuery {
    artist: String,
    title: String,
    local: Option<bool>,
}

#[derive(Serialize)]
struct LoudnessResponse {
    loudness_lufs: Option<f32>,
}

fn base_url(config: &Config) -> String {
    format!("http://{}:{}", config.host, config.port)
}

async fn resolve_effective(
    state: &AppState,
    artist: &str,
    title: &str,
    duration_ms: Option<u64>,
) -> Result<(crate::streamer::ResolvedStream, bool), String> {
    if let Some(ov) = state.overrides.get(artist, title).await {
        let resolved = state
            .streamer
            .resolve_override_url(artist, title, &ov.soundcloud_url)
            .await?;
        Ok((resolved, true))
    } else {
        let resolved = state.streamer.resolve(artist, title, duration_ms).await?;
        Ok((resolved, false))
    }
}

async fn resolve(
    State(state): State<AppState>,
    Json(payload): Json<ResolveRequest>,
) -> Result<Json<ResolveResponse>, (StatusCode, Json<ErrorResponse>)> {
    info!("resolve request: {} - {}", payload.artist, payload.title);
    let track_key = LoudnessAnalyzer::track_key(&payload.artist, &payload.title);
    let loudness_lufs = state.loudness.get_cached(&track_key).await;
    let override_entry = state.overrides.get(&payload.artist, &payload.title).await;
    let expected_url = override_entry.as_ref().map(|o| o.soundcloud_url.as_str());
    let cache_status = state.track_cache.status(&track_key, expected_url).await;

    if cache_status.cached {
        return Ok(Json(ResolveResponse {
            ready: true,
            source: "cache".to_string(),
            title: override_entry
                .as_ref()
                .and_then(|o| o.sc_title.clone())
                .unwrap_or(payload.title),
            url: override_entry.as_ref().map(|o| o.soundcloud_url.clone()),
            is_hls: false,
            cached: true,
            is_override: override_entry.is_some(),
            snipped: false,
            cache_version: cache_status.cache_version,
            duration_sec: cache_status.duration_sec,
            loudness_lufs,
        }));
    }

    match resolve_effective(&state, &payload.artist, &payload.title, payload.duration_ms).await {
        Ok((resolved, is_override)) => {
            let is_hls = resolved.url.contains(".m3u8");
            let base = base_url(&state.config);
            let cache_version = Some(compute_cache_version(
                resolved.canonical_source_url().as_deref(),
                0,
            ));

            state.track_cache.clone().prefetch(
                track_key.clone(),
                payload.artist.clone(),
                payload.title.clone(),
                resolved.clone(),
                base.clone(),
            );

            if is_hls && loudness_lufs.is_none() {
                state.loudness.clone().prefetch_hls(
                    track_key,
                    resolved.url.clone(),
                    base,
                );
            }

            Ok(Json(ResolveResponse {
                ready: true,
                source: resolved.source,
                title: resolved.title,
                url: resolved.permalink_url,
                is_hls,
                cached: false,
                is_override,
                snipped: resolved.snipped,
                cache_version,
                duration_sec: cache_status.duration_sec,
                loudness_lufs,
            }))
        }
        Err(err) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse { error: err }),
        )),
    }
}

async fn candidates(
    State(state): State<AppState>,
    Json(payload): Json<ResolveRequest>,
) -> Result<Json<CandidatesResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state
        .sc
        .search_candidates(&payload.artist, &payload.title, payload.duration_ms, 8)
        .await
    {
        Ok(list) => Ok(Json(CandidatesResponse { candidates: list })),
        Err(err) => Err((
            StatusCode::BAD_GATEWAY,
            Json(ErrorResponse { error: err }),
        )),
    }
}

async fn candidate_preview(
    State(state): State<AppState>,
    Query(query): Query<PreviewQuery>,
) -> Response {
    if !is_valid_soundcloud_url(&query.url) {
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "invalid SoundCloud URL".to_string(),
            }),
        )
            .into_response();
    }

    match state.streamer.open_preview_stream(&query.url).await {
        Ok(stream) => {
            let mut res = Response::new(Body::from_stream(stream));
            res.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(ErrorResponse { error: err }),
        )
            .into_response(),
    }
}

async fn audio_status(
    State(state): State<AppState>,
    Query(query): Query<StreamQuery>,
) -> Json<TrackCacheStatus> {
    let track_key = LoudnessAnalyzer::track_key(&query.artist, &query.title);
    let override_entry = state.overrides.get(&query.artist, &query.title).await;
    let expected_url = override_entry.as_ref().map(|o| o.soundcloud_url.as_str());
    Json(state.track_cache.status(&track_key, expected_url).await)
}

async fn audio_stream(
    State(state): State<AppState>,
    Query(query): Query<LiveQuery>,
    req_headers: HeaderMap,
) -> Response {
    let start_sec = query.t.unwrap_or(0.0).max(0.0);
    let track_key = LoudnessAnalyzer::track_key(&query.artist, &query.title);
    let override_entry = state.overrides.get(&query.artist, &query.title).await;
    let expected_url = override_entry.as_ref().map(|o| o.soundcloud_url.as_str());

    let entry = if let Some(completed) = state
        .track_cache
        .get_completed(&track_key, expected_url)
        .await
    {
        completed
    } else {
        let (resolved, _) =
            match resolve_effective(&state, &query.artist, &query.title, query.duration_ms).await {
                Ok(r) => r,
                Err(err) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(ErrorResponse { error: err }),
                    )
                        .into_response()
                }
            };
        let base = base_url(&state.config);
        state
            .track_cache
            .get_or_start(track_key, query.artist, query.title, resolved, base)
            .await
    };

    if start_sec <= 0.25 {
        if let Some((bytes, content_type, duration_sec)) = entry.snapshot_completed().await {
            let total = bytes.len();
            if let Some(range_raw) = req_headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
                let Ok((start, end)) = parse_byte_range(range_raw, total) else {
                    let mut res = Response::new(Body::empty());
                    *res.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                    if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total}")) {
                        res.headers_mut().insert(header::CONTENT_RANGE, val);
                    }
                    return res;
                };

                let slice_len = end - start + 1;
                let mut res = Response::new(Body::from(bytes.slice(start..=end)));
                *res.status_mut() = StatusCode::PARTIAL_CONTENT;
                set_cached_audio_headers(
                    res.headers_mut(),
                    &content_type,
                    slice_len,
                    duration_sec,
                    true,
                );
                if let Ok(val) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                    res.headers_mut().insert(header::CONTENT_RANGE, val);
                }
                return res;
            }

            let mut res = Response::new(Body::from(bytes));
            set_cached_audio_headers(res.headers_mut(), &content_type, total, duration_sec, true);
            return res;
        }
    }

    let (content_type, duration_sec) = entry.metadata().await;
    let mut res = Response::new(Body::from_stream(stream_entry(entry, start_sec)));
    if let Ok(val) = HeaderValue::from_str(&content_type) {
        res.headers_mut().insert(header::CONTENT_TYPE, val);
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.headers_mut().insert(
        HeaderName::from_static("x-audio-cached"),
        HeaderValue::from_static("0"),
    );
    if let Some(dur) = duration_sec {
        if let Ok(val) = HeaderValue::from_str(&format!("{dur:.3}")) {
            res.headers_mut()
                .insert(HeaderName::from_static("x-audio-duration"), val);
        }
    }
    res
}

fn set_cached_audio_headers(
    headers: &mut HeaderMap,
    content_type: &str,
    content_len: usize,
    duration_sec: Option<f64>,
    cached: bool,
) {
    if let Ok(val) = HeaderValue::from_str(content_type) {
        headers.insert(header::CONTENT_TYPE, val);
    }
    if let Ok(val) = HeaderValue::from_str(&content_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, val);
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    headers.insert(
        HeaderName::from_static("x-audio-cached"),
        HeaderValue::from_static(if cached { "1" } else { "0" }),
    );
    if let Some(dur) = duration_sec {
        if let Ok(val) = HeaderValue::from_str(&format!("{dur:.3}")) {
            headers.insert(HeaderName::from_static("x-audio-duration"), val);
        }
    }
}

async fn loudness(
    State(state): State<AppState>,
    Query(query): Query<LoudnessQuery>,
) -> Json<LoudnessResponse> {
    let key = LoudnessAnalyzer::track_key(&query.artist, &query.title);
    let override_entry = state.overrides.get(&query.artist, &query.title).await;
    let expected_url = override_entry.as_ref().map(|o| o.soundcloud_url.as_str());
    let lufs = if query.local.unwrap_or(false) {
        if let Some(path) = find_local_file(&state.config.output_dir, &query.artist, &query.title) {
            let local_key = format!("local:{key}");
            state.loudness.measure_file(&local_key, &path).await.ok()
        } else {
            None
        }
    } else if let Some(cached) = state.loudness.get_cached(&key).await {
        Some(cached)
    } else if let Some(entry) = state.track_cache.get_completed(&key, expected_url).await {
        if let Some(cached) = state.loudness.get_cached(&key).await {
            Some(cached)
        } else if let Some((bytes, _, _)) = entry.snapshot_completed().await {
            state.loudness.measure_bytes(&key, bytes).await.ok()
        } else {
            None
        }
    } else if let Ok((resolved, _)) = resolve_effective(&state, &query.artist, &query.title, None).await {
        if resolved.url.contains(".m3u8") {
            let base = base_url(&state.config);
            state
                .loudness
                .measure_hls(&key, &resolved.url, &base)
                .await
                .ok()
        } else {
            None
        }
    } else {
        None
    };

    Json(LoudnessResponse { loudness_lufs: lufs })
}

async fn hls_manifest(
    State(state): State<AppState>,
    Query(query): Query<StreamQuery>,
) -> Response {
    let (resolved, _) = match resolve_effective(&state, &query.artist, &query.title, None).await {
        Ok(r) => r,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse { error: err }),
            )
                .into_response()
        }
    };

    match state
        .hls
        .get_manifest(&resolved.url, &base_url(&state.config))
        .await
    {
        Ok(info) => {
            let mut res = Response::new(Body::from(info.text));
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/vnd.apple.mpegurl"),
            );
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(ErrorResponse { error: err }),
        )
            .into_response(),
    }
}

async fn hls_segment(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.hls.get_segment(&id).await {
        Ok((bytes, ct)) => {
            let mut res = Response::new(Body::from(bytes));
            if let Ok(val) = HeaderValue::from_str(&ct) {
                res.headers_mut().insert(header::CONTENT_TYPE, val);
            }
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300"),
            );
            res
        }
        Err((status, err)) => (status, Json(ErrorResponse { error: err })).into_response(),
    }
}

async fn proxy(
    State(state): State<AppState>,
    Query(query): Query<StreamQuery>,
    req_headers: HeaderMap,
) -> Response {
    let (resolved, _) = match resolve_effective(&state, &query.artist, &query.title, None).await {
        Ok(r) => r,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse { error: err }),
            )
                .into_response()
        }
    };

    let range = req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    let upstream = match state
        .sc
        .proxy_stream(&resolved.url, range, &resolved.http_headers)
        .await
    {
        Ok(r) => r,
        Err(err) => {
            return (StatusCode::BAD_GATEWAY, Json(ErrorResponse { error: err })).into_response()
        }
    };

    let status = StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status);
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(val) = upstream.headers().get(&name) {
            builder = builder.header(name, val);
        }
    }
    if upstream.headers().get(header::ACCEPT_RANGES).is_none() {
        builder = builder.header(header::ACCEPT_RANGES, "bytes");
    }

    builder
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: format!("proxy body error: {e}"),
                }),
            )
                .into_response()
        })
}

#[derive(Deserialize)]
struct LiveQuery {
    artist: String,
    title: String,
    t: Option<f64>,
    duration_ms: Option<u64>,
    #[serde(rename = "v")]
    _v: Option<String>,
}

async fn live(State(state): State<AppState>, Query(query): Query<LiveQuery>) -> Response {
    let start_sec = query.t.unwrap_or(0.0).max(0.0);
    info!("live stream request: {} - {} (t={:.2}s)", query.artist, query.title, start_sec);
    let (resolved, _) =
        match resolve_effective(&state, &query.artist, &query.title, query.duration_ms).await {
            Ok(r) => r,
            Err(err) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorResponse { error: err }),
                )
                    .into_response()
            }
        };
    match state
        .streamer
        .open_live_stream_for(&resolved, start_sec)
        .await
    {
        Ok(stream) => {
            let mut res = Response::new(Body::from_stream(stream));
            res.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse { error: err }),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct StreamQuery {
    artist: String,
    title: String,
}

async fn stream(
    State(state): State<AppState>,
    Query(query): Query<StreamQuery>,
    req: Request<Body>,
) -> Response {
    let Some(path) = find_local_file(&state.config.output_dir, &query.artist, &query.title) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "local track not found".to_string(),
            }),
        )
            .into_response();
    };

    match ServeFile::new(path).oneshot(req).await {
        Ok(res) => res.into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: format!("stream error: {err}"),
            }),
        )
            .into_response(),
    }
}

#[derive(Serialize)]
struct RefreshDbResponse {
    tracks_count: usize,
}

async fn refresh_db(
    State(state): State<AppState>,
) -> Result<Json<RefreshDbResponse>, (StatusCode, Json<ErrorResponse>)> {
    match state.db.refresh(true).await {
        Ok(tracks_count) => Ok(Json(RefreshDbResponse { tracks_count })),
        Err(err) => Err((
            StatusCode::BAD_GATEWAY,
            Json(ErrorResponse { error: err }),
        )),
    }
}

#[derive(Serialize)]
struct ClearCacheResponse {
    cleared: bool,
    cache: CacheStats,
}

async fn clear_cache(State(state): State<AppState>) -> Json<ClearCacheResponse> {
    state.track_cache.clear_all().await;
    state.streamer.clear_cache().await;
    state.loudness.clear_cache().await;
    Json(ClearCacheResponse {
        cleared: true,
        cache: state.track_cache.stats().await,
    })
}

#[derive(Deserialize)]
struct LogsQuery {
    lines: Option<usize>,
}

#[derive(Serialize)]
struct LogsResponse {
    path: String,
    lines: Vec<String>,
}

async fn get_logs(State(state): State<AppState>, Query(query): Query<LogsQuery>) -> Json<LogsResponse> {
    let count = query.lines.unwrap_or(200).clamp(10, 1000);
    let lines = read_log_tail(&state.config.log_path, count);
    Json(LogsResponse {
        path: state.config.log_path.to_string_lossy().into_owned(),
        lines,
    })
}

#[derive(Deserialize)]
struct GitHubReleaseDto {
    tag_name: Option<String>,
    html_url: Option<String>,
}

const UPDATE_CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);

async fn check_update(State(state): State<AppState>) -> Json<UpdateInfo> {
    {
        let guard = state.update_cache.lock().await;
        if let Some((cached, ts)) = guard.as_ref() {
            if ts.elapsed() < UPDATE_CACHE_TTL {
                return Json(cached.clone());
            }
        }
    }

    let current = env!("CARGO_PKG_VERSION").to_string();
    let mut info = UpdateInfo {
        current_version: current.clone(),
        latest_version: None,
        update_available: false,
        release_url: None,
    };

    if let Ok(resp) = state
        .proxy
        .general_client()
        .await
        .get("https://api.github.com/repos/Fluorouacil/spicetify-uncensor/releases/latest")
        .header(header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(bytes) = resp.bytes().await {
                if let Ok(rel) = serde_json::from_slice::<GitHubReleaseDto>(&bytes) {
                    if let Some(tag) = rel.tag_name {
                        let clean = tag.trim().trim_start_matches('v').to_string();
                        if !clean.is_empty() && clean != "latest" {
                            info.update_available = is_newer_semver(&clean, &current);
                            info.latest_version = Some(clean);
                            info.release_url = rel.html_url;
                        }
                    }
                }
            }
        }
    }

    *state.update_cache.lock().await = Some((info.clone(), Instant::now()));
    Json(info)
}

fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.split(['-', '+']).next()?.trim();
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn is_newer_semver(candidate: &str, current: &str) -> bool {
    match (parse_semver_tuple(candidate), parse_semver_tuple(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

#[derive(Deserialize)]
struct ProxyPayload {
    proxy: Option<String>,
}

#[derive(Serialize)]
struct ProxySettingsResponse {
    proxy: Option<String>,
}

#[derive(Serialize)]
struct ProxySetResponse {
    proxy: Option<String>,
    applied: bool,
}

async fn get_proxy_settings(State(state): State<AppState>) -> Json<ProxySettingsResponse> {
    Json(ProxySettingsResponse {
        proxy: state.proxy.get_url().await,
    })
}

async fn set_proxy_settings(
    State(state): State<AppState>,
    Json(payload): Json<ProxyPayload>,
) -> Result<Json<ProxySetResponse>, (StatusCode, Json<ErrorResponse>)> {
    let saved = state
        .proxy
        .set_proxy(payload.proxy)
        .await
        .map_err(|err| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error: err })))?;

    state.sc.clear_session().await;
    state.streamer.clear_cache().await;
    state.sc.clone().spawn_warmup();

    if state.db.len().await == 0 {
        let db = state.db.clone();
        tokio::spawn(async move {
            let _ = db.refresh(false).await;
        });
    }

    info!(
        "proxy updated: {}",
        saved.as_deref().unwrap_or("direct (disabled)")
    );

    Ok(Json(ProxySetResponse {
        proxy: saved,
        applied: true,
    }))
}

async fn test_proxy_settings(
    Json(payload): Json<ProxyPayload>,
) -> Result<Json<ProxyTestResponse>, (StatusCode, Json<ErrorResponse>)> {
    ProxyManager::test_proxy(payload.proxy)
        .await
        .map(Json)
        .map_err(|err| (StatusCode::BAD_REQUEST, Json(ErrorResponse { error: err })))
}

#[derive(Serialize)]
struct ShutdownResponse {
    shutting_down: bool,
}

async fn shutdown(State(state): State<AppState>) -> Json<ShutdownResponse> {
    let _ = state.shutdown_tx.send(true);
    Json(ShutdownResponse {
        shutting_down: true,
    })
}
