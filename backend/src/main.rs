#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod custom_list;
mod database;
mod downloader;
mod hls_proxy;
mod loudness;
mod matcher;
mod routes;
mod soundcloud;
mod streamer;
mod track_cache;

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
use reqwest::Client;
use routes::AppState;
use soundcloud::SoundCloudClient;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use streamer::Streamer;
use tower_http::cors::{Any, CorsLayer};
use tracing::{info, warn};
use track_cache::TrackCache;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "spicetify_uncensor=info".into()),
        )
        .init();

    let config = Arc::new(Config::load());
    if let Err(err) = tokio::fs::create_dir_all(&config.output_dir).await {
        warn!(
            "failed to create output directory {}: {err}",
            config.output_dir.display()
        );
    }

    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("spicetify-uncensor/0.1")
        .build()
        .expect("failed to build HTTP client");

    let db = Arc::new(TrackDatabase::new(client.clone(), config.data_url.clone()));
    match db.refresh().await {
        Ok(count) => info!("loaded {count} tracks into database"),
        Err(err) => warn!("initial database load failed (continuing offline): {err}"),
    }
    db.clone().spawn_refresh_task(config.refresh_interval_secs);

    let sc = Arc::new(SoundCloudClient::new());
    sc.clone().spawn_warmup();

    let downloader = Arc::new(Downloader::new(config.clone(), client));
    let streamer = Arc::new(Streamer::new(config.clone(), sc.clone()));
    let hls = Arc::new(HlsProxy::new(sc.clone()));
    let track_cache = Arc::new(TrackCache::new(config.clone(), sc.clone(), hls.clone()));
    let loudness = Arc::new(LoudnessAnalyzer::new(
        config.ffmpeg_path.clone(),
        hls.clone(),
    ));
    let custom = Arc::new(CustomTrackList::load(config.custom_list_path.clone()));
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
        .with_graceful_shutdown(shutdown_signal())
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

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
