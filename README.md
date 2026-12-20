# danbruder.com

One Rust binary (axum, rusqlite, askama) serving the blog, built and
deployed the same way as jumpy and up.

- **Public pages** (everything search engines index: home, writing, notes,
  posts, podcasts, projects, feeds, sitemap) are server-rendered HTML from
  `templates/`, with a little vanilla JS in `assets/js/app.js` (theme,
  highlighting, kudos, the page-view beacon and "reading now" heartbeat).
- **Apps** (`/admin`, `/games/snake`, `/games/sand`) are one Elm app in
  `frontend/`, mounted by the server-rendered shell.
- **The Sea** (`/sea`) is three.js in `assets/js/sea/`, talking to
  `/ws/sea`.

## Data

Both files live on the `/data` volume.

- `app.db`: posts, in the exact table the Elixir app created (Ecto's
  `schema_migrations` and `oban_jobs` are left untouched, so the old image
  can still run against it). Our migrations are tracked in
  `_rust_migrations`.
- `analytics.db`: page views and kudos. On first start, the old
  `analytics.duckdb` is imported once with the DuckDB CLI: copied, exported,
  loaded into a staging table and checked against a fingerprint (row
  counts, per-day counts, sums, nulls, text bytes) before anything is
  committed. A failed check changes nothing, shows on the admin analytics
  page, and retries on the next start. The `.duckdb` file is never written.

## Develop

```bash
scripts/dev.sh                  # http://localhost:4000, admin password "admin"
cargo test                      # set DUCKDB_BIN to run the import end to end
cd frontend && elm-test
```

Debug builds read `dist/` and `static/` from disk, so Elm/JS/CSS edits
never recompile Rust. Release builds (`cargo build --release`) run
`scripts/build-frontend.sh --release` and embed everything.

## Configuration

Same variables as the Elixir app: `DATABASE_PATH`, `SECRET_KEY_BASE`
(32+ chars), `PHX_HOST`, `PORT`, `ADMIN_PASSWORD`, `MCP_API_TOKEN`,
`RESEND_API_KEY`, `RESEND_FROM_EMAIL`, `KUDOS_DIGEST_TO_EMAIL`. New:

- `ANALYTICS_DB_PATH` (default: `analytics.db` next to `app.db`)
- `ANALYTICS_PATH` (the old DuckDB file to import; default
  `analytics.duckdb` next to `app.db`), `DUCKDB_BIN`
- `GEO_DB` (DB-IP country file; the image ships one)
- `ROBOTS_NOINDEX=1` for a shadow copy: noindex headers and meta, and no
  kudos digest email.

## MCP server

`POST /mcp` with `Authorization: Bearer $MCP_API_TOKEN`: JSON-RPC 2.0 over
plain HTTP with the same tools as before (`list_posts`, `get_post`,
`create_post`, `update_post`, `publish_post`, `unpublish_post`,
`delete_post`, `preview_post`).

## Deploy

Push to `main`: CI runs clippy, tests and the Elm build; the litehouse
workflow builds `ghcr.io/danbruder/blog` and tells litehouse to deploy app
`blog`. The container runs as `nobody`, like the Elixir image, so the files
on `/data` keep the same owner and the previous image stays a working
rollback.
