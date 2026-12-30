#!/bin/sh
# Copies KaTeX and Mermaid, as published on npm, to src/assets/vendor/.
# Versions are pinned exactly. The files are committed; this script only needs
# to run when upgrading.

set -e

KATEX=0.19.4
MERMAID=11.17.2

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
OUT_DIR="$SCRIPT_DIR/../src/assets/vendor"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

cd "$WORK_DIR"
npm pack --silent "katex@$KATEX" "mermaid@$MERMAID" > /dev/null
mkdir katex mermaid
tar -xzf "katex-$KATEX.tgz" -C katex
tar -xzf "mermaid-$MERMAID.tgz" -C mermaid

mkdir -p "$OUT_DIR/katex" "$OUT_DIR/mermaid"
rm -rf "$OUT_DIR/katex/fonts"
cp -R katex/package/dist/katex.min.js katex/package/dist/katex.min.css katex/package/dist/fonts "$OUT_DIR/katex/"
cp mermaid/package/dist/mermaid.min.js "$OUT_DIR/mermaid/"
cp katex/package/LICENSE "$OUT_DIR/katex/"
cp mermaid/package/LICENSE "$OUT_DIR/mermaid/"
