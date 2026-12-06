// Sổ thu chi — JS phía trình duyệt. Chỉ lo tương tác và gọi /api/v1;
// mọi HTML do server (maud) render, sau mỗi thay đổi thì xin lại đoạn HTML mới.
'use strict';

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

// ---------- tiền ----------
const digits = (v) => v.replace(/\D/g, '').replace(/^0+/, '').slice(0, 11);
const full = (n) => Math.abs(n).toLocaleString('vi-VN') + ' ₫';

function short(n) {
    const a = Math.abs(n);
    const fix = (v, d, unit) => v.toFixed(d).replace(/\.?0+$/, '').replace('.', ',') + unit;
    if (a >= 1e9) return fix(a / 1e9, 2, ' tỷ');
    if (a >= 1e6) return fix(a / 1e6, a >= 1e7 ? 1 : 2, ' tr');
    if (a >= 1e3) return Math.round(a / 1e3) + 'k';
    return String(a);
}

const signedShort = (n) => (n < 0 ? '−' : '+') + short(n);

// ---------- gọi API: kèm X-XSRF-TOKEN, lỗi theo problem+json ----------
function xsrf() {
    const m = document.cookie.match(/(?:^|;\s*)XSRF-TOKEN=([^;]+)/);
    return m ? decodeURIComponent(m[1]) : '';
}

async function api(method, url, body, headers = {}) {
    const res = await fetch(url, {
        method,
        credentials: 'same-origin',
        headers: {
            Accept: 'application/json',
            'X-XSRF-TOKEN': xsrf(),
            ...(body ? {'Content-Type': 'application/json'} : {}),
            ...headers,
        },
        body: body ? JSON.stringify(body) : undefined,
    });
    if (res.status === 401) {
        location.href = '/login?returnTo=' + encodeURIComponent(location.pathname + location.search);
        throw Object.assign(new Error('Phiên đã hết hạn'), {status: 401, data: {}});
    }
    const data = res.status === 204 ? null : await res.json().catch(() => null);
    if (!res.ok) {
        throw Object.assign(new Error((data && data.title) || 'Có lỗi, thử lại nhé'), {
            status: res.status,
            data: data || {}
        });
    }
    return data;
}

// ---------- xin lại HTML từ server và thay một vùng ----------
let swapCtl;

async function fetchDoc(url, signal) {
    const res = await fetch(url, {credentials: 'same-origin', signal});
    if (res.redirected && new URL(res.url).pathname === '/login') {
        location.href = res.url;
        return null;
    }
    return new DOMParser().parseFromString(await res.text(), 'text/html');
}

async function swap(url, selector) {
    if (swapCtl) swapCtl.abort(); // huỷ request cũ khi gõ tìm liên tục
    swapCtl = new AbortController();
    const cur = $(selector);
    if (cur) cur.setAttribute('aria-busy', 'true');
    try {
        const doc = await fetchDoc(url, swapCtl.signal);
        const fresh = doc && $(selector, doc);
        if (fresh && cur) cur.replaceWith(fresh);
    } catch (e) {
        if (e.name !== 'AbortError') toast('Mất kết nối, thử lại nhé');
    } finally {
        const now = $(selector);
        if (now) now.removeAttribute('aria-busy');
    }
}

const refreshPage = () => swap(location.pathname + location.search, $('#results') ? '#results' : '#recent');

// ---------- toast ----------
let toastTimer;

function toast(msg, label, action) {
    const el = $('#toast');
    if (!el) return;
    const hide = () => el.classList.remove('on');
    const span = document.createElement('span');
    span.textContent = msg;
    el.replaceChildren(span);
    if (label) {
        const b = document.createElement('button');
        b.type = 'button';
        b.textContent = label;
        b.addEventListener('click', () => {
            hide();
            action();
        });
        el.append(b);
    }
    el.classList.add('on');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(hide, label ? 4500 : 2600);
}

// ---------- bottom sheet ----------
function openSheet(content) {
    const sheet = $('#sheet');
    if (!sheet) return;
    sheet.replaceChildren(content);
    if (!sheet.open) sheet.showModal();
    // showModal tự focus nút đầu tiên (VD dòng Danh mục) → hiện khung viền như đang chọn.
    // Đưa focus về chính bảng; nơi nào cần ô nhập (tìm danh mục) sẽ tự focus sau.
    sheet.tabIndex = -1;
    sheet.focus({preventScroll: true});
}

const closeSheet = () => {
    const s = $('#sheet');
    if (s && s.open) s.close();
};

// ---------- Bảng chọn danh mục có tìm kiếm (dùng ở màn Nhập và bảng chi tiết giao dịch) ----------
// Bỏ dấu khi so: gõ "an uong" ra "Ăn uống"
const fold = (s) => s.toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g, '').replace(/đ/g, 'd');

/** items: [{id, name, tag, bg, fg}]; onPick(id) khi chọn; onAdd(name) (tuỳ chọn) khi không tìm thấy */
function pickCategory({items, selected, onPick, onAdd}) {
    const el = (tag, props) => Object.assign(document.createElement(tag), props);
    const body = el('div', {className: 'sheet-body'});
    const search = el('input', {
        type: 'search',
        className: 'input fld cat-search',
        placeholder: 'Tìm danh mục…',
        enterKeyHint: 'done',
        autocomplete: 'off',
    });
    search.setAttribute('aria-label', 'Tìm danh mục');
    const list = el('div', {className: 'cat-list'});
    list.setAttribute('role', 'listbox');
    list.setAttribute('aria-label', 'Danh mục');
    body.append(el('div', {className: 'grab'}), el('div', {className: 'sheet-title', textContent: 'Chọn danh mục'}), search, list);

    const choose = (id) => {
        closeSheet();
        onPick(String(id));
    };

    function render() {
        const q = fold(search.value.trim());
        const hits = items.filter((c) => !q || fold(c.name).includes(q));
        list.replaceChildren(...hits.map((c) => {
            const b = el('button', {type: 'button', className: 'cat-item-btn'});
            b.setAttribute('role', 'option');
            b.setAttribute('aria-selected', String(String(c.id) === String(selected)));
            const dot = el('span', {className: 'dot', textContent: c.tag});
            dot.style.background = c.bg;
            dot.style.color = c.fg;
            b.append(dot, document.createTextNode(c.name));
            b.addEventListener('click', () => choose(c.id));
            return b;
        }));
        if (!hits.length) {
            const empty = el('div', {className: 'cat-empty', textContent: 'Không có danh mục này. '});
            if (onAdd) {
                const add = el('button', {type: 'button', className: 'btn btn-secondary', textContent: `Thêm “${search.value.trim()}”`});
                add.addEventListener('click', () => {
                    closeSheet();
                    onAdd(search.value.trim());
                });
                empty.append(add);
            }
            list.replaceChildren(empty);
        }
        return hits;
    }

    search.addEventListener('input', render);
    search.addEventListener('keydown', (e) => {
        if (e.key !== 'Enter') return;
        e.preventDefault();
        const hits = render();
        if (hits.length) choose(hits[0].id);
    });
    render();
    openSheet(body);
    search.focus();
}

function openTx(row) {
    const d = JSON.parse(row.dataset.tx);
    const node = $('#tx-tpl').content.cloneNode(true);
    $$('[data-f]', node).forEach((el) => {
        el.textContent = d[el.dataset.f];
    });
    const dot = $('[data-f=tag]', node);
    dot.style.background = d.bg;
    dot.style.color = d.fg;
    if (d.income) $('.amount-full', node).classList.add('in');
    const cat = $('[data-action=tx-cat]', node);
    Object.assign(cat.dataset, {id: d.id, kind: d.kind, catId: d.catId});
    const del = $('[data-action=tx-delete]', node);
    del.dataset.id = d.id;
    del.dataset.title = d.title;
    openSheet(node);
}

// =====================================================================
// Hành động dùng data-action (không có inline handler → CSP script-src 'self')
// =====================================================================
const actions = {
    'sheet-close': closeSheet,

    'login'(el) {
        el.setAttribute('aria-busy', 'true');
        el.textContent = 'Đang chuyển tới Google…';
    },

    async 'logout'() {
        await api('POST', '/api/v1/auth/logout').catch(() => {
        });
        location.href = '/login';
    },

    // ----- Đổi danh mục của giao dịch đã ghi -----
    async 'tx-cat'(el) {
        const {id, kind, catId} = el.dataset;
        let cats;
        try {
            cats = await api('GET', `/api/v1/categories?kind=${kind}`);
        } catch (err) {
            return toast(err.message);
        }
        pickCategory({
            items: cats.map((c) => ({id: c.id, name: c.name, tag: c.tag, bg: c.chipBg, fg: c.chipFg})),
            selected: catId,
            async onPick(newId) {
                if (newId === catId) return;
                try {
                    const tx = await api('PATCH', `/api/v1/transactions/${id}`, {categoryId: Number(newId)});
                    await refreshPage();
                    toast(`Đã đổi sang “${tx.category.name}”`);
                } catch (err) {
                    toast(err.message);
                }
            },
        });
    },

    // ----- Luồng 5: xoá mềm, ẩn ngay, Hoàn tác trong 4,5 giây -----
    async 'tx-delete'(el) {
        const {id, title} = el.dataset;
        closeSheet();
        const row = $(`[data-tx-id="${id}"]`);
        if (row) row.hidden = true;
        try {
            await api('DELETE', `/api/v1/transactions/${id}`);
            await refreshPage();
            toast(`Đã xoá “${title}”`, 'Hoàn tác', async () => {
                try {
                    await api('POST', `/api/v1/transactions/${id}/restore`);
                    await refreshPage();
                } catch (err) {
                    toast(err.message);
                }
            });
        } catch (err) {
            if (row) row.hidden = false;
            toast(err.message);
        }
    },

    // ----- Tài khoản -----
    async 'account-open'() {
        try {
            const doc = await fetchDoc('/account');
            const body = doc && $('#account-body', doc);
            if (body) openSheet(body); else toast('Không mở được tài khoản');
        } catch {
            toast('Mất kết nối, thử lại nhé');
        }
    },

    async 'invite-create'(el) {
        try {
            const inv = await api('POST', '/api/v1/households/current/invites');
            $('#invite-url').value = inv.url;
            $('#invite-new-revoke').dataset.id = inv.id;
            $('#invite-new').hidden = false;
            el.hidden = true;
        } catch (err) {
            toast(err.message);
        }
    },

    async 'invite-copy'() {
        const input = $('#invite-url');
        try {
            await navigator.clipboard.writeText(input.value);
            toast('Đã sao chép link mời');
        } catch {
            input.select();
            toast('Chọn link rồi sao chép thủ công nhé');
        }
    },

    async 'invite-revoke'(el) {
        try {
            await api('DELETE', `/api/v1/households/current/invites/${el.dataset.id}`);
            toast('Đã thu hồi link mời, link cũ không dùng được nữa');
            await actions['account-open']();
        } catch (err) {
            toast(err.message);
        }
    },

    async 'user-remove'(el) {
        if (!el.classList.contains('confirm')) { // bấm lần 1: xin xác nhận
            el.classList.add('confirm');
            el.textContent = 'Chắc chắn gỡ?';
            setTimeout(() => {
                el.classList.remove('confirm');
                el.textContent = 'Gỡ';
            }, 4000);
            return;
        }
        const name = el.dataset.name;
        try {
            await api('DELETE', `/api/v1/households/current/users/${el.dataset.id}`);
            toast(`Đã gỡ ${name} khỏi sổ, mọi thiết bị của ${name} bị đăng xuất`);
            await actions['account-open']();
        } catch (err) {
            toast(err.message);
        }
    },

    async 'session-revoke'(el) {
        try {
            await api('DELETE', `/api/v1/auth/sessions/${el.dataset.id}`);
            toast(`Đã đăng xuất ${el.dataset.device}`);
            await actions['account-open']();
        } catch (err) {
            toast(err.message);
        }
    },

    async 'sessions-revoke-others'() {
        try {
            const r = await api('POST', '/api/v1/auth/sessions/revoke-others');
            toast(`Đã đăng xuất ${r.revoked} thiết bị khác`);
            await actions['account-open']();
        } catch (err) {
            toast(err.message);
        }
    },

    // ----- Luồng 8: nhận lời mời -----
    async 'invite-accept'(el) {
        el.disabled = true;
        try {
            await api('POST', `/api/v1/invites/${encodeURIComponent(el.dataset.token)}/accept`);
            location.href = '/';
        } catch (err) {
            el.disabled = false;
            toast(err.status === 410 ? 'Link đã hết hạn, nhờ chủ sổ gửi link mới' : err.message);
        }
    },
};

document.addEventListener('click', (e) => {
    const el = e.target.closest('[data-action]');
    if (el && actions[el.dataset.action]) {
        actions[el.dataset.action](el, e);
        return;
    }
    const row = e.target.closest('[data-tx]');
    if (row) return openTx(row);
    const more = e.target.closest('[data-more]');
    if (more) loadMore(more);
});

// Chọn tháng ở header → tải lại màn hiện tại với tháng mới
document.addEventListener('change', (e) => {
    const sel = e.target.closest('.month-sel');
    if (sel) location.href = `${sel.dataset.base}?month=${sel.value}`;
});

// Chạm nền tối ngoài sheet thì đóng
document.addEventListener('click', (e) => {
    if (e.target.id === 'sheet') closeSheet();
});

// =====================================================================
// Màn Nhập (Luồng 1, 2, 3)
// =====================================================================
function initForm(form) {
    const amt = $('#f-amt', form);
    const hint = $('#f-amt-hint', form);
    const save = $('#save-btn', form);
    const date = $('#f-date', form);
    const dateShow = $('#f-date-show', form);
    // Bấm vào đâu trên ô cũng mở lịch (Chrome desktop mặc định chỉ mở khi bấm icon)
    date.addEventListener('click', () => {
        try {
            date.showPicker();
        } catch {
            /* trình duyệt cũ: để hành vi mặc định */
        }
    });
    let idemKey = null; // giữ nguyên khi bấm Lưu lại sau lỗi mạng → server không ghi trùng

    const kind = () => $('input[name=kind]:checked', form).value;
    // Ô số tiền nhận được phép cộng: "20.000+30.000" → 50.000. Mỗi số hạng được định dạng riêng,
    // tổng hiện ở dòng gợi ý và được gộp lại thành một số khi rời ô hoặc nhấn Enter.
    const isExpr = () => amt.value.includes('+');
    const amount = () => Math.min(amt.value.split('+').reduce((s, t) => s + Number(digits(t) || 0), 0), 99_999_999_999);

    function formatAmt() {
        const raw = amt.value.replace(/[^\d+]/g, '').replace(/\++/g, '+').replace(/^\+/, '');
        amt.value = raw.split('+').map((t) => (digits(t) ? Number(digits(t)).toLocaleString('vi-VN') : '')).join('+');
    }

    function collapseAmt() {
        if (!isExpr()) return;
        const n = amount();
        amt.value = n ? n.toLocaleString('vi-VN') : '';
    }

    amt.addEventListener('keydown', (e) => {
        if (e.key !== 'Enter' && e.key !== '=') return;
        if (e.key === '=' || isExpr()) {
            e.preventDefault(); // Enter khi đang có phép cộng chỉ tính tổng, không lưu luôn
            collapseAmt();
            refresh();
        }
    });
    const catSelect = () => $(`#f-cat-${kind()}`, form);

    function paintDot(select) {
        const o = select.selectedOptions[0];
        const dot = $('.cat-dot', select.parentElement);
        if (!o || !dot) return;
        dot.textContent = o.dataset.tag;
        dot.style.background = o.dataset.bg;
        dot.style.color = o.dataset.fg;
    }

    const suggest = $('#amt-suggest', form);
    const quickRow = $('#amt-quick', form);

    // Số gõ vào dưới 1.000 gần như luôn là viết tắt → đưa ra 4 mức nghìn / chục nghìn / trăm nghìn / triệu
    // Lần chạm đầu làm ô số tiền mất focus → sự kiện change → refresh(). Nếu lúc đó dựng lại các nút,
    // nút đang được chạm bị gỡ khỏi trang và trình duyệt bỏ luôn cú click → phải chạm lần hai.
    // Vì vậy chỉ dựng lại khi số thật sự đổi.
    let painted = null;

    function paintSuggest(n) {
        const show = !isExpr() && n > 0 && n < 1000;
        suggest.hidden = !show;
        quickRow.hidden = show;
        if (!show || n === painted) {
            return;
        }
        painted = n;
        suggest.replaceChildren(...[1e3, 1e4, 1e5, 1e6].map((mul) => {
            const b = document.createElement('button');
            b.type = 'button';
            b.className = 'chip';
            b.dataset.set = String(n * mul);
            b.textContent = (n * mul).toLocaleString('vi-VN');
            return b;
        }));
    }

    // Giữ focus ở ô số tiền khi chạm gợi ý: bàn phím không đóng giữa chừng nên các nút không bị đẩy lệch chỗ
    suggest.addEventListener('mousedown', (e) => e.preventDefault());

    function refresh() {
        const n = amount();
        paintSuggest(n);
        const inc = kind() === 'income';
        hint.classList.remove('err');
        hint.textContent = isExpr() ? `= ${n.toLocaleString('vi-VN')} ₫` : n ? short(n) + (inc ? ' thu vào' : ' chi ra') : 'Chạm để nhập';
        save.textContent = n ? `Lưu ${inc ? 'khoản thu' : 'khoản chi'} ${short(n)}` : 'Lưu vào sổ';
        $$('[data-date]', form).forEach((b) => b.setAttribute('aria-pressed', String(b.dataset.date === date.value)));
        dateShow.textContent = date.value ? date.value.split('-').reverse().join('/') : 'dd/mm/yyyy';
    }

    function clearErrors() {
        $$('.field-err', form).forEach((el) => {
            el.textContent = '';
        });
    }

    function showError(field, msg) {
        const el = $(`[data-err="${field}"]`, form);
        if (!el) return toast(msg);
        el.textContent = msg;
        if (field === 'amount') el.classList.add('err');
    }

    form.addEventListener('input', (e) => {
        if (e.target === amt) formatAmt();
        if (!e.target.closest('.add-row')) idemKey = null; // nội dung đổi → lần Lưu sau là yêu cầu mới
        refresh();
    });
    form.addEventListener('change', (e) => {
        if (e.target.matches('.cat-pick select')) paintDot(e.target);
        if (e.target === amt) collapseAmt(); // rời ô số tiền → 20.000+30.000 thành 50.000
        idemKey = null;
        refresh();
    });

    form.addEventListener('click', async (e) => {
        if (e.target.closest('.cat-open')) {
            return openCatSearch();
        }
        const pick = e.target.closest('[data-set]');
        if (pick) {
            amt.value = Number(pick.dataset.set).toLocaleString('vi-VN');
            idemKey = null;
            refresh();
            return amt.blur(); // đã chọn xong số tiền → đóng bàn phím
        }
        const quick = e.target.closest('[data-add]');
        if (quick) {
            amt.value = (amount() + Number(quick.dataset.add)).toLocaleString('vi-VN');
            idemKey = null;
            return refresh();
        }
        const day = e.target.closest('[data-date]');
        if (day) {
            date.value = day.dataset.date;
            idemKey = null;
            return refresh();
        }
        const btn = e.target.closest('[data-action]');
        if (!btn) return;
        if (btn.dataset.action === 'toggle-add') toggleAdd(btn);
        if (btn.dataset.action === 'add-category') addCategory();
    });

    form.addEventListener('keydown', (e) => {
        if (!e.target.closest('.add-row')) return;
        if (e.key === 'Enter') {
            e.preventDefault();
            addCategory();
        } else if (e.key === 'Escape') {
            toggleAdd($(`[data-target="${e.target.closest('.add-row').id}"]`, form), false);
        }
    });

    function toggleAdd(btn, open) {
        const box = $('#' + btn.dataset.target, form);
        const show = open ?? box.hidden;
        box.hidden = !show;
        btn.setAttribute('aria-expanded', String(show));
        if (show) $('input', box).focus();
    }

    // ----- Chọn danh mục có tìm kiếm -----
    function openCatSearch() {
        const select = catSelect();
        pickCategory({
            items: [...select.options].map((o) => ({id: o.value, name: o.text, tag: o.dataset.tag, bg: o.dataset.bg, fg: o.dataset.fg})),
            selected: select.value,
            onPick(id) {
                select.value = id;
                select.dispatchEvent(new Event('change', {bubbles: true})); // vẽ lại chấm màu + refresh()
            },
            onAdd(name) {
                // Chưa có → mời thêm mới bằng ô "Thêm danh mục" sẵn có, điền sẵn tên đang gõ
                toggleAdd($('[data-target=add-cat]', form), true);
                $('#f-newcat', form).value = name;
            },
        });
    }

    // ----- Luồng 2: thêm danh mục, để UNIQUE của DB quyết định trùng tên -----
    async function addCategory() {
        const input = $('#f-newcat', form);
        const name = input.value.trim().replace(/\s+/g, ' ');
        if (!name) return toast('Nhập tên danh mục trước nhé!');
        const k = kind();
        try {
            const c = await api('POST', '/api/v1/categories', {kind: k, name});
            const opt = new Option(c.name, c.id, true, true);
            Object.assign(opt.dataset, {tag: c.tag, bg: c.chipBg, fg: c.chipFg});
            catSelect().append(opt);
            paintDot(catSelect());
            toast(`Đã thêm danh mục “${c.name}”`);
        } catch (err) {
            const ex = err.data && err.data.existing;
            if (err.status === 409 && ex && ex.kind === k) {
                catSelect().value = ex.id;
                paintDot(catSelect());
                toast(`Đã có “${ex.name}”, chọn sẵn cho bạn`);
            } else if (err.status === 409 && ex) {
                return toast(`“${ex.name}” là danh mục của khoản ${ex.kind === 'income' ? 'thu' : 'chi'}`);
            } else {
                return toast(err.message);
            }
        }
        input.value = '';
        toggleAdd($('[data-target=add-cat]', form), false);
    }

    // ----- Luồng 3: lưu giao dịch với Idempotency-Key -----
    form.addEventListener('submit', async (e) => {
        e.preventDefault();
        clearErrors();
        const n = amount();
        const member = $('input[name=memberId]:checked', form);
        const note = $('#f-note', form);
        const today = date.max;
        // Kiểm tra đủ mọi trường trước khi gửi; server vẫn kiểm tra lại
        const errs = [];
        if (!n) errs.push(['amount', 'Nhập số tiền để lưu', amt]);
        if (!catSelect().value) {
            errs.push(['categoryId', 'Chọn danh mục', $(`.cat-open[data-kind=${kind()}]`, form)]);
        }
        if (!date.value) errs.push(['occurredOn', 'Chọn ngày phát sinh', date]);
        else if (today && date.value > today) errs.push(['occurredOn', 'Không ghi được ngày trong tương lai', date]);
        if (!member) errs.push(['memberId', 'Chọn người chi/thu', $('#member-chips', form)]);
        if (!note.value.trim()) errs.push(['note', 'Nhập ghi chú', note]);
        if (errs.length) {
            errs.forEach(([field, msg]) => showError(field, msg));
            const first = errs[0][2];
            first.scrollIntoView({block: 'center', behavior: 'smooth'});
            if (first.focus && first !== date) first.focus({preventScroll: true});
            return;
        }
        const body = {
            kind: kind(),
            amount: n,
            occurredOn: date.value,
            categoryId: Number(catSelect().value),
            memberId: Number(member.value),
            note: note.value.trim(),
        };
        idemKey = idemKey || crypto.randomUUID();
        save.disabled = true;
        try {
            const tx = await api('POST', '/api/v1/transactions', body, {'Idempotency-Key': idemKey});
            idemKey = null;
            amt.value = '';
            $('#f-note', form).value = '';
            refresh();
            toast(`Đã ghi ${tx.kind === 'income' ? '+' : '−'}${full(tx.amount)} · ${tx.category.name}`, 'Xem', () => {
                location.href = '/list';
            });
            await swap('/', '#recent');
        } catch (err) {
            if (err.status === 422 && err.data.errors) err.data.errors.forEach((x) => showError(x.field, x.message));
            else if (err.status) toast(err.message);
            else toast('Mất mạng? Bấm Lưu lại, khoản này sẽ không bị ghi trùng');
        } finally {
            save.disabled = false;
        }
    });

    refresh();
}

// =====================================================================
// Màn Sao kê (Luồng 4): lọc → thay #results; Xem thêm → nối trang sau
// =====================================================================
function initList(filter) {
    let timer;
    const go = () => {
        const params = new URLSearchParams([...new FormData(filter)].filter(([, v]) => v !== ''));
        const url = '/list?' + params;
        history.replaceState(null, '', url);
        swap(url, '#results');
    };
    filter.addEventListener('input', (e) => {
        if (e.target.type !== 'search') return;
        clearTimeout(timer);
        timer = setTimeout(go, 300); // debounce khi gõ tìm
    });
    filter.addEventListener('change', (e) => {
        if (e.target.type !== 'search') go();
    });
    filter.addEventListener('submit', (e) => {
        e.preventDefault();
        go();
    });
}

async function loadMore(btn) {
    btn.disabled = true;
    try {
        const doc = await fetchDoc(btn.dataset.more);
        if (!doc) return;
        const days = $('#days');
        for (const sec of $$('#days > section', doc)) {
            const last = days.lastElementChild;
            if (last && last.dataset.day === sec.dataset.day) {
                // Ngày bị cắt đôi giữa hai trang: gộp dòng rồi tính lại tổng của ngày
                $('.items', last).append(...$$('.items > *', sec));
                const total = $$('[data-signed]', last).reduce((a, r) => a + Number(r.dataset.signed), 0);
                $('.day-total', last).textContent = signedShort(total);
            } else {
                days.append(sec);
            }
        }
        const next = $('#results .more', doc);
        if (next) btn.replaceWith(next); else btn.remove();
    } catch {
        btn.disabled = false;
        toast('Mất kết nối, thử lại nhé');
    }
}

const form = $('#tx-form');
if (form) initForm(form);
const filter = $('#filter');
if (filter) initList(filter);
