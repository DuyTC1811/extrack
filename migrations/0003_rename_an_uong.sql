-- Migration number: 0003 	 2026-12-05T00:00:00.000Z
-- Đổi danh mục mặc định 'Chợ & ăn uống' thành 'Ăn uống' cho các sổ đã có.
-- Bỏ qua sổ đã có sẵn danh mục mã AN_UONG (tránh đụng UNIQUE (household_id, name_key)).
UPDATE category
SET name     = 'Ăn uống',
    name_key = 'AN_UONG',
    tag      = 'ĂU'
WHERE name_key = 'CHO_AN_UONG'
  AND NOT EXISTS (SELECT 1 FROM category c2
                  WHERE c2.household_id = category.household_id AND c2.name_key = 'AN_UONG');
