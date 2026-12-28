#!/usr/bin/env bash
# Builds the static site into dist/ and checks it against the free-plan limits of Cloudflare Pages
# (25 MiB per file, 20,000 files). The result works from any sub-path, so it also suits GitHub Pages.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$ROOT_DIR/dist"
MARKER="$OUT_DIR/.virtual-taiwan-build"
WASM_BIN="${CARGO_TARGET_DIR:-$ROOT_DIR/target}/wasm32-unknown-unknown/wasm-release/tw_render.wasm"
MAX_FILE_BYTES=$((25 * 1024 * 1024))
MAX_FILES=20000

cd "$ROOT_DIR"

if [[ ! -f assets/map/index.json ]]; then
  echo "[build_web] ERROR: assets/map is missing. Bake it first (see README.md, tools/bake_tw/bake_taiwan.py)." >&2
  exit 1
fi

# The JS glue only works with the exact wasm-bindgen version of Cargo.lock.
WANT="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/[^0-9.]/, "", $3); print $3; exit }' Cargo.lock)"
HAVE="$(wasm-bindgen --version 2>/dev/null | awk '{ print $2 }' || true)"
if [[ "$HAVE" != "$WANT" ]]; then
  echo "[build_web] ERROR: wasm-bindgen-cli $WANT is required (found: ${HAVE:-none})." >&2
  echo "Install it with: cargo install wasm-bindgen-cli --version $WANT --locked" >&2
  exit 1
fi

echo "[build_web] Building tw_render (profile=wasm-release)..."
cargo build --locked --profile wasm-release --target wasm32-unknown-unknown -p tw_render
# The linker wraps every export like this when it believes that nobody runs the static constructors. All of them then
# run again in each call from JavaScript, which once took more than half of every frame (run_constructors_once in main.rs).
if LC_ALL=C grep -aq '\.command_export' "$WASM_BIN"; then
  echo "[build_web] ERROR: the module runs its static constructors in every call from JavaScript." >&2
  exit 1
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/virtual-taiwan-web.XXXXXX")"
trap 'rm -rf -- "$STAGE"' EXIT
echo "[build_web] Running wasm-bindgen $HAVE..."
wasm-bindgen --out-dir "$STAGE" --target web --no-typescript --remove-name-section --remove-producers-section "$WASM_BIN"
if command -v wasm-opt >/dev/null 2>&1; then
  echo "[build_web] Running wasm-opt -Oz..."
  if wasm-opt --all-features -Oz -o "$STAGE/opt.wasm" "$STAGE/tw_render_bg.wasm"; then
    mv "$STAGE/opt.wasm" "$STAGE/tw_render_bg.wasm"
  else
    echo "[build_web] wasm-opt failed (too old?); continuing with the unoptimized module"
  fi
fi
RAW_BYTES="$(wc -c < "$STAGE/tw_render_bg.wasm" | tr -d ' ')"
BUILD_ID="$(cksum "$STAGE/tw_render_bg.wasm" | cut -d' ' -f1)"
gzip -9 -n "$STAGE/tw_render_bg.wasm"

sed "s/__BUILD_ID__/$BUILD_ID/" web/index.html > "$STAGE/index.html"
cp web/_headers "$STAGE/_headers"
touch "$STAGE/.nojekyll" "$STAGE/.virtual-taiwan-build"
mkdir -p "$STAGE/assets"
cp -R assets/map "$STAGE/assets/map"
# External models, and their list, because a browser cannot look into a folder.
mkdir -p "$STAGE/assets/cc0_packs"
python3 - assets/cc0_packs "$STAGE/assets/cc0_packs" <<'PY'
import json, pathlib, shutil, sys
source, target = map(pathlib.Path, sys.argv[1:])
models = sorted(p for p in source.glob("*") if p.suffix in (".glb", ".vrm"))
for p in models:
    shutil.copyfile(p, target / p.name)
(target / "index.json").write_text(json.dumps([p.name for p in models]))
print(f"[build_web] {len(models)} external models")
PY

if [[ -d "$OUT_DIR" && ! -f "$MARKER" && -n "$(ls -A "$OUT_DIR")" ]]; then
  echo "[build_web] ERROR: $OUT_DIR exists but was not created by this script; move it away first." >&2
  exit 1
fi
# mktemp creates a private directory; GitHub Pages needs world-readable files.
find "$STAGE" -type d -exec chmod 755 {} +
find "$STAGE" -type f -exec chmod 644 {} +
mkdir -p "$OUT_DIR"
rsync -a --delete "$STAGE/" "$OUT_DIR/"

FILES="$(find "$OUT_DIR" -type f | wc -l | tr -d ' ')"
LARGEST="$(find "$OUT_DIR" -type f -exec wc -c {} + | awk '$2 != "total" && $1 > m { m = $1; f = $2 } END { print m, f }')"
TOTAL="$(find "$OUT_DIR" -type f -exec wc -c {} + | awk '$2 != "total" { s += $1 } END { print s }')"
mib() { awk -v b="$1" 'BEGIN { printf "%.2f MiB", b / 1048576 }'; }
echo "[build_web] wasm: $(mib "$RAW_BYTES") raw, $(mib "$(wc -c < "$OUT_DIR/tw_render_bg.wasm.gz")") gzip"
echo "[build_web] dist/: $FILES files, $(mib "$TOTAL"); largest $(mib "${LARGEST%% *}") (${LARGEST#* })"
if (( ${LARGEST%% *} > MAX_FILE_BYTES || FILES > MAX_FILES )); then
  echo "[build_web] ERROR: exceeds the Cloudflare Pages free plan (25 MiB per file, $MAX_FILES files)." >&2
  exit 1
fi
echo "[build_web] OK. Try it with: python3 -m http.server 8080 --directory dist"
