#!/bin/bash
# Use the bundled client and an isolated settings directory for the demo.
set -eu
root="$(cd "$(dirname "$0")/.." && pwd -P)"
app="$root/dist/VSCTree.app/Contents/MacOS/vsctree"
lab="$root/local-svn"
case "${1:-A}" in
    A|B) wc="$lab/${1:-A}" ;;
    *) echo "Usage: $0 [A|B]" >&2; exit 2 ;;
esac
if [ ! -x "$app" ] || [ ! -d "$wc/.svn" ]; then
    echo "请先按 docs/local-lab.md 准备 VSCTree.app 和本地样例。" >&2
    exit 1
fi
export VSCTREE_HOME="$lab/settings"
exec "$app" "$wc"
