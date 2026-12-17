#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
VLEER_VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' ../Cargo.toml | head -n1)"
export VLEER_VERSION
exec xcodegen generate "$@"
