use crate::config::Config;
use crate::custom_list::{CustomTrackDto, CustomTrackList};
use crate::database::TrackDatabase;
use crate::downloader::{find_local_file, DownloadRequest, Downloader};
use crate::hls_proxy::HlsProxy;
use crate::loudness::LoudnessAnalyzer;
use crate::soundcloud::SoundCloudClient;
use crate::streamer::Streamer;
use crate::track_cache::{parse_byte_range, stream_entry, TrackCache, TrackCacheStatus};
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::header::HeaderName;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use tracing::info;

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
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/check", post(check))
        .route("/custom", get(list_custom).post(add_custom).delete(remove_custom))
        .route("/resolve", post(resolve))
        .route("/audio", get(audio_stream))
        .route("/audio/status", get(audio_status))
        .route("/loudness", get(loudness))
        .route("/hls/manifest", get(hls_manifest))
        .route("/hls/seg/{id}", get(hls_segment))
        .route("/proxy", get(proxy))
        .route("/live", get(live))
        .route("/download", post(download))
        .route("/stream", get(stream))
        .with_state(state)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    tracks_count: usize,
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        tracks_count: state.db.len().await,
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
    yandex_id: Option<String>,
    local_file_exists: bool,
}

async fn check(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Json<CheckResponse> {
    let matched = state.db.find(&payload.artist, &payload.title).await;
    let is_custom = state.custom.contains(&payload.artist, &payload.title).await;
    let local_file_exists =
        find_local_file(&state.config.output_dir, &payload.artist, &payload.title).is_some();

    Json(CheckResponse {
        is_censored: matched.is_some() || is_custom,
        is_custom,
        yandex_id: matched.map(|m| m.yandex_id),
        local_file_exists,
    })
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
        artist: payload.artist,
        title: payload.title,
        album: payload.album,
        cover_url,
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
struct ResolveResponse {
    ready: bool,
    source: String,
    title: String,
    is_hls: bool,
    cached: bool,
    duration_sec: Option<f64>,
    loudness_lufs: Option<f32>,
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

async fn resolve(
    State(state): State<AppState>,
    Json(payload): Json<CheckRequest>,
) -> Result<Json<ResolveResponse>, (StatusCode, Json<ErrorResponse>)> {
    info!("resolve request: {} - {}", payload.artist, payload.title);
    let track_key = LoudnessAnalyzer::track_key(&payload.artist, &payload.title);
    let loudness_lufs = state.loudness.get_cached(&track_key).await;
    let cache_status = state.track_cache.status(&track_key).await;

    if cache_status.cached {
        return Ok(Json(ResolveResponse {
            ready: true,
            source: "cache".to_string(),
            title: payload.title,
            is_hls: false,
            cached: true,
            duration_sec: cache_status.duration_sec,
            loudness_lufs,
        }));
    }

    match state.streamer.resolve(&payload.artist, &payload.title).await {
        Ok(resolved) => {
            let is_hls = resolved.url.contains(".m3u8");
            let base = base_url(&state.config);

            state.track_cache.clone().prefetch(
                track_key.clone(),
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
                is_hls,
                cached: false,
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

async fn audio_status(
    State(state): State<AppState>,
    Query(query): Query<StreamQuery>,
) -> Json<TrackCacheStatus> {
    let track_key = LoudnessAnalyzer::track_key(&query.artist, &query.title);
    Json(state.track_cache.status(&track_key).await)
}

async fn audio_stream(
    State(state): State<AppState>,
    Query(query): Query<LiveQuery>,
    req_headers: HeaderMap,
) -> Response {
    let start_sec = query.t.unwrap_or(0.0).max(0.0);
    let track_key = LoudnessAnalyzer::track_key(&query.artist, &query.title);

    let entry = if let Some(completed) = state.track_cache.get_completed(&track_key).await {
        completed
    } else {
        let resolved = match state.streamer.resolve(&query.artist, &query.title).await {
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
            .get_or_start(track_key, resolved, base)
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
        HeaderValue::from_static("public, max-age=3600"),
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
    let lufs = if query.local.unwrap_or(false) {
        if let Some(path) = find_local_file(&state.config.output_dir, &query.artist, &query.title) {
            let local_key = format!("local:{key}");
            state.loudness.measure_file(&local_key, &path).await.ok()
        } else {
            None
        }
    } else if let Ok(resolved) = state.streamer.resolve(&query.artist, &query.title).await {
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
    let resolved = match state.streamer.resolve(&query.artist, &query.title).await {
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
    let resolved = match state.streamer.resolve(&query.artist, &query.title).await {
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
}

async fn live(State(state): State<AppState>, Query(query): Query<LiveQuery>) -> Response {
    let start_sec = query.t.unwrap_or(0.0).max(0.0);
    info!("live stream request: {} - {} (t={:.2}s)", query.artist, query.title, start_sec);
    match state
        .streamer
        .open_live_stream(&query.artist, &query.title, start_sec)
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
