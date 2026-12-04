-- Migration number: 0002 	 2026-12-03T00:00:00.000Z
-- =====================================================================
--  category.name_key: đổi dữ liệu từ tên lowercase sang mã danh mục (giữ tên cột)
--  Mã danh mục: bỏ dấu, viết hoa, ký tự không phải chữ/số thành '_'
--    'Hoá đơn nhà'   -> 'HOA_DON_NHA'
--    'Chợ & ăn uống' -> 'CHO_AN_UONG'
--  App tính mã bằng util::name_code; bảng chữ dưới đây phải khớp VN_FROM / VN_TO ở src/util.rs.
--  Bảng member giữ name_key (bỏ dấu sẽ làm "Ba" và "Bà" trùng nhau).
-- =====================================================================

-- Tính mã cho từng danh mục: duyệt tên từng ký tự
CREATE TABLE _category_code AS
WITH RECURSIVE
    vn(src, dst) AS (SELECT 'àáảãạăằắẳẵặâầấẩẫậèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵđ'
                                || 'ÀÁẢÃẠĂẰẮẲẴẶÂẦẤẨẪẬÈÉẺẼẸÊỀẾỂỄỆÌÍỈĨỊÒÓỎÕỌÔỒỐỔỖỘƠỜỚỞỠỢÙÚỦŨỤƯỪỨỬỮỰỲÝỶỸỴĐ',
                            'AAAAAAAAAAAAAAAAAEEEEEEEEEEEIIIIIOOOOOOOOOOOOOOOOOUUUUUUUUUUUYYYYYD'
                                || 'AAAAAAAAAAAAAAAAAEEEEEEEEEEEIIIIIOOOOOOOOOOOOOOOOOUUUUUUUUUUUYYYYYD'),
    walk(id, household_id, name, i, out) AS (
        SELECT id, household_id, name, 1, '' FROM category
        UNION ALL
        SELECT w.id, w.household_id, w.name, w.i + 1,
               w.out || CASE
                   WHEN instr(vn.src, substr(w.name, w.i, 1)) > 0
                       THEN substr(vn.dst, instr(vn.src, substr(w.name, w.i, 1)), 1)
                   WHEN substr(w.name, w.i, 1) GLOB '[A-Za-z0-9]' THEN upper(substr(w.name, w.i, 1))
                   WHEN unicode(substr(w.name, w.i, 1)) BETWEEN 768 AND 879 THEN '' -- dấu rời (NFD)
                   ELSE ' '
                   END
        FROM walk w, vn
        WHERE w.i <= length(w.name)
    ),
    -- Gộp khoảng trắng liên tiếp rồi thay bằng '_'
    code(id, household_id, code) AS (
        SELECT id, household_id,
               replace(replace(replace(replace(replace(trim(out), '     ', ' '), '   ', ' '), '  ', ' '), '  ', ' '), ' ', '_')
        FROM walk
        WHERE i = length(name) + 1
    )
-- Hai tên khác nhau ra cùng mã (VD "Y tế" và "Y-tế") → dòng sau thêm hậu tố _id
SELECT id,
       CASE WHEN row_number() OVER (PARTITION BY household_id, code ORDER BY id) > 1 OR code = ''
                THEN ltrim(code || '_' || id, '_')
            ELSE code END AS code
FROM code;

-- Bước 1 đặt mã tạm duy nhất, bước 2 gán mã thật → không đụng UNIQUE giữa chừng
UPDATE category SET name_key = '~' || id;
UPDATE category SET name_key = (SELECT code FROM _category_code c WHERE c.id = category.id);

DROP TABLE _category_code;
