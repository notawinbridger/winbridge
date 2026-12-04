#!/bin/sh
# Generate the self-contained installer from installer.sh.in and the module sources.
# Usage: sh mkinstaller.sh [OUTPUT]   (default: winbridge-kmod-installer.sh)
set -eu
cd "$(dirname "$0")"
out=${1:-winbridge-kmod-installer.sh}
ver=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"$/\1/p' dkms.conf)
[ -n "$ver" ] || { echo "no PACKAGE_VERSION in dkms.conf" >&2; exit 1; }
grep -q "MODULE_VERSION(\"$ver\")" winbridge_binfmt.c || { echo "MODULE_VERSION differs from dkms.conf ($ver)" >&2; exit 1; }
for f in winbridge_binfmt.c wb_pe.h Makefile dkms.conf; do
    if grep -qx WINBRIDGE_EOF "$f"; then echo "$f contains the heredoc delimiter" >&2; exit 1; fi
done
{
    sed '/^@SOURCES@$/,$d' installer.sh.in | sed "s/@VERSION@/$ver/"
    echo '# Module sources, written verbatim by write_sources DIR.'
    echo 'write_sources() {'
    for f in winbridge_binfmt.c wb_pe.h Makefile dkms.conf; do
        printf "cat >\"\$1/%s\" <<'WINBRIDGE_EOF'\n" "$f"
        cat "$f"
        echo WINBRIDGE_EOF
    done
    echo '}'
    sed '1,/^@SOURCES@$/d' installer.sh.in
} >"$out.tmp"
chmod 755 "$out.tmp"
mv "$out.tmp" "$out"
