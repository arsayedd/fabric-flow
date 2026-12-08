use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{ConnectInfo, FromRequestParts, State},
    http::{header, request::Parts, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{
    access,
    error::{ApiError, ApiResult},
    workspaces, AppState,
};

const COOKIE: &str = "sanaa_sid";
const REMEMBER_DAYS: i64 = 30;
const SHORT_HOURS: i64 = 24;

/* ── الحساب ────────────────────────────────────────────── */

#[derive(sqlx::FromRow, Clone)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub phone: String,
    pub country_code: String,
    pub email_verified: bool,
    pub terms_accepted_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

const ACCOUNT_COLS: &str =
    "id, email, full_name, phone, country_code, email_verified, terms_accepted_at, created_at";

impl Account {
    /// نفس شكل `UserAccount` في الواجهة. الهاش مابيخرجش من السيرفر أبدًا.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "fullName": self.full_name,
            "email": self.email,
            "phone": self.phone,
            "countryCode": self.country_code,
            "passwordHash": "",
            "salt": "",
            "emailVerified": self.email_verified,
            "verifyCode": null,
            "verifySentAt": null,
            "termsAcceptedAt": self.terms_accepted_at,
            "createdAt": self.created_at,
            "cloud": true,
        })
    }
}

/// الحساب الداخل — أي handler بياخده كـargument بيبقى محمي تلقائيًا.
pub struct CurrentUser(pub Account);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        session_account(state, &parts.headers).await?.map(CurrentUser).ok_or_else(ApiError::unauthorized)
    }
}

/// الحساب صاحب الكوكي، أو None لو مافيش جلسة سارية.
pub async fn session_account(state: &AppState, headers: &HeaderMap) -> ApiResult<Option<Account>> {
    let Some(token) = cookie_value(headers, COOKIE) else { return Ok(None) };
    Ok(sqlx::query_as::<_, Account>(&format!(
        "SELECT {ACCOUNT_COLS} FROM accounts WHERE id = (SELECT account_id FROM sessions WHERE token_hash = $1 AND expires_at > now())"
    ))
    .bind(hash_token(&token))
    .fetch_optional(&state.db)
    .await?)
}

/* ── تحديد عدد المحاولات ───────────────────────────────── */

/// عدّاد بسيط في الذاكرة: كفاية لسيرفر واحد، وبيقفل التخمين على كلمات السر.
#[derive(Default)]
pub struct Limiter {
    hits: Mutex<HashMap<String, (u32, Instant)>>,
}

impl Limiter {
    pub(crate) fn hit(&self, key: &str, max: u32, window: Duration) -> bool {
        let mut map = self.hits.lock().unwrap();
        let now = Instant::now();
        if map.len() > 50_000 {
            map.retain(|_, (_, t)| now.duration_since(*t) < window);
        }
        let entry = map.entry(key.to_string()).or_insert((0, now));
        if now.duration_since(entry.1) > window {
            *entry = (0, now);
        }
        entry.0 += 1;
        entry.0 <= max
    }
}

pub(crate) fn client_ip(headers: &HeaderMap, addr: &SocketAddr) -> String {
    // السيرفر بيسمع على localhost بس، فالهيدر ده جاي من نجينكس ومش من المستخدم
    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| addr.ip().to_string())
}

fn throttle(state: &AppState, headers: &HeaderMap, addr: &SocketAddr, email: &str) -> ApiResult<()> {
    let window = Duration::from_secs(600);
    let ip_ok = state.limiter.hit(&format!("ip:{}", client_ip(headers, addr)), 30, window);
    let email_ok = state.limiter.hit(&format!("email:{email}"), 10, window);
    if ip_ok && email_ok {
        Ok(())
    } else {
        Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "محاولات كتير — استنى ١٠ دقايق وجرّب تاني."))
    }
}

/* ── كلمة السر والجلسة ─────────────────────────────────── */

pub(crate) async fn hash_password(password: String) -> ApiResult<String> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default().hash_password(password.as_bytes(), &salt).map(|h| h.to_string())
    })
    .await
    .ok()
    .and_then(|r| r.ok())
    .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "مشكلة في حفظ كلمة السر."))
}

async fn verify_password(password: String, stored: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&stored)
            .map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

/// هاش حقيقي لكلمة سر عشوائية، بيتعمل مرة واحدة. بنتحقق قصاده لما الإيميل
/// مش موجود، عشان وقت الرد يبقى واحد سواء الإيميل مسجّل ولا لأ.
fn dummy_hash() -> String {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default().hash_password(new_id().as_bytes(), &salt).map(|h| h.to_string()).unwrap_or_default()
    })
    .clone()
}

pub(crate) fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|raw| {
        raw.split(';').find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name && !v.is_empty()).then(|| v.to_string())
        })
    })
}

fn session_cookie(state: &AppState, token: &str, max_age: Option<i64>) -> HeaderValue {
    let mut c = format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax");
    if state.cfg.cookie_secure {
        c.push_str("; Secure");
    }
    if let Some(d) = &state.cfg.cookie_domain {
        c.push_str(&format!("; Domain={d}"));
    }
    if let Some(age) = max_age {
        c.push_str(&format!("; Max-Age={age}"));
    }
    HeaderValue::from_str(&c).unwrap()
}

async fn start_session(state: &AppState, account_id: &str, remember: bool) -> ApiResult<HeaderValue> {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let life = if remember { chrono::Duration::days(REMEMBER_DAYS) } else { chrono::Duration::hours(SHORT_HOURS) };
    sqlx::query("INSERT INTO sessions (token_hash, account_id, expires_at) VALUES ($1, $2, $3)")
        .bind(hash_token(&token))
        .bind(account_id)
        .bind(Utc::now() + life)
        .execute(&state.db)
        .await?;
    Ok(session_cookie(state, &token, remember.then(|| life.num_seconds())))
}

/// رد الدخول: الحساب + المصانع اللي يقدر يفتحها، بنفس شكل `/me`.
async fn me_body(state: &AppState, account: &Account) -> ApiResult<Value> {
    let rows = workspaces::list_for(state, &account.id).await?;
    Ok(json!({ "account": account.to_json(), "workspaces": rows }))
}

fn with_cookie(body: Value, cookie: HeaderValue) -> Response {
    let mut res = Json(body).into_response();
    res.headers_mut().insert(header::SET_COOKIE, cookie);
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/* ── الـhandlers ──────────────────────────────────────── */

pub fn valid_email(email: &str) -> bool {
    let Some((user, domain)) = email.split_once('@') else { return false };
    !user.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !email.contains(char::is_whitespace) && email.len() <= 254
}

/// نفس شروط `checkPassword` في الواجهة.
pub(crate) fn strong_password(p: &str) -> bool {
    p.chars().count() >= 8
        && p.chars().any(|c| c.is_ascii_uppercase())
        && p.chars().any(|c| c.is_ascii_lowercase())
        && p.chars().any(|c| c.is_ascii_digit())
        && p.chars().any(|c| !c.is_alphanumeric() && c != '_' && !c.is_whitespace())
        && p.len() <= 256
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignupInput {
    full_name: String,
    email: String,
    #[serde(default)]
    phone: String,
    #[serde(default)]
    country_code: String,
    password: String,
    terms_accepted: bool,
    #[serde(default = "yes")]
    remember: bool,
}
fn yes() -> bool {
    true
}

pub async fn signup(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<SignupInput>,
) -> ApiResult<Response> {
    let email = input.email.trim().to_lowercase();
    throttle(&state, &headers, &addr, &email)?;
    let name = input.full_name.trim();
    if name.is_empty() {
        return Err(ApiError::bad("الاسم مطلوب."));
    }
    if !valid_email(&email) {
        return Err(ApiError::bad("الإيميل مش مظبوط."));
    }
    if !strong_password(&input.password) {
        return Err(ApiError::bad("كلمة السر مش مطابقة للشروط."));
    }
    if !input.terms_accepted {
        return Err(ApiError::bad("لازم توافق على الشروط."));
    }
    let hash = hash_password(input.password).await?;
    let id = new_id();
    let inserted = sqlx::query_as::<_, Account>(&format!(
        "INSERT INTO accounts (id, email, full_name, phone, country_code, password_hash, terms_accepted_at)
         VALUES ($1, $2, $3, $4, $5, $6, now()) ON CONFLICT (email) DO NOTHING RETURNING {ACCOUNT_COLS}"
    ))
    .bind(&id)
    .bind(&email)
    .bind(name)
    .bind(input.phone.trim())
    .bind(input.country_code.trim())
    .bind(hash)
    .fetch_optional(&state.db)
    .await?;
    let account = inserted.ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "الإيميل ده مسجّل بالفعل — تقدر تدخل بيه."))?;
    // لو صاحب مصنع كان عامل دعوة بالإيميل ده، المصنع يفتح له على طول
    access::grant_from_invites(&state.db, &account).await?;
    let cookie = start_session(&state, &account.id, input.remember).await?;
    Ok(with_cookie(me_body(&state, &account).await?, cookie))
}

#[derive(Deserialize)]
pub struct LoginInput {
    email: String,
    password: String,
    #[serde(default = "yes")]
    remember: bool,
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<LoginInput>,
) -> ApiResult<Response> {
    let email = input.email.trim().to_lowercase();
    throttle(&state, &headers, &addr, &email)?;
    let row: Option<(String,)> = sqlx::query_as("SELECT password_hash FROM accounts WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.db)
        .await?;
    // نفس الرسالة للإيميل الغلط والباسورد الغلط
    let fail = || ApiError::new(StatusCode::UNAUTHORIZED, "الإيميل أو كلمة السر غلط.");
    let stored = row.as_ref().map(|r| r.0.clone()).unwrap_or_else(dummy_hash);
    let ok = verify_password(input.password, stored).await;
    if row.is_none() || !ok {
        return Err(fail());
    }
    let account = sqlx::query_as::<_, Account>(&format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE email = $1"))
        .bind(&email)
        .fetch_one(&state.db)
        .await?;
    access::grant_from_invites(&state.db, &account).await?;
    let cookie = start_session(&state, &account.id, input.remember).await?;
    Ok(with_cookie(me_body(&state, &account).await?, cookie))
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = cookie_value(&headers, COOKIE) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1").bind(hash_token(&token)).execute(&state.db).await?;
    }
    Ok(with_cookie(json!({ "ok": true }), session_cookie(&state, "", Some(0))))
}

/// مين داخل؟ — بيرد ٢٠٠ دايمًا، و`account: null` لو مافيش حد. الزائر اللي
/// فاتح الصفحة الرئيسية مش «خطأ»، فمايبقاش 401 أحمر في الكونسول كل زيارة.
pub async fn me(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    let body = match session_account(&state, &headers).await? {
        Some(account) => me_body(&state, &account).await?,
        None => json!({ "account": null, "workspaces": [] }),
    };
    let mut res = Json(body).into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

pub fn new_id() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}
