#!/bin/bash
# Called in a fresh directory containing verified source archives.
set -euo pipefail
jobs="${JOBS:-4}"
prefix="$PWD/usr"
cross=()
case "${1:-$(uname -s)}" in
    x86_64-linux-musl)
        cross=(--build="$(uname -m)-apple-darwin" --host=x86_64-linux-musl)
        export CC_FOR_BUILD=/usr/bin/cc
        # Runtime tests that configure cannot execute on the build host.
        export apr_cv_process_shared_works=yes apr_cv_mutex_robust_shared=yes
        export apr_cv_tcp_nodelay_with_cork=yes ac_cv_file__dev_zero=yes
        export ac_cv_func_setpgrp_void=yes ac_cv_strerror_r_rc_int=yes
        system_libs=""
        ;;
    Darwin)
        export MACOSX_DEPLOYMENT_TARGET=13.0
        system_libs="-liconv"
        ;;
    Linux)
        system_libs="-lcrypt"
        ;;
    *) exit 1 ;;
esac
# Avoid Homebrew's and Conda's include, library and pkg-config search paths.
export PATH=/usr/bin:/bin
unset CPATH LIBRARY_PATH LD_LIBRARY_PATH PKG_CONFIG_PATH DYLD_LIBRARY_PATH
export LC_ALL=C CFLAGS="-O2 -fPIC"
if [[ ${#cross[@]} -gt 0 ]]; then
    (
        cd expat-2.11.0
        ./configure "${cross[@]}" --prefix="$prefix" --disable-shared \
            --without-xmlwf --without-examples --without-tests --without-docbook
        make -j"$jobs"
        make install
    )
    (
        cd zlib-1.3.2
        CHOST=x86_64-linux-musl ./configure --prefix="$prefix" --static
        make -j"$jobs" libz.a
        make install
    )
fi
(
    cd apr-1.7.6
    ./configure ${cross[@]+"${cross[@]}"} --prefix="$prefix" --disable-shared --enable-static
    make -j"$jobs"
    make install
)
(
    cd apr-util-1.6.6
    if [[ ${#cross[@]} -gt 0 ]]; then cross+=("--with-expat=$prefix"); fi
    ./configure ${cross[@]+"${cross[@]}"} --prefix="$prefix" --with-apr="$prefix" \
        --disable-util-dso --without-berkeley-db --without-pgsql \
        --without-mysql --without-sqlite3 --without-odbc
    grep -Eq 'define APU_HAVE_ICONV[[:space:]]+1' "$PWD/include/apu.h"
    make -j"$jobs"
    make install
)
(
    cd openssl-3.6.5
    # DESTDIR is a staging path only. No plugin search path can reference it.
    if [[ ${#cross[@]} -gt 0 ]]; then
        # OpenSSL embeds the compiler name in its version diagnostics.
        export PATH="$(dirname "$CC"):$PATH"
        export CC=cc
        set -- linux-x86_64
    else
        set --
    fi
    perl Configure "$@" --prefix=/usr --libdir=lib --openssldir=/etc/ssl \
        no-shared no-module no-dso no-engine no-tests no-apps no-docs
    make -j"$jobs" build_libs
    make install_dev DESTDIR="$(dirname "$prefix")"
)
(
    cd serf-1.3.10
    # Static target and source globs mirror upstream SConstruct.
    "${CC:-cc}" -O2 -DNDEBUG -DOPENSSL_NO_STDIO -I. -I"$prefix/include/apr-1" \
        -I"$prefix/include" -c ./*.c auth/*.c buckets/*.c
    "${AR:-ar}" rcs "$prefix/lib/libserf-1.a" ./*.o
    mkdir -p "$prefix/include/serf-1"
    cp serf*.h "$prefix/include/serf-1/"
)
(
    cd subversion-1.15.0
    export LDFLAGS="-L$prefix/lib"
    if [[ ${#cross[@]} -gt 0 ]]; then
        export CPPFLAGS="-I$prefix/include" LDFLAGS="$LDFLAGS -static"
    fi
    # SVN's --enable-static omits APR's transitive libraries when probing
    # Serf. Include the libraries detected on this host (e.g. libuuid on Linux).
    if [[ $(uname -s) == Linux ]]; then
        system_libs="$system_libs $("$prefix/bin/apu-1-config" --libs) $("$prefix/bin/apr-1-config" --libs)"
    fi
    export LIBS="-lssl -lcrypto -lz -lexpat -lpthread -ldl -lm $system_libs"
    ./configure ${cross[@]+"${cross[@]}"} --prefix=/usr --disable-shared --enable-static \
        --with-apr="$prefix" --with-apr-util="$prefix" --with-serf="$prefix" \
        --with-sqlite="$PWD/../sqlite-amalgamation-3550000/sqlite3.c" \
        --with-utf8proc=internal --with-lz4=internal \
        --without-apxs --without-berkeley-db --without-sasl --without-gpg-agent \
        --without-kwallet --without-gnome-keyring --disable-keychain --disable-nls \
        --disable-plaintext-password-storage --without-libmagic --without-jdk \
        --without-swig-perl --without-swig-ruby --without-swig-python || {
        # configure reports missing Serf even for a failed transitive link.
        # Keep the relevant linker diagnostics without dumping the environment.
        grep -E 'undefined reference|cannot find -l|Undefined symbols|ld: ' config.log | tail -10 >&2 || :
        exit 1
    }
    make -j"$jobs" svn svnadmin svnlook svnversion
)
