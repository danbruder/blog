#!/usr/bin/env bash
# Builds everything the browser loads into dist/:
#   dist/assets/js/elm.js        Elm app (admin + games)
#   dist/assets/js/app.js        small vanilla JS for content pages
#   dist/assets/js/sea/*         three.js Sea scene (ES module, loaded on /sea)
#   dist/assets/js/paintWorklet.js
#   dist/assets/css/app.css      Tailwind
# `--release` optimizes/minifies; without it, builds are fast and readable.
set -euo pipefail
cd "$(dirname "$0")/.."
release=0; [[ "${1:-}" == "--release" ]] && release=1
mkdir -p dist/assets/js dist/assets/css
[[ -d assets/node_modules ]] || (cd assets && npm ci --no-audit --no-fund)

elm_flags=(); esbuild_flags=(); tw_flags=()
if [[ $release == 1 ]]; then elm_flags=(--optimize); esbuild_flags=(--minify); tw_flags=(--minify); fi

(cd frontend && elm make src/Main.elm "${elm_flags[@]}" --output=../dist/assets/js/elm.js | grep -v '^Compiling\|^Success' || true)
test -s dist/assets/js/elm.js

esb=assets/node_modules/.bin/esbuild
if [[ $release == 1 ]]; then
  $esb dist/assets/js/elm.js --minify --allow-overwrite --outfile=dist/assets/js/elm.js --log-level=warning
fi
$esb assets/js/app.js assets/js/paintWorklet.js --bundle --target=es2020 --outdir=dist/assets/js "${esbuild_flags[@]}" --log-level=warning
$esb assets/js/sea/index.js --bundle --format=esm --target=es2020 --outdir=dist/assets/js/sea "${esbuild_flags[@]}" --log-level=warning

(cd assets && node_modules/.bin/tailwindcss --config=tailwind.config.js --input=css/app.css --output=../dist/assets/css/app.css "${tw_flags[@]}" 2>&1 | grep -v 'Done in\|Rebuilding\|browserslist\|npx update-browserslist\|caniuse-lite\|^$' || true)
test -s dist/assets/css/app.css
