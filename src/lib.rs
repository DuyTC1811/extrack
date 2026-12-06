//! Sổ thu chi — Cloudflare Worker viết bằng Rust, HTML render bằng maud, dữ liệu ở D1.

mod endpoint;
mod auth;
mod error;
mod household;
mod pages;
mod util;

use worker::*;

const CSS: &str = include_str!("../assets/app.css");
const JS: &str = include_str!("../assets/app.js");
const LOGO: &[u8] = include_bytes!("../assets/logo.png");

/// FNV-1a của CSS + JS + logo, tính lúc biên dịch → ?v= đổi mỗi khi asset đổi, cache immutable không giữ bản cũ
pub(crate) const ASSET_V: u64 = {
    let mut h: u64 = 0xcbf29ce484222325;
    let parts = [CSS.as_bytes(), JS.as_bytes(), LOGO];
    let mut p = 0;
    while p < parts.len() {
        let b = parts[p];
        let mut i = 0;
        while i < b.len() {
            h ^= b[i] as u64;
            h = h.wrapping_mul(0x100000001b3);
            i += 1;
        }
        p += 1;
    }
    h
};

/// Bọc handler API: POST/DELETE phải qua CSRF, lỗi ApiError → problem+json
macro_rules! endpoint_handlers {
    ($($name:ident => $f:path),* $(,)?) => {$(
        async fn $name(req: Request, ctx: RouteContext<()>) -> Result<Response> {
            if req.method() != Method::Get {
                if let Err(e) = auth::check_csrf(&req) {
                    return e.into_response();
                }
            }
            error::respond($f(req, ctx).await)
        }
    )*};
}

/// Handler không dùng cookie nên không cần CSRF (OAuth redirect, Google RISC)
macro_rules! open_handlers {
    ($($name:ident => $f:path),* $(,)?) => {$(
        async fn $name(req: Request, ctx: RouteContext<()>) -> Result<Response> {
            error::respond($f(req, ctx).await)
        }
    )*};
}

endpoint_handlers! {
    // Màn Nhập
    categories_list => endpoint::list_categories,
    categories_create => endpoint::create_category,
    members_list => endpoint::list_members,
    tx_create => endpoint::create_transaction,
    // Màn Sao kê
    tx_list => endpoint::list_transactions,
    tx_delete => endpoint::delete_transaction,
    tx_update => endpoint::update_transaction,
    tx_restore => endpoint::restore_transaction,
    // Màn Báo cáo
    report_expense => endpoint::expense_report,
    // Tài khoản
    me => household::me,
    invite_create => household::create_invite,
    invite_preview => household::preview_invite,
    invite_accept => household::accept_invite,
    invite_revoke => household::revoke_invite,
    user_remove => household::remove_user,
    logout => auth::logout,
    sessions_list => auth::list_sessions,
    session_revoke => auth::revoke_session,
    sessions_revoke_others => auth::revoke_others,
}

open_handlers! {
    google_start => auth::google_start,
    google_callback => auth::google_callback,
    google_risc => auth::google_risc,
}

fn asset(body: &str, content_type: &str) -> Result<Response> {
    let mut resp = Response::ok(body)?;
    resp.headers_mut().set("Content-Type", content_type)?;
    // URL có ?v=<băm nội dung asset> nên cache lâu được
    resp.headers_mut().set("Cache-Control", "public, max-age=31536000, immutable")?;
    Ok(resp)
}

fn logo() -> Result<Response> {
    let mut resp = Response::from_bytes(LOGO.to_vec())?;
    resp.headers_mut().set("Content-Type", "image/png")?;
    resp.headers_mut().set("Cache-Control", "public, max-age=31536000, immutable")?;
    Ok(resp)
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let resp = Router::new()
        // ---------- Trang (maud SSR) ----------
        .get_async("/", pages::form)
        .get_async("/list", pages::list)
        .get_async("/report", pages::report)
        .get_async("/account", pages::account)
        .get_async("/login", pages::login)
        .get_async("/join/:token", pages::join)
        .get("/app.css", |_, _| asset(CSS, "text/css; charset=utf-8"))
        .get("/app.js", |_, _| asset(JS, "text/javascript; charset=utf-8"))
        .get("/logo.png", |_, _| logo())
        // Trình duyệt tự xin /favicon.ico khi chưa đọc thẻ <link rel=icon>; PNG ở đây vẫn hiển thị được
        .get("/favicon.ico", |_, _| logo())        // ---------- Đăng nhập Google + RISC ----------
        .get_async("/oauth2/authorization/google", google_start)
        .get_async("/login/oauth2/code/google", google_callback)
        .post_async("/security/google-risc", google_risc)
        // ---------- 1. Màn Nhập ----------
        .get_async("/api/v1/categories", categories_list)
        .post_async("/api/v1/categories", categories_create)
        .get_async("/api/v1/members", members_list)
        .post_async("/api/v1/transactions", tx_create)
        // ---------- 2. Màn Sao kê ----------
        .get_async("/api/v1/transactions", tx_list)
        .delete_async("/api/v1/transactions/:id", tx_delete)
        .patch_async("/api/v1/transactions/:id", tx_update)
        .post_async("/api/v1/transactions/:id/restore", tx_restore)
        // ---------- 3. Màn Báo cáo ----------
        .get_async("/api/v1/reports/expense-by-category", report_expense)
        // ---------- 4. Tài khoản Google ----------
        .get_async("/api/v1/me", me)
        .post_async("/api/v1/households/current/invites", invite_create)
        .get_async("/api/v1/invites/:token", invite_preview)
        .post_async("/api/v1/invites/:token/accept", invite_accept)
        .post_async("/api/v1/auth/logout", logout)
        // ---------- 5. Thu hồi & bảo mật ----------
        .get_async("/api/v1/auth/sessions", sessions_list)
        .delete_async("/api/v1/auth/sessions/:id", session_revoke)
        .post_async("/api/v1/auth/sessions/revoke-others", sessions_revoke_others)
        .delete_async("/api/v1/households/current/users/:userId", user_remove)
        .delete_async("/api/v1/households/current/invites/:id", invite_revoke)
        .run(req, env)
        .await?;
    util::with_security_headers(resp)
}

/// Dọn dẹp hằng đêm (cron trong wrangler.toml)
#[event(scheduled)]
async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    let Ok(db) = env.d1("DB") else { return };
    let sql = [
        // Phiên hết hạn hoặc đã thu hồi quá 90 ngày
        "DELETE FROM user_session
         WHERE COALESCE(revoked_at, min(expires_at, absolute_expires_at)) < datetime('now', '-90 days')",
        "DELETE FROM request_idempotency WHERE created_at < datetime('now', '-1 day')",
        // Giao dịch xoá mềm quá 30 ngày thì xoá hẳn
        "DELETE FROM transactions WHERE deleted_at < datetime('now', '-30 days')",
        "DELETE FROM oauth_login WHERE expires_at < CURRENT_TIMESTAMP",
        "DELETE FROM rate_limit WHERE expires_at < CURRENT_TIMESTAMP",
    ];
    let stmts = sql.iter().map(|q| db.prepare(*q)).collect::<Vec<_>>();
    if let Err(e) = db.batch(stmts).await {
        console_error!("cleanup: {e}");
    }
}
