//! Sổ, thành viên, link mời — Luồng 8 và phần gỡ người / thu hồi link của Luồng 10.

use crate::auth::{self, Ctx};
use crate::error::{json, no_content, ApiError, ApiResult};
use crate::util::{self, n, s};
use serde::{Deserialize, Serialize};
use serde_json::json;
use worker::{D1Database, Request, Response, Result, RouteContext};

/// 8 danh mục có sẵn cho sổ mới: kind, name, name_key (mã), tag, chip_bg, chip_fg, chart_color, sort_order
const DEFAULT_CATEGORIES: &str = "
  ('expense', 'Ăn uống',       'AN_UONG',       'AU', '#ffe1d0', '#8c491a', '#c67139', 1),
  ('expense', 'Hoá đơn nhà',   'HOA_DON_NHA',   'HĐ', '#eee7db', '#474238', '#3d472b', 2),
  ('expense', 'Con cái',       'CON_CAI',       'CC', '#ffc6a5', '#643312', '#8c491a', 3),
  ('expense', 'Đi lại',        'DI_LAI',        'ĐL', '#e1eecc', '#3d472b', '#7d9450', 4),
  ('expense', 'Giải trí',      'GIAI_TRI',      'GT', '#ffe1d0', '#8c491a', '#e0a370', 5),
  ('expense', 'Sức khoẻ',      'SUC_KHOE',      'SK', '#ccdbb2', '#272e1b', '#5d5448', 6),
  ('income',  'Lương',         'LUONG',         'LG', '#e1eecc', '#3d472b', '#3d472b', 7),
  ('income',  'Thu khác',      'THU_KHAC',      'TK', '#ccdbb2', '#272e1b', '#7d9450', 8)";

#[derive(Deserialize)]
struct HouseholdIdRow {
    household_id: i64,
}

/// Lần đầu đăng nhập: sổ riêng + owner + member của mình + "Cả hai" + 8 danh mục.
/// D1 không có BEGIN/COMMIT qua binding; batch() chạy cả khối trong một transaction.
pub async fn create_household(db: &D1Database, user_id: i64, given: &str) -> ApiResult<i64> {
    let name = util::normalize_name(given);
    let hh = "(SELECT MAX(household_id) FROM household_user WHERE user_id = ?1 AND role = 'owner')";
    let res = db
        .batch(vec![
            db.prepare("INSERT INTO household (name) VALUES (?1)")
                .bind(&[s(&format!("Sổ của {name}"))])?,
            db.prepare("INSERT INTO household_user (household_id, user_id, role) VALUES (last_insert_rowid(), ?1, 'owner')")
                .bind(&[n(user_id)])?,
            db.prepare(&format!(
                "INSERT INTO member (household_id, user_id, name, name_key, sort_order) VALUES ({hh}, ?1, ?2, ?3, 1)"
            ))
                .bind(&[n(user_id), s(&name), s(&util::name_key(&name))])?,
            db.prepare(&format!(
                "INSERT INTO member (household_id, name, name_key, is_shared, sort_order) VALUES ({hh}, 'Cả hai', 'cả hai', 1, 99)"
            ))
                .bind(&[n(user_id)])?,
            db.prepare(&format!(
                "INSERT INTO category (household_id, kind, name, name_key (mã), tag, chip_bg, chip_fg, chart_color, is_system, sort_order)
                 SELECT {hh}, column1, column2, column3, column4, column5, column6, column7, 1, column8
                 FROM (VALUES {DEFAULT_CATEGORIES})"
            ))
                .bind(&[n(user_id)])?,
            db.prepare(&format!("SELECT {hh} AS household_id")).bind(&[n(user_id)])?,
        ])
        .await?;
    res[5].results::<HouseholdIdRow>()?.first().map(|r| r.household_id).ok_or_else(ApiError::internal)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HouseholdView {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub member_id: Option<i64>,
}

/// GET /api/v1/me
pub async fn me(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let se = auth::session(&req, &db).await?;
    let households: Vec<HouseholdView> = db
        .prepare(
            "SELECT h.id, h.name, hu.role, m.id AS memberId
             FROM household_user hu
             JOIN household h ON h.id = hu.household_id
             LEFT JOIN member m ON m.household_id = hu.household_id AND m.user_id = hu.user_id
             WHERE hu.user_id = ?1 ORDER BY hu.joined_at",
        )
        .bind(&[n(se.user_id)])?
        .all()
        .await?
        .results()?;
    json(
        200,
        &json!({
            "user": { "id": se.user_id, "name": se.name, "email": se.email, "avatarUrl": se.avatar_url },
            "currentHouseholdId": se.household_id,
            "households": households,
        }),
    )
}

// ---------------------------------------------------------------------
// Link mời
// ---------------------------------------------------------------------
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatedInvite {
    id: i64,
    expires_at: String,
}

/// POST /api/v1/households/current/invites
pub async fn create_invite(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    auth::require_owner(&c)?;
    util::rate_limit(&db, "invite", &util::client_ip(&req), 10, 60).await?;

    let token = util::random_token(32);
    let row = db
        .prepare(
            "INSERT INTO household_invite (household_id, token_hash, created_by, expires_at)
             VALUES (?1, ?2, ?3, datetime('now', '+7 days'))
             RETURNING id, strftime('%Y-%m-%dT%H:%M:%SZ', expires_at) AS expiresAt",
        )
        .bind(&[n(c.hh), s(&util::sha256_hex(&token)), n(c.s.user_id)])?
        .first::<CreatedInvite>(None)
        .await?
        .ok_or_else(ApiError::internal)?;
    let origin = req.url()?.origin().ascii_serialization();
    json(201, &json!({ "id": row.id, "url": format!("{origin}/join/{token}"), "expiresAt": row.expires_at }))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvitePreview {
    pub household_name: String,
    pub invited_by: String,
    pub expires_at: String,
    #[serde(skip_serializing)]
    pub status: String,
    #[serde(skip_serializing)]
    pub accepted_by: Option<i64>,
}

pub async fn invite_preview(db: &D1Database, token: &str) -> Result<Option<InvitePreview>> {
    db.prepare(
        "SELECT h.name AS householdName, u.display_name AS invitedBy,
                strftime('%Y-%m-%dT%H:%M:%SZ', i.expires_at) AS expiresAt, i.accepted_by AS acceptedBy,
                CASE WHEN i.accepted_at IS NOT NULL THEN 'used'
                     WHEN i.revoked_at IS NOT NULL OR i.expires_at <= CURRENT_TIMESTAMP THEN 'expired'
                     ELSE 'ok' END AS status
         FROM household_invite i
         JOIN household h ON h.id = i.household_id
         JOIN app_user u ON u.id = i.created_by
         WHERE i.token_hash = ?1",
    )
        .bind(&[s(&util::sha256_hex(token))])?
        .first::<InvitePreview>(None)
        .await
}

fn invite_error(status: &str) -> ApiError {
    match status {
        "used" => ApiError::new(409, "INVITE_ALREADY_USED", "Link mời đã có người nhận"),
        "expired" => ApiError::new(410, "INVITE_EXPIRED", "Link mời đã hết hạn"),
        _ => ApiError::new(404, "INVITE_NOT_FOUND", "Không tìm thấy lời mời"),
    }
}

/// GET /api/v1/invites/{token} — xem trước, không cần đăng nhập
pub async fn preview_invite(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    util::rate_limit(&db, "invite", &util::client_ip(&req), 10, 60).await?;
    let token = ctx.param("token").cloned().unwrap_or_default();
    match invite_preview(&db, &token).await? {
        Some(p) if p.status == "ok" => json(200, &p),
        Some(p) => Err(invite_error(&p.status)),
        None => Err(invite_error("")),
    }
}

#[derive(Deserialize)]
struct AcceptedRow {
    household_id: i64,
}

/// POST /api/v1/invites/{token}/accept
/// Mọi câu sau câu đầu đều có điều kiện "accepted_by = tôi" → link hết hạn thì cả khối không làm gì.
pub async fn accept_invite(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    util::rate_limit(&db, "invite", &util::client_ip(&req), 10, 60).await?;
    let se = auth::session(&req, &db).await?;
    let token = ctx.param("token").cloned().unwrap_or_default();
    let name = util::normalize_name(&se.given);
    let p =
        [s(&util::sha256_hex(&token)), n(se.user_id), s(&util::name_key(&name)), s(&name), s(&se.id_hash)];
    // D1 bắt bind đúng số tham số mà câu SQL dùng (chỉ số lớn nhất) → mỗi câu nhận một lát của p
    let mine = "(SELECT household_id FROM household_invite WHERE token_hash = ?1 AND accepted_by = ?2)";

    let res = db
        .batch(vec![
            db.prepare(
                "UPDATE household_invite SET accepted_by = ?2, accepted_at = CURRENT_TIMESTAMP
                 WHERE token_hash = ?1 AND accepted_at IS NULL AND revoked_at IS NULL
                   AND expires_at > CURRENT_TIMESTAMP
                   AND NOT EXISTS (SELECT 1 FROM household_user hu
                                   WHERE hu.household_id = household_invite.household_id AND hu.user_id = ?2)
                 RETURNING household_id",
            )
                .bind(&p[..2])?,
            db.prepare(&format!(
                "INSERT OR IGNORE INTO household_user (household_id, user_id, role)
                 SELECT {mine}, ?2, 'member' WHERE {mine} IS NOT NULL"
            ))
                .bind(&p[..2])?,
            // Đã có member "Hà" chưa gắn tài khoản → gắn vào, giao dịch cũ của "Hà" vẫn đúng người
            db.prepare(&format!(
                "UPDATE member SET user_id = ?2
                 WHERE id = (SELECT id FROM member
                             WHERE household_id = {mine} AND name_key = ?3 AND user_id IS NULL AND is_shared = 0)
                   AND NOT EXISTS (SELECT 1 FROM member WHERE household_id = {mine} AND user_id = ?2)"
            ))
                .bind(&p[..3])?,
            db.prepare(&format!(
                "INSERT INTO member (household_id, user_id, name, name_key, sort_order)
                 SELECT {mine}, ?2, ?4, ?3, 50
                 WHERE {mine} IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM member WHERE household_id = {mine} AND (user_id = ?2 OR name_key = ?3))"
            ))
                .bind(&p[..4])?,
            db.prepare(&format!(
                "UPDATE user_session SET household_id = {mine} WHERE id_hash = ?5 AND {mine} IS NOT NULL"
            ))
                .bind(&p)?,
        ])
        .await?;

    if let Some(row) = res[0].results::<AcceptedRow>()?.first() {
        return json(200, &json!({ "householdId": row.household_id }));
    }
    match invite_preview(&db, &token).await? {
        Some(p) if p.accepted_by == Some(se.user_id) => json(200, &json!({ "alreadyMember": true })),
        Some(p) => Err(invite_error(&p.status)),
        None => Err(invite_error("")),
    }
}

#[derive(Deserialize)]
struct IdRow {
    #[allow(dead_code)]
    id: i64,
}

/// DELETE /api/v1/households/current/invites/{id}
pub async fn revoke_invite(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    auth::require_owner(&c)?;
    let id: i64 = ctx.param("id").and_then(|v| v.parse().ok()).unwrap_or(0);
    let rows = db
        .prepare(
            "UPDATE household_invite SET revoked_at = CURRENT_TIMESTAMP
             WHERE id = ?1 AND household_id = ?2 AND accepted_at IS NULL AND revoked_at IS NULL RETURNING id",
        )
        .bind(&[n(id), n(c.hh)])?
        .all()
        .await?
        .results::<IdRow>()?;
    if rows.is_empty() {
        return Err(ApiError::new(404, "INVITE_NOT_FOUND", "Không tìm thấy link mời đang chờ"));
    }
    no_content()
}

#[derive(Deserialize)]
struct RoleRow {
    role: String,
}

/// DELETE /api/v1/households/current/users/{userId}
/// Quyền vào sổ, phiên đang mở và link mời người đó tạo bị cắt trong cùng một batch.
pub async fn remove_user(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let c = auth::member(&req, &db).await?;
    auth::require_owner(&c)?;
    let target: i64 = ctx.param("userId").and_then(|v| v.parse().ok()).unwrap_or(0);

    let role = db
        .prepare("SELECT role FROM household_user WHERE household_id = ?1 AND user_id = ?2")
        .bind(&[n(c.hh), n(target)])?
        .first::<RoleRow>(None)
        .await?
        .ok_or_else(|| ApiError::new(404, "USER_NOT_FOUND", "Người này không có trong sổ"))?;
    if role.role == "owner" {
        return Err(ApiError::new(403, "CANNOT_REMOVE_OWNER", "Không gỡ được chủ sổ"));
    }

    let p = [n(c.hh), n(target)];
    db.batch(vec![
        db.prepare("DELETE FROM household_user WHERE household_id = ?1 AND user_id = ?2 AND role <> 'owner'")
            .bind(&p)?,
        db.prepare(
            "UPDATE user_session SET revoked_at = CURRENT_TIMESTAMP, revoked_reason = 'member_removed'
             WHERE user_id = ?2 AND household_id = ?1 AND revoked_at IS NULL",
        )
            .bind(&p)?,
        db.prepare(
            "UPDATE household_invite SET revoked_at = CURRENT_TIMESTAMP
             WHERE household_id = ?1 AND created_by = ?2 AND accepted_at IS NULL AND revoked_at IS NULL",
        )
            .bind(&p)?,
        // Giao dịch cũ vẫn còn; member "Hà" chỉ bỏ liên kết tài khoản
        db.prepare("UPDATE member SET user_id = NULL WHERE household_id = ?1 AND user_id = ?2").bind(&p)?,
        auth::security_event(
            &db,
            Some(c.s.user_id),
            Some(c.hh),
            "member_removed",
            Some(&target.to_string()),
            &util::client_ip(&req),
        )?,
    ])
        .await?;
    no_content()
}

// ---------------------------------------------------------------------
// Dữ liệu cho bảng Tài khoản
// ---------------------------------------------------------------------
#[derive(Deserialize)]
pub struct HouseholdUser {
    pub user_id: i64,
    pub name: String,
    pub role: String,
}

#[derive(Deserialize)]
pub struct ActiveInvite {
    pub id: i64,
    pub expires_on: String,
}

#[derive(Deserialize)]
struct NameRow {
    name: String,
}

pub async fn household_name(db: &D1Database, hh: i64) -> Result<String> {
    Ok(db
        .prepare("SELECT name FROM household WHERE id = ?1")
        .bind(&[n(hh)])?
        .first::<NameRow>(None)
        .await?
        .map(|r| r.name)
        .unwrap_or_default())
}

pub async fn users_of(db: &D1Database, hh: i64) -> Result<Vec<HouseholdUser>> {
    db.prepare(
        "SELECT hu.user_id, u.display_name AS name, hu.role
         FROM household_user hu JOIN app_user u ON u.id = hu.user_id
         WHERE hu.household_id = ?1 ORDER BY hu.role DESC, hu.joined_at",
    )
        .bind(&[n(hh)])?
        .all()
        .await?
        .results()
}

pub async fn active_invites(db: &D1Database, c: &Ctx) -> Result<Vec<ActiveInvite>> {
    db.prepare(
        "SELECT id, strftime('%d/%m', expires_at, '+7 hours') AS expires_on
         FROM household_invite
         WHERE household_id = ?1 AND accepted_at IS NULL AND revoked_at IS NULL AND expires_at > CURRENT_TIMESTAMP
         ORDER BY id DESC",
    )
        .bind(&[n(c.hh)])?
        .all()
        .await?
        .results()
}
