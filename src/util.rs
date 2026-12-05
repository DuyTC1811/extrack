//! Tiện ích dùng chung: bind D1, random/hash, ngày giờ VN, định dạng tiền, cookie, rate limit.

use crate::error::{ApiError, ApiResult};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use worker::{js_sys::Date, wasm_bindgen::JsValue, D1Database, Headers, Request, Response, Url};

// ---------------------------------------------------------------------
// Bind tham số D1. i64 phải đi qua f64: JsValue::from(i64) là BigInt, D1 không nhận.
// ---------------------------------------------------------------------
pub fn n(v: i64) -> JsValue {
    JsValue::from_f64(v as f64)
}
pub fn s(v: &str) -> JsValue {
    JsValue::from_str(v)
}
pub fn on(v: Option<i64>) -> JsValue {
    v.map(n).unwrap_or(JsValue::NULL)
}
pub fn os(v: Option<&str>) -> JsValue {
    v.map(s).unwrap_or(JsValue::NULL)
}

/// D1 trả cột boolean dạng 0/1
pub fn int_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(f64::deserialize(d)? != 0.0)
}

// ---------------------------------------------------------------------
// Random, hash, base64url
// ---------------------------------------------------------------------
pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("crypto.getRandomValues");
    B64.encode(buf)
}
pub fn sha256_hex(input: &str) -> String {
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn sha256_b64url(input: &str) -> String {
    B64.encode(Sha256::digest(input.as_bytes()))
}
pub fn b64url_encode(bytes: &[u8]) -> String {
    B64.encode(bytes)
}
pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    B64.decode(s.trim_end_matches('=')).ok()
}

// ---------------------------------------------------------------------
// Ngày giờ (Workers chạy UTC, người dùng ở UTC+7)
// ---------------------------------------------------------------------
const VN_OFFSET_MS: f64 = 7.0 * 3600.0 * 1000.0;
pub const WEEKDAYS: [&str; 7] = [
    "Chủ nhật",
    "Thứ hai",
    "Thứ ba",
    "Thứ tư",
    "Thứ năm",
    "Thứ sáu",
    "Thứ bảy",
];

pub fn now_secs() -> i64 {
    (Date::now() / 1000.0) as i64
}

/// Hôm nay theo giờ VN: "2026-12-02"
pub fn today_vn() -> String {
    let d = Date::new(&JsValue::from_f64(Date::now() + VN_OFFSET_MS));
    format!(
        "{:04}-{:02}-{:02}",
        d.get_utc_full_year(),
        d.get_utc_month() + 1,
        d.get_utc_date()
    )
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// "2026-07-30" -> Some((2026, 7, 30)); loại cả ngày không tồn tại như 2026-02-30
pub fn parse_date(v: &str) -> Option<(i32, u32, u32)> {
    let b = v.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return None;
    }
    let (y, m, d) = (
        v[..4].parse().ok()?,
        v[5..7].parse().ok()?,
        v[8..].parse().ok()?,
    );
    ((2000..=2100).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m))
        .then_some((y, m, d))
}

/// 0 = Chủ nhật (thuật toán Sakamoto)
pub fn weekday(y: i32, m: u32, d: u32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7) as usize
}

pub fn prev_day(date: &str) -> String {
    let (y, m, d) = parse_date(date).unwrap_or((2000, 1, 2));
    if d > 1 {
        format!("{y:04}-{m:02}-{:02}", d - 1)
    } else {
        let p = Month { y, m }.prev();
        format!("{p}-{:02}", days_in_month(p.y, p.m))
    }
}

/// "2026-12-03" -> "03/12/2026"
pub fn dmy(date: &str) -> String {
    match parse_date(date) {
        Some((y, m, d)) => format!("{d:02}/{m:02}/{y}"),
        None => date.to_string(),
    }
}

/// "Hôm nay · Thứ tư, 02/12" — tiêu đề nhóm ngày trong Sao kê
pub fn day_title(date: &str, today: &str) -> String {
    let Some((y, m, d)) = parse_date(date) else {
        return date.to_string();
    };
    let rel = if date == today {
        "Hôm nay · "
    } else if date == prev_day(today) {
        "Hôm qua · "
    } else {
        ""
    };
    format!("{rel}{}, {d:02}/{m:02}", WEEKDAYS[weekday(y, m, d)])
}

/// "Thứ tư, 30/07/2026"
pub fn long_date(date: &str) -> String {
    match parse_date(date) {
        Some((y, m, d)) => format!("{}, {d:02}/{m:02}/{y}", WEEKDAYS[weekday(y, m, d)]),
        None => date.to_string(),
    }
}

/// "4 ngày trước"
pub fn ago(secs: i64) -> String {
    match secs {
        s if s < 3600 => format!("{} phút trước", (s / 60).max(1)),
        s if s < 86_400 => format!("{} giờ trước", s / 3600),
        s if s < 7 * 86_400 => format!("{} ngày trước", s / 86_400),
        s if s < 60 * 86_400 => format!("{} tuần trước", s / (7 * 86_400)),
        s => format!("{} tháng trước", s / (30 * 86_400)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Month {
    pub y: i32,
    pub m: u32,
}

impl Month {
    /// "2026-07" -> Month { y: 2026, m: 7 }
    pub fn parse(v: &str) -> Option<Self> {
        let (y, m) = v.split_once('-')?;
        if y.len() != 4 || m.len() != 2 {
            return None;
        }
        let (y, m) = (y.parse().ok()?, m.parse().ok()?);
        ((2000..=2100).contains(&y) && (1..=12).contains(&m)).then_some(Self { y, m })
    }
    pub fn current() -> Self {
        Self::parse(&today_vn()[..7]).expect("today_vn luôn hợp lệ")
    }
    pub fn next(self) -> Self {
        if self.m == 12 {
            Self {
                y: self.y + 1,
                m: 1,
            }
        } else {
            Self {
                m: self.m + 1,
                ..self
            }
        }
    }
    pub fn prev(self) -> Self {
        if self.m == 1 {
            Self {
                y: self.y - 1,
                m: 12,
            }
        } else {
            Self {
                m: self.m - 1,
                ..self
            }
        }
    }
    pub fn key(self) -> i32 {
        self.y * 12 + self.m as i32
    }
    pub fn first_day(self) -> String {
        format!("{self}-01")
    }
    pub fn last_day(self) -> String {
        format!("{self}-{:02}", days_in_month(self.y, self.m))
    }
    /// "Tháng 7/2026"
    pub fn label(self) -> String {
        format!("Tháng {}/{}", self.m, self.y)
    }
}

impl fmt::Display for Month {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}", self.y, self.m)
    }
}

// ---------------------------------------------------------------------
// Tiền
// ---------------------------------------------------------------------

/// 1250000 -> "1.250.000 ₫"
pub fn fmt_vnd(v: i64) -> String {
    let digits = v.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + 6);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out + " ₫"
}

/// 285000 -> "285k", 1250000 -> "1,25 tr", 19200000 -> "19,2 tr", 2.5e9 -> "2,5 tỷ"
pub fn short_vnd(v: i64) -> String {
    let a = v.unsigned_abs() as f64;
    let (val, unit, dec) = if a >= 1e9 {
        (a / 1e9, " tỷ", 2)
    } else if a >= 1e6 {
        (a / 1e6, " tr", if a >= 1e7 { 1 } else { 2 })
    } else if a >= 1e3 {
        return format!("{}k", (a / 1e3).round());
    } else {
        return format!("{a}");
    };
    let txt = format!("{val:.dec$}");
    let txt = txt.trim_end_matches('0').trim_end_matches('.');
    format!("{}{unit}", txt.replace('.', ","))
}

/// Có dấu: −285k / +22 tr / −1.250.000 ₫
pub fn signed(v: i64, short: bool) -> String {
    let sign = if v < 0 { "−" } else { "+" };
    format!("{sign}{}", if short { short_vnd(v) } else { fmt_vnd(v) })
}

/// 50.3 -> "50%", 4.2 -> "4,2%"
pub fn pct(v: f64) -> String {
    let txt = if v >= 10.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    };
    format!("{}%", txt.replace('.', ","))
}

// ---------------------------------------------------------------------
// Tên danh mục / người
// ---------------------------------------------------------------------

/// "  Thú   cưng " -> "Thú cưng"
pub fn normalize_name(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "THÚ CƯNG" -> "thú cưng" (to_lowercase của Rust gộp được cả chữ có dấu) — khoá trùng tên của member
pub fn name_key(v: &str) -> String {
    normalize_name(v).to_lowercase()
}

/// Chữ tiếng Việt có dấu (dựng sẵn, NFC) và chữ Latin tương ứng — cùng thứ tự từng ký tự.
/// Giữ khớp với migrations/0002_category_name_key_code.sql.
const VN_FROM: &str = "àáảãạăằắẳẵặâầấẩẫậèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵđ\
                       ÀÁẢÃẠĂẰẮẲẴẶÂẦẤẨẪẬÈÉẺẼẸÊỀẾỂỄỆÌÍỈĨỊÒÓỎÕỌÔỒỐỔỖỘƠỜỚỞỠỢÙÚỦŨỤƯỪỨỬỮỰỲÝỶỸỴĐ";
const VN_TO: &str = "aaaaaaaaaaaaaaaaaeeeeeeeeeeeiiiiiooooooooooooooooouuuuuuuuuuuyyyyyd\
                     AAAAAAAAAAAAAAAAAEEEEEEEEEEEIIIIIOOOOOOOOOOOOOOOOOUUUUUUUUUUUYYYYYD";

/// "Hoá đơn nhà" -> "HOA_DON_NHA", "Chợ & ăn uống" -> "CHO_AN_UONG" — mã danh mục (lưu ở category.name_key).
/// Bỏ dấu, viết hoa, mọi ký tự không phải chữ/số thành một dấu gạch dưới.
pub fn name_code(v: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for ch in v.chars() {
        // Dấu thanh rời (chuỗi NFD) thì bỏ, chữ gốc đứng trước đã được giữ
        if ('\u{0300}'..='\u{036f}').contains(&ch) {
            continue;
        }
        let ch = VN_FROM
            .chars()
            .position(|c| c == ch)
            .and_then(|i| VN_TO.chars().nth(i))
            .unwrap_or(ch);
        if ch.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('_');
            }
            gap = false;
            out.push(ch.to_ascii_uppercase());
        } else {
            gap = true;
        }
    }
    out
}

/// "Thú cưng" -> "TC", "Chợ & ăn uống" -> "CA"
pub fn initials(v: &str) -> String {
    let tag: String = v
        .split_whitespace()
        .filter_map(|w| w.chars().next().filter(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if tag.is_empty() {
        "#".into()
    } else {
        tag
    }
}

// ---------------------------------------------------------------------
// HTTP: query, cookie, redirect, header bảo mật
// ---------------------------------------------------------------------
pub fn query(req: &Request) -> HashMap<String, String> {
    req.url()
        .map(|u| u.query_pairs().into_owned().collect())
        .unwrap_or_default()
}

pub fn header(req: &Request, name: &str) -> Option<String> {
    req.headers().get(name).ok().flatten()
}

pub fn client_ip(req: &Request) -> String {
    header(req, "CF-Connecting-IP").unwrap_or_else(|| "0.0.0.0".into())
}

pub fn cookie(req: &Request, name: &str) -> Option<String> {
    header(req, "Cookie")?
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

/// Cookie luôn Secure + SameSite=Lax + Path=/ (tiền tố __Host- bắt buộc vậy)
pub fn set_cookie(name: &str, value: &str, max_age: i64, http_only: bool) -> String {
    let http_only = if http_only { "; HttpOnly" } else { "" };
    format!("{name}={value}; Path=/; Secure; SameSite=Lax; Max-Age={max_age}{http_only}")
}

pub fn url_encode(v: &str) -> String {
    form_encode(&[("x", v)])[2..].to_string()
}

pub fn form_encode(pairs: &[(&str, &str)]) -> String {
    let mut u = Url::parse("http://x/").expect("url tĩnh");
    u.query_pairs_mut().extend_pairs(pairs);
    u.query().unwrap_or_default().to_string()
}

/// Chỉ nhận đường dẫn nội bộ: "/list?x=1" ok; "//evil.com", "https://…" → "/"
pub fn safe_return_to(v: Option<&String>) -> String {
    match v {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.starts_with("/\\")
                && !p.chars().any(char::is_control) =>
        {
            p.clone()
        }
        _ => "/".into(),
    }
}

/// 302 dựng tay: Response.redirect() của JS trả header bất biến, không thêm Set-Cookie được
pub fn redirect(location: &str, cookies: &[String]) -> worker::Result<Response> {
    let headers = Headers::new();
    headers.set("Location", location)?;
    for c in cookies {
        headers.append("Set-Cookie", c)?;
    }
    Ok(Response::empty()?.with_status(302).with_headers(headers))
}

pub fn with_security_headers(mut resp: Response) -> worker::Result<Response> {
    let h = resp.headers_mut();
    h.set(
        "Content-Security-Policy",
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
         font-src https://fonts.gstatic.com; img-src 'self' data:; connect-src 'self'; \
         frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
    )?;
    h.set("Strict-Transport-Security", "max-age=31536000")?;
    h.set("X-Content-Type-Options", "nosniff")?;
    h.set("Referrer-Policy", "no-referrer")?;
    Ok(resp)
}

/// "iPhone · Safari", "Windows · Chrome"
pub fn device_label(ua: &str) -> String {
    let os = [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Windows", "Windows"),
        ("Mac OS", "Mac"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]
    .iter()
    .find(|(k, _)| ua.contains(k))
    .map_or("Thiết bị lạ", |(_, v)| *v);
    let browser = [
        ("Edg/", "Edge"),
        ("CriOS", "Chrome"),
        ("Chrome/", "Chrome"),
        ("FxiOS", "Firefox"),
        ("Firefox/", "Firefox"),
        ("Safari/", "Safari"),
    ]
    .iter()
    .find(|(k, _)| ua.contains(k))
    .map_or("Trình duyệt", |(_, v)| *v);
    format!("{os} · {browser}")
}

// ---------------------------------------------------------------------
// Rate limit đơn giản trên D1: mỗi (scope, ip, cửa sổ) là một dòng
// ---------------------------------------------------------------------
#[derive(Deserialize)]
struct Hits {
    hits: i64,
}

pub async fn rate_limit(
    db: &D1Database,
    scope: &str,
    ip: &str,
    limit: i64,
    window_secs: i64,
) -> ApiResult<()> {
    let now = now_secs();
    let bucket = format!("{scope}:{ip}:{}", now / window_secs);
    let row = db
        .prepare(
            "INSERT INTO rate_limit (bucket, hits, expires_at) VALUES (?1, 1, datetime('now', ?2))
             ON CONFLICT (bucket) DO UPDATE SET hits = hits + 1
             RETURNING hits",
        )
        .bind(&[s(&bucket), s(&format!("+{window_secs} seconds"))])?
        .first::<Hits>(None)
        .await?;
    match row {
        Some(h) if h.hits > limit => {
            let mut e = ApiError::new(
                429,
                "RATE_LIMITED",
                "Thao tác quá nhanh, thử lại sau ít phút",
            );
            e.retry_after = Some(window_secs - now % window_secs);
            Err(e)
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod name_code_tests {
    use super::{dmy, name_code, VN_FROM, VN_TO};

    #[test]
    fn name_code_bo_dau_viet_hoa() {
        assert_eq!(VN_FROM.chars().count(), VN_TO.chars().count());
        assert_eq!(name_code("Hoá đơn nhà"), "HOA_DON_NHA");
        assert_eq!(name_code("Chợ & ăn uống"), "CHO_AN_UONG");
        assert_eq!(name_code("  Đi   lại "), "DI_LAI");
        assert_eq!(name_code("Sức khoẻ"), "SUC_KHOE");
        assert_eq!(name_code("Hoa\u{0301} NFD"), "HOA_NFD");
        assert_eq!(name_code("!!!"), "");
        assert_eq!(dmy("2026-12-03"), "03/12/2026");
    }
}
