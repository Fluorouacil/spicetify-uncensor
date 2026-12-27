#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod custom_list;
mod database;
mod downloader;
mod hls_proxy;
mod logging;
mod loudness;
mod matcher;
mod overrides;
mod proxy;
mod routes;
mod soundcloud;
mod streamer;
mod track_cache;
mod tray;

use axum::body::Body;
use axum::http::header::HeaderName;
use axum::http::{header, HeaderValue, Method, Request};
use axum::middleware::{self, Next};
use axum::response::Response;
use config::Config;
use custom_list::CustomTrackList;
use database::TrackDatabase;
use downloader::Downloader;
use hls_proxy::HlsProxy;
use loudness::LoudnessAnalyzer;
use overrides::{ExcludedTrackList, TrackOverrideList};
use proxy::ProxyManager;
use routes::AppState;
use soundcloud::SoundCloudClient;
use std::net::SocketAddr;
use std::sync::Arc;
use streamer::Streamer;
use tokio::sync::{watch, Mutex};
use tower_http::cors::{Any, CorsLayer};
use tracing::{info, warn};
use track_cache::TrackCache;

#[tokio::main]
async fn main() {
    let config = Arc::new(Config::load());
    logging::init_logging(config.log_path.clone());

    if let Err(err) = tokio::fs::create_dir_all(&config.output_dir).await {
        warn!(
            "failed to create output directory {}: {err}",
            config.output_dir.display()
        );
    }

    let proxy = Arc::new(ProxyManager::load(
        config.proxy_settings_path.clone(),
        config.proxy.clone(),
    ));
    if let Some(p) = proxy.get_url().await {
        info!("using outbound proxy: {p}");
    }

    let db = Arc::new(TrackDatabase::new(
        proxy.clone(),
        config.data_url.clone(),
        config.db_cache_path.clone(),
    ));
    let disk_count = db.load_from_disk().await;
    if disk_count > 0 {
        info!("loaded {disk_count} tracks from offline disk cache");
    }
    match db.refresh(false).await {
        Ok(count) => info!("loaded {count} tracks into database"),
        Err(err) => warn!("initial database load failed (continuing with cached/offline DB): {err}"),
    }
    db.clone().spawn_refresh_task(config.refresh_interval_secs);

    let sc = Arc::new(SoundCloudClient::new(proxy.clone()));
    sc.clone().spawn_warmup();

    let streamer = Arc::new(Streamer::new(config.clone(), sc.clone(), proxy.clone()));
    let hls = Arc::new(HlsProxy::new(sc.clone()));
    let loudness = Arc::new(LoudnessAnalyzer::new(
        config.ffmpeg_path.clone(),
        hls.clone(),
    ));
    let track_cache = Arc::new(TrackCache::new(
        config.clone(),
        sc.clone(),
        hls.clone(),
        loudness.clone(),
    ));
    let downloader = Arc::new(Downloader::new(
        config.clone(),
        proxy.clone(),
        streamer.clone(),
        track_cache.clone(),
    ));
    let custom = Arc::new(CustomTrackList::load(config.custom_list_path.clone()));
    let excluded = Arc::new(ExcludedTrackList::load(config.excluded_list_path.clone()));
    let overrides = Arc::new(TrackOverrideList::load(config.overrides_path.clone()));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let _tray: Option<tray::TrayHandle> = if config.tray_enabled {
        Some(tray::spawn(
            config.port,
            config.log_path.clone(),
            tokio::runtime::Handle::current(),
            db.clone(),
            track_cache.clone(),
            streamer.clone(),
            loudness.clone(),
            shutdown_tx.clone(),
        ))
    } else {
        None
    };

    let state = AppState {
        config: config.clone(),
        db,
        downloader,
        streamer,
        hls,
        track_cache,
        loudness,
        sc,
        custom,
        excluded,
        overrides,
        proxy,
        update_cache: Arc::new(Mutex::new(None)),
        shutdown_tx,
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::DELETE,
            Method::HEAD,
            Method::OPTIONS,
        ])
        .allow_headers(Any)
        .expose_headers([
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::CONTENT_LENGTH,
            header::CONTENT_TYPE,
            HeaderName::from_static("x-audio-cached"),
            HeaderName::from_static("x-audio-duration"),
        ]);

    let app = routes::router(state)
        .layer(middleware::from_fn(private_network_header))
        .layer(cors);

    let addr: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .expect("invalid listen address");
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("failed to bind TCP listener");

    info!("listening on http://{addr}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_rx))
        .await
        .expect("server error");
}

async fn private_network_header(req: Request<Body>, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        "Access-Control-Allow-Private-Network",
        HeaderValue::from_static("true"),
    );
    res
}

async fn shutdown_signal(mut shutdown_rx: watch::Receiver<bool>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let tray_or_api = async {
        let _ = shutdown_rx.wait_for(|v| *v).await;
    };
    tokio::select! {
        _ = ctrl_c => {}
        _ = tray_or_api => {}
    }
}
