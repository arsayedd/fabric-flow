-- كود استرجاع كلمة السر: واحد لكل حساب، بيتخزّن متشفّر، وبيعيش ١٥ دقيقة
-- وبخمس محاولات بس.
CREATE TABLE password_resets (
  account_id  text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  code_hash   text NOT NULL,
  expires_at  timestamptz NOT NULL,
  attempts    int NOT NULL DEFAULT 0,
  created_at  timestamptz NOT NULL DEFAULT now()
);
