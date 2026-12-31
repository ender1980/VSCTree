#!/bin/bash
# Rebuild everything private to the test, or reuse an existing development build.
set -euo pipefail
cd "$(dirname "$0")/../.."
work="$(mktemp -d /tmp/vsctree-https.XXXXXXXX)"
trap 'rm -rf -- "$work"' EXIT

if [[ -z "${VSCTREE_DAV_SVN_BIN:-}" ]]; then
    HOME="$work" python3 -I -B packaging/build_svn.py | tee "$work/client.log"
    export VSCTREE_DAV_SVN_BIN="$(tail -n 1 "$work/client.log")/bin"
fi
bin="$(cd "$VSCTREE_DAV_SVN_BIN" && pwd -P)"
export VSCTREE_DAV_SVN_BIN="$bin"
if [[ -z "${VSCTREE_DAV_SERVER:-}" ]]; then
    echo 'Building isolated Apache and mod_dav_svn…'
    mkdir "$work/build"
    export SVN_DOWNLOADS="${SVN_DOWNLOADS:-$bin/../../downloads}"
    if ! bash tools/https/build-server.sh "$work/build" >"$work/build.log" 2>&1; then
        tail -n 30 "$work/build.log" >&2
        exit 1
    fi
    export VSCTREE_DAV_SERVER="$work/build/server"
fi
cargo test --locked --offline -p vsctree --test https -- --ignored --exact isolated_svn_https
if [[ "$(uname -s)" == Darwin ]]; then
    cargo test --locked --offline -p vsctree --bin vsctree -- --ignored --exact ui_tests::keychain::private_keychain_checkout --nocapture
fi
