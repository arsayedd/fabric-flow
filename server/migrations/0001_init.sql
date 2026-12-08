-- صنعة: الحسابات والمصانع ودفتر كل مصنع.
--
-- الدفتر (books.data) هو نفس كائن `Db` اللي الواجهة شغّالة عليه، محفوظ
-- JSONB. الحسابات كلها (التكلفة والسكور والجدولة) لسه في الواجهة، فالسيرفر
-- شغلته: مين يقدر يفتح أنهي مصنع، وإن نسخة واحدة بس هي الصح، وإن تعديلين
-- من جهازين مايمسحوش بعض (رقم النسخة `version`).

CREATE TABLE accounts (
  id               TEXT PRIMARY KEY,
  email            TEXT NOT NULL UNIQUE,
  full_name        TEXT NOT NULL,
  phone            TEXT NOT NULL DEFAULT '',
  country_code     TEXT NOT NULL DEFAULT '',
  password_hash    TEXT NOT NULL,
  email_verified   BOOLEAN NOT NULL DEFAULT FALSE,
  terms_accepted_at TIMESTAMPTZ NOT NULL,
  created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE sessions (
  token_hash  TEXT PRIMARY KEY,
  account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  expires_at  TIMESTAMPTZ NOT NULL
);
CREATE INDEX sessions_account ON sessions(account_id);
CREATE INDEX sessions_expires ON sessions(expires_at);

CREATE TABLE workspaces (
  factory_id  TEXT PRIMARY KEY,
  subdomain   TEXT NOT NULL UNIQUE,
  owner_id    TEXT NOT NULL REFERENCES accounts(id),
  -- باقي خانات Workspace زي ما الواجهة بتبعتها (الاسم، النشاط، الموديولات…)
  meta        JSONB NOT NULL,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE workspace_access (
  factory_id  TEXT NOT NULL REFERENCES workspaces(factory_id) ON DELETE CASCADE,
  account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  role        TEXT NOT NULL CHECK (role IN ('owner', 'accountant', 'supervisor')),
  PRIMARY KEY (factory_id, account_id)
);
CREATE INDEX workspace_access_account ON workspace_access(account_id);

CREATE TABLE books (
  factory_id  TEXT PRIMARY KEY REFERENCES workspaces(factory_id) ON DELETE CASCADE,
  data        JSONB NOT NULL,
  version     BIGINT NOT NULL DEFAULT 1,
  updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by  TEXT REFERENCES accounts(id)
);

-- آخر نسخ من كل دفتر — للرجوع لو حصل غلط، مش للمزامنة
CREATE TABLE book_history (
  id          BIGSERIAL PRIMARY KEY,
  factory_id  TEXT NOT NULL REFERENCES workspaces(factory_id) ON DELETE CASCADE,
  version     BIGINT NOT NULL,
  data        JSONB NOT NULL,
  saved_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
  saved_by    TEXT
);
CREATE INDEX book_history_factory ON book_history(factory_id, version DESC);
