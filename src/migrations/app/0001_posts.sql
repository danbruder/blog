-- The posts table exactly as the Elixir app's Ecto migration created it
-- (ecto_sqlite3), so either app can run against a database the other made.
-- On the production database this is a no-op: the table already exists.
CREATE TABLE IF NOT EXISTS "posts" (
  "id" INTEGER PRIMARY KEY AUTOINCREMENT,
  "title" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "body" TEXT DEFAULT '' NOT NULL,
  "kind" TEXT DEFAULT 'post' NOT NULL,
  "published" INTEGER DEFAULT true NOT NULL,
  "category" TEXT,
  "tags" TEXT,
  "published_at" TEXT,
  "inserted_at" TEXT NOT NULL,
  "updated_at" TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS "posts_slug_index" ON "posts" ("slug");
CREATE INDEX IF NOT EXISTS "posts_kind_published_published_at_index" ON "posts" ("kind", "published", "published_at");
