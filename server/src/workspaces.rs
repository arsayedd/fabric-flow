//! المصانع (workspaces): الإنشاء، التعديل، وقائمة اللي الحساب يقدر يفتحه.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{
    access,
    auth::CurrentUser,
    error::{ApiError, ApiResult},
    AppState,
};

/// نفس `RESERVED_SLUGS` في الواجهة + عنوان المصنع التجريبي.
const RESERVED: &[&str] = &[
    "www", "app", "api", "admin", "dashboard", "login", "signup", "auth", "account", "billing", "help",
    "support", "docs", "status", "mail", "static", "cdn", "assets", "sanaa", "factory", "demo", "test", "new",
    "alnoor",
];

/// الخانات اللي السيرفر هو اللي بيحددها — مابتتاخدش من الواجهة.
const SERVER_KEYS: &[&str] = &["factoryId", "subdomain", "ownerId", "access", "dbKey", "createdAt", "role", "version"];

pub fn slug_rule(slug: &str) -> Option<&'static str> {
    if slug.is_empty() {
        return Some("empty");
    }
    if slug.len() < 3 {
        return Some("short");
    }
    let ok_chars = slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok_chars || slug.starts_with('-') || slug.ends_with('-') || slug.len() > 63 {
        return Some("invalid");
    }
    if RESERVED.contains(&slug) {
        return Some("reserved");
    }
    None
}

fn slug_message(state: &str) -> &'static str {
    match state {
        "empty" => "اكتب اسم للـworkspace",
        "short" => "لازم ٣ حروف على الأقل",
        "invalid" => "حروف إنجليزي صغيرة وأرقام وشرطة بس، وميبدأش أو يخلص بشرطة",
        "reserved" => "الاسم ده محجوز للمنصة",
        _ => "الاسم ده مستخدم بالفعل",
    }
}

async fn slug_taken(state: &AppState, slug: &str, except: Option<&str>) -> ApiResult<bool> {
    let row: Option<(String,)> = sqlx::query_as("SELECT factory_id FROM workspaces WHERE subdomain = $1")
        .bind(slug)
        .fetch_optional(&state.db)
        .await?;
    Ok(matches!(row, Some((id,)) if Some(id.as_str()) != except))
}

pub async fn slug_state(State(state): State<AppState>, Path(slug): Path<String>) -> ApiResult<Json<Value>> {
    let slug = slug.to_lowercase();
    let s = match slug_rule(&slug) {
        Some(rule) => rule,
        None if slug_taken(&state, &slug, None).await? => "taken",
        None => "free",
    };
    Ok(Json(json!({ "slug": slug, "state": s })))
}

#[derive(sqlx::FromRow)]
struct Row {
    factory_id: String,
    subdomain: String,
    owner_id: String,
    meta: Value,
    created_at: chrono::DateTime<chrono::Utc>,
    version: i64,
    role: String,
    access: Value,
}

const LIST_SQL: &str = "
  SELECT w.factory_id, w.subdomain, w.owner_id, w.meta, w.created_at, b.version,
         CASE WHEN w.owner_id = $1 THEN 'owner' ELSE wa.role END AS role,
         COALESCE((SELECT jsonb_agg(jsonb_build_object('userId', x.account_id, 'role', x.role))
                   FROM workspace_access x WHERE x.factory_id = w.factory_id), '[]'::jsonb) AS access
  FROM workspaces w
  JOIN books b USING (factory_id)
  LEFT JOIN workspace_access wa ON wa.factory_id = w.factory_id AND wa.account_id = $1
  WHERE w.owner_id = $1 OR wa.account_id IS NOT NULL";

/// نفس شكل `Workspace` في الواجهة، ومعاه `version` و`role`.
fn to_json(r: Row) -> Value {
    let mut out: Map<String, Value> = r.meta.as_object().cloned().unwrap_or_default();
    out.insert("factoryId".into(), json!(r.factory_id));
    out.insert("subdomain".into(), json!(r.subdomain));
    out.insert("ownerId".into(), json!(r.owner_id));
    out.insert("access".into(), r.access);
    out.insert("createdAt".into(), json!(r.created_at));
    out.insert("version".into(), json!(r.version));
    out.insert("role".into(), json!(r.role));
    out.insert("cloud".into(), json!(true));
    Value::Object(out)
}

pub async fn list_for(state: &AppState, account_id: &str) -> ApiResult<Vec<Value>> {
    let rows = sqlx::query_as::<_, Row>(&format!("{LIST_SQL} ORDER BY w.created_at DESC"))
        .bind(account_id)
        .fetch_all(&state.db)
        .await?;
    Ok(rows.into_iter().map(to_json).collect())
}

async fn one_for(state: &AppState, account_id: &str, factory_id: &str) -> ApiResult<Value> {
    let row = sqlx::query_as::<_, Row>(&format!("{LIST_SQL} AND w.factory_id = $2"))
        .bind(account_id)
        .bind(factory_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(ApiError::forbidden)?;
    Ok(to_json(row))
}

fn clean_meta(v: &Value) -> Map<String, Value> {
    let mut m = v.as_object().cloned().unwrap_or_default();
    for k in SERVER_KEYS {
        m.remove(*k);
    }
    m.remove("cloud");
    m
}

fn valid_id(id: &str) -> bool {
    (8..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Deserialize)]
pub struct CreateInput {
    workspace: Value,
    data: Value,
}

pub async fn create(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Json(input): Json<CreateInput>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ws = &input.workspace;
    let factory_id = ws.get("factoryId").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if !valid_id(&factory_id) {
        return Err(ApiError::bad("رقم المصنع مش مظبوط."));
    }
    let data_fid = input.data.pointer("/factory/id").and_then(|v| v.as_str());
    if !input.data.is_object() || data_fid != Some(factory_id.as_str()) {
        return Err(ApiError::bad("بيانات المصنع مش مطابقة للمصنع."));
    }
    let slug = ws.get("subdomain").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
    if let Some(rule) = slug_rule(&slug) {
        return Err(ApiError::bad(slug_message(rule)));
    }
    let meta = Value::Object(clean_meta(ws));
    if meta.get("name").and_then(|v| v.as_str()).map(str::trim).unwrap_or("").is_empty() {
        return Err(ApiError::bad("اسم المصنع مطلوب."));
    }

    let mut tx = state.db.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO workspaces (factory_id, subdomain, owner_id, meta) VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING",
    )
    .bind(&factory_id)
    .bind(&slug)
    .bind(&user.id)
    .bind(&meta)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        // نفس الطلب اتبعت مرتين (النت قطع بعد ما السيرفر حفظ): نرجّع اللي اتعمل
        let mine: Option<(String,)> = sqlx::query_as("SELECT factory_id FROM workspaces WHERE factory_id = $1 AND owner_id = $2")
            .bind(&factory_id)
            .bind(&user.id)
            .fetch_optional(&mut *tx)
            .await?;
        if mine.is_some() {
            tx.rollback().await?;
            return Ok((StatusCode::OK, Json(one_for(&state, &user.id, &factory_id).await?)));
        }
        return Err(ApiError::new(StatusCode::CONFLICT, "الـsubdomain مش متاح — اختار غيره."));
    }
    sqlx::query("INSERT INTO books (factory_id, data, version, updated_by) VALUES ($1, $2, 1, $3)")
        .bind(&factory_id)
        .bind(&input.data)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    access::reconcile(&mut *tx, &factory_id, &user.id, &input.data).await?;
    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(one_for(&state, &user.id, &factory_id).await?)))
}

#[derive(Deserialize)]
pub struct UpdateInput {
    patch: Value,
}

/// تعديل بيانات المصنع (الاسم، الموديولات، العنوان…). صاحب المصنع بس.
pub async fn update(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(factory_id): Path<String>,
    Json(input): Json<UpdateInput>,
) -> ApiResult<Json<Value>> {
    if access::role_in(&state.db, &factory_id, &user.id).await? != "owner" {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "بيانات المصنع بيعدّلها صاحب المصنع بس."));
    }
    if let Some(slug) = input.patch.get("subdomain").and_then(|v| v.as_str()) {
        let slug = slug.trim().to_lowercase();
        if let Some(rule) = slug_rule(&slug) {
            return Err(ApiError::bad(slug_message(rule)));
        }
        if slug_taken(&state, &slug, Some(&factory_id)).await? {
            return Err(ApiError::new(StatusCode::CONFLICT, slug_message("taken")));
        }
        sqlx::query("UPDATE workspaces SET subdomain = $2 WHERE factory_id = $1")
            .bind(&factory_id)
            .bind(&slug)
            .execute(&state.db)
            .await?;
    }
    let patch = Value::Object(clean_meta(&input.patch));
    sqlx::query("UPDATE workspaces SET meta = meta || $2 WHERE factory_id = $1")
        .bind(&factory_id)
        .bind(&patch)
        .execute(&state.db)
        .await?;
    Ok(Json(one_for(&state, &user.id, &factory_id).await?))
}
