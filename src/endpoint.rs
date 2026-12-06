//! API sổ: danh mục, người, giao dịch, sao kê, báo cáo — Luồng 1 đến 6.

use crate::auth::{self, Ctx};
use crate::error::{json, no_content, ApiError, ApiResult};
use crate::util::{self, n, on, os, s, Month};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use worker::{wasm_bindgen, D1Database, Request, Response, Result, RouteContext};

/// Màu cho danh mục người dùng thêm: (chip_bg, chip_fg, chart_color), xoay vòng
const PALETTE: [(&str, &str, &str); 14] = [
    ("#ffe1d0", "#8c491a", "#b2622d"), // cam đất
    ("#e1eecc", "#3d472b", "#a3b57f"), // xanh rêu
    ("#eee7db", "#474238", "#8a7f6e"), // be xám
    ("#ffc6a5", "#643312", "#d98b55"), // đào
    ("#e3ecf5", "#2f4a63", "#5b84a8"), // xanh lam bụi
    ("#f3e3ef", "#5e2f52", "#a4669a"), // tím hoa cà
    ("#fff0c2", "#6b4e00", "#a07c14"), // vàng mù tạt
    ("#dff0ec", "#22524a", "#3d8173"), // xanh ngọc
    ("#f7dcd8", "#7a2e26", "#c0584c"), // đỏ gạch
    ("#e8e4f4", "#3e3566", "#7a6db3"), // oải hương
    ("#e9efd6", "#4a5520", "#6f8236"), // ô liu
    ("#f4e6d7", "#5c3b1e", "#a67c52"), // nâu da bò
    ("#dbe9f0", "#1f4d5c", "#3f8aa3"), // xanh biển
    ("#f6dfe6", "#6b2840", "#b85b7d"), // hồng đất
];

// ---------------------------------------------------------------------
// Kiểu dữ liệu: cột SQL được alias sẵn sang camelCase nên một struct dùng cho cả D1 lẫn JSON
// ---------------------------------------------------------------------
pub const CATEGORY_COLS: &str = "id, name, kind, tag, chip_bg AS chipBg, chip_fg AS chipFg,
                                 chart_color AS chartColor, is_system AS isSystem";

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub tag: String,
    pub chip_bg: String,
    pub chip_fg: String,
    pub chart_color: String,
    #[serde(deserialize_with = "util::int_bool")]
    pub is_system: bool,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: i64,
    pub name: String,
    #[serde(deserialize_with = "util::int_bool")]
    pub is_shared: bool,
    pub user_id: Option<i64>,
}

pub const TX_COLS: &str = "id, occurred_on AS occurredOn, kind, amount, note,
    category_id AS categoryId, category_name AS categoryName, tag, chip_bg AS chipBg, chip_fg AS chipFg,
    member_id AS memberId, member_name AS memberName,
    strftime('%Y-%m-%dT%H:%M:%SZ', created_at) AS createdAt";

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TxRow {
    pub id: i64,
    pub occurred_on: String,
    pub kind: String,
    pub amount: i64,
    pub note: Option<String>,
    pub category_id: i64,
    pub category_name: String,
    pub tag: String,
    pub chip_bg: String,
    pub chip_fg: String,
    pub member_id: i64,
    pub member_name: String,
    pub created_at: String,
}

impl TxRow {
    pub fn signed(&self) -> i64 {
        if self.kind == "income" {
            self.amount
        } else {
            -self.amount
        }
    }
    pub fn json(&self) -> Value {
        json!({
            "id": self.id, "kind": self.kind, "amount": self.amount, "occurredOn": self.occurred_on,
            "category": { "id": self.category_id, "name": self.category_name, "tag": self.tag },
            "member": { "id": self.member_id, "name": self.member_name },
            "note": self.note, "createdAt": self.created_at,
        })
    }
}

// ---------------------------------------------------------------------
// Truy vấn dùng chung cho API và trang HTML
// ---------------------------------------------------------------------
pub async fn categories(db: &D1Database, hh: i64, kind: Option<&str>) -> Result<Vec<Category>> {
    db.prepare(&format!(
        "SELECT {CATEGORY_COLS} FROM category
         WHERE household_id = ?1 AND (?2 IS NULL OR kind = ?2) AND archived_at IS NULL
         ORDER BY sort_order, id"
    ))
    .bind(&[n(hh), os(kind)])?
    .all()
    .await?
    .results()
}

pub async fn members(db: &D1Database, hh: i64) -> Result<Vec<Member>> {
    db.prepare(
        "SELECT id, name, is_shared AS isShared, user_id AS userId FROM member
         WHERE household_id = ?1 AND archived_at IS NULL ORDER BY sort_order, id",
    )
    .bind(&[n(hh)])?
    .all()
    .await?
    .results()
}

/// "Vừa ghi" trên màn Nhập: 3 khoản mới nhất do chính người này ghi
pub async fn recent(db: &D1Database, hh: i64, user_id: i64) -> Result<Vec<TxRow>> {
    db.prepare(&format!(
        "SELECT {TX_COLS} FROM v_statement WHERE household_id = ?1 AND created_by = ?2 ORDER BY id DESC LIMIT 3"
    ))
        .bind(&[n(hh), n(user_id)])?
        .all()
        .await?
        .results()
}

pub async fn get_tx(db: &D1Database, hh: i64, id: i64) -> Result<Option<TxRow>> {
    db.prepare(&format!(
        "SELECT {TX_COLS} FROM v_statement WHERE household_id = ?1 AND id = ?2"
    ))
    .bind(&[n(hh), n(id)])?
    .first::<TxRow>(None)
    .await
}

// ---------------------------------------------------------------------
// Bộ lọc Sao kê + phân trang keyset (occurred_on, id)
// ---------------------------------------------------------------------
pub struct Filter {
    pub month: Option<Month>,
    pub from: String,
    pub to: String,
    pub category_id: Option<i64>,
    pub kind: Option<String>,
    pub q: Option<String>,
    pub limit: i64,
    pub cursor: Option<(String, i64)>,
}

impl Filter {
    pub fn month(m: Month) -> Self {
        Self {
            month: Some(m),
            from: m.first_day(),
            to: m.last_day(),
            category_id: None,
            kind: None,
            q: None,
            limit: 50,
            cursor: None,
        }
    }

    /// ?month=2026-07 hoặc ?from=2026-07-01&to=2026-07-31, kèm categoryId, kind, q, limit, cursor
    pub fn from_query(q: &HashMap<String, String>) -> ApiResult<Self> {
        let get = |k: &str| q.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
        let mut f = match (get("month"), get("from"), get("to")) {
            (Some(m), _, _) => Self::month(
                Month::parse(m).ok_or_else(|| ApiError::bad_query("month phải dạng YYYY-MM"))?,
            ),
            (None, Some(from), Some(to)) => {
                if util::parse_date(from).is_none() || util::parse_date(to).is_none() || from > to {
                    return Err(ApiError::bad_query(
                        "from/to phải là ngày hợp lệ và from ≤ to",
                    ));
                }
                Self {
                    month: None,
                    from: from.into(),
                    to: to.into(),
                    ..Self::month(Month::current())
                }
            }
            _ => Self::month(Month::current()),
        };
        f.category_id = match get("categoryId") {
            Some(v) => Some(
                v.parse()
                    .map_err(|_| ApiError::bad_query("categoryId không hợp lệ"))?,
            ),
            None => None,
        };
        f.kind = match get("kind") {
            Some(k @ ("expense" | "income")) => Some(k.into()),
            Some(_) => return Err(ApiError::bad_query("kind phải là expense hoặc income")),
            None => None,
        };
        f.q = get("q").map(|v| v.chars().take(100).collect());
        f.limit = match get("limit") {
            Some(v) => v
                .parse()
                .ok()
                .filter(|l| (1..=100).contains(l))
                .ok_or_else(|| ApiError::bad_query("limit từ 1 đến 100"))?,
            None => 50,
        };
        f.cursor = match get("cursor") {
            Some(c) => {
                Some(decode_cursor(c).ok_or_else(|| ApiError::bad_query("cursor không hợp lệ"))?)
            }
            None => None,
        };
        Ok(f)
    }

    /// Query string để dựng link "Xem thêm" / lọc lại, giữ nguyên bộ lọc
    pub fn query_string(&self, cursor: Option<&str>) -> String {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        match self.month {
            Some(m) => pairs.push(("month", m.to_string())),
            None => {
                pairs.push(("from", self.from.clone()));
                pairs.push(("to", self.to.clone()));
            }
        }
        if let Some(c) = self.category_id {
            pairs.push(("categoryId", c.to_string()));
        }
        if let Some(k) = &self.kind {
            pairs.push(("kind", k.clone()));
        }
        if let Some(q) = &self.q {
            pairs.push(("q", q.clone()));
        }
        if let Some(c) = cursor {
            pairs.push(("cursor", c.to_string()));
        }
        let refs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        util::form_encode(&refs)
    }

    pub fn has_filter(&self) -> bool {
        self.category_id.is_some() || self.kind.is_some() || self.q.is_some()
    }

    /// LIKE an toàn: escape \ % _; "1.250.000" → "1250000" để tìm được theo số tiền
    fn like(&self) -> Option<String> {
        let q = self.q.as_deref()?;
        let q = if q
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        {
            q.replace(['.', ','], "")
        } else {
            q.to_string()
        };
        let esc = q
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        Some(format!("%{esc}%"))
    }

    fn params(&self, hh: i64) -> Vec<wasm_bindgen::JsValue> {
        vec![
            n(hh),
            s(&self.from),
            s(&self.to),
            on(self.category_id),
            os(self.kind.as_deref()),
            os(self.like().as_deref()),
        ]
    }
}

/// Con trỏ là chuỗi đóng với FE: base64url("2026-07-16.12")
fn encode_cursor(date: &str, id: i64) -> String {
    util::b64url_encode(format!("{date}.{id}").as_bytes())
}
fn decode_cursor(c: &str) -> Option<(String, i64)> {
    let raw = String::from_utf8(util::b64url_decode(c)?).ok()?;
    let (date, id) = raw.split_once('.')?;
    util::parse_date(date)?;
    Some((date.to_string(), id.parse().ok()?))
}

const FILTER_SQL: &str = "household_id = ?1 AND occurred_on >= ?2 AND occurred_on <= ?3
  AND (?4 IS NULL OR category_id = ?4)
  AND (?5 IS NULL OR kind = ?5)
  AND (?6 IS NULL OR note LIKE ?6 ESCAPE '\\' OR category_name LIKE ?6 ESCAPE '\\'
       OR member_name LIKE ?6 ESCAPE '\\' OR CAST(amount AS TEXT) LIKE ?6 ESCAPE '\\')";

#[derive(Deserialize, Serialize, Default)]
pub struct Summary {
    pub income: i64,
    pub expense: i64,
    pub count: i64,
}

/// Một round-trip D1: trang hiện tại (LIMIT n+1 để biết còn trang sau) + tổng trên toàn bộ kết quả lọc
pub async fn statement(
    db: &D1Database,
    hh: i64,
    f: &Filter,
) -> Result<(Vec<TxRow>, Option<String>, Summary)> {
    let mut page = f.params(hh);
    let (cur_date, cur_id) = match &f.cursor {
        Some((d, i)) => (s(d), n(*i)),
        None => (wasm_bindgen::JsValue::NULL, wasm_bindgen::JsValue::NULL),
    };
    page.extend([cur_date, cur_id, n(f.limit + 1)]);
    let res = db
        .batch(vec![
            db.prepare(&format!(
                "SELECT {TX_COLS} FROM v_statement
                 WHERE {FILTER_SQL} AND (?7 IS NULL OR (occurred_on, id) < (?7, ?8))
                 ORDER BY occurred_on DESC, id DESC LIMIT ?9"
            ))
            .bind(&page)?,
            db.prepare(&format!(
                "SELECT COALESCE(SUM(CASE WHEN kind = 'income'  THEN amount END), 0) AS income,
                        COALESCE(SUM(CASE WHEN kind = 'expense' THEN amount END), 0) AS expense,
                        COUNT(*) AS count
                 FROM v_statement WHERE {FILTER_SQL}"
            ))
            .bind(&f.params(hh))?,
        ])
        .await?;
    let mut rows: Vec<TxRow> = res[0].results()?;
    let next = if rows.len() as i64 > f.limit {
        rows.truncate(f.limit as usize);
        rows.last().map(|r| encode_cursor(&r.occurred_on, r.id))
    } else {
        None
    };
    let sum = res[1]
        .results::<Summary>()?
        .into_iter()
        .next()
        .unwrap_or_default();
    Ok((rows, next, sum))
}

// ---------------------------------------------------------------------
// Báo cáo chi theo danh mục (Luồng 6): lọc theo khoảng ngày để đi được index
// ---------------------------------------------------------------------
#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CatTotal {
    pub id: i64,
    pub name: String,
    pub chart_color: String,
    pub total: i64,
    pub count: i64,
    pub avg_amount: i64,
    #[serde(default)]
    pub share_pct: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    #[serde(serialize_with = "ser_month")]
    pub month: Month,
    pub total_expense: i64,
    pub expense_count: i64,
    pub avg_per_day: i64,
    pub top_category: Option<Value>,
    pub categories: Vec<CatTotal>,
}

fn ser_month<S: serde::Serializer>(m: &Month, ser: S) -> std::result::Result<S::Ok, S::Error> {
    ser.serialize_str(&m.to_string())
}

pub async fn report(db: &D1Database, hh: i64, m: Month) -> Result<Report> {
    let mut cats: Vec<CatTotal> = db
        .prepare(
            "SELECT c.id, c.name, c.chart_color AS chartColor, SUM(t.amount) AS total, COUNT(*) AS count,
                    CAST(ROUND(AVG(t.amount)) AS INTEGER) AS avgAmount
             FROM transactions t JOIN category c ON c.id = t.category_id
             WHERE t.household_id = ?1 AND t.deleted_at IS NULL AND t.kind = 'expense'
               AND t.occurred_on >= ?2 AND t.occurred_on < ?3
             GROUP BY c.id ORDER BY total DESC",
        )
        .bind(&[n(hh), s(&m.first_day()), s(&m.next().first_day())])?
        .all()
        .await?
        .results()?;

    let total: i64 = cats.iter().map(|c| c.total).sum();
    let count: i64 = cats.iter().map(|c| c.count).sum();
    for c in &mut cats {
        c.share_pct = if total > 0 {
            (c.total as f64 * 1000.0 / total as f64).round() / 10.0
        } else {
            0.0
        };
    }
    // Chia cho số ngày đã qua nếu là tháng hiện tại, cả tháng nếu đã qua, 0 nếu là tháng tương lai
    let now = Month::current();
    let days = if m == now {
        util::today_vn()[8..].parse().unwrap_or(1)
    } else if m.key() < now.key() {
        util::days_in_month(m.y, m.m) as i64
    } else {
        0
    };
    Ok(Report {
        month: m,
        total_expense: total,
        expense_count: count,
        avg_per_day: if days > 0 { total / days } else { 0 },
        top_category: cats
            .first()
            .map(|c| json!({ "id": c.id, "name": c.name, "sharePct": c.share_pct })),
        categories: cats,
    })
}

// ---------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------
async fn body<T: serde::de::DeserializeOwned>(req: &mut Request) -> ApiResult<T> {
    let text = req.text().await?;
    serde_json::from_str(&text)
        .map_err(|_| ApiError::validation(&[("body", "Body phải là JSON đúng định dạng")]))
}

fn tx_id(ctx: &RouteContext<()>) -> i64 {
    ctx.param("id").and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn not_found() -> ApiError {
    ApiError::new(404, "TRANSACTION_NOT_FOUND", "Không tìm thấy giao dịch")
}

/// GET /api/v1/categories?kind=expense
pub async fn list_categories(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    let q = util::query(&req);
    let kind = match q.get("kind").map(String::as_str) {
        None | Some("") => None,
        Some(k @ ("expense" | "income")) => Some(k),
        Some(_) => return Err(ApiError::bad_query("kind phải là expense hoặc income")),
    };
    json(200, &categories(&db, c.hh, kind).await?)
}

/// GET /api/v1/members
pub async fn list_members(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    json(200, &members(&db, c.hh).await?)
}

#[derive(Deserialize)]
struct CategoryIn {
    kind: String,
    name: String,
}

#[derive(Deserialize)]
struct CountRow {
    c: i64,
}

/// POST /api/v1/categories — INSERT luôn, để UNIQUE (household_id, name_key) quyết định trùng tên (name_key của danh mục là mã, VD HOA_DON_NHA)
pub async fn create_category(mut req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    auth::require_owner(&c)?;
    let b: CategoryIn = body(&mut req).await?;
    let name = util::normalize_name(&b.name);
    let mut errs = Vec::new();
    if !matches!(b.kind.as_str(), "expense" | "income") {
        errs.push(("kind", "Loại phải là expense hoặc income"));
    }
    if name.is_empty() || name.chars().count() > 30 {
        errs.push(("name", "Tên danh mục từ 1 đến 30 ký tự"));
    }
    if !errs.is_empty() {
        return Err(ApiError::validation(&errs));
    }

    let code = util::name_code(&name);
    if code.is_empty() {
        return Err(ApiError::validation(&[(
            "name",
            "Tên danh mục cần có chữ hoặc số",
        )]));
    }
    let custom = db
        .prepare("SELECT COUNT(*) AS c FROM category WHERE household_id = ?1 AND is_system = 0")
        .bind(&[n(c.hh)])?
        .first::<CountRow>(None)
        .await?
        .map_or(0, |r| r.c);
    let (bg, fg, chart) = PALETTE[custom as usize % PALETTE.len()];

    let inserted = db
        .prepare(&format!(
            "INSERT INTO category (household_id, kind, name, name_key, tag, chip_bg, chip_fg, chart_color, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) RETURNING {CATEGORY_COLS}"
        ))
        .bind(&[n(c.hh), s(&b.kind), s(&name), s(&code), s(&util::initials(&name)), s(bg), s(fg), s(chart), n(100 + custom)])?
        .first::<Category>(None)
        .await;
    match inserted {
        Ok(Some(cat)) => {
            let mut resp = json(201, &cat)?;
            resp.headers_mut()
                .set("Location", &format!("/api/v1/categories/{}", cat.id))?;
            Ok(resp)
        }
        Err(e) if e.to_string().contains("UNIQUE") => {
            let existing = db
                .prepare(&format!(
                    "SELECT {CATEGORY_COLS} FROM category WHERE household_id = ?1 AND name_key = ?2"
                ))
                .bind(&[n(c.hh), s(&code)])?
                .first::<Category>(None)
                .await?;
            Err(ApiError::new(409, "CATEGORY_EXISTS", "Danh mục đã tồn tại")
                .with(json!({ "existing": existing })))
        }
        Ok(None) => Err(ApiError::internal()),
        Err(e) => Err(e.into()),
    }
}

/// Thiếu trường nào thì về giá trị rỗng → báo lỗi đúng trường đó thay vì "Body sai định dạng"
#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct TxIn {
    kind: String,
    amount: i64,
    occurred_on: String,
    category_id: i64,
    member_id: i64,
    note: Option<String>,
}

#[derive(Deserialize)]
struct IdemRow {
    transaction_id: i64,
    request_hash: String,
}

#[derive(Deserialize)]
struct IdRow {
    id: i64,
}

async fn find_idem(db: &D1Database, hh: i64, key: &str) -> Result<Option<IdemRow>> {
    db.prepare("SELECT transaction_id, request_hash FROM request_idempotency WHERE household_id = ?1 AND idem_key = ?2")
        .bind(&[n(hh), s(key)])?
        .first::<IdemRow>(None)
        .await
}

async fn created(db: &D1Database, hh: i64, id: i64) -> ApiResult<Response> {
    let body = get_tx(db, hh, id)
        .await?
        .map_or_else(|| json!({ "id": id }), |t| t.json());
    let mut resp = json(201, &body)?;
    resp.headers_mut()
        .set("Location", &format!("/api/v1/transactions/{id}"))?;
    Ok(resp)
}

async fn replay(db: &D1Database, hh: i64, prev: IdemRow, req_hash: &str) -> ApiResult<Response> {
    if prev.request_hash != req_hash {
        return Err(ApiError::new(
            422,
            "IDEMPOTENCY_KEY_REUSED",
            "Idempotency-Key đã dùng cho một yêu cầu khác",
        ));
    }
    created(db, hh, prev.transaction_id).await
}

/// POST /api/v1/transactions + Idempotency-Key — bấm hai lần cũng chỉ ghi một lần (Luồng 3)
pub async fn create_transaction(mut req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c: Ctx = auth::member(&req, &db).await?;
    let mut b: TxIn = body(&mut req).await?;
    b.note = b
        .note
        .as_deref()
        .map(util::normalize_name)
        .filter(|v| !v.is_empty());

    let mut errs = Vec::new();
    if !matches!(b.kind.as_str(), "expense" | "income") {
        errs.push(("kind", "Loại phải là expense hoặc income"));
    }
    if b.amount <= 0 {
        errs.push(("amount", "Số tiền phải lớn hơn 0"));
    } else if b.amount > 99_999_999_999 {
        errs.push(("amount", "Số tiền quá lớn"));
    }
    if b.occurred_on.is_empty() {
        errs.push(("occurredOn", "Chọn ngày phát sinh"));
    } else if util::parse_date(&b.occurred_on).is_none() {
        errs.push(("occurredOn", "Ngày không tồn tại"));
    } else if b.occurred_on > util::today_vn() {
        errs.push(("occurredOn", "Không ghi được ngày trong tương lai"));
    }
    if b.category_id <= 0 {
        errs.push(("categoryId", "Chọn danh mục"));
    }
    if b.member_id <= 0 {
        errs.push(("memberId", "Chọn người chi/thu"));
    }
    match &b.note {
        None => errs.push(("note", "Nhập ghi chú")),
        Some(v) if v.chars().count() > 200 => errs.push(("note", "Ghi chú tối đa 200 ký tự")),
        _ => {}
    }
    if !errs.is_empty() {
        return Err(ApiError::validation(&errs));
    }

    let idem = util::header(&req, "Idempotency-Key").filter(|k| !k.is_empty() && k.len() <= 64);
    let req_hash = util::sha256_hex(&serde_json::to_string(&b).unwrap_or_default());
    if let Some(key) = &idem {
        if let Some(prev) = find_idem(&db, c.hh, key).await? {
            return replay(&db, c.hh, prev, &req_hash).await;
        }
    }

    // INSERT giao dịch + ghi key trong cùng một batch (một transaction của D1)
    let mut stmts = vec![db
        .prepare(
            "INSERT INTO transactions (household_id, kind, amount, occurred_on, category_id, member_id, note, created_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING id",
        )
        .bind(&[
            n(c.hh),
            s(&b.kind),
            n(b.amount),
            s(&b.occurred_on),
            n(b.category_id),
            n(b.member_id),
            os(b.note.as_deref()),
            n(c.s.user_id),
        ])?];
    if let Some(key) = &idem {
        stmts.push(
            db.prepare(
                "INSERT INTO request_idempotency (household_id, idem_key, request_hash, transaction_id)
                 VALUES (?1, ?2, ?3, last_insert_rowid())",
            )
                .bind(&[n(c.hh), s(key), s(&req_hash)])?,
        );
    }

    match db.batch(stmts).await {
        Ok(res) => {
            let id = res[0]
                .results::<IdRow>()?
                .first()
                .map(|r| r.id)
                .ok_or_else(ApiError::internal)?;
            created(&db, c.hh, id).await
        }
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("request_idempotency") {
                // Hai request cùng key chạy song song: request kia đã ghi trước
                if let Some(key) = &idem {
                    if let Some(prev) = find_idem(&db, c.hh, key).await? {
                        return replay(&db, c.hh, prev, &req_hash).await;
                    }
                }
            }
            // Lỗi từ trigger/CHECK → 422 có field, không lộ nguyên câu lỗi SQLite
            if msg.contains("category không thuộc") {
                return Err(ApiError::validation(&[(
                    "categoryId",
                    "Danh mục không thuộc sổ này hoặc sai loại thu/chi",
                )]));
            }
            if msg.contains("member không thuộc") {
                return Err(ApiError::validation(&[(
                    "memberId",
                    "Người chi/thu không thuộc sổ này",
                )]));
            }
            if msg.contains("CHECK") || msg.contains("FOREIGN KEY") {
                return Err(ApiError::validation(&[("body", "Dữ liệu không hợp lệ")]));
            }
            Err(e.into())
        }
    }
}

/// GET /api/v1/transactions?from&to&categoryId&kind&q&limit&cursor
pub async fn list_transactions(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    let f = Filter::from_query(&util::query(&req))?;
    let (rows, next, sum) = statement(&db, c.hh, &f).await?;
    json(
        200,
        &json!({
            "summary": { "income": sum.income, "expense": sum.expense, "net": sum.income - sum.expense, "count": sum.count },
            "items": rows.iter().map(TxRow::json).collect::<Vec<_>>(),
            "nextCursor": next,
        }),
    )
}

/// DELETE /api/v1/transactions/{id} — xoá mềm; gọi lần hai nhận 404
pub async fn delete_transaction(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    let rows = db
        .prepare(
            "UPDATE transactions SET deleted_at = CURRENT_TIMESTAMP, deleted_by = ?3
             WHERE id = ?1 AND household_id = ?2 AND deleted_at IS NULL RETURNING id",
        )
        .bind(&[n(tx_id(&ctx)), n(c.hh), n(c.s.user_id)])?
        .all()
        .await?
        .results::<IdRow>()?;
    if rows.is_empty() {
        return Err(not_found());
    }
    no_content()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxCategoryIn {
    category_id: i64,
}

/// PATCH /api/v1/transactions/{id} {categoryId} — đổi danh mục; danh mục phải cùng hộ, cùng loại thu/chi
pub async fn update_transaction(mut req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    let id = tx_id(&ctx);
    let b: TxCategoryIn = body(&mut req).await?;
    let rows = db
        .prepare(
            "UPDATE transactions SET category_id = ?3
             WHERE id = ?1 AND household_id = ?2 AND deleted_at IS NULL
               AND EXISTS (SELECT 1 FROM category c
                           WHERE c.id = ?3 AND c.household_id = ?2
                             AND c.kind = transactions.kind AND c.archived_at IS NULL)
             RETURNING id",
        )
        .bind(&[n(id), n(c.hh), n(b.category_id)])?
        .all()
        .await?
        .results::<IdRow>()?;
    let tx = get_tx(&db, c.hh, id).await?.ok_or_else(not_found)?;
    if rows.is_empty() {
        return Err(ApiError::validation(&[("categoryId", "Danh mục không hợp lệ")]));
    }
    json(200, &tx.json())
}

/// POST /api/v1/transactions/{id}/restore — Hoàn tác
pub async fn restore_transaction(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    let id = tx_id(&ctx);
    let rows = db
        .prepare(
            "UPDATE transactions SET deleted_at = NULL, deleted_by = NULL
             WHERE id = ?1 AND household_id = ?2 AND deleted_at IS NOT NULL RETURNING id",
        )
        .bind(&[n(id), n(c.hh)])?
        .all()
        .await?
        .results::<IdRow>()?;
    if rows.is_empty() {
        return Err(not_found());
    }
    let tx = get_tx(&db, c.hh, id).await?.ok_or_else(not_found)?;
    json(200, &tx.json())
}

/// GET /api/v1/reports/expense-by-category?month=2026-07
pub async fn expense_report(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    let q = util::query(&req);
    let m = match q.get("month") {
        Some(v) => Month::parse(v).ok_or_else(|| ApiError::bad_query("month phải dạng YYYY-MM"))?,
        None => Month::current(),
    };
    json(200, &report(&db, c.hh, m).await?)
}
