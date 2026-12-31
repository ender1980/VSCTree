#!/bin/bash
# Requires a VSCTree DMG with adjacent checksum and a trusted r7 demo hotcopy.
# Uses only tools present on macOS and the contents of the disk image.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
release=0
if [[ "${1:-}" = --release ]]; then
    release=1
    shift
fi
if [[ $# -ne 2 || ! -f "$1" || ! -f "$1.sha256" || ! -f "$2/db/current" ]]; then
    echo "Usage: $0 [--release] VSCTree.dmg DEMO_REPOSITORY_HOTCOPY" >&2
    exit 2
fi
test "$(uname -m)" = arm64
echo "macOS $(sw_vers -productVersion) $(uname -m)"
dmg="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
expected="$(awk 'NR == 1 {print $1}' "$dmg.sha256")"
test "$(shasum -a 256 "$dmg" | awk '{print $1}')" = "$expected"
codesign --verify --strict "$dmg"
developer_id() {
    local details
    details="$(codesign --display --verbose=4 "$1" 2>&1)"
    if [[ "$details" != *"Authority=Developer ID Application:"* ||
          "$details" != *"Timestamp="* || "$details" != *"TeamIdentifier=$team"* ]]; then
        echo "Expected timestamped Developer ID Application signature from the same team on $1" >&2
        exit 1
    fi
    if [[ "$1" != "$dmg" && "$details" != *"(runtime)"* ]]; then
        echo "Expected hardened runtime on $1" >&2
        exit 1
    fi
}
if [[ $release = 1 ]]; then
    team="$(codesign --display --verbose=4 "$dmg" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
    [[ "$team" =~ ^[A-Z0-9]{10}$ ]] || { echo 'Missing Developer ID team on disk image' >&2; exit 1; }
    developer_id "$dmg"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
else
    echo 'Local install test only. Developer ID and Gatekeeper checks are disabled.'
fi
work="$(mktemp -d /private/tmp/vsctree-install.XXXXXXXX)"
mounted=0
cleanup() {
    if [[ $mounted = 1 ]]; then
        hdiutil detach "$work/media" >/dev/null || return 1
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
mkdir "$work/media" "$work/empty" "$work/home" "$work/config" "$work/安装 演练"
hdiutil attach -readonly -nobrowse -mountpoint "$work/media" "$dmg" >/dev/null
mounted=1
app="$work/安装 演练/VSCTree.app"
ditto "$work/media/VSCTree.app" "$app"
hdiutil detach "$work/media" >/dev/null
mounted=0
codesign --verify --deep --strict "$app"
contents="$app/Contents"
test -s "$contents/Resources/cert.pem"
test -s "$contents/Resources/Licenses/subversion-1.15.0-NOTICE"
main="$contents/MacOS/vsctree"
cli="$contents/Helpers/svn"
for item in "$main" "$cli" "$contents/Helpers/svnversion"; do
    if [[ "$item" = */svnversion && ! -x "$item" && $release = 0 ]]; then
        # Legacy packages before 0.1.5 did not include svnversion.
        version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")"
        [[ "$version" =~ ^0\.1\.[0-4]$ ]] || { echo 'Missing bundled svnversion' >&2; exit 1; }
        continue
    fi
    test -x "$item"
    codesign --verify --strict "$item"
    if [[ $release = 1 ]]; then developer_id "$item"; fi
done
if [[ $release = 1 ]]; then
    spctl --assess --type execute --verbose=2 "$app"
    echo "Gatekeeper accepted both the disk image and installed app for team $team"
fi
isolated() {
    env -i HOME="$work/home" CFFIXED_USER_HOME="$work/home" LANG=en_US.UTF-8 \
        PATH="$work/empty" VSCTREE_HOME="$work/config" "$@"
}
client() {
    isolated "$cli" "$1" --non-interactive --no-auth-cache --config-dir "$work/config/cli" \
        --username tester "${@:2}"
}
probe="$(isolated "$main" --probe)"
[[ "$probe" = *"SVN 1.15.0"* && "$probe" = *"$cli" ]]
echo "Relocated application uses its bundled SVN after unmount"
# Only write to a private, hook-free copy. Reject symlinks before copying.
test -z "$(find "$2/" -type l -print -quit)"
ditto "$2" "$work/repo"
mv "$work/repo/hooks" "$work/unused-hooks"
mkdir "$work/repo/hooks"
url="file://$work/repo/trunk"
test "$(client info --show-item revision -- "$url")" = 7
a="$work/工作 副本 A"
b="$work/工作 副本 B"
for wc in "$a" "$b"; do
    client checkout -q --compatible-version 1.8 --store-pristine yes --ignore-externals -- "$url" "$wc"
    info="$(client info --xml -- "$wc")"
    [[ "$info" = *'<wc-format>31</wc-format>'* && "$info" = *'<store-pristine>yes</store-pristine>'* ]]
    isolated "$main" --status "$wc" | grep -Fxq '0 changes, 0 conflicts'
done
test "$(client propget svn:mime-type -- "$a/Player.cs")" = application/octet-stream
printf 'commit only this file\n' >> "$a/notes.txt"
cp "$a/src/Logic.cs" "$work/expected"
printf '\n// 保留本地修改\n' >> "$a/src/Logic.cs"
printf '\n// 保留本地修改\n' >> "$work/expected"
isolated "$main" --status "$a" | grep -Fxq '2 changes, 0 conflicts'
client commit -q --depth empty -m '只提交已选文件' -- "$a/notes.txt"
client update -q --ignore-externals -- "$b"
cmp "$a/notes.txt" "$b/notes.txt"
cmp "$work/expected" "$a/src/Logic.cs"
client cat -r 7 -- "$url/src/Logic.cs" | cmp - "$b/src/Logic.cs"
client cat -- "$url/src/Logic.cs" | cmp - "$b/src/Logic.cs"
test "$(client info --show-item revision -- "$url")" = 8
isolated "$main" --status "$a" | grep -Fxq '1 changes, 0 conflicts'
isolated "$main" --status "$b" | grep -Fxq '0 changes, 0 conflicts'
if [[ -x "$contents/Helpers/svnversion" ]]; then
    isolated "$main" --status "$a" | grep -Fx 'Mixed r7–r8'
    isolated "$main" --status "$b" | grep -Fx 'Working copy r8'
fi
echo 'PASS • two format-31 checkouts with pristines, r8 private selective commit, update, excluded edit retained'
