//! Phiên, CSRF, đăng nhập Google (BFF), thu hồi phiên, Google RISC — Luồng 7, 9, 10, 11.

use crate::error::{json, no_content, ApiError, ApiResult};
use crate::household;
use crate::util::{self, n, on, os, s};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::{console_error, console_warn, D1Database, D1PreparedStatement, Error, Fetch, Headers, Method, Request, RequestInit, Response, Result, RouteContext, Url};

pub const SID: &str = "__Host-SID";
pub const XSRF: &str = "XSRF-TOKEN";
const OAUTH: &str = "__Host-OAUTH";
const SESSION_DAYS: i64 = 30;
const ABSOLUTE_DAYS: i64 = 90;

#[derive(Deserialize, Clone)]
pub struct Session {
    pub id_hash: String,
    pub user_id: i64,
    pub household_id: Option<i64>,
    pub role: Option<String>,
    pub member_id: Option<i64>,
    pub name: String,
    pub given: String,
    pub email: String,
    pub avatar_url: Option<String>,
    stale: i64,
}

/// Phiên hợp lệ + chắc chắn còn là thành viên của sổ đang dùng
pub struct Ctx {
    pub s: Session,
    pub hh: i64,
}

impl Ctx {
    pub fn is_owner(&self) -> bool {
        self.s.role.as_deref() == Some("owner")
    }
}

// ---------------------------------------------------------------------
// Luồng 9: mỗi request kiểm tra phiên rồi kiểm tra quyền vào sổ
// ---------------------------------------------------------------------
const SESSION_SQL: &str = "
SELECT s.id_hash, s.user_id, s.household_id, hu.role,
       (SELECT m.id FROM member m WHERE m.household_id = s.household_id AND m.user_id = s.user_id) AS member_id,
       u.display_name AS name, COALESCE(u.given_name, u.display_name) AS given, u.email, u.avatar_url,
       (s.last_seen_at < datetime('now', '-5 minutes')) AS stale
FROM user_session s
JOIN app_user u ON u.id = s.user_id
LEFT JOIN household_user hu ON hu.household_id = s.household_id AND hu.user_id = s.user_id
WHERE s.id_hash = ?1
  AND s.revoked_at IS NULL
  AND u.disabled_at IS NULL
  AND s.expires_at > CURRENT_TIMESTAMP
  AND s.absolute_expires_at > CURRENT_TIMESTAMP";

pub async fn session(req: &Request, db: &D1Database) -> ApiResult<Session> {
    let sid = util::cookie(req, SID).ok_or_else(ApiError::unauth)?;
    let se = db
        .prepare(SESSION_SQL)
        .bind(&[s(&util::sha256_hex(&sid))])?
        .first::<Session>(None)
        .await?
        .ok_or_else(ApiError::unauth)?;
    if se.stale == 1 {
        // Trượt hạn 30 ngày nhưng không vượt hạn cứng; tối đa 5 phút ghi một lần
        db.prepare(
            "UPDATE user_session
             SET last_seen_at = CURRENT_TIMESTAMP, last_ip = ?2,
                 expires_at = min(datetime('now', '+30 days'), absolute_expires_at)
             WHERE id_hash = ?1",
        )
            .bind(&[s(&se.id_hash), s(&util::client_ip(req))])?
            .run()
            .await?;
    }
    Ok(se)
}

pub async fn member(req: &Request, db: &D1Database) -> ApiResult<Ctx> {
    let se = session(req, db).await?;
    match (se.household_id, se.role.is_some()) {
        (Some(hh), true) => Ok(Ctx { s: se, hh }),
        _ => Err(ApiError::new(403, "NOT_A_MEMBER", "Bạn không còn trong sổ này")),
    }
}

pub fn require_owner(c: &Ctx) -> ApiResult<()> {
    if c.is_owner() {
        Ok(())
    } else {
        Err(ApiError::new(403, "OWNER_ONLY", "Chỉ chủ sổ mới làm được việc này"))
    }
}

/// Dùng cho trang HTML: chưa đăng nhập → về /login, nhớ trang đang mở để quay lại
pub async fn page_ctx(req: &Request, db: &D1Database) -> Result<std::result::Result<Ctx, Response>> {
    match member(req, db).await {
        Ok(c) => Ok(Ok(c)),
        Err(e) if e.status == 401 => {
            let url = req.url()?;
            let here = match url.query() {
                Some(q) => format!("{}?{q}", url.path()),
                None => url.path().to_string(),
            };
            let to = format!("/login?returnTo={}", util::url_encode(&here));
            Ok(Err(util::redirect(&to, &[])?))
        }
        Err(e) if e.status == 403 => {
            Ok(Err(Response::from_html(crate::pages::not_member_view().into_string())?.with_status(403)))
        }
        Err(e) => Err(Error::RustError(e.title)),
    }
}

/// Double-submit: header X-XSRF-TOKEN phải bằng cookie XSRF-TOKEN.
/// Trang khác không tự gắn được header riêng nếu không qua CORS preflight.
pub fn check_csrf(req: &Request) -> ApiResult<()> {
    match (util::header(req, "X-XSRF-TOKEN"), util::cookie(req, XSRF)) {
        (Some(h), Some(c)) if !h.is_empty() && h == c => Ok(()),
        _ => Err(ApiError::new(403, "CSRF_INVALID", "Thiếu hoặc sai X-XSRF-TOKEN")),
    }
}

pub fn security_event(
    db: &D1Database,
    user: Option<i64>,
    hh: Option<i64>,
    kind: &str,
    detail: Option<&str>,
    ip: &str,
) -> Result<D1PreparedStatement> {
    db.prepare(
        "INSERT INTO security_event (user_id, household_id, event_type, detail, ip)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
        .bind(&[on(user), on(hh), s(kind), os(detail), s(ip)])
}

// ---------------------------------------------------------------------
// Luồng 7: đăng nhập Google — Authorization Code + PKCE, token không tới trình duyệt
// ---------------------------------------------------------------------
fn redirect_uri(req: &Request) -> Result<String> {
    Ok(format!("{}/login/oauth2/code/google", req.url()?.origin().ascii_serialization()))
}

/// GET /oauth2/authorization/google?returnTo=/
pub async fn google_start(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    util::rate_limit(&db, "login", &util::client_ip(&req), 20, 3600).await?;
    let return_to = util::safe_return_to(util::query(&req).get("returnTo"));
    let (state, nonce, verifier) = (util::random_token(32), util::random_token(32), util::random_token(48));

    db.prepare(
        "INSERT INTO oauth_login (state_hash, nonce, code_verifier, return_to, expires_at)
         VALUES (?1, ?2, ?3, ?4, datetime('now', '+10 minutes'))",
    )
        .bind(&[s(&util::sha256_hex(&state)), s(&nonce), s(&verifier), s(&return_to)])?
        .run()
        .await?;

    let client_id = ctx.env.var("GOOGLE_CLIENT_ID")?.to_string();
    if ctx.env.secret("GOOGLE_CLIENT_SECRET").map(|v| v.to_string().ends_with(".apps.googleusercontent.com")).unwrap_or(true) {
        console_warn!("GOOGLE_CLIENT_SECRET is missing or is a Client ID - copy the Client secret (GOCSPX-...) from Google Cloud Console into .dev.vars");
    }
    if !client_id.ends_with(".apps.googleusercontent.com") || client_id.starts_with("GOCSPX-") {
        console_warn!("GOOGLE_CLIENT_ID looks wrong: expected <number>-<id>.apps.googleusercontent.com without GOCSPX- prefix");
    }
    let redirect = redirect_uri(&req)?;
    let challenge = util::sha256_b64url(&verifier);
    let url = Url::parse_with_params(
        "https://accounts.google.com/o/oauth2/v2/auth",
        &[
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("scope", "openid email profile"),
            ("state", state.as_str()),
            ("nonce", nonce.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ],
    )
        .map_err(|_| ApiError::internal())?;

    Ok(util::redirect(url.as_str(), &[util::set_cookie(OAUTH, &state, 600, true)])?)
}

#[derive(Deserialize)]
struct LoginRow {
    nonce: String,
    code_verifier: String,
    return_to: String,
}

#[derive(Deserialize)]
struct TokenResp {
    id_token: Option<String>,
}

#[derive(Deserialize)]
struct IdClaims {
    iss: String,
    aud: String,
    exp: i64,
    nonce: Option<String>,
    sub: String,
    email: String,
    #[serde(default)]
    email_verified: bool,
    name: Option<String>,
    given_name: Option<String>,
    picture: Option<String>,
}

#[derive(Deserialize)]
struct UserRow {
    id: i64,
    disabled: i64,
}

#[derive(Deserialize)]
struct UserIdRow {
    user_id: i64,
}

#[derive(Deserialize)]
struct HouseholdIdRow {
    household_id: i64,
}

/// id_token nhận thẳng từ token endpoint của Google qua TLS (server ↔ server) nên theo
/// OIDC Core 3.1.3.7 được dựa vào TLS thay cho kiểm chữ ký; vẫn kiểm iss, aud, exp, nonce.
fn decode_id_token(jwt: &str, client_id: &str, nonce: &str) -> Option<IdClaims> {
    let payload = util::b64url_decode(jwt.split('.').nth(1)?)?;
    let c: IdClaims = serde_json::from_slice(&payload).ok()?;
    let iss_ok = c.iss == "https://accounts.google.com" || c.iss == "accounts.google.com";
    (iss_ok && c.aud == client_id && c.exp > util::now_secs() && c.nonce.as_deref() == Some(nonce))
        .then_some(c)
}

/// GET /login/oauth2/code/google?code&state — Google gọi về
pub async fn google_callback(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let q = util::query(&req);
    let fail = |code: &str| -> ApiResult<Response> {
        Ok(util::redirect(&format!("/login?error={code}"), &[util::set_cookie(OAUTH, "", 0, true)])?)
    };
    if q.contains_key("error") {
        return fail("access_denied");
    }
    let (Some(code), Some(state)) = (q.get("code"), q.get("state")) else {
        return fail("state_mismatch");
    };
    if util::cookie(&req, OAUTH).as_deref() != Some(state.as_str()) {
        return fail("state_mismatch");
    }

    let db = ctx.env.d1("DB")?;
    let Some(login) = db
        .prepare(
            "DELETE FROM oauth_login WHERE state_hash = ?1 AND expires_at > CURRENT_TIMESTAMP
             RETURNING nonce, code_verifier, return_to",
        )
        .bind(&[s(&util::sha256_hex(state))])?
        .first::<LoginRow>(None)
        .await?
    else {
        return fail("state_mismatch");
    };

    // Đổi code lấy id_token (access_token không dùng, không lưu)
    let client_id = ctx.env.var("GOOGLE_CLIENT_ID")?.to_string();
    let secret = ctx.env.secret("GOOGLE_CLIENT_SECRET")?.to_string();
    let redirect = redirect_uri(&req)?;
    let body = util::form_encode(&[
        ("code", code.as_str()),
        ("client_id", client_id.as_str()),
        ("client_secret", secret.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
        ("code_verifier", login.code_verifier.as_str()),
    ]);
    let headers = Headers::new();
    headers.set("Content-Type", "application/x-www-form-urlencoded")?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_headers(headers).with_body(Some(JsValue::from_str(&body)));
    let mut resp =
        Fetch::Request(Request::new_with_init("https://oauth2.googleapis.com/token", &init)?).send().await?;
    let status = resp.status_code();
    let raw = resp.text().await.unwrap_or_default();
    if status != 200 {
        // Google trả {"error":"invalid_client"|"redirect_uri_mismatch"|...}: ghi log để dễ dò
        let err = serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        console_error!("google token exchange failed: status={status} error={err} redirect_uri={redirect}");
        return fail("token_exchange");
    }
    let token: TokenResp = serde_json::from_str(&raw).unwrap_or(TokenResp { id_token: None });
    let Some(id_token) = token.id_token else { return fail("token_exchange") };
    let Some(claims) = decode_id_token(&id_token, &client_id, &login.nonce) else {
        return fail("invalid_token");
    };
    if !claims.email_verified {
        return fail("email_not_verified");
    }

    let given = claims
        .given_name
        .clone()
        .or_else(|| claims.name.clone())
        .unwrap_or_else(|| claims.email.split('@').next().unwrap_or("Tôi").to_string());
    let display = claims.name.clone().unwrap_or_else(|| given.clone());
    let profile = [s(&claims.sub), s(&claims.email), s(&display), s(&given), os(claims.picture.as_deref())];

    // Tìm theo sub; có thì cập nhật hồ sơ, chưa có thì tạo tài khoản
    let existing = db
        .prepare(
            "UPDATE app_user
             SET email = ?2, display_name = ?3, given_name = ?4, avatar_url = ?5, last_login_at = CURRENT_TIMESTAMP
             WHERE id = (SELECT user_id FROM user_identity WHERE provider = 'google' AND provider_subject = ?1)
             RETURNING id, disabled_at IS NOT NULL AS disabled",
        )
        .bind(&profile)?
        .first::<UserRow>(None)
        .await?;
    let user_id = match existing {
        Some(u) if u.disabled == 1 => return fail("account_disabled"),
        Some(u) => u.id,
        None => {
            let res = db
                .batch(vec![
                    db.prepare(
                        "INSERT INTO app_user (email, display_name, given_name, avatar_url, last_login_at)
                         VALUES (?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)",
                    )
                        .bind(&profile)?,
                    db.prepare(
                        "INSERT INTO user_identity (user_id, provider, provider_subject)
                         VALUES (last_insert_rowid(), 'google', ?1) RETURNING user_id",
                    )
                        .bind(&[s(&claims.sub)])?,
                ])
                .await?;
            res[1].results::<UserIdRow>()?.first().map(|r| r.user_id).ok_or_else(ApiError::internal)?
        }
    };

    // Luồng 8: chưa thuộc sổ nào và không đến từ link mời → tạo sổ riêng, làm owner
    let joining = login.return_to.starts_with("/join/");
    let mut hh = db
        .prepare("SELECT household_id FROM household_user WHERE user_id = ?1 ORDER BY joined_at DESC LIMIT 1")
        .bind(&[n(user_id)])?
        .first::<HouseholdIdRow>(None)
        .await?
        .map(|r| r.household_id);
    if hh.is_none() && !joining {
        hh = Some(household::create_household(&db, user_id, &given).await?);
    }

    // Luôn cấp SID mới (chống session fixation); phiên cũ trên trình duyệt này bị thu hồi
    let sid = util::random_token(32);
    let xsrf = util::random_token(24);
    let ip = util::client_ip(&req);
    let device = util::device_label(&util::header(&req, "User-Agent").unwrap_or_default());
    let mut stmts = Vec::new();
    if let Some(old) = util::cookie(&req, SID) {
        stmts.push(
            db.prepare(
                "UPDATE user_session SET revoked_at = CURRENT_TIMESTAMP, revoked_reason = 'rotated'
                 WHERE id_hash = ?1 AND revoked_at IS NULL",
            )
                .bind(&[s(&util::sha256_hex(&old))])?,
        );
    }
    stmts.push(
        db.prepare(
            "INSERT INTO user_session (id_hash, public_id, user_id, household_id, device_label, last_ip,
                                       expires_at, absolute_expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now', '+30 days'), datetime('now', '+90 days'))",
        )
            .bind(&[
                s(&util::sha256_hex(&sid)),
                s(&format!("s_{}", util::random_token(12))),
                n(user_id),
                on(hh),
                s(&device),
                s(&ip),
            ])?,
    );
    stmts.push(security_event(&db, Some(user_id), hh, "login", Some(&device), &ip)?);
    db.batch(stmts).await?;

    Ok(util::redirect(
        &login.return_to,
        &[
            util::set_cookie(SID, &sid, SESSION_DAYS * 86_400, true),
            util::set_cookie(XSRF, &xsrf, ABSOLUTE_DAYS * 86_400, false),
            util::set_cookie(OAUTH, "", 0, true),
        ],
    )?)
}

/// POST /api/v1/auth/logout
pub async fn logout(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let se = session(&req, &db).await?;
    db.batch(vec![
        db.prepare(
            "UPDATE user_session SET revoked_at = CURRENT_TIMESTAMP, revoked_reason = 'logout'
             WHERE id_hash = ?1",
        )
            .bind(&[s(&se.id_hash)])?,
        security_event(&db, Some(se.user_id), se.household_id, "logout", None, &util::client_ip(&req))?,
    ])
        .await?;
    let mut resp = Response::empty()?.with_status(204);
    resp.headers_mut().append("Set-Cookie", &util::set_cookie(SID, "", 0, true))?;
    Ok(resp)
}

// ---------------------------------------------------------------------
// Luồng 10: thiết bị đang đăng nhập và thu hồi phiên
// ---------------------------------------------------------------------
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: String,
    pub device: String,
    pub last_seen_at: String,
    #[serde(deserialize_with = "util::int_bool")]
    pub current: bool,
    #[serde(skip_serializing)]
    pub ago_secs: i64,
}

pub async fn sessions_of(db: &D1Database, se: &Session) -> Result<Vec<SessionView>> {
    db.prepare(
        "SELECT public_id AS id, COALESCE(device_label, 'Thiết bị lạ') AS device,
                strftime('%Y-%m-%dT%H:%M:%SZ', last_seen_at) AS lastSeenAt,
                (id_hash = ?2) AS current,
                CAST((julianday('now') - julianday(last_seen_at)) * 86400 AS INTEGER) AS agoSecs
         FROM user_session
         WHERE user_id = ?1 AND revoked_at IS NULL
           AND expires_at > CURRENT_TIMESTAMP AND absolute_expires_at > CURRENT_TIMESTAMP
         ORDER BY current DESC, last_seen_at DESC",
    )
        .bind(&[n(se.user_id), s(&se.id_hash)])?
        .all()
        .await?
        .results()
}

/// GET /api/v1/auth/sessions
pub async fn list_sessions(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let se = session(&req, &db).await?;
    json(200, &sessions_of(&db, &se).await?)
}

#[derive(Deserialize)]
struct PublicId {
    #[allow(dead_code)]
    public_id: String,
}

/// DELETE /api/v1/auth/sessions/{id} — luôn kèm user_id nên không cắt được phiên người khác
pub async fn revoke_session(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let se = session(&req, &db).await?;
    let id = ctx.param("id").cloned().unwrap_or_default();
    let res = db
        .batch(vec![
            db.prepare(
                "UPDATE user_session SET revoked_at = CURRENT_TIMESTAMP, revoked_reason = 'user_revoked'
                 WHERE public_id = ?1 AND user_id = ?2 AND revoked_at IS NULL RETURNING public_id",
            )
                .bind(&[s(&id), n(se.user_id)])?,
            security_event(
                &db,
                Some(se.user_id),
                se.household_id,
                "session_revoked",
                Some(&id),
                &util::client_ip(&req),
            )?,
        ])
        .await?;
    if res[0].results::<PublicId>()?.is_empty() {
        return Err(ApiError::new(404, "SESSION_NOT_FOUND", "Không tìm thấy phiên"));
    }
    no_content()
}

/// POST /api/v1/auth/sessions/revoke-others
pub async fn revoke_others(req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let db = ctx.env.d1("DB")?;
    let se = session(&req, &db).await?;
    let res = db
        .batch(vec![
            db.prepare(
                "UPDATE user_session SET revoked_at = CURRENT_TIMESTAMP, revoked_reason = 'logout_others'
                 WHERE user_id = ?1 AND id_hash <> ?2 AND revoked_at IS NULL RETURNING public_id",
            )
                .bind(&[n(se.user_id), s(&se.id_hash)])?,
            security_event(
                &db,
                Some(se.user_id),
                se.household_id,
                "logout_others",
                None,
                &util::client_ip(&req),
            )?,
        ])
        .await?;
    json(200, &serde_json::json!({ "revoked": res[0].results::<PublicId>()?.len() }))
}

// ---------------------------------------------------------------------
// Luồng 11: Google RISC — Google báo tài khoản bị chiếm → cắt mọi phiên
// ---------------------------------------------------------------------
#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    kid: String,
}

#[derive(Deserialize)]
struct SetClaims {
    iss: String,
    aud: Value,
    jti: String,
    events: Value,
}

#[derive(Deserialize)]
struct Exists {
    #[allow(dead_code)]
    x: i64,
}

async fn fetch_json(url: &str) -> ApiResult<Value> {
    let url = Url::parse(url).map_err(|_| ApiError::internal())?;
    Ok(Fetch::Url(url).send().await?.json().await?)
}

/// Kiểm chữ ký RS256 bằng WebCrypto của runtime (không kéo thêm crate RSA vào wasm)
async fn rs256_verify(jwk: &Value, data: &[u8], sig: &[u8]) -> ApiResult<bool> {
    use worker::js_sys::{global, Array, Function, Object, Promise, Reflect, Uint8Array, JSON};
    use worker::wasm_bindgen_futures::JsFuture;

    let subtle = Reflect::get(&Reflect::get(&global(), &"crypto".into())?, &"subtle".into())?;
    let alg = Object::new();
    Reflect::set(&alg, &"name".into(), &"RSASSA-PKCS1-v1_5".into())?;
    Reflect::set(&alg, &"hash".into(), &"SHA-256".into())?;
    let call = |name: &str, args: Array| -> std::result::Result<JsFuture, JsValue> {
        let f: Function = Reflect::get(&subtle, &name.into())?.dyn_into()?;
        let p: Promise = Reflect::apply(&f, &subtle, &args)?.dyn_into()?;
        Ok(JsFuture::from(p))
    };

    let usages = Array::new();
    usages.push(&"verify".into());
    let args = Array::new();
    for v in
        [&"jwk".into(), &JSON::parse(&jwk.to_string())?, &alg.clone().into(), &JsValue::FALSE, &usages.into()]
    {
        args.push(v);
    }
    let key = call("importKey", args)?.await?;

    let args = Array::new();
    for v in [&alg.into(), &key, &Uint8Array::from(sig).into(), &Uint8Array::from(data).into()] {
        args.push(v);
    }
    Ok(call("verify", args)?.await?.as_bool().unwrap_or(false))
}

async fn verify_risc(jwt: &str, client_id: &str) -> ApiResult<Option<SetClaims>> {
    let mut parts = jwt.trim().split('.');
    let (Some(h), Some(p), Some(sig), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Ok(None);
    };
    let Some(header) = util::b64url_decode(h).and_then(|b| serde_json::from_slice::<JwtHeader>(&b).ok())
    else {
        return Ok(None);
    };
    if header.alg != "RS256" {
        return Ok(None);
    }
    let conf = fetch_json("https://accounts.google.com/.well-known/risc-configuration").await?;
    let jwks = fetch_json(conf["jwks_uri"].as_str().unwrap_or_default()).await?;
    let Some(jwk) =
        jwks["keys"].as_array().and_then(|ks| ks.iter().find(|k| k["kid"] == header.kid.as_str()))
    else {
        return Ok(None);
    };
    let Some(sig) = util::b64url_decode(sig) else { return Ok(None) };
    if !rs256_verify(jwk, format!("{h}.{p}").as_bytes(), &sig).await? {
        return Ok(None);
    }
    let Some(c) = util::b64url_decode(p).and_then(|b| serde_json::from_slice::<SetClaims>(&b).ok()) else {
        return Ok(None);
    };
    let aud_ok = c.aud == client_id || c.aud.as_array().is_some_and(|a| a.iter().any(|x| *x == client_id));
    let iss_ok = c.iss == conf["issuer"].as_str().unwrap_or("https://accounts.google.com/");
    Ok((aud_ok && iss_ok).then_some(c))
}

const USER_BY_SUB: &str =
    "(SELECT user_id FROM user_identity WHERE provider = 'google' AND provider_subject = ?1)";

fn revoke_all(db: &D1Database, sub: &str, reason: &str) -> Result<D1PreparedStatement> {
    db.prepare(&format!(
        "UPDATE user_session SET revoked_at = CURRENT_TIMESTAMP, revoked_reason = ?2
         WHERE revoked_at IS NULL AND user_id = {USER_BY_SUB}"
    ))
        .bind(&[s(sub), s(reason)])
}

/// POST /security/google-risc — không cookie, không CSRF: chỉ tin chữ ký JWT
pub async fn google_risc(mut req: Request, ctx: RouteContext<()>) -> ApiResult<Response> {
    let jwt = req.text().await?;
    let client_id = ctx.env.var("GOOGLE_CLIENT_ID")?.to_string();
    let claims = verify_risc(&jwt, &client_id)
        .await?
        .ok_or_else(|| ApiError::new(400, "INVALID_SET", "Security Event Token không hợp lệ"))?;
    let db = ctx.env.d1("DB")?;

    // Mỗi jti chỉ xử lý một lần
    let seen = db
        .prepare("SELECT 1 AS x FROM security_event WHERE event_type = 'google_risc' AND ref = ?1")
        .bind(&[s(&claims.jti)])?
        .first::<Exists>(None)
        .await?;
    if seen.is_some() {
        return Ok(Response::empty()?.with_status(202));
    }

    let ip = util::client_ip(&req);
    let mut stmts = Vec::new();
    for (event_type, ev) in claims.events.as_object().into_iter().flatten() {
        let sub = ev.pointer("/subject/sub").and_then(Value::as_str).unwrap_or_default();
        let short = event_type.rsplit('/').next().unwrap_or_default();
        match short {
            "sessions-revoked" | "tokens-revoked" | "account-credential-change-required" => {
                stmts.push(revoke_all(&db, sub, "google_risc")?)
            }
            "account-disabled" if ev["reason"] == "hijacking" => {
                stmts.push(
                    db.prepare(&format!(
                        "UPDATE app_user SET disabled_at = CURRENT_TIMESTAMP WHERE id = {USER_BY_SUB}"
                    ))
                        .bind(&[s(sub)])?,
                );
                stmts.push(revoke_all(&db, sub, "account_disabled")?);
            }
            "account-disabled" => stmts.push(revoke_all(&db, sub, "google_risc")?),
            "account-enabled" => stmts.push(
                db.prepare(&format!("UPDATE app_user SET disabled_at = NULL WHERE id = {USER_BY_SUB}"))
                    .bind(&[s(sub)])?,
            ),
            _ => {} // verification và các loại khác: chỉ ghi nhật ký
        }
        stmts.push(
            db.prepare(&format!(
                "INSERT OR IGNORE INTO security_event (user_id, event_type, ref, detail, ip)
                 VALUES ({USER_BY_SUB}, 'google_risc', ?2, ?3, ?4)"
            ))
                .bind(&[s(sub), s(&claims.jti), s(short), s(&ip)])?,
        );
    }
    if !stmts.is_empty() {
        db.batch(stmts).await?;
    }
    Ok(Response::empty()?.with_status(202))
}
