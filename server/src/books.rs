//! دفتر المصنع: قراءة وكتابة برقم نسخة.
//!
//! الكتابة بتقول «أنا مبني على النسخة N». لو حد تاني كتب بعد N، السيرفر
//! بيرفض بـ409 ومعاه النسخة الحالية، والواجهة بتدمج التعديلين وتبعت تاني.
//! كده جهازين شغالين على نفس المصنع مايمسحوش شغل بعض أبدًا.

use axum::{
    extract::{Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    access,
    auth::CurrentUser,
    error::{ApiError, ApiResult},
    perms::{apply_write, view_for, Matrix},
    AppState,
};

/// نسخة احتياطية كل ١٠ دقايق شغل، وبنحتفظ بآخر ٣٠.
const HISTORY_EVERY_MIN: i32 = 10;
const HISTORY_KEEP: i64 = 30;

fn no_store(v: Value) -> Response {
    let mut res = Json(v).into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn read(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(factory_id): Path<String>,
) -> ApiResult<Response> {
    let role = access::role_in(&state.db, &factory_id, &user.id).await?;
    let (data, version, updated_at): (Value, i64, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("SELECT data, version, updated_at FROM books WHERE factory_id = $1")
            .bind(&factory_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(ApiError::not_found)?;
    // كل دور بياخد الدفتر زي ما مصفوفته تسمح — مش الدفتر كله
    let shown = view_for(&Matrix::for_role(&role, &data), &data);
    Ok(no_store(json!({ "version": version, "updatedAt": updated_at, "data": shown })))
}

/// سؤال خفيف بيتسأل كل شوية: «فيه نسخة أجدد من اللي عندي؟»
pub async fn version(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(factory_id): Path<String>,
) -> ApiResult<Response> {
    access::role_in(&state.db, &factory_id, &user.id).await?;
    let (version, updated_at): (i64, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("SELECT version, updated_at FROM books WHERE factory_id = $1")
            .bind(&factory_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(ApiError::not_found)?;
    Ok(no_store(json!({ "version": version, "updatedAt": updated_at })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteInput {
    base_version: i64,
    data: Value,
}

/// الخانات اللي بتحدد مين يدخل المصنع وبأي صلاحية. صاحب المصنع بس اللي
/// يغيّرها — غير كده أي موظف يقدر يدي نفسه دور أعلى من الدفتر.
fn guard_owner_fields(next: &mut Value, current: &Value) -> bool {
    let mut changed = false;
    for key in ["members", "invites"] {
        let cur = current.get(key).cloned().unwrap_or(Value::Null);
        if next.get(key) != Some(&cur) {
            next[key] = cur;
            changed = true;
        }
    }
    let cur_perm = current.pointer("/settings/permissions").cloned();
    if next.pointer("/settings/permissions").cloned() != cur_perm {
        if let Some(settings) = next.get_mut("settings").and_then(|s| s.as_object_mut()) {
            match cur_perm {
                Some(p) => settings.insert("permissions".into(), p),
                None => settings.remove("permissions"),
            };
            changed = true;
        }
    }
    changed
}

pub async fn write(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(factory_id): Path<String>,
    Json(input): Json<WriteInput>,
) -> ApiResult<Response> {
    let role = access::role_in(&state.db, &factory_id, &user.id).await?;
    let mut next = input.data;
    if !next.is_object() || next.pointer("/factory/id").and_then(|v| v.as_str()) != Some(factory_id.as_str()) {
        return Err(ApiError::bad("الدفتر ده مش بتاع المصنع ده."));
    }

    let mut tx = state.db.begin().await?;
    let (current, version, owner_id): (Value, i64, String) = sqlx::query_as(
        "SELECT b.data, b.version, w.owner_id FROM books b JOIN workspaces w USING (factory_id)
         WHERE b.factory_id = $1 FOR UPDATE OF b",
    )
    .bind(&factory_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;

    let matrix = Matrix::for_role(&role, &current);
    if version != input.base_version {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "فيه تعديل أحدث من جهاز تاني.".into(),
            body: Some(json!({ "version": version, "data": view_for(&matrix, &current) })),
        });
    }

    // كل إضافة وتعديل ومسح بيتسأل عن صلاحيته، والخانات المخفية بتفضل زي ما هي
    let (applied, mut adjusted) = apply_write(&matrix, &current, next);
    next = applied;
    if role != "owner" && guard_owner_fields(&mut next, &current) {
        adjusted = true;
    }
    let new_version = version + 1;
    sqlx::query("UPDATE books SET data = $2, version = $3, updated_at = now(), updated_by = $4 WHERE factory_id = $1")
        .bind(&factory_id)
        .bind(&next)
        .bind(new_version)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO book_history (factory_id, version, data, saved_by)
         SELECT $1, $2, $3, $4 WHERE NOT EXISTS (
           SELECT 1 FROM book_history WHERE factory_id = $1 AND saved_at > now() - make_interval(mins => $5))",
    )
    .bind(&factory_id)
    .bind(new_version)
    .bind(&next)
    .bind(&user.id)
    .bind(HISTORY_EVERY_MIN)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM book_history WHERE factory_id = $1 AND id NOT IN (
           SELECT id FROM book_history WHERE factory_id = $1 ORDER BY id DESC LIMIT $2)",
    )
    .bind(&factory_id)
    .bind(HISTORY_KEEP)
    .execute(&mut *tx)
    .await?;

    if role == "owner" {
        access::reconcile(&mut *tx, &factory_id, &owner_id, &next).await?;
    }
    tx.commit().await?;

    let mut body = json!({ "version": new_version });
    if adjusted {
        // فيه حاجة اترفضت — الواجهة تاخد نسخة السيرفر (زي ما الدور ده يشوفها)
        body["data"] = view_for(&matrix, &next);
    }
    Ok(no_store(body))
}
