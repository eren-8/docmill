#!/bin/sh
# Builds quickly, then scores accuracy. Usage: eval/check.sh <corpus folder>
# Windows virus scanners sometimes lock new files for a moment, so building is retried.
for k in 1 2 3 4; do
  out=$(cargo build --profile quick -j 8 2>&1) && break
  echo "$out" | grep -qE 'os error (32|5)' || { echo "$out" | grep -A12 '^error'; exit 1; }
done
echo "$out" | grep -A8 '^warning: [^`]' | head -30
python eval/score.py "$1" "$PWD/target/quick/docmill"
