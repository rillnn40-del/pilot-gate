#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_ROOT}"

if command -v python3 >/dev/null 2>&1; then
  PYTHON_BIN="python3"
elif command -v python >/dev/null 2>&1; then
  PYTHON_BIN="python"
else
  echo "Error: neither python3 nor python was found in PATH." >&2
  exit 1
fi

run_gate_step() {
  local title="$1"
  shift
  printf '\033[36m==> %s\033[0m\n' "${title}"
  "$@"
}

run_gate_step "1/10 WCAG AA Contrast Audit (74 pairs)" \
  "${PYTHON_BIN}" web/scripts/contrast.py web/src/styles/theme.css

run_gate_step "2/10 Frontend TypeScript Strict Check" \
  npm --prefix web run typecheck

run_gate_step "3/10 Frontend Lint Strict Zero-Warning Check (oxlint)" \
  npm --prefix web run lint

run_gate_step "4/10 Frontend Unit & Stateful Mock Contract Tests" \
  npm --prefix web run test -- --run

run_gate_step "5/10 Frontend Single-Bundle Production Build (Vite 8 Rolldown)" \
  npm --prefix web run build

printf '\033[36m==> 6/10 Verify Strict Single JS + Single CSS Bundle & __CSP_NONCE__ Template\033[0m\n'
"${PYTHON_BIN}" - <<'PY'
import pathlib
import re
import sys

assets_dir = pathlib.Path("web/dist/assets")
index_path = pathlib.Path("web/dist/index.html")

if not assets_dir.is_dir():
    print(f"Missing build output directory: {assets_dir}", file=sys.stderr)
    sys.exit(1)
if not index_path.is_file():
    print(f"Missing build HTML entry: {index_path}", file=sys.stderr)
    sys.exit(1)

js_files = sorted(p for p in assets_dir.rglob("*.js") if p.is_file())
css_files = sorted(p for p in assets_dir.rglob("*.css") if p.is_file())
if len(js_files) != 1 or len(css_files) != 1:
    print(
        f"Single-bundle contract violated in web/dist/assets: expected 1 .js and 1 .css file, "
        f"found {len(js_files)} .js and {len(css_files)} .css.",
        file=sys.stderr,
    )
    sys.exit(1)

html = index_path.read_text(encoding="utf-8")
if "__CSP_NONCE__" not in html:
    print(
        "CSP Nonce contract violated: web/dist/index.html is missing __CSP_NONCE__ placeholder.",
        file=sys.stderr,
    )
    sys.exit(1)

script_tags = re.findall(r"<script\b[^>]*>", html, flags=re.IGNORECASE)
if len(script_tags) < 1:
    print(
        "CSP Nonce contract violated: web/dist/index.html contains zero <script> tags.",
        file=sys.stderr,
    )
    sys.exit(1)

for tag in script_tags:
    if 'nonce="__CSP_NONCE__"' not in tag:
        print(
            f'CSP Nonce contract violated: found <script> tag without nonce="__CSP_NONCE__": {tag}',
            file=sys.stderr,
        )
        sys.exit(1)

print(
    f"\033[32m    Verified: {js_files[0].name} + {css_files[0].name} + "
    f"{len(script_tags)} nonced <script> tag(s)\033[0m"
)
PY

run_gate_step "7/10 Rust Format Check (cargo fmt --check)" \
  cargo fmt --check

run_gate_step "8/10 Rust Clippy Strict Lint (--all-targets -D warnings)" \
  cargo clippy --all-targets -- -D warnings

run_gate_step "9/10 Rust Embedded Single-Binary Build (pilot-gate --features embed-assets)" \
  cargo build --bin pilot-gate --features embed-assets

run_gate_step "10/10 Rust Unit & Integration Test Suite" \
  cargo test

printf '\033[32m==> All Pilot Gate verification steps passed!\033[0m\n'
