#!/bin/bash
# AppKit checks use only our own window and a disposable SVN repository.
set -euo pipefail
cd "$(dirname "$0")/.."
test "$(uname -s)" = Darwin || { echo 'Requires a macOS desktop'; exit 1; }
lab="$(mktemp -d /private/tmp/vsctree-appkit.XXXXXXXX)"
trap 'rm -rf -- "$lab"' EXIT
export VSCTREE_TEST_SVN="${VSCTREE_TEST_SVN:-$PWD/dist/VSCTree.app/Contents/Helpers/svn}"
test -x "$VSCTREE_TEST_SVN"
export VSCTREE_TEST_SVNLOOK="${VSCTREE_TEST_SVNLOOK:-$(command -v svnlook)}"
export VSCTREE_TEST_SVNADMIN="${VSCTREE_TEST_SVNADMIN:-$(command -v svnadmin)}"
cargo run --locked --offline --release -p vsctree-svn --example local_lab -- "$lab/demo"
clang -O1 -fobjc-arc -Wall -Werror -fblocks -mmacosx-version-min=13.0 \
    -c tools/appkit-lab.m -o "$lab/lab.o"
# Never replace the release executable or inject the harness into an installed app.
cargo rustc --locked --offline --release -p vsctree --bin vsctree \
    --target-dir target/appkit-lab -- -C "link-arg=$lab/lab.o"
python3 -I -B tools/appkit-lab.py "$lab" target/appkit-lab/release/vsctree
"$VSCTREE_TEST_SVNADMIN" verify --quiet "$lab/demo/repository"
echo "PASS svnadmin verify r0-r10"
