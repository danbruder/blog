# Build: frontend (Elm, esbuild, Tailwind) then the Rust server, which
# embeds dist/ and static/ (build.rs). Tuned like jumpy for build speed:
# npm, Elm and Rust dependencies each get a cached layer, and the release
# profile skips LTO.
FROM rust:1-bookworm AS build
ARG TARGETARCH=amd64
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
 && apt-get install -y --no-install-recommends nodejs unzip \
 && rm -rf /var/lib/apt/lists/* \
 && curl -fsSL https://github.com/elm/compiler/releases/download/0.19.1/binary-for-linux-64-bit.gz \
      | gunzip > /usr/local/bin/elm \
 && chmod +x /usr/local/bin/elm
WORKDIR /app

# DuckDB CLI, only for the one-time import of the old analytics.duckdb.
RUN curl -fsSL -o /tmp/duckdb.zip https://github.com/duckdb/duckdb/releases/download/v1.4.3/duckdb_cli-linux-${TARGETARCH}.zip \
 && unzip -o /tmp/duckdb.zip -d /usr/local/bin && rm /tmp/duckdb.zip && /usr/local/bin/duckdb --version

# Country lookups: DB-IP's free country file (CC BY 4.0), this month's or
# last month's. Without it, countries show as unknown.
RUN mkdir -p /geo && for m in $(date -u +%Y-%m) $(date -u -d "$(date -u +%Y-%m-15) -1 month" +%Y-%m); do \
      curl -fsSL -o /tmp/geo.gz "https://download.db-ip.com/free/dbip-country-lite-$m.mmdb.gz" \
      && gunzip -c /tmp/geo.gz > /geo/geo.mmdb && break; \
    done; rm -f /tmp/geo.gz; ls -la /geo

# npm packages in their own layer.
COPY assets/package.json assets/package-lock.json assets/
RUN cd assets && npm ci --no-audit --no-fund

# Elm packages in their own layer.
COPY frontend/elm.json frontend/elm.json
RUN cd frontend && mkdir -p src \
 && printf 'module Main exposing (main)\nimport Browser\nimport Http\nimport Json.Decode\nimport Time\nimport Url\nimport Svg\nimport Html\nmain = Html.text ""\n' > src/Main.elm \
 && elm make src/Main.elm --output=/dev/null && rm -rf src

# Rust dependencies, compiled once and cached until Cargo.lock changes.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs && echo 'fn main() {}' > build.rs \
 && cargo build --release --locked \
 && rm -rf src build.rs target/release/.fingerprint/blog-* target/release/build/blog-* target/release/deps/blog-*

COPY scripts scripts
COPY frontend frontend
COPY assets assets
COPY templates templates
COPY content content
RUN bash scripts/build-frontend.sh --release

COPY build.rs ./
COPY static static
COPY src src
# COPY keeps old mtimes, which can look older than the stub above: touch so
# cargo rebuilds (and re-runs build.rs, which embeds dist/ and static/).
ENV BLOG_SKIP_FRONTEND_BUILD=1
RUN touch build.rs src/main.rs && cargo build --release --locked \
 && cp target/release/blog /usr/local/bin/blog \
 && strings /usr/local/bin/blog | grep -q 'assets/js/sea/index.js' || (echo 'frontend not embedded' && exit 1)

# Run: small Debian with the binary, the DuckDB CLI and the country file.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /data && chown nobody /data
COPY --from=build /usr/local/bin/blog /usr/local/bin/blog
COPY --from=build /usr/local/bin/duckdb /usr/local/bin/duckdb
COPY --from=build /geo/ /usr/share/blog/
# `nobody`, like the Elixir image: the files on /data stay owned by the
# same user, so either image can run against them (rollback included).
USER nobody
ENV PORT=4000 DATABASE_PATH=/data/app.db RUST_LOG=info
EXPOSE 4000
VOLUME /data
CMD ["blog"]
