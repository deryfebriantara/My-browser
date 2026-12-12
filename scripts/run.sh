#!/usr/bin/env bash
# Build the app bundle and open it.
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/bundle.sh
open dist/Nesaia.app
