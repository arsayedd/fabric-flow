//! نسيت كلمة السر: إيميل → كود من ٦ أرقام على الإيميل → كلمة سر جديدة.
//!
//! - الرد على طلب الكود واحد سواء الإيميل متسجل أو لأ، والإيميل بيتبعت في
//!   الخلفية، فمحدش يقدر يعرف مين عنده حساب.
//! - الكود بيتخزن متشفّر، بيعيش ١٥ دقيقة، وبيتقفل بعد ٥ محاولات غلط.
//! - تغيير كلمة السر بيقفل كل الجلسات المفتوحة للحساب.

use std::net::SocketAddr;

use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::{client_ip, hash_password, hash_token, strong_password, valid_email},
    error::{ApiError, ApiResult},
    AppState,
};

const CODE_MINUTES: i32 = 15;
const MAX_ATTEMPTS: i32 = 5;

fn code_hash(account_id: &str, code: &str) -> String {
    hash_token(&format!("{account_id}:{code}"))
}

fn too_many() -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "محاولات كتير — استنى شوية وجرّب تاني.")
}

#[derive(Deserialize)]
pub struct StartInput {
    email: String,
}

pub async fn start(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<StartInput>,
) -> ApiResult<Json<Value>> {
    let email = input.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(ApiError::bad("الإيميل مش مظبوط."));
    }
    let window = std::time::Duration::from_secs(3600);
    if !state.limiter.hit(&format!("reset-ip:{}", client_ip(&headers, &addr)), 10, window)
        || !state.limiter.hit(&format!("reset:{email}"), 3, window)
    {
        return Err(too_many());
    }

    let row: Option<(String, String)> = sqlx::query_as("SELECT id, full_name FROM accounts WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.db)
        .await?;
    if let Some((id, name)) = row {
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000));
        sqlx::query(
            "INSERT INTO password_resets (account_id, code_hash, expires_at)
             VALUES ($1, $2, now() + make_interval(mins => $3))
             ON CONFLICT (account_id) DO UPDATE
               SET code_hash = EXCLUDED.code_hash, expires_at = EXCLUDED.expires_at, attempts = 0, created_at = now()",
        )
        .bind(&id)
        .bind(code_hash(&id, &code))
        .bind(CODE_MINUTES)
        .execute(&state.db)
        .await?;
        let mailer = state.mailer.clone();
        tokio::spawn(async move {
            let (text, html) = reset_email(&name, &code);
            mailer.send(&email, &format!("كود استرجاع كلمة السر: {code}"), text, html).await;
        });
    }
    Ok(Json(json!({ "ok": true })))
}

/// بيرجّع الحساب لو الكود صح، وبيعدّ المحاولة الغلط.
async fn check_code(state: &AppState, email: &str, code: &str) -> ApiResult<String> {
    let bad = || ApiError::bad("الكود غلط أو انتهى — اطلب كود جديد.");
    let row: Option<(String, String, bool, i32)> = sqlx::query_as(
        "SELECT a.id, r.code_hash, r.expires_at > now(), r.attempts
         FROM accounts a JOIN password_resets r ON r.account_id = a.id WHERE a.email = $1",
    )
    .bind(email)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, hash, fresh, attempts)) = row else { return Err(bad()) };
    if !fresh || attempts >= MAX_ATTEMPTS {
        return Err(bad());
    }
    let code = code.trim();
    if code.len() != 6 || code_hash(&id, code) != hash {
        sqlx::query("UPDATE password_resets SET attempts = attempts + 1 WHERE account_id = $1")
            .bind(&id)
            .execute(&state.db)
            .await?;
        return Err(bad());
    }
    Ok(id)
}

#[derive(Deserialize)]
pub struct CheckInput {
    email: String,
    code: String,
}

/// تأكيد الكود قبل ما المستخدم يكتب كلمة السر الجديدة.
pub async fn check(State(state): State<AppState>, Json(input): Json<CheckInput>) -> ApiResult<Json<Value>> {
    check_code(&state, &input.email.trim().to_lowercase(), &input.code).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct FinishInput {
    email: String,
    code: String,
    password: String,
}

pub async fn finish(State(state): State<AppState>, Json(input): Json<FinishInput>) -> ApiResult<Json<Value>> {
    if !strong_password(&input.password) {
        return Err(ApiError::bad("كلمة السر الجديدة مش مطابقة للشروط."));
    }
    let id = check_code(&state, &input.email.trim().to_lowercase(), &input.code).await?;
    let hash = hash_password(input.password).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE accounts SET password_hash = $2 WHERE id = $1").bind(&id).bind(&hash).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM password_resets WHERE account_id = $1").bind(&id).execute(&mut *tx).await?;
    // أي حد كان داخل بالكلمة القديمة بيخرج
    sqlx::query("DELETE FROM sessions WHERE account_id = $1").bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn reset_email(name: &str, code: &str) -> (String, String) {
    let text = format!(
        "أهلًا {name}،\n\nكود استرجاع كلمة السر بتاعك في صنعة:\n\n{code}\n\n\
         الكود صالح {CODE_MINUTES} دقيقة. لو ماطلبتش تغيير كلمة السر، تجاهل الإيميل ده وحسابك هيفضل زي ما هو.\n\n— صنعة\nhttps://sanaa.cloud"
    );
    let html = format!(
        r#"<!doctype html><html lang="ar" dir="rtl"><body style="margin:0;background:#f6f4ef;font-family:Tahoma,Arial,sans-serif;color:#1c1b19">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr><td align="center" style="padding:32px 16px">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:460px;background:#ffffff;border:1px solid #e6e1d6;border-radius:12px">
<tr><td style="padding:28px 28px 8px;font-size:20px;font-weight:bold">صنعة</td></tr>
<tr><td style="padding:8px 28px;font-size:15px;line-height:1.8">أهلًا {name}،<br>ده كود استرجاع كلمة السر بتاعك:</td></tr>
<tr><td align="center" style="padding:16px 28px"><div dir="ltr" style="display:inline-block;font-family:Menlo,Consolas,monospace;font-size:32px;letter-spacing:8px;font-weight:bold;background:#f6f4ef;border-radius:8px;padding:12px 20px">{code}</div></td></tr>
<tr><td style="padding:8px 28px 28px;font-size:13px;line-height:1.8;color:#6b675f">الكود صالح {CODE_MINUTES} دقيقة. لو ماطلبتش تغيير كلمة السر، تجاهل الإيميل ده وحسابك هيفضل زي ما هو.</td></tr>
</table>
<div style="padding:16px;font-size:12px;color:#9a958a"><a href="https://sanaa.cloud" style="color:#9a958a">sanaa.cloud</a></div>
</td></tr></table></body></html>"#,
        name = escape(name),
    );
    (text, html)
}
