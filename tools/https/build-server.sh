#!/bin/bash
# Build a private DAV test server without using the system Apache or user config.
set -euo pipefail
test "$#" = 1 || { echo "Usage: $0 EMPTY_TEMP_DIR" >&2; exit 2; }
work="$(cd "$1" && pwd -P)"
root="$(cd "$(dirname "$0")/../.." && pwd -P)"
[[ "$work" != *' '* && -z "$(ls -A "$work")" ]] || { echo 'Use an empty directory with no spaces in the path.' >&2; exit 2; }
cd "$work"
export HOME="$work" PATH=/usr/bin:/bin LC_ALL=C CFLAGS="-O2 -fPIC"
unset CPATH LIBRARY_PATH LD_LIBRARY_PATH PKG_CONFIG_PATH DYLD_LIBRARY_PATH
prefix="$work/server"
jobs="${JOBS:-4}"
obtain() {
    local url="$1" digest="$2" file="${1##*/}"
    if [[ -n "${SVN_DOWNLOADS:-}" && -f "$SVN_DOWNLOADS/$file" ]]; then
        cp "$SVN_DOWNLOADS/$file" "$file"
    elif ! curl -qfsSL --proto '=https' --retry 3 --retry-all-errors --max-time 300 "$url" -o "$file"; then
        [[ "$url" = https://downloads.apache.org/* ]] || return 1
        curl -qfsSL --proto '=https' --max-time 300 "https://archive.apache.org/dist/${url#https://downloads.apache.org/}" -o "$file"
    fi
    echo "$digest  $file" | shasum -a 256 -c -
    if [[ "$file" == *.zip ]]; then unzip -q "$file"; else tar -xf "$file"; fi
}
while read -r os digest url; do
    [[ "$os" = unix ]] || continue
    case "${url##*/}" in
        apr*.tar.bz2|subversion*.tar.bz2|openssl*.tar.gz|sqlite*.zip) obtain "$url" "$digest" ;;
    esac
done < "$root/packaging/sources.lock"
obtain https://downloads.apache.org/httpd/httpd-2.4.72.tar.bz2 da1f6afbe82a8f4425a0b1990c7faf1f8dc0432e12ed540680c6d9054ec37051
obtain https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.50/pcre2-10.50.tar.gz 6b82c13aec938cc8187e31d067277160ebd2262524c3ecd2dbf392511d623e4d

install_package() (
    cd "$1"
    shift
    ./configure --prefix="$prefix" "$@"
    make -j"$jobs"
    make install
)
install_package apr-1.7.6
install_package apr-util-1.6.6 --with-apr="$prefix" --disable-util-dso --without-berkeley-db \
    --without-pgsql --without-mysql --without-sqlite3 --without-odbc
install_package pcre2-10.50 --disable-shared
(
    cd openssl-3.6.5
    perl Configure --prefix="$prefix" --libdir=lib no-shared no-module no-dso no-engine no-apps no-tests no-docs
    make -j"$jobs" build_libs
    make install_dev
)
install_package httpd-2.4.72 --with-apr="$prefix" --with-apr-util="$prefix" \
    --with-pcre="$prefix/bin/pcre2-config" --with-ssl="$prefix" --with-mpm=prefork \
    --enable-so --enable-mods-static=few --enable-dav=static --enable-ssl=static \
    --enable-auth-basic=static --enable-authn-file=static --enable-authz-user=static
(
    cd subversion-1.15.0
    ./configure --prefix="$prefix" --with-apxs="$prefix/bin/apxs" \
        --with-apr="$prefix" --with-apr-util="$prefix" --without-serf \
        --with-sqlite="$work/sqlite-amalgamation-3550000/sqlite3.c" \
        --with-utf8proc=internal --with-lz4=internal --without-berkeley-db --without-sasl \
        --without-gpg-agent --without-kwallet --without-gnome-keyring --disable-keychain --disable-nls \
        --without-libmagic --without-jdk --without-swig-perl --without-swig-ruby --without-swig-python
    make -j"$jobs" mod_dav_svn
    make -j"$jobs" install-ramod-lib
    make install-mods-shared
)
