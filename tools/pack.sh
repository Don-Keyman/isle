#!/usr/bin/env bash
# Packs this checkout (tracked and new files, minus ignored ones) for a build on another PC.
# usage: tools/pack.sh <name>  ->  <name>.tar in the folder ISLE_PACK_OUT, or in out/ at the top of the repository
set -euo pipefail
name="${1:?usage: tools/pack.sh <name>}"
root="$(git rev-parse --show-toplevel)"
out="${ISLE_PACK_OUT:-$root/out}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
cd "$root"
git ls-files -co --exclude-standard -z | tar --null --ignore-failed-read -T - -cf "$out/$name.tar"
echo "$out/$name.tar $(stat -c %s "$out/$name.tar") bytes"
