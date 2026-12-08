//! مين يفتح أنهي مصنع.
//!
//! المصدر هو الدفتر نفسه: قائمة الموظفين (`members`) والدعوات (`invites`)
//! اللي صاحب المصنع بيديرها من شاشة الموظفين. أي حساب إيميله موجود فيهم
//! بياخد الدور المكتوب جنبه، واللي اتشال منهم بيتقفل عليه المصنع.
//! صاحب المصنع (`workspaces.owner_id`) دايمًا ليه الوصول ومايتشالش.

use std::collections::HashMap;

use serde_json::{json, Value};
use sqlx::{PgExecutor, PgPool};

use crate::{
    auth::Account,
    error::{ApiError, ApiResult},
};

pub const ROLES: [&str; 3] = ["owner", "accountant", "supervisor"];

/// الإيميل → الدور، من الموظفين أولًا وبعدين الدعوات.
fn roster(data: &Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for key in ["members", "invites"] {
        let Some(rows) = data.get(key).and_then(|v| v.as_array()) else { continue };
        for r in rows {
            let email = r.get("email").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
            let role = r.get("role").and_then(|v| v.as_str()).unwrap_or("supervisor");
            if email.is_empty() || !ROLES.contains(&role) {
                continue;
            }
            out.entry(email).or_insert_with(|| role.to_string());
        }
    }
    out
}

/// يظبط جدول الوصول على اللي في الدفتر.
pub async fn reconcile<'c, E>(db: E, factory_id: &str, owner_id: &str, data: &Value) -> ApiResult<()>
where
    E: PgExecutor<'c>,
{
    let roster = roster(data);
    let emails: Vec<String> = roster.keys().cloned().collect();
    let roles: Vec<String> = emails.iter().map(|e| roster[e].clone()).collect();
    sqlx::query(
        "WITH wanted AS (
           SELECT a.id, r.role FROM unnest($3::text[], $4::text[]) AS r(email, role)
           JOIN accounts a ON a.email = r.email WHERE a.id <> $2
         ),
         gone AS (
           DELETE FROM workspace_access wa WHERE wa.factory_id = $1
             AND wa.account_id NOT IN (SELECT id FROM wanted)
         )
         INSERT INTO workspace_access (factory_id, account_id, role)
         SELECT $1, id, role FROM wanted
         ON CONFLICT (factory_id, account_id) DO UPDATE SET role = EXCLUDED.role",
    )
    .bind(factory_id)
    .bind(owner_id)
    .bind(&emails)
    .bind(&roles)
    .execute(db)
    .await?;
    Ok(())
}

/// حساب جديد أو داخل: أي مصنع فيه دعوة أو موظف بإيميله يفتح له.
pub async fn grant_from_invites(db: &PgPool, account: &Account) -> ApiResult<()> {
    let probe = json!([{ "email": account.email }]);
    let rows: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT b.factory_id, w.owner_id, b.data FROM books b JOIN workspaces w USING (factory_id)
         WHERE b.data->'members' @> $1 OR b.data->'invites' @> $1",
    )
    .bind(&probe)
    .fetch_all(db)
    .await?;
    for (fid, owner, data) in rows {
        reconcile(db, &fid, &owner, &data).await?;
    }
    Ok(())
}

/// دور الحساب في المصنع، أو 403 لو مالوش وصول.
pub async fn role_in(db: &PgPool, factory_id: &str, account_id: &str) -> ApiResult<String> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT 'owner' FROM workspaces WHERE factory_id = $1 AND owner_id = $2
         UNION ALL
         SELECT role FROM workspace_access WHERE factory_id = $1 AND account_id = $2
         LIMIT 1",
    )
    .bind(factory_id)
    .bind(account_id)
    .fetch_optional(db)
    .await?;
    row.map(|r| r.0).ok_or_else(ApiError::forbidden)
}
