//! Giao diện web mobile render phía server bằng maud: Đăng nhập, Nhập, Sao kê, Báo cáo, Tài khoản, Lời mời.
//! JS (assets/app.js) chỉ lo tương tác rồi gọi /api/v1, sau đó xin lại HTML mới từ server.

use crate::auth::{self, Ctx, SessionView};
use crate::endpoint::{self, Category, Filter, Member, Report, Summary, TxRow};
use crate::household::{self, ActiveInvite, HouseholdUser, InvitePreview};
use crate::util::{self, Month};
use maud::{html, Markup, DOCTYPE};
use worker::{Request, Response, Result, RouteContext};

const ICON_FORM: &str = "M12 5v14M5 12h14";
const ICON_LIST: &str = "M4 7h16M4 12h16M4 17h10";
const ICON_REPORT: &str = "M12 3a9 9 0 1 0 9 9h-9z M15 3.5A9 9 0 0 1 20.5 9H15z";
const ICON_SEARCH: &str = "M11 4.5a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13z M20 20l-4.2-4.2";
const ICON_PHONE: &str = "M8 3h8a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z M11 18h2";
const ICON_TABLET: &str = "M6 3h12a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z M11 18h2";
const ICON_DESKTOP: &str = "M3 5h18v11H3z M8 20h8 M12 16v4";

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Form,
    List,
    Report,
}

fn html_response(m: Markup) -> Result<Response> {
    Response::from_html(m.into_string())
}

fn icon(d: &str, size: u32) -> Markup {
    html! {
        svg aria-hidden="true" width=(size) height=(size) viewBox="0 0 24 24" fill="none" stroke="currentColor"
            stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" { path d=(d) {} }
    }
}

fn chevron() -> Markup {
    html! {
        svg.chev aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
            stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" { path d="m6 9 6 6 6-6" {} }
    }
}

fn initial(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

fn document(title: &str, body: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="vi" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
                meta name="theme-color" content="#f5ead8";
                title { (title) " · Sổ thu chi" }
                link rel="icon" type="image/png" href={ "/logo.png?v=" (format!("{:x}", crate::ASSET_V)) };
                link rel="apple-touch-icon" href={ "/logo.png?v=" (format!("{:x}", crate::ASSET_V)) };
                link rel="preconnect" href="https://fonts.gstatic.com" crossorigin;
                link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Baloo+2:wght@600;700&family=Figtree:wght@400;600;700&display=swap";
                link rel="stylesheet" href={ "/app.css?v=" (format!("{:x}", crate::ASSET_V)) };
                script src={ "/app.js?v=" (format!("{:x}", crate::ASSET_V)) } defer {}
            }
            body {
                (body)
                div #toast role="status" aria-live="polite" {}
            }
        }
    }
}

/// Các tháng cho ô chọn tháng: 24 tháng gần nhất tới tháng hiện tại, mới nhất lên đầu.
/// Tháng đang xem nằm ngoài khoảng đó (bấm ‹ › đi xa) thì thêm vào để vẫn hiện đúng.
fn month_options(selected: Month) -> Vec<Month> {
    let mut out = Vec::with_capacity(25);
    let mut m = Month::current();
    for _ in 0..24 {
        out.push(m);
        m = m.prev();
    }
    if !out.iter().any(|o| o.key() == selected.key()) {
        out.push(selected);
        out.sort_by_key(|o| -o.key());
    }
    out
}

/// Khung chung của 3 màn: header (tiêu đề, chọn tháng, avatar) + main + thanh tab dưới
fn shell(c: &Ctx, tab: Tab, title: &str, month: Option<(Month, &str)>, main: Markup) -> Markup {
    let tabs = [
        (Tab::Form, "/", "Nhập", ICON_FORM),
        (Tab::List, "/list", "Sao kê", ICON_LIST),
        (Tab::Report, "/report", "Báo cáo", ICON_REPORT),
    ];
    document(
        title,
        html! {
            div.app {
                header.head {
                    a.logo href="/" aria-label="Sổ thu chi — về màn Nhập" {
                        img src={ "/logo.png?v=" (format!("{:x}", crate::ASSET_V)) } alt="" width="36" height="36";
                    }
                    div.grow {
                        div.sub { "Sổ thu chi nhà mình" }
                        h1 { (title) }
                    }
                    @if let Some((m, base)) = month {
                        nav.month aria-label="Chọn tháng" {
                            a href={ (base) "?month=" (m.prev()) } aria-label="Tháng trước" { "‹" }
                            // Chạm vào nhãn tháng → mở danh sách chọn tháng (select trong suốt phủ lên trên)
                            label.month-pick {
                                span aria-hidden="true" { (m.label()) " ▾" }
                                select.month-sel data-base=(base) aria-label="Chọn tháng" {
                                    @for opt in month_options(m) {
                                        option value=(opt) selected[opt.key() == m.key()] { (opt.label()) }
                                    }
                                }
                            }
                            a href={ (base) "?month=" (m.next()) } aria-label="Tháng sau" { "›" }
                        }
                    }
                    button.avatar type="button" data-action="account-open" aria-label={ "Tài khoản: " (c.s.name) } {
                        (initial(&c.s.given))
                    }
                }
                main #main .main { (main) }
                nav.nav aria-label="Điều hướng chính" {
                    @for (t, href, name, ic) in tabs {
                        a href=(href) aria-current=[(t == tab).then_some("page")] {
                            span.pill { (icon(ic, 22)) }
                            (name)
                        }
                    }
                }
            }
            dialog #sheet .sheet {}
            (tx_template())
        },
    )
}

/// Bảng chi tiết giao dịch: JS clone template, điền textContent từ data-tx của dòng được chạm
fn tx_template() -> Markup {
    html! {
        template #tx-tpl {
            div.sheet-body {
                div.grab aria-hidden="true" {}
                div.sheet-top {
                    span.dot.big aria-hidden="true" data-f="tag" {}
                    div.grow {
                        div.sheet-title data-f="title" {}
                        div.muted data-f="cat" {}
                    }
                }
                div.amount-full data-f="amountFull" {}
                div.card.kv {
                    div { span { "Loại" } span data-f="kindLabel" {} }
                    div { span { "Ngày" } span data-f="dateLabel" {} }
                    // Chạm để đổi danh mục (mở bảng chọn có tìm kiếm)
                    button.kv-edit type="button" data-action="tx-cat" aria-label="Đổi danh mục" {
                        span { "Danh mục" }
                        span { span data-f="cat" {} " ✎" }
                    }
                    div { span { "Ai chi/thu" } span data-f="who" {} }
                }
                div.sheet-actions {
                    button.btn.btn-secondary.danger type="button" data-action="tx-delete" { "Xoá giao dịch" }
                    button.btn.btn-primary type="button" data-action="sheet-close" { "Đóng" }
                }
            }
        }
    }
}

fn tx_row(t: &TxRow) -> Markup {
    let income = t.kind == "income";
    let title = t.note.clone().unwrap_or_else(|| t.category_name.clone());
    let data = serde_json::json!({
        "id": t.id,
        "title": title,
        "cat": t.category_name,
        "catId": t.category_id,
        "kind": t.kind,
        "who": t.member_name,
        "kindLabel":
        if income {
            "Thu vào"
        } else {
            "Chi ra"
        },
        "dateLabel": util::long_date(&t.occurred_on),
        "amountFull": util::signed(t.signed(), false),
        "tag": t.tag,
        "bg": t.chip_bg,
        "fg": t.chip_fg,
        "income": income,
    })
    .to_string();
    html! {
        button.row type="button" data-tx=(data) data-tx-id=(t.id) data-signed=(t.signed()) {
            span.dot aria-hidden="true" style={ "background:" (t.chip_bg) ";color:" (t.chip_fg) } { (t.tag) }
            span.grow {
                span.ell.t { (title) }
                span.ell.meta { (t.category_name) " · " (t.member_name) }
            }
            span.amt.in[income] { (util::signed(t.signed(), true)) }
        }
    }
}

// =====================================================================
// Màn Nhập
// =====================================================================
fn form_view(
    c: &Ctx,
    cats: &[Category],
    members: &[Member],
    recent: &[TxRow],
    today: &str,
) -> Markup {
    let yesterday = util::prev_day(today);
    let default_member = c.s.member_id.or(members.first().map(|m| m.id));
    let main = html! {
        form #tx-form .tx-form novalidate {
            div.seg2 role="radiogroup" aria-label="Loại giao dịch" {
                input #k-exp type="radio" name="kind" value="expense" checked;
                label for="k-exp" { "Chi ra" }
                input #k-inc type="radio" name="kind" value="income";
                label for="k-inc" { "Thu vào" }
            }

            div {
                div.amt-box {
                    label.eyebrow.muted for="f-amt" { "Số tiền (₫)" }
                    // inputmode tel: bàn phím số trên điện thoại có phím "+" để cộng dồn
                    input #f-amt .amt-in required inputmode="tel" autocomplete="off" placeholder="0" aria-describedby="f-amt-hint";
                    div #f-amt-hint .amt-hint data-err="amount" { "Chạm để nhập" }
                }
                // Gõ số nhỏ (VD "2") → gợi ý 2.000 / 20.000 / 200.000 / 2.000.000, thay chỗ các nút cộng nhanh
                div #amt-suggest .quick hidden role="group" aria-label="Gợi ý số tiền" {}
                div #amt-quick .quick {
                    @for v in [50_000i64, 100_000, 200_000, 500_000, 1_000_000] {
                        button.chip type="button" data-add=(v) { "+" (util::short_vnd(v)) }
                    }
                }
            }

            div {
                label.lbl for="f-cat-expense" { "Danh mục" }
                div.cat-row {
                    @for kind in ["expense", "income"] {
                        @let list = cats.iter().filter(|x| x.kind == kind).collect::<Vec<_>>();
                        div.cat-pick data-kind=(kind) {
                            @if let Some(first) = list.first() {
                                span.dot.cat-dot aria-hidden="true" style={ "background:" (first.chip_bg) ";color:" (first.chip_fg) } { (first.tag) }
                            }
                            // Nút trong suốt phủ lên select: mở bảng chọn có ô tìm kiếm; select chỉ còn giữ giá trị
                            button.cat-open type="button" data-kind=(kind) aria-haspopup="dialog"
                                aria-label="Chọn danh mục" {}
                            select.input.fld.sel id={ "f-cat-" (kind) } required tabindex="-1" aria-label="Danh mục" {
                                @for cat in &list {
                                    option value=(cat.id) data-tag=(cat.tag) data-bg=(cat.chip_bg) data-fg=(cat.chip_fg) { (cat.name) }
                                }
                            }
                            (chevron())
                        }
                    }
                    @if c.is_owner() {
                        button.btn.btn-secondary.round type="button" data-action="toggle-add" data-target="add-cat"
                            aria-expanded="false" aria-label="Thêm danh mục mới" { (icon(ICON_FORM, 20)) }
                    }
                }
                @if c.is_owner() {
                    div #add-cat .add-row hidden {
                        label.sr for="f-newcat" { "Tên danh mục mới" }
                        input #f-newcat .input.fld maxlength="30" enterkeyhint="done" placeholder="VD: Thú cưng, Hiếu hỉ…";
                        button.btn.btn-primary type="button" data-action="add-category" { "Thêm" }
                    }
                }
                div.field-err data-err="categoryId" {}
            }

            div {
                label.lbl for="f-date" { "Ngày phát sinh" }
                div.date-row {
                    // Ô date gốc hiển thị theo locale trình duyệt → phủ trong suốt lên ô dd/mm/yyyy
                    div.date-pick {
                        span #f-date-show .input.fld aria-hidden="true" { (util::dmy(today)) }
                        input #f-date .date-native type="date" required value=(today) max=(today);
                    }
                    button.chip type="button" data-date=(today) aria-pressed="true" { "Hôm nay" }
                    button.chip type="button" data-date=(yesterday) aria-pressed="false" { "Hôm qua" }
                }
                div.field-err data-err="occurredOn" {}
            }

            fieldset {
                legend.lbl { "Ai chi/thu" }
                div #member-chips .chips {
                    @for m in members {
                        label.pick {
                            input type="radio" name="memberId" required value=(m.id) checked[Some(m.id) == default_member];
                            span.chip { (m.name) }
                        }
                    }
                }
                div.field-err data-err="memberId" {}
            }

            div {
                label.lbl for="f-note" { "Ghi chú" }
                input #f-note .input.fld required maxlength="200" enterkeyhint="done" placeholder="VD: chợ chiều, xăng xe…";
                div.field-err data-err="note" {}
            }

            button #save-btn .btn.btn-primary.save type="submit" { "Lưu vào sổ" }
            (recent_section(recent))
        }
    };
    shell(c, Tab::Form, "Ghi một khoản", None, main)
}

fn recent_section(recent: &[TxRow]) -> Markup {
    html! {
        section #recent aria-label="Vừa ghi" hidden[recent.is_empty()] {
            div.sec-head {
                h2.eyebrow { "Vừa ghi" }
                a.btn.btn-ghost href="/list" { "Xem sao kê" }
            }
            @for t in recent { (tx_row(t)) }
        }
    }
}

// =====================================================================
// Màn Sao kê
// =====================================================================
fn group_by_day(rows: &[TxRow]) -> Vec<(&str, Vec<&TxRow>)> {
    let mut out: Vec<(&str, Vec<&TxRow>)> = Vec::new();
    for r in rows {
        match out.last_mut() {
            Some((day, items)) if *day == r.occurred_on => items.push(r),
            _ => out.push((&r.occurred_on, vec![r])),
        }
    }
    out
}

fn list_view(
    c: &Ctx,
    f: &Filter,
    cats: &[Category],
    rows: &[TxRow],
    sum: &Summary,
    next: Option<&str>,
) -> Markup {
    let m = f.month.unwrap_or_else(Month::current);
    let kind = f.kind.as_deref().unwrap_or("");
    let main = html! {
        form #filter method="get" action="/list" role="search" {
            input type="hidden" name="month" value=(m);
            div.search {
                (icon(ICON_SEARCH, 18))
                label.sr for="l-q" { "Tìm giao dịch" }
                input #l-q .input.fld type="search" name="q" enterkeyhint="search"
                    placeholder="Tìm nội dung, người, số tiền…" value=[f.q.as_deref()];
            }
            div.filters {
                div.cat {
                    label.sr for="l-cat" { "Lọc theo danh mục" }
                    select #l-cat .input.fld.sel name="categoryId" {
                        option value="" { "Tất cả danh mục" }
                        @for cat in cats {
                            option value=(cat.id) selected[f.category_id == Some(cat.id)] { (cat.name) }
                        }
                    }
                    (chevron())
                }
                div.kinds role="radiogroup" aria-label="Lọc loại" {
                    @for (v, id, text) in [("", "lk-all", "Tất cả"), ("expense", "lk-exp", "Chi"), ("income", "lk-inc", "Thu")] {
                        input type="radio" name="kind" id=(id) value=(v) checked[kind == v];
                        label for=(id) { (text) }
                    }
                }
            }
        }
        (results(m, f, rows, sum, next))
    };
    shell(c, Tab::List, "Sao kê", Some((m, "/list")), main)
}

/// Phần JS thay mới khi đổi bộ lọc / xoá / hoàn tác: tổng + danh sách theo ngày + nút Xem thêm
fn results(m: Month, f: &Filter, rows: &[TxRow], sum: &Summary, next: Option<&str>) -> Markup {
    let today = util::today_vn();
    let net = sum.income - sum.expense;
    html! {
        div #results {
            div.card.sum {
                div { small { "Thu" } b.in { "+" (util::short_vnd(sum.income)) } }
                div { small { "Chi" } b { "−" (util::short_vnd(sum.expense)) } }
                div { small { "Còn lại" } b.in[net >= 0].neg[net < 0] { (util::signed(net, true)) } }
            }
            div.count {
                span { (sum.count) " giao dịch" }
                @if f.has_filter() {
                    a.btn.btn-ghost href={ "/list?month=" (m) } { "Xoá bộ lọc" }
                }
            }
            @if rows.is_empty() {
                div.card.empty {
                    @if f.has_filter() {
                        b { "Không có giao dịch nào khớp" }
                        div.muted { "Thử bỏ bớt bộ lọc hoặc đổi từ khoá." }
                    } @else {
                        b { "Chưa có giao dịch nào trong tháng" }
                        a.btn.btn-ghost href="/" { "Ghi khoản đầu tiên" }
                    }
                }
            }
            div #days {
                @for (day, items) in group_by_day(rows) {
                    section.day data-day=(day) {
                        div.day-head {
                            h2.eyebrow { (util::day_title(day, &today)) }
                            span.day-total { (util::signed(items.iter().map(|t| t.signed()).sum(), true)) }
                        }
                        div.items { @for t in items { (tx_row(t)) } }
                    }
                }
            }
            @if let Some(url) = next {
                button.btn.btn-secondary.more type="button" data-more=(url) { "Xem thêm" }
            }
        }
    }
}

// =====================================================================
// Màn Báo cáo
// =====================================================================
fn report_view(c: &Ctx, r: &Report) -> Markup {
    const CIRC: f64 = 2.0 * std::f64::consts::PI * 60.0;
    let gap = if r.categories.len() > 1 { 2.0 } else { 0.0 };
    let mut acc = 0.0;
    let segs: Vec<(String, String, String)> = r
        .categories
        .iter()
        .map(|k| {
            let len = if r.total_expense > 0 {
                k.total as f64 / r.total_expense as f64 * CIRC
            } else {
                0.0
            };
            let seg = (
                k.chart_color.clone(),
                format!("{:.2} {CIRC:.2}", (len - gap).max(0.0)),
                format!("{:.2}", -acc),
            );
            acc += len;
            seg
        })
        .collect();
    let max = r.categories.first().map_or(1, |k| k.total.max(1));
    let top = r.categories.first();
    let donut_label = r
        .categories
        .iter()
        .map(|k| format!("{} {}", k.name, util::pct(k.share_pct)))
        .collect::<Vec<_>>()
        .join(", ");

    let main = html! {
        div.report {
            div.card.overview {
                div.donut {
                    svg role="img" aria-label={ "Tỷ trọng chi theo danh mục: " (donut_label) } viewBox="0 0 160 160" width="148" height="148" {
                        circle cx="80" cy="80" r="60" fill="none" stroke="#dcd3c4" stroke-width="22" {}
                        @for (color, dash, off) in &segs {
                            circle cx="80" cy="80" r="60" fill="none" stroke=(color) stroke-width="22"
                                stroke-dasharray=(dash) stroke-dashoffset=(off) {}
                        }
                    }
                    div.c { div { small { "Tổng chi" } b { (util::short_vnd(r.total_expense)) } } }
                }
                div.stats {
                    div.stat {
                        small { "Chi nhiều nhất" }
                        div.name { (top.map_or("—", |t| t.name.as_str())) }
                        small { (top.map_or("0%".to_string(), |t| util::pct(t.share_pct))) " tổng chi" }
                    }
                    div.stat { small { "Trung bình mỗi ngày" } b { (util::short_vnd(r.avg_per_day)) } }
                    div.stat { small { "Số khoản chi" } b { (r.expense_count) " khoản" } }
                }
            }
            section.card.cats {
                div.sec-head.pad {
                    h2.eyebrow { "Chi theo danh mục" }
                    span.muted.small { "Chạm để xem sao kê" }
                }
                @if r.categories.is_empty() {
                    p.muted { "Tháng này chưa có khoản chi nào." }
                }
                @for k in &r.categories {
                    a.row.cat-item href={ "/list?month=" (r.month) "&categoryId=" (k.id) "&kind=expense" } {
                        span.cat-line {
                            span.sw style={ "background:" (k.chart_color) } {}
                            span.grow {
                                span.ell.cat-name { (k.name) }
                                span.ell.meta { (k.count) " khoản · TB " (util::short_vnd(k.avg_amount)) }
                            }
                            span.right { b { (util::short_vnd(k.total)) } small { (util::pct(k.share_pct)) } }
                        }
                        span.bar { span style={ "width:" ((k.total * 100 / max).max(2)) "%;background:" (k.chart_color) } {} }
                    }
                }
            }
            p.foot {
                "Chỉ tính các khoản chi trong tháng " (r.month.m) "/" (r.month.y)
                ". Khoản thu (lương, thu khác) không nằm trong báo cáo này."
            }
        }
    };
    shell(
        c,
        Tab::Report,
        "Chi tiêu theo danh mục",
        Some((r.month, "/report")),
        main,
    )
}

// =====================================================================
// Đăng nhập, lời mời, chưa thuộc sổ nào
// =====================================================================
fn demo_donut() -> Markup {
    let segs = [
        ("#3d472b", "150 377", "0"),
        ("#8c491a", "78 377", "-152"),
        ("#c67139", "56 377", "-232"),
        ("#7d9450", "40 377", "-290"),
    ];
    html! {
        svg aria-hidden="true" viewBox="0 0 160 160" width="92" height="92" style="transform:rotate(-90deg);flex:none" {
            circle cx="80" cy="80" r="60" fill="none" stroke="#dcd3c4" stroke-width="24" {}
            @for (color, dash, off) in segs {
                circle cx="80" cy="80" r="60" fill="none" stroke=(color) stroke-width="24" stroke-dasharray=(dash) stroke-dashoffset=(off) {}
            }
        }
    }
}

fn login_view(error: Option<&str>, return_to: &str, invite: Option<&InvitePreview>) -> Markup {
    let href = format!(
        "/oauth2/authorization/google?returnTo={}",
        util::url_encode(return_to)
    );
    let msg = error.map(|e| match e {
        "access_denied" => "Bạn đã huỷ đăng nhập ở trang Google. Bấm nút bên dưới để thử lại.",
        "email_not_verified" => "Email Google của bạn chưa được xác minh nên chưa đăng nhập được.",
        "account_disabled" => "Tài khoản đang bị khoá vì Google báo có dấu hiệu bị chiếm. Kiểm tra bảo mật tài khoản Google rồi thử lại.",
        "state_mismatch" => "Phiên đăng nhập đã hết hạn hoặc link không còn hợp lệ. Thử lại nhé.",
        _ => "Không xác minh được với Google. Thử lại sau ít phút nhé.",
    });
    document(
        "Đăng nhập",
        html! {
            div.app {
                main.login {
                    div.card.overview.hero aria-hidden="true" {
                        (demo_donut())
                        div.grow {
                            div.muted.small { "Mỗi khoản đều có chỗ" }
                            div.hero-num { "Thu · Chi · Còn lại" }
                            div.muted.small { "Sao kê và báo cáo cho cả nhà" }
                        }
                    }
                    div {
                        img.login-logo src={ "/logo.png?v=" (format!("{:x}", crate::ASSET_V)) } alt="Logo Sổ thu chi" width="64" height="64";
                        h1 { "Sổ thu chi nhà mình" }
                        p { "Ghi một khoản trong vài giây. Cả nhà cùng xem sao kê và báo cáo, mỗi người trên điện thoại của mình." }
                    }
                    @if let Some(i) = invite.filter(|i| i.status == "ok") {
                        div.banner {
                            span.dot.owner aria-hidden="true" { (initial(&i.invited_by)) }
                            div { b { (i.invited_by) } " mời bạn vào sổ " b { (i.household_name) } ". Đăng nhập để vào sổ chung." }
                        }
                    }
                    @if let Some(m) = msg {
                        div.alert role="alert" { (m) }
                    }
                    a.gbtn href=(href) data-action="login" { "Tiếp tục với Google" }
                    p.fine { "App chỉ nhận tên, email và ảnh đại diện từ Google. Mật khẩu Google không đi qua app." }
                }
            }
        },
    )
}

fn join_view(inv: Option<&InvitePreview>, token: &str) -> Markup {
    document(
        "Lời mời",
        html! {
            div.app {
                main.login {
                    @match inv {
                        Some(i) if i.status == "ok" => {
                            div.banner {
                                span.dot.owner aria-hidden="true" { (initial(&i.invited_by)) }
                                div { b { (i.invited_by) } " mời bạn vào sổ " b { (i.household_name) } }
                            }
                            div {
                                h1 { "Vào sổ chung" }
                                p { "Bạn sẽ xem và ghi được giao dịch của cả nhà. Link chỉ dùng được một lần." }
                            }
                            button.btn.btn-primary.save type="button" data-action="invite-accept" data-token=(token) { "Vào sổ " (i.household_name) }
                            a.btn.btn-ghost.center href="/" { "Để sau" }
                        }
                        Some(i) => {
                            h1 { @if i.status == "used" { "Link mời đã được dùng" } @else { "Link mời đã hết hạn" } }
                            p { "Nhờ " (i.invited_by) " gửi cho bạn một link mới nhé." }
                        }
                        None => {
                            h1 { "Không tìm thấy lời mời" }
                            p { "Kiểm tra lại link, hoặc nhờ chủ sổ gửi link mới." }
                        }
                    }
                }
            }
        },
    )
}

pub fn not_member_view() -> Markup {
    document(
        "Chưa có sổ",
        html! {
            div.app {
                main.login {
                    div {
                        h1 { "Bạn không còn trong sổ nào" }
                        p { "Nhờ chủ sổ gửi link mời mới, hoặc đăng xuất rồi đăng nhập lại để tạo sổ riêng." }
                    }
                    button.btn.btn-secondary.save type="button" data-action="logout" { "Đăng xuất" }
                }
            }
        },
    )
}

// =====================================================================
// Bảng Tài khoản (JS lấy #account-body bỏ vào dialog)
// =====================================================================
fn device_icon(device: &str) -> &'static str {
    if device.starts_with("iPhone") || device.starts_with("Android") {
        ICON_PHONE
    } else if device.starts_with("iPad") {
        ICON_TABLET
    } else {
        ICON_DESKTOP
    }
}

fn account_view(
    c: &Ctx,
    household_name: &str,
    users: &[HouseholdUser],
    invites: &[ActiveInvite],
    sessions: &[SessionView],
) -> Markup {
    let owner = c.is_owner();
    let owner_name = users
        .iter()
        .find(|u| u.role == "owner")
        .map_or("chủ sổ", |u| u.name.as_str());
    let others = sessions.iter().filter(|x| !x.current).count();
    document(
        "Tài khoản",
        html! {
            div #account-body .sheet-body {
                div.grab aria-hidden="true" {}
                div.sheet-top {
                    span.dot.big.owner aria-hidden="true" { (initial(&c.s.given)) }
                    div.grow {
                        div.sheet-title { (c.s.name) }
                        div.ell.muted.small { (c.s.email) " · Google" }
                    }
                }

                div.card.block {
                    div.sec-head.pad {
                        h2.eyebrow { "Sổ đang dùng" }
                        span.muted.small { @if owner { "Bạn là chủ sổ" } @else { "Bạn là thành viên" } }
                    }
                    div.book-name { (household_name) }
                    @for u in users {
                        div.srow {
                            span.dot.mini aria-hidden="true" { (initial(&u.name)) }
                            span.grow { (u.name) @if u.user_id == c.s.user_id { " (bạn)" } }
                            span.muted.small { @if u.role == "owner" { "Chủ sổ" } @else { "Thành viên" } }
                            @if owner && u.role != "owner" {
                                button.chip.danger type="button" data-action="user-remove" data-id=(u.user_id) data-name=(u.name) { "Gỡ" }
                            }
                        }
                    }
                    div.invite {
                        @if owner {
                            @for i in invites {
                                div.srow {
                                    span.grow.muted.small { "Link mời đang chờ · hết hạn " (i.expires_on) }
                                    button.btn.btn-ghost.danger type="button" data-action="invite-revoke" data-id=(i.id) { "Thu hồi" }
                                }
                            }
                            div #invite-new hidden {
                                label.lbl for="invite-url" { "Link mời" }
                                div.add-row.flat {
                                    input #invite-url .input.fld readonly;
                                    button.btn.btn-primary type="button" data-action="invite-copy" { "Sao chép" }
                                }
                                div.sec-head {
                                    span.muted.small { "Dùng được 1 lần, hết hạn sau 7 ngày." }
                                    button #invite-new-revoke .btn.btn-ghost.danger type="button" data-action="invite-revoke" { "Thu hồi link" }
                                }
                            }
                            button #invite-create .btn.btn-secondary.wide type="button" data-action="invite-create" { "Mời người vào sổ" }
                        } @else {
                            div.muted.small { "Chỉ chủ sổ (" (owner_name) ") mới mời thêm người được." }
                        }
                    }
                }

                section.card.block aria-label="Thiết bị đang đăng nhập" {
                    div.pad { h2.eyebrow { "Thiết bị đang đăng nhập" } }
                    @for x in sessions {
                        div.srow {
                            (icon(device_icon(&x.device), 22))
                            span.grow {
                                span.ell { (x.device) }
                                @if x.current {
                                    span.ell.small.in { "Đang dùng thiết bị này" }
                                } @else {
                                    span.ell.small.muted { "Lần cuối " (util::ago(x.ago_secs)) }
                                }
                            }
                            @if !x.current {
                                button.chip type="button" data-action="session-revoke" data-id=(x.id) data-device=(x.device)
                                    aria-label={ "Đăng xuất " (x.device) } { "Đăng xuất" }
                            }
                        }
                    }
                    @if others > 0 {
                        button.btn.btn-secondary.danger.wide type="button" data-action="sessions-revoke-others" { "Đăng xuất mọi thiết bị khác" }
                    }
                    div.muted.small.note { "Thấy thiết bị lạ? Đăng xuất nó rồi kiểm tra bảo mật tài khoản Google của bạn." }
                }

                div.sheet-actions {
                    button.btn.btn-secondary.danger type="button" data-action="logout" { "Đăng xuất" }
                    button.btn.btn-primary type="button" data-action="sheet-close" { "Đóng" }
                }
            }
        },
    )
}

// =====================================================================
// Handler trang
// =====================================================================
macro_rules! ctx_or_return {
    ($req:expr, $db:expr) => {
        match auth::page_ctx(&$req, &$db).await? {
            Ok(c) => c,
            Err(resp) => return Ok(resp),
        }
    };
}

/// GET /
pub async fn form(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let db = ctx.env.d1("DB")?;
    let c = ctx_or_return!(req, db);
    let cats = endpoint::categories(&db, c.hh, None).await?;
    let members = endpoint::members(&db, c.hh).await?;
    let recent = endpoint::recent(&db, c.hh, c.s.user_id).await?;
    html_response(form_view(&c, &cats, &members, &recent, &util::today_vn()))
}

/// GET /list?month&categoryId&kind&q&cursor
pub async fn list(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let db = ctx.env.d1("DB")?;
    let c = ctx_or_return!(req, db);
    let f =
        Filter::from_query(&util::query(&req)).unwrap_or_else(|_| Filter::month(Month::current()));
    let cats = endpoint::categories(&db, c.hh, None).await?;
    let (rows, next, sum) = endpoint::statement(&db, c.hh, &f).await?;
    let next_url = next.map(|cur| format!("/list?{}", f.query_string(Some(&cur))));
    html_response(list_view(&c, &f, &cats, &rows, &sum, next_url.as_deref()))
}

/// GET /report?month
pub async fn report(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let db = ctx.env.d1("DB")?;
    let c = ctx_or_return!(req, db);
    let m = util::query(&req)
        .get("month")
        .and_then(|v| Month::parse(v))
        .unwrap_or_else(Month::current);
    let r = endpoint::report(&db, c.hh, m).await?;
    html_response(report_view(&c, &r))
}

/// GET /account — nội dung bảng Tài khoản
pub async fn account(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let db = ctx.env.d1("DB")?;
    let c = ctx_or_return!(req, db);
    let name = household::household_name(&db, c.hh).await?;
    let users = household::users_of(&db, c.hh).await?;
    let invites = if c.is_owner() {
        household::active_invites(&db, &c).await?
    } else {
        Vec::new()
    };
    let sessions = auth::sessions_of(&db, &c.s).await?;
    let mut resp = html_response(account_view(&c, &name, &users, &invites, &sessions))?;
    resp.headers_mut().set("Cache-Control", "no-store")?;
    Ok(resp)
}

/// GET /login?error&returnTo — đã đăng nhập thì đi thẳng tới returnTo
pub async fn login(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let db = ctx.env.d1("DB")?;
    let q = util::query(&req);
    let return_to = util::safe_return_to(q.get("returnTo"));
    if auth::session(&req, &db).await.is_ok() {
        return util::redirect(&return_to, &[]);
    }
    let invite = match return_to.strip_prefix("/join/") {
        Some(token) => household::invite_preview(&db, token).await?,
        None => None,
    };
    html_response(login_view(
        q.get("error").map(String::as_str),
        &return_to,
        invite.as_ref(),
    ))
}

/// GET /join/{token} — chưa đăng nhập thì sang /login, sau đó Google đưa về lại đây
pub async fn join(req: Request, ctx: RouteContext<()>) -> Result<Response> {
    let db = ctx.env.d1("DB")?;
    let token = ctx.param("token").cloned().unwrap_or_default();
    let Ok(se) = auth::session(&req, &db).await else {
        let back = util::url_encode(&format!("/join/{token}"));
        return util::redirect(&format!("/login?returnTo={back}"), &[]);
    };
    let inv = household::invite_preview(&db, &token).await?;
    if inv
        .as_ref()
        .is_some_and(|i| i.accepted_by == Some(se.user_id))
    {
        return util::redirect("/", &[]);
    }
    html_response(join_view(inv.as_ref(), &token))
}
