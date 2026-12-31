#!/bin/bash
# Open a real local Git worktree without sharing the normal VSCTree preferences.
set -eu
root="$(cd "$(dirname "$0")/.." && pwd -P)"
app="$root/dist/VSCTree.app/Contents/MacOS/vsctree"
lab="$root/local-git"
case "${1:-A}" in
    ""|A) wc="$lab/A" ;;
    B) wc="$lab/B" ;;
    *) echo "Usage: $0 [A|B]" >&2; exit 2 ;;
esac
if [ ! -x "$app" ] || [ ! -d "$wc/.git" ]; then
    echo "请按 docs/git.md 准备 VSCTree.app 和本地 Git 样例。" >&2
    exit 1
fi
export VSCTREE_HOME="$lab/settings"
exec "$app" "$wc"
