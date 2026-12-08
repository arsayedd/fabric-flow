//! صلاحيات الأقسام على السيرفر.
//!
//! نفس مصفوفة الواجهة (`src/store/permissions.ts`): ١٥ قسم × ٥ أفعال،
//! والقيم الافتراضية للأدوار، وتعديلات صاحب المصنع في `settings.permissions`.
//! الفرق إن هنا هي اللي بتمنع فعلًا:
//!
//! - **القراءة** (`view_for`): كل مجموعة في الدفتر تحت قسم. اللي مايشوفش
//!   القسم ياخد المجموعة فاضية، أو بالخانات اللي أقسام تانية محتاجاها بس
//!   (اسم العميل جنب أمر الإنتاج من غير موبايله ولا حد ائتمانه). وخانات
//!   الفلوس (السعر، التكلفة) بتتخبى حتى جوه مجموعة بيشوفها.
//! - **الكتابة** (`apply_write`): بنقارن اللي اتبعت باللي كان يقدر يشوفه.
//!   كل إضافة وتعديل ومسح بيتسأل عن صلاحيته، والخانات المخفية بتفضل زي
//!   ما هي على السيرفر.
//!
//! الخانة المخفية مش بتتشال — بتتحط مكانها قيمة فاضية من نفس النوع (""،
//! ٠، []…). الواجهة مكتوبة على إن الخانات موجودة، و`undefined.trim()`
//! بيوقّع الشاشة.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

pub const MODULES: [&str; 15] = [
    "production", "planning", "inventory", "purchasing", "workers", "parties", "sales", "finance", "costing",
    "quality", "machines", "reports", "staff", "audit", "settings",
];

const ALL: &[&str] = &["view", "create", "edit", "delete", "export"];
const RWX: &[&str] = &["view", "create", "edit", "export"];
const RW: &[&str] = &["view", "create", "edit"];
const R: &[&str] = &["view"];
const RX: &[&str] = &["view", "export"];

/// نفس `ROLE_DEFAULTS` في الواجهة بالحرف.
fn defaults(role: &str) -> Vec<(&'static str, &'static [&'static str])> {
    match role {
        "accountant" => vec![
            ("production", RWX), ("planning", RWX), ("inventory", RWX), ("purchasing", RWX), ("workers", RWX),
            ("parties", RWX), ("sales", RWX), ("finance", RWX), ("costing", RWX), ("quality", RW), ("machines", R),
            ("reports", RX), ("settings", R),
        ],
        "supervisor" => vec![
            ("production", RWX), ("planning", RX), ("inventory", RWX), ("workers", RWX), ("quality", RWX),
            ("machines", R), ("settings", R),
        ],
        _ => MODULES.iter().map(|m| (*m, if *m == "audit" { RX } else { ALL })).collect(),
    }
}

/// مصفوفة دور في مصنع معيّن: تعديل صاحب المصنع لو موجود، وإلا الافتراضي.
#[derive(Debug, Clone)]
pub struct Matrix {
    pub owner: bool,
    cells: HashMap<String, HashSet<String>>,
}

impl Matrix {
    pub fn for_role(role: &str, book: &Value) -> Self {
        let owner = role == "owner";
        let mut cells: HashMap<String, HashSet<String>> = HashMap::new();
        let custom = if owner { None } else { book.pointer(&format!("/settings/permissions/{role}")).and_then(|v| v.as_object()) };
        match custom {
            Some(obj) => {
                for (m, acts) in obj {
                    let set = acts.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                    cells.insert(m.clone(), set);
                }
            }
            None => {
                for (m, acts) in defaults(role) {
                    cells.insert(m.to_string(), acts.iter().map(|a| a.to_string()).collect());
                }
            }
        }
        Self { owner, cells }
    }

    pub fn can(&self, module: &str, action: &str) -> bool {
        self.owner || self.cells.get(module).is_some_and(|s| s.contains(action))
    }
}

/* ── خريطة المجموعات ───────────────────────────────────── */

/// المجموعة بتبان إزاي لحد مايشوفش قسمها.
enum Hidden {
    /// مابتوصلوش خالص
    Empty,
    /// بتوصله كاملة — بيانات مرجعية أقسام تانية مبنية عليها، وتعديلها بس هو المقفول
    All,
    /// الخانات دي بس، والباقي بيتفضّى
    Keep(&'static [&'static str]),
    /// كاملة ما عدا الخانات دي
    Drop(&'static [&'static str]),
}

struct Policy {
    module: &'static str,
    hidden: Hidden,
    /// خانات بتتخبى حتى لو القسم ظاهر، إلا لو بيشوف القسم ده كمان
    guards: &'static [(&'static str, &'static str)],
    /// كل الأدوار تضيف عليها، ومحدش يعدّل ولا يمسح (سجل التعديلات)
    append_only: bool,
}

const fn p(module: &'static str, hidden: Hidden) -> Policy {
    Policy { module, hidden, guards: &[], append_only: false }
}
const fn pg(module: &'static str, hidden: Hidden, guards: &'static [(&'static str, &'static str)]) -> Policy {
    Policy { module, hidden, guards, append_only: false }
}

/// نفس خريطة `0017_rls_policies.sql` (كل جدول تحت قسم شاشته في App.tsx)،
/// بأسامي مجموعات الدفتر.
fn policy(key: &str) -> Option<Policy> {
    use Hidden::*;
    Some(match key {
        "accounts" | "collections" | "manualTx" => p("finance", Empty),

        "units" | "categories" | "warehouses" => p("inventory", All),
        "materials" => pg("inventory", Drop(&["avgCost", "defaultVendor"]), &[("avgCost", "costing")]),
        "stockMovements" => pg("inventory", Drop(&["unitCost"]), &[("unitCost", "costing")]),
        "batches" => pg("inventory", Drop(&["unitCost"]), &[("unitCost", "costing")]),

        "products" => pg("sales", Drop(&["sellPrice"]), &[("sellPrice", "sales")]),
        "boms" | "bomItems" | "routingSteps" => p("sales", All),
        "deliveries" => pg("sales", Drop(&["amount", "notes"]), &[("amount", "finance")]),

        "orders" => pg("production", Drop(&["pieceCost", "piecePrice"]), &[("pieceCost", "costing"), ("piecePrice", "sales")]),
        "operations" | "stageEntries" | "cutLays" | "cutLayLines" | "bundles" | "bundleOps" | "floorIssues" | "scans" => {
            p("production", All)
        }

        "supplyOrders" => p("purchasing", Keep(&["id", "factoryId", "code", "partyId", "date", "expectedDate", "status", "closedAt"])),
        "supplyOrderLines" => pg("purchasing", Drop(&["unitPrice"]), &[("unitPrice", "costing")]),
        "supplyReceipts" => p("purchasing", Drop(&["costEntryId", "supplierDocNo"])),
        "supplyReceiptLines" | "subReceipts" => p("purchasing", All),
        "subcontracts" => pg("purchasing", Drop(&["rate"]), &[("rate", "costing")]),
        "subPayments" | "costEntries" | "costPayments" => p("purchasing", Empty),
        "costItems" => p("purchasing", Keep(&["id", "factoryId", "name", "unit"])),

        "workers" => p("workers", Keep(&["id", "factoryId", "name", "payType"])),
        "workerEarnings" | "workerPayments" => p("workers", Empty),

        "parties" => p("parties", Keep(&["id", "factoryId", "kind", "name", "tradeName", "code", "roles", "mergedIntoId"])),
        "contacts" | "addresses" | "communications" | "tasks" | "portalGrants" => p("parties", Empty),

        "recalls" | "repairs" => p("quality", All),
        "returns" => pg(
            "quality",
            Drop(&["unitValue", "settleAmount", "accountId", "method", "costs"]),
            &[("unitValue", "finance"), ("settleAmount", "finance"), ("accountId", "finance"), ("method", "finance"), ("costs", "finance")],
        ),
        "complaints" => pg("quality", Drop(&["claimAmount"]), &[("claimAmount", "finance")]),

        "machines" => pg("machines", Drop(&["cost"]), &[("cost", "finance")]),
        "machineTickets" => pg("machines", Drop(&["laborCost", "outsideCost"]), &[("laborCost", "finance"), ("outsideCost", "finance")]),

        // المستندات المطبوعة (إذن صرف، ورقة إنتاج، فاتورة) لكل الأدوار، والمبلغ للمالية بس
        "documents" => pg("reports", All, &[("amount", "finance")]),

        "members" => p("staff", Keep(&["id", "factoryId", "email", "name", "role"])),
        "invites" => p("staff", Empty),
        "auditLog" => Policy { module: "audit", hidden: Empty, guards: &[], append_only: true },
        _ => return None,
    })
}

/// إعدادات المصنع: كل خانة تحت القسم اللي بيعدّلها (زي `need()` في الواجهة).
fn settings_module(key: &str) -> &'static str {
    match key {
        "overheadPerUnit" => "finance",
        "targetMarginPct" => "costing",
        "capacity" => "planning",
        _ => "settings",
    }
}

/// صاحب المصنع بس — حتى لو حد اتدّاله `settings: edit`.
const OWNER_SETTINGS: &[&str] = &["permissions"];

/// سجل التعديلات على السيرفر بيتقص عند الرقم ده (الأحدث الأول).
const AUDIT_KEEP: usize = 2000;

/* ── القراءة ───────────────────────────────────────────── */

fn blank_like(v: &Value) -> Value {
    match v {
        Value::String(_) => Value::String(String::new()),
        Value::Number(_) => Value::from(0),
        Value::Bool(_) => Value::Bool(false),
        Value::Array(_) => Value::Array(vec![]),
        Value::Object(_) => Value::Object(Map::new()),
        Value::Null => Value::Null,
    }
}

/// الخانة دي بتبان للمصفوفة دي في المجموعة دي؟
fn field_visible(pol: &Policy, m: &Matrix, field: &str) -> bool {
    if field == "id" || field == "factoryId" {
        return true;
    }
    if let Some((_, module)) = pol.guards.iter().find(|(f, _)| *f == field) {
        if !m.can(module, "view") {
            return false;
        }
    }
    if m.can(pol.module, "view") {
        return true;
    }
    match pol.hidden {
        Hidden::Empty => false,
        Hidden::All => true,
        Hidden::Keep(keep) => keep.contains(&field),
        Hidden::Drop(drop) => !drop.contains(&field),
    }
}

fn project(pol: &Policy, m: &Matrix, rec: &Value) -> Value {
    let Some(obj) = rec.as_object() else { return rec.clone() };
    let out: Map<String, Value> = obj
        .iter()
        .map(|(k, v)| (k.clone(), if field_visible(pol, m, k) { v.clone() } else { blank_like(v) }))
        .collect();
    Value::Object(out)
}

fn list_hidden(pol: &Policy, m: &Matrix) -> bool {
    !m.can(pol.module, "view") && matches!(pol.hidden, Hidden::Empty)
}

/// الدفتر زي ما الدور ده يقدر يشوفه.
pub fn view_for(m: &Matrix, book: &Value) -> Value {
    if m.owner {
        return book.clone();
    }
    let Some(obj) = book.as_object() else { return book.clone() };
    let mut out = Map::new();
    for (k, v) in obj {
        let shown = match (policy(k), v.as_array()) {
            (Some(pol), Some(rows)) => {
                if list_hidden(&pol, m) {
                    Value::Array(vec![])
                } else {
                    Value::Array(rows.iter().map(|r| project(&pol, m, r)).collect())
                }
            }
            _ if k == "settings" => view_settings(m, v),
            _ => v.clone(),
        };
        out.insert(k.clone(), shown);
    }
    Value::Object(out)
}

/// الإعدادات اللي فيها فلوس (المصاريف الثابتة، هامش الربح) بتتخفي عن اللي
/// مايشوفش قسمها. `permissions` بتفضل ظاهرة: الواجهة محتاجاها ترسم الصلاحيات.
fn view_settings(m: &Matrix, v: &Value) -> Value {
    let Some(obj) = v.as_object() else { return v.clone() };
    let mut out = obj.clone();
    for (k, val) in obj {
        if k != "permissions" && !m.can(settings_module(k), "view") {
            out.insert(k.clone(), blank_like(val));
        }
    }
    Value::Object(out)
}

/* ── الكتابة ───────────────────────────────────────────── */

fn id_of(v: &Value) -> Option<&str> {
    v.get("id").and_then(|x| x.as_str())
}

/// السجل القديم + الخانات اللي الدور يشوفها من السجل الجديد.
fn overlay(pol: &Policy, m: &Matrix, server: &Value, client: &Value) -> Value {
    let (Some(s), Some(c)) = (server.as_object(), client.as_object()) else { return server.clone() };
    let mut out = s.clone();
    for (k, v) in c {
        if k == "id" || k == "factoryId" {
            continue;
        }
        if field_visible(pol, m, k) {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn merge_list(pol: &Policy, m: &Matrix, server: &[Value], client: &[Value], adjusted: &mut bool) -> Vec<Value> {
    let hidden_list = list_hidden(pol, m);
    let client_by: HashMap<&str, &Value> = client.iter().filter_map(|c| id_of(c).map(|i| (i, c))).collect();
    let server_ids: HashSet<&str> = server.iter().filter_map(id_of).collect();
    let mut out = Vec::with_capacity(server.len() + 4);

    // الجديد الأول — القوائم في الواجهة بتحط الجديد فوق
    for c in client {
        let Some(id) = id_of(c) else {
            *adjusted = true;
            continue;
        };
        if server_ids.contains(id) {
            continue;
        }
        if pol.append_only || m.can(pol.module, "create") {
            out.push(c.clone());
        } else {
            *adjusted = true;
        }
    }

    for s in server {
        let Some(id) = id_of(s) else {
            out.push(s.clone());
            continue;
        };
        if hidden_list {
            // ماكانش شايفه أصلًا، فغيابه من اللي بعته مش مسح
            out.push(s.clone());
            continue;
        }
        let seen = project(pol, m, s);
        match client_by.get(id) {
            None => {
                if !pol.append_only && m.can(pol.module, "delete") {
                    // اتمسح
                } else {
                    *adjusted = true;
                    out.push(s.clone());
                }
            }
            Some(c) if **c == seen => out.push(s.clone()),
            Some(c) => {
                if !pol.append_only && m.can(pol.module, "edit") {
                    out.push(overlay(pol, m, s, c));
                } else {
                    *adjusted = true;
                    out.push(s.clone());
                }
            }
        }
    }
    out
}

fn merge_settings(m: &Matrix, server: &Value, client: &Value, adjusted: &mut bool) -> Value {
    let (Some(s), Some(c)) = (server.as_object(), client.as_object()) else {
        *adjusted = true;
        return server.clone();
    };
    let mut out = s.clone();
    // الواجهة بترجّع الخانات المخفية فاضية زي ما استلمتها — ده مش تعديل
    let shown = view_settings(m, server);
    let keys: HashSet<&String> = s.keys().chain(c.keys()).collect();
    for k in keys {
        let (sv, cv) = (s.get(k), c.get(k));
        if sv == cv || shown.get(k) == cv {
            continue;
        }
        let ok = !OWNER_SETTINGS.contains(&k.as_str()) && m.can(settings_module(k), "edit");
        if !ok {
            *adjusted = true;
            continue;
        }
        match cv {
            Some(v) => out.insert(k.clone(), v.clone()),
            None => out.remove(k),
        };
    }
    Value::Object(out)
}

/// الدفتر الجديد بعد تطبيق اللي الدور ده مسموح له بيه بس.
/// `adjusted` = فيه حاجة اترفضت، فالواجهة لازم تاخد نسخة السيرفر.
pub fn apply_write(m: &Matrix, server: &Value, client: Value) -> (Value, bool) {
    if m.owner {
        let mut next = client;
        cap_audit(&mut next);
        return (next, false);
    }
    let mut adjusted = false;
    let (Some(s), Some(c)) = (server.as_object(), client.as_object()) else { return (server.clone(), true) };
    let mut out = Map::new();
    for (k, sv) in s {
        let cv = c.get(k);
        let next = match (policy(k), sv.as_array(), cv.and_then(|v| v.as_array())) {
            (Some(pol), Some(srows), Some(crows)) => Value::Array(merge_list(&pol, m, srows, crows, &mut adjusted)),
            (Some(_), Some(_), None) => {
                adjusted = true;
                sv.clone()
            }
            _ if k == "settings" => merge_settings(m, sv, cv.unwrap_or(&Value::Null), &mut adjusted),
            _ => {
                // المصنع نفسه (`factory`) وأي خانة تانية: صاحب المصنع بس
                if cv != Some(sv) {
                    adjusted = true;
                }
                sv.clone()
            }
        };
        out.insert(k.clone(), next);
    }
    // مجموعة جديدة مش على السيرفر: مسموحة لو ليها قسم وبيقدر يضيف فيه
    for (k, cv) in c {
        if s.contains_key(k) {
            continue;
        }
        match (policy(k), cv.as_array()) {
            (Some(pol), Some(rows)) => {
                let merged = merge_list(&pol, m, &[], rows, &mut adjusted);
                out.insert(k.clone(), Value::Array(merged));
            }
            _ => adjusted = true,
        }
    }
    let mut next = Value::Object(out);
    cap_audit(&mut next);
    (next, adjusted)
}

fn cap_audit(book: &mut Value) {
    if let Some(Value::Array(rows)) = book.get_mut("auditLog") {
        rows.truncate(AUDIT_KEEP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn book() -> Value {
        json!({
            "factory": {"id": "f1", "name": "F"},
            "settings": {"industry": "apparel", "overheadPerUnit": 5, "capacity": {"workers": 10}},
            "members": [{"id": "m1", "factoryId": "f1", "email": "o@x", "name": "O", "role": "owner"}],
            "invites": [{"id": "i1", "email": "a@x", "role": "accountant"}],
            "parties": [{"id": "p1", "factoryId": "f1", "name": "عميل", "phone": "0100", "creditLimit": 5000, "roles": ["customer"], "tags": ["vip"]}],
            "orders": [{"id": "o1", "factoryId": "f1", "clientId": "p1", "quantity": 100, "piecePrice": 50, "pieceCost": 30, "notes": ""}],
            "collections": [{"id": "c1", "amount": 1000}],
            "workers": [{"id": "w1", "factoryId": "f1", "name": "عامل", "payType": "daily", "rate": 300, "phone": "011"}],
            "auditLog": [{"id": "a1", "action": "create"}],
            "products": [{"id": "pr1", "name": "قميص", "sellPrice": 120}],
        })
    }

    #[test]
    fn supervisor_reads_without_money() {
        let b = book();
        let m = Matrix::for_role("supervisor", &b);
        let v = view_for(&m, &b);
        assert_eq!(v["collections"], json!([]));
        assert_eq!(v["invites"], json!([]));
        assert_eq!(v["auditLog"], json!([]));
        assert_eq!(v["parties"][0]["name"], "عميل");
        assert_eq!(v["parties"][0]["phone"], "");
        assert_eq!(v["parties"][0]["creditLimit"], 0);
        assert_eq!(v["parties"][0]["tags"], json!([]));
        assert_eq!(v["orders"][0]["quantity"], 100);
        assert_eq!(v["orders"][0]["piecePrice"], 0);
        assert_eq!(v["orders"][0]["pieceCost"], 0);
        assert_eq!(v["workers"][0]["rate"], 300); // العمال قسمه
        assert_eq!(v["products"][0]["sellPrice"], 0);
        assert_eq!(v["products"][0]["name"], "قميص");
    }

    #[test]
    fn accountant_sees_money_but_not_staff() {
        let b = book();
        let m = Matrix::for_role("accountant", &b);
        let v = view_for(&m, &b);
        assert_eq!(v["collections"][0]["amount"], 1000);
        assert_eq!(v["orders"][0]["piecePrice"], 50);
        assert_eq!(v["invites"], json!([]));
        assert_eq!(v["members"][0]["email"], "o@x");
    }

    #[test]
    fn supervisor_edit_keeps_hidden_fields() {
        let b = book();
        let m = Matrix::for_role("supervisor", &b);
        let mut c = view_for(&m, &b);
        c["orders"][0]["quantity"] = json!(150);
        let (next, adjusted) = apply_write(&m, &b, c);
        assert!(!adjusted);
        assert_eq!(next["orders"][0]["quantity"], 150);
        assert_eq!(next["orders"][0]["piecePrice"], 50);
        assert_eq!(next["parties"][0]["phone"], "0100");
        assert_eq!(next["collections"][0]["amount"], 1000);
        assert_eq!(next["invites"][0]["email"], "a@x");
    }

    #[test]
    fn supervisor_cannot_touch_hidden_or_readonly() {
        let b = book();
        let m = Matrix::for_role("supervisor", &b);
        let mut c = view_for(&m, &b);
        c["parties"][0]["name"] = json!("اسم تاني"); // parties: مالوش تعديل
        c["collections"] = json!([{"id": "c9", "amount": 1}]); // مالية: مالوش إضافة
        c["products"] = json!([]); // مسح منتج: مالوش
        c["settings"]["overheadPerUnit"] = json!(99); // مالية
        let (next, adjusted) = apply_write(&m, &b, c);
        assert!(adjusted);
        assert_eq!(next["parties"][0]["name"], "عميل");
        assert_eq!(next["collections"], b["collections"]);
        assert_eq!(next["products"][0]["name"], "قميص");
        assert_eq!(next["settings"]["overheadPerUnit"], 5);
    }

    #[test]
    fn supervisor_appends_audit_and_deletes_own_section() {
        let b = book();
        let m = Matrix::for_role("supervisor", &b);
        let mut c = view_for(&m, &b);
        c["auditLog"] = json!([{"id": "a2", "action": "update"}]);
        c["workers"] = json!([]); // supervisor: workers بدون delete
        let (next, adjusted) = apply_write(&m, &b, c);
        assert!(adjusted);
        let ids: Vec<_> = next["auditLog"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["a2", "a1"]);
        assert_eq!(next["workers"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn owner_override_widens_supervisor() {
        let mut b = book();
        b["settings"]["permissions"] = json!({"supervisor": {"finance": ["view"], "production": ["view"]}});
        let m = Matrix::for_role("supervisor", &b);
        let v = view_for(&m, &b);
        assert_eq!(v["collections"][0]["amount"], 1000);
        assert_eq!(v["workers"][0]["rate"], json!(0)); // workers اتقفل في التعديل
        let mut c = v.clone();
        c["orders"][0]["quantity"] = json!(1);
        let (next, adjusted) = apply_write(&m, &b, c);
        assert!(adjusted);
        assert_eq!(next["orders"][0]["quantity"], 100);
    }

    #[test]
    fn supervisor_settings_hide_money() {
        let book = json!({ "settings": { "industry": "apparel", "overheadPerUnit": 5, "targetMarginPct": 30 } });
        let m = Matrix::for_role("supervisor", &book);
        let v = view_for(&m, &book);
        assert_eq!(v["settings"]["overheadPerUnit"], 0);
        assert_eq!(v["settings"]["targetMarginPct"], 0);
        assert_eq!(v["settings"]["industry"], "apparel");
        // الكتابة بالقيم المخفية مابتغيرش الأصل
        let (next, _) = apply_write(&m, &book, v);
        assert_eq!(next["settings"]["overheadPerUnit"], 5);
    }

    #[test]
    fn new_record_with_create() {
        let b = book();
        let m = Matrix::for_role("supervisor", &b);
        let mut c = view_for(&m, &b);
        c["orders"].as_array_mut().unwrap().insert(0, json!({"id": "o2", "factoryId": "f1", "quantity": 5, "piecePrice": 0, "pieceCost": 0}));
        let (next, adjusted) = apply_write(&m, &b, c);
        assert!(!adjusted);
        assert_eq!(next["orders"][0]["id"], "o2");
        assert_eq!(next["orders"][1]["piecePrice"], 50);
    }
}
