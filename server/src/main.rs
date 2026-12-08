//! صنعة API — الحسابات والمصانع ودفتر كل مصنع.
//!
//! السيرفر ده صغير بقصد. الحسابات كلها (التكلفة والسكور والجدولة) في
//! الواجهة، والسيرفر بيعمل الحاجات اللي ماينفعش تتعمل في المتصفح:
//!   - تسجيل الدخول وكلمات السر (argon2id) والجلسات (كوكي HttpOnly على
//!     `.sanaa.cloud`، فالجلسة واحدة على الدومين وكل صاب دومين مصنع).
//!   - مين يفتح أنهي مصنع — العزل بين المصانع بيحصل هنا، مش في الواجهة.
//!   - نسخة واحدة صح من كل دفتر، برقم نسخة يمنع جهازين يمسحوا شغل بعض.

mod access;
mod auth;
mod books;
mod error;
mod mail;
mod perms;
mod reset;
mod workspaces;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    extract::DefaultBodyLimit,
    routing::{get, patch, post},
    Json, Router,
};
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::PgPool,
    pub cfg: Arc<Config>,
    pub limiter: Arc<auth::Limiter>,
    pub mailer: Arc<mail::Mailer>,
}

pub struct Config {
    pub cookie_domain: Option<String>,
    pub cookie_secure: bool,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL مطلوب");
    let bind: SocketAddr = std::env::var("BIND")
        .unwrap_or_else(|_| "127.0.0.1:8790".into())
        .parse()
        .expect("BIND مش مظبوط");
    let cfg = Config {
        cookie_domain: std::env::var("COOKIE_DOMAIN").ok().filter(|s| !s.is_empty()),
        cookie_secure: std::env::var("COOKIE_SECURE").map(|v| v != "0").unwrap_or(true),
    };

    let db = PgPoolOptions::new()
        .max_connections(8)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&url)
        .await
        .expect("مش قادر أوصل للداتا بيز");
    sqlx::migrate!("./migrations").run(&db).await.expect("الـmigrations فشلت");

    let state = AppState { db: db.clone(), cfg: Arc::new(cfg), limiter: Arc::new(auth::Limiter::default()),
        mailer: Arc::new(mail::Mailer::from_env()),
    };

    // الجلسات المنتهية بتتمسح كل ساعة
    tokio::spawn(async move {
        loop {
            let _ = sqlx::query("DELETE FROM sessions WHERE expires_at < now()").execute(&db).await;
            let _ = sqlx::query("DELETE FROM password_resets WHERE expires_at < now()").execute(&db).await;
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });

    let app = Router::new()
        .route("/api/health", get(|| async { Json(serde_json::json!({ "ok": true })) }))
        .route("/api/auth/signup", post(auth::signup))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/me", get(auth::me))
        .route("/api/auth/reset/start", post(reset::start))
        .route("/api/auth/reset/check", post(reset::check))
        .route("/api/auth/reset/finish", post(reset::finish))
        .route("/api/slugs/{slug}", get(workspaces::slug_state))
        .route("/api/workspaces", post(workspaces::create))
        .route("/api/workspaces/{id}", patch(workspaces::update))
        .route("/api/books/{id}", get(books::read).put(books::write))
        .route("/api/books/{id}/version", get(books::version))
        // الدفتر ممكن يكبر — الصور (لوجو، صورة تحويل) جوّاه base64
        .layer(DefaultBodyLimit::max(25 * 1024 * 1024))
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .with_state(state);

    tracing::info!("sanaa-api على {bind}");
    let listener = tokio::net::TcpListener::bind(bind).await.expect("البورت مشغول");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .unwrap();
}
