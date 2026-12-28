#!/usr/bin/env bash
set -euo pipefail

ARCH="${1:?arch}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

if [ "$ARCH" = "aarch64" ]; then
  cd "$ROOT"
  cargo run -q -p vleer-fairplay --features convert --bin vleer-fairplay-convert --release -- --platform macos "$ROOT/desktop/FairPlay/macos"
else
  python3 - "$ROOT/desktop/Cargo.toml" <<'P'
import re, sys
path = sys.argv[1]
text = open(path).read()
text, count = re.subn(r"^frameworks = \[.*?^\]\n", "", text, flags=re.S | re.M)
assert count == 1, "could not find the frameworks list"
open(path, "w").write(text)
P
fi
