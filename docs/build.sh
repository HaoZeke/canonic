#!/usr/bin/env bash
# Build the canonic Sphinx/Shibuya site with embedded Rust API docs.
# Prose: docs/orgmode/*.org → ox-rst → docs/source/*.rst (untracked).
# Rust API: sphinxcontrib-rust → docs/source/crates/** (untracked, Shibuya HTML).
# Usage (from repo root or this directory):
#   ./docs/build.sh
# Optional: CANONIC_DOC_VENV=path  CANONIC_SKIP_ORG_EXPORT=1
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VENV="${CANONIC_DOC_VENV:-$ROOT/.venv-docs}"
REQ="$ROOT/docs/requirements.txt"
SRC="$ROOT/docs/source"
BUILD="$ROOT/docs/build"
DOCS="$ROOT/docs"

if [[ "${CANONIC_SKIP_ORG_EXPORT:-0}" != "1" ]]; then
  echo "==> 0/3 orgmode → RST"
  exported=0
  if command -v emacs >/dev/null 2>&1; then
    echo "    try emacs ox-rst (export.el)"
    if ( cd "$DOCS" && emacs --batch --load export.el ); then
      exported=1
    else
      echo "    emacs export failed; falling back to docs/mkrst.py" >&2
    fi
  fi
  if [[ "$exported" -ne 1 ]]; then
    echo "    docs/mkrst.py (extract #+begin_export rst blocks)"
    python3 "$DOCS/mkrst.py"
  fi
else
  echo "==> 0/3 skip org export (CANONIC_SKIP_ORG_EXPORT=1)"
fi

echo "==> 1/3 ensure Python doc deps in $VENV"
if [[ ! -d "$VENV" ]]; then
  python3 -m venv "$VENV"
fi
# shellcheck disable=SC1091
source "$VENV/bin/activate"
python -m pip install -q --upgrade pip
python -m pip install -q -r "$REQ"

if ! command -v sphinx-rustdocgen >/dev/null 2>&1; then
  echo "==> install sphinx-rustdocgen (needed by sphinxcontrib-rust)"
  if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo required to install sphinx-rustdocgen" >&2
    exit 1
  fi
  cargo install sphinx-rustdocgen --locked
fi


# Optional: refresh measured tutorial transcript when a release binary is present
# (or set CANONIC_REFRESH_TUTORIAL=1 to require it).
if [[ "${CANONIC_REFRESH_TUTORIAL:-0}" == "1" ]] || [[ -x "$ROOT/target/release/canonic" ]]; then
  if [[ -x "$ROOT/target/release/canonic" ]]; then
    echo "==> refresh tutorial session capture"
    "$ROOT/scripts/tutorial-run.sh" --capture "$ROOT/target/release/canonic" >/dev/null
  elif [[ "${CANONIC_REFRESH_TUTORIAL:-0}" == "1" ]]; then
    echo "error: CANONIC_REFRESH_TUTORIAL=1 but target/release/canonic missing" >&2
    exit 1
  fi
fi

echo "==> 2/3 sphinx-build (Shibuya + embedded Rust API) → $BUILD"
rm -rf "$BUILD"
# sphinxcontrib-rust regenerates docs/source/crates/ during this step
sphinx-build -b html -n "$SRC" "$BUILD" 2>&1

if command -v pandoc >/dev/null 2>&1; then
  pandoc -f org -t html5 --standalone docs/404.org -o "$BUILD/404.html"
elif command -v emacs >/dev/null 2>&1; then
  MANUAL_BUILD="$BUILD" emacs --batch -Q docs/404.org --eval "(require 'ox-html)" \
    --eval '(org-export-to-file (quote html) (expand-file-name "404.html" (getenv "MANUAL_BUILD")))'
fi

echo ""
echo "OK: open $BUILD/index.html"
echo "    Rust API: $BUILD/api.html (and $BUILD/crates/…)"
echo "    python3 -m http.server -d $BUILD 8000   # optional"
