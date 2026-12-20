#!/usr/bin/env sh
# Build the release binary and run the benchmark (Linux / X11 or Xvfb).
#
#   benchmarks/run_bench.sh <label> [extra bench.py args]
#
# Writes benchmarks/results/<label>-linux-hwaccel-on.json and -off.json.
# Requirements: python3, xdotool, Xvfb (when no $DISPLAY), dbus-daemon (optional).
set -eu
cd "$(dirname "$0")/.."
LABEL="${1:-current}"
[ $# -gt 0 ] && shift
BIN="${BIN:-target/release/mbrowser}"
if [ -z "${SKIP_BUILD:-}" ]; then
  cargo build --release
fi
for HW in on off; do
  python3 benchmarks/bench.py --bin "$BIN" --label "$LABEL" --hwaccel "$HW" \
    --out "benchmarks/results/$LABEL-linux-hwaccel-$HW.json" "$@"
done
python3 benchmarks/compare.py benchmarks/results/*-linux-hwaccel-on.json
