-- Migration number: 0001 	 2026-12-02T16:44:37.533Z
-- =====================================================================
--  Sổ thu chi — schema cho Cloudflare D1 (SQLite)
--  Quy ước:
--   - Tiền INTEGER theo đồng, luôn > 0; thu/chi nằm ở cột kind, không dùng số âm.
--   - Ngày phát sinh TEXT 'YYYY-MM-DD'; thời điểm hệ thống TEXT UTC 'YYYY-MM-DD HH:MM:SS'.
--   - name_key = tên đã trim + gộp khoảng trắng + lowercase (app tự tính,
--     vì COLLATE NOCASE của SQLite không gộp được Đ/đ, Ắ/ắ…).
--   - D1 luôn bật foreign_keys; migration không dùng PRAGMA / BEGIN.
-- =====================================================================

-- ---------------------------------------------------------------------
-- Tài khoản, sổ, phiên
-- ---------------------------------------------------------------------
CREATE TABLE app_user
(
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    email         TEXT NOT NULL,
    display_name  TEXT NOT NULL,
    given_name    TEXT,
    avatar_url    TEXT,
    disabled_at   TEXT,
    last_login_at TEXT,
    created_at    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Nhận diện bằng claim sub của Google, không bằng email (email đổi được)
CREATE TABLE user_identity
(
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id          INTEGER NOT NULL,
    provider         TEXT    NOT NULL CHECK (provider IN ('google')),
    provider_subject TEXT    NOT NULL,
    created_at       TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (provider, provider_subject),
    FOREIGN KEY (user_id) REFERENCES app_user (id) ON DELETE CASCADE
);
CREATE INDEX idx_identity_user ON user_identity (user_id);

CREATE TABLE household
(
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    currency   TEXT NOT NULL DEFAULT 'VND',
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- owner: mời người, gỡ người; member: ghi và xem
CREATE TABLE household_user
(
    household_id INTEGER NOT NULL,
    user_id      INTEGER NOT NULL,
    role         TEXT    NOT NULL DEFAULT 'member' CHECK (role IN ('owner', 'member')),
    joined_at    TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (household_id, user_id),
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE CASCADE,
    FOREIGN KEY (user_id) REFERENCES app_user (id) ON DELETE CASCADE
);
CREATE INDEX idx_household_user_user ON household_user (user_id);

-- Link mời: chỉ lưu SHA-256 của token, token gốc chỉ nằm trong link gửi đi
CREATE TABLE household_invite
(
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    household_id INTEGER NOT NULL,
    token_hash   TEXT    NOT NULL UNIQUE,
    created_by   INTEGER NOT NULL,
    expires_at   TEXT    NOT NULL,
    accepted_by  INTEGER,
    accepted_at  TEXT,
    revoked_at   TEXT,
    created_at   TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE CASCADE,
    FOREIGN KEY (created_by) REFERENCES app_user (id),
    FOREIGN KEY (accepted_by) REFERENCES app_user (id)
);
CREATE INDEX idx_invite_household ON household_invite (household_id);

-- Phiên phía server. Cookie __Host-SID chỉ chứa 256 bit ngẫu nhiên, DB lưu SHA-256 của nó.
--   expires_at          : hạn trượt 30 ngày, gia hạn khi còn dùng
--   absolute_expires_at : hạn cứng 90 ngày kể từ lúc đăng nhập
CREATE TABLE user_session
(
    id_hash             TEXT PRIMARY KEY,
    public_id           TEXT    NOT NULL UNIQUE,
    user_id             INTEGER NOT NULL,
    household_id        INTEGER,
    device_label        TEXT,
    last_ip             TEXT,
    created_at          TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_seen_at        TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    expires_at          TEXT    NOT NULL,
    absolute_expires_at TEXT    NOT NULL,
    revoked_at          TEXT,
    revoked_reason      TEXT CHECK (revoked_reason IN ('logout', 'logout_others', 'user_revoked',
                                                       'member_removed', 'google_risc', 'rotated', 'account_disabled')),
    FOREIGN KEY (user_id) REFERENCES app_user (id) ON DELETE CASCADE,
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE SET NULL
);
CREATE INDEX idx_session_user ON user_session (user_id);

-- Nhật ký bảo mật. ref = jti của sự kiện RISC → xử lý mỗi sự kiện đúng một lần.
CREATE TABLE security_event
(
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id      INTEGER,
    household_id INTEGER,
    event_type   TEXT NOT NULL,
    ref          TEXT,
    detail       TEXT,
    ip           TEXT,
    created_at   TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY (user_id) REFERENCES app_user (id) ON DELETE SET NULL,
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE SET NULL
);
CREATE UNIQUE INDEX ux_security_event_ref ON security_event (event_type, ref) WHERE ref IS NOT NULL;
CREATE INDEX idx_security_event_user ON security_event (user_id, created_at);

-- state / nonce / PKCE verifier của một lần đăng nhập, sống 10 phút, dùng một lần
CREATE TABLE oauth_login
(
    state_hash    TEXT PRIMARY KEY,
    nonce         TEXT NOT NULL,
    code_verifier TEXT NOT NULL,
    return_to     TEXT NOT NULL DEFAULT '/',
    expires_at    TEXT NOT NULL
);

-- Đếm request theo cửa sổ thời gian: bucket = 'scope:ip:window'
CREATE TABLE rate_limit
(
    bucket     TEXT PRIMARY KEY,
    hits       INTEGER NOT NULL,
    expires_at TEXT    NOT NULL
);

-- ---------------------------------------------------------------------
-- Dữ liệu sổ
-- ---------------------------------------------------------------------

-- Người chi/thu. "Cả hai" là một dòng is_shared = 1.
-- user_id: gắn với tài khoản nếu người đó đăng nhập; NULL với "Bà ngoại", "Cả hai".
CREATE TABLE member
(
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    household_id INTEGER NOT NULL,
    user_id      INTEGER,
    name         TEXT    NOT NULL,
    name_key     TEXT    NOT NULL,
    is_shared    INTEGER NOT NULL DEFAULT 0 CHECK (is_shared IN (0, 1)),
    sort_order   INTEGER NOT NULL DEFAULT 0,
    archived_at  TEXT,
    created_at   TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (household_id, name_key),
    UNIQUE (household_id, user_id),
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE CASCADE,
    FOREIGN KEY (user_id) REFERENCES app_user (id) ON DELETE SET NULL
);

-- Danh mục thu/chi. is_system = 1: có sẵn; 0: người dùng thêm bằng nút +
CREATE TABLE category
(
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    household_id INTEGER NOT NULL,
    kind         TEXT    NOT NULL CHECK (kind IN ('expense', 'income')),
    name         TEXT    NOT NULL,
    name_key     TEXT    NOT NULL,
    tag          TEXT    NOT NULL,
    chip_bg      TEXT    NOT NULL,
    chip_fg      TEXT    NOT NULL,
    chart_color  TEXT    NOT NULL,
    is_system    INTEGER NOT NULL DEFAULT 0 CHECK (is_system IN (0, 1)),
    sort_order   INTEGER NOT NULL DEFAULT 0,
    archived_at  TEXT,
    created_at   TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (household_id, name_key),
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE CASCADE
);

-- Giao dịch. deleted_at = xoá mềm → "Hoàn tác" chỉ cần set lại NULL.
CREATE TABLE transactions
(
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    household_id INTEGER NOT NULL,
    kind         TEXT    NOT NULL CHECK (kind IN ('expense', 'income')),
    amount       INTEGER NOT NULL CHECK (amount > 0),
    occurred_on  TEXT    NOT NULL CHECK (occurred_on = date (occurred_on
) ),
  category_id   INTEGER NOT NULL,
  member_id     INTEGER NOT NULL,
  note          TEXT,
  created_by    INTEGER,
  deleted_by    INTEGER,
  created_at    TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
  updated_at    TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
  deleted_at    TEXT,
  FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE CASCADE,
  FOREIGN KEY (category_id)  REFERENCES category (id)  ON DELETE RESTRICT,
  FOREIGN KEY (member_id)    REFERENCES member (id)    ON DELETE RESTRICT,
  FOREIGN KEY (created_by)   REFERENCES app_user (id)  ON DELETE SET NULL,
  FOREIGN KEY (deleted_by)   REFERENCES app_user (id)  ON DELETE SET NULL
);

-- Index một phần: chỉ chứa giao dịch chưa xoá, khớp mọi truy vấn của Sao kê / Báo cáo
CREATE INDEX idx_tx_live_household_date
    ON transactions (household_id, occurred_on DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX idx_tx_category_date ON transactions (category_id, occurred_on);
CREATE INDEX idx_tx_member ON transactions (member_id);
-- SQLite không tự index FK

-- Chống ghi trùng khi bấm Lưu 2 lần / mạng chập chờn gửi lại (Luồng 3)
CREATE TABLE request_idempotency
(
    household_id   INTEGER NOT NULL,
    idem_key       TEXT    NOT NULL,
    request_hash   TEXT    NOT NULL,
    transaction_id INTEGER NOT NULL,
    created_at     TEXT    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (household_id, idem_key),
    FOREIGN KEY (household_id) REFERENCES household (id) ON DELETE CASCADE,
    FOREIGN KEY (transaction_id) REFERENCES transactions (id) ON DELETE CASCADE
);

-- ---------------------------------------------------------------------
-- Ràng buộc chéo bảng mà CHECK không làm được
-- ---------------------------------------------------------------------
CREATE TRIGGER trg_tx_validate_insert
    BEFORE INSERT
    ON transactions
BEGIN
    SELECT RAISE(ABORT, 'category không thuộc household này hoặc sai kind') WHERE NOT EXISTS (
    SELECT 1 FROM category c
    WHERE c.id = NEW.category_id AND c.household_id = NEW.household_id AND c.kind = NEW.kind
  );
    SELECT RAISE(ABORT, 'member không thuộc household này') WHERE NOT EXISTS (
    SELECT 1 FROM member m WHERE m.id = NEW.member_id AND m.household_id = NEW.household_id
  );
END;

CREATE TRIGGER trg_tx_validate_update
    BEFORE UPDATE OF household_id, kind, category_id, member_id
    ON transactions
BEGIN
    SELECT RAISE(ABORT, 'category không thuộc household này hoặc sai kind') WHERE NOT EXISTS (
    SELECT 1 FROM category c
    WHERE c.id = NEW.category_id AND c.household_id = NEW.household_id AND c.kind = NEW.kind
  );
    SELECT RAISE(ABORT, 'member không thuộc household này') WHERE NOT EXISTS (
    SELECT 1 FROM member m WHERE m.id = NEW.member_id AND m.household_id = NEW.household_id
  );
END;

-- Không cho đổi kind của danh mục đã có giao dịch
CREATE TRIGGER trg_category_kind_locked
    BEFORE UPDATE OF kind
    ON category
    WHEN EXISTS (SELECT 1
                 FROM transactions t
                 WHERE t.category_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'danh mục đã có giao dịch, không đổi được kind');
END;

CREATE TRIGGER trg_tx_touch
    AFTER UPDATE
    ON transactions
    WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE transactions SET updated_at = CURRENT_TIMESTAMP WHERE id = NEW.id;
END;

-- ---------------------------------------------------------------------
-- View cho màn Sao kê
-- ---------------------------------------------------------------------
CREATE VIEW v_statement AS
SELECT t.id,
       t.household_id,
       t.occurred_on,
       t.kind,
       CASE t.kind WHEN 'income' THEN t.amount ELSE -t.amount END AS signed_amount,
       t.amount,
       t.note,
       t.created_by,
       t.created_at,
       c.id                                                       AS category_id,
       c.name                                                     AS category_name,
       c.tag,
       c.chip_bg,
       c.chip_fg,
       m.id                                                       AS member_id,
       m.name                                                     AS member_name
FROM transactions t
         JOIN category c ON c.id = t.category_id
         JOIN member m ON m.id = t.member_id
WHERE t.deleted_at IS NULL;