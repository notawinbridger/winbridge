#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
#
# WinBridge installer (command-line tool + kernel module), for any Linux
# distribution. Tested on Arch; package commands known for Arch, Debian,
# Ubuntu, Linux Mint (and LMDE), Fedora, RHEL-likes, openSUSE, Alpine, Void.
#
# It clones the WinBridge git repository (REPO_URL below) as your normal user,
# builds WinBridge from it, and builds the kernel module from its kmod/ folder.
# This one file is all you need; read it before running it, it runs as root.
#
# Usage: sudo sh install.sh [install|uninstall|status] [options]
#
#   install      build WinBridge, build and load the module, load it at boot (default)
#   uninstall    remove the module and the WinBridge files this installer installed
#   status       show what is installed; needs no root
#   --yes        do not ask before changing the system
#   --no-winbridge   only install the kernel module (it then uses plain Wine)
#   --reinstall  rebuild WinBridge even if this version is installed
#   --repo URL   git repository of WinBridge (default below, REPO_URL)
#   --ref REF    tag or branch to build (default: main)
#   --prefix DIR where WinBridge goes (default /usr/local)
#   --no-dkms    build the module only for the running kernel, even if dkms
#                is present (then re-run the installer after kernel updates)
#   --interpreter PATH   WinBridge's handler, if installed elsewhere
#
# What the module does: it recognises Windows PE programs and *.msi files at
# exec time (./program.exe) and starts them with WinBridge if it is installed,
# otherwise with plain Wine (wine program.exe, wine msiexec /i package.msi).
# Windows code always runs in Wine; the kernel only recognises and dispatches.
# Without Wine or WinBridge installed the module does nothing.
#
# If the module ever stops a system from booting, add
#   module_blacklist=winbridge_binfmt
# to the kernel command line (GRUB: press e on the entry), then uninstall.

set -eu
umask 022  # installed files must stay readable even under a strict root umask

NAME=winbridge-binfmt
MOD=winbridge_binfmt
SRC=  # /usr/src/winbridge-binfmt-<version>, set from the clone's dkms.conf
WB_TMP=
LOAD_CONF=/etc/modules-load.d/winbridge.conf
OPT_CONF=/etc/modprobe.d/winbridge.conf
DEFAULT_INTERP=/usr/local/bin/winbridge-exec
REPO_URL="https://github.com/notawinbridger/winbridge.git"
REPO_REF=main
PREFIX=/usr/local
RUST_MIN=1.89
MANIFEST=/var/lib/winbridge-installer/installed-files
SYSFS=/sys  # tests point this elsewhere
# Must equal the "wine" default in winbridge_binfmt.c (checked by test/installer_test.sh).
DEFAULT_WINE=/usr/bin/wine:/usr/local/bin/wine:/opt/wine-stable/bin/wine:/opt/wine-staging/bin/wine:/opt/wine-devel/bin/wine
KVER=$(uname -r)
YES=0
WITH_WB=1
REINSTALL=0
USE_DKMS=1
INTERP=
WINE_LIST=$DEFAULT_WINE

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
# How to call this script again (it may have been piped into sh).
self() { case ${0##*/} in sh | ash | dash | bash) echo "install.sh" ;; *) echo "$0" ;; esac; }

# Works when stdin is a pipe (curl ... | sh), too.
ask() {
    [ "$YES" = 1 ] && return 0
    printf '%s [y/N] ' "$1"
    read -r answer </dev/tty || return 1
    case $answer in y | Y | yes | YES) return 0 ;; *) return 1 ;; esac
}

moddir() {
    for d in /lib/modules /usr/lib/modules; do
        if [ -d "$d/$1" ]; then printf '%s\n' "$d/$1"; return; fi
    done
    printf '%s\n' "/lib/modules/$1"
}

has_headers() { [ -e "$(moddir "$1")/build/Makefile" ]; }

os_field() {
    f=${OS_RELEASE:-/etc/os-release}
    [ -r "$f" ] || return 0
    sed -n "s/^$1=//p" "$f" | tr -d "\"'" | head -n 1
}

# Package-manager command that installs build tools and headers for kernel $1.
# Prints nothing for distributions it does not know.
deps_cmd() {
    k=$1
    for id in $(os_field ID) $(os_field ID_LIKE); do
        case $id in
            arch)
                base=$(cat "$(moddir "$k")/pkgbase" 2>/dev/null || echo linux)
                say "pacman -S --needed --noconfirm $base-headers gcc make dkms"; return ;;
            linuxmint | debian | ubuntu) say "apt-get install -y linux-headers-$k build-essential dkms"; return ;;
            fedora) say "dnf install -y kernel-devel-$k gcc make dkms"; return ;;
            rhel | centos) say "dnf install -y kernel-devel-$k gcc make"; return ;;
            opensuse* | suse | sles) say "zypper --non-interactive install kernel-${k##*-}-devel gcc make"; return ;;
            alpine) say "apk add linux-${k##*-}-dev build-base"; return ;;
            void) say "xbps-install -y linux-headers base-devel dkms"; return ;;
        esac
    done
}

wine_cmd() {
    for id in $(os_field ID) $(os_field ID_LIKE); do
        case $id in
            arch) say "pacman -S --needed --noconfirm wine"; return ;;
            linuxmint | debian | ubuntu) say "apt-get install -y wine"; return ;;
            fedora | rhel | centos) say "dnf install -y wine"; return ;;
            opensuse* | suse | sles) say "zypper --non-interactive install wine"; return ;;
            alpine) say "apk add wine"; return ;;
            void) say "xbps-install -y wine"; return ;;
        esac
    done
}

# git and a C linker, needed to build WinBridge.
tools_cmd() {
    for id in $(os_field ID) $(os_field ID_LIKE); do
        case $id in
            arch) say "pacman -S --needed --noconfirm git gcc"; return ;;
            linuxmint | debian | ubuntu) say "apt-get install -y git build-essential"; return ;;
            fedora | rhel | centos) say "dnf install -y git gcc"; return ;;
            opensuse* | suse | sles) say "zypper --non-interactive install git gcc"; return ;;
            alpine) say "apk add git build-base"; return ;;
            void) say "xbps-install -y git base-devel"; return ;;
        esac
    done
}

# Distribution Rust, only where it is usually new enough (Debian, Ubuntu and
# Mint ship an older rustc than WinBridge needs: use rustup there).
rust_cmd() {
    for id in $(os_field ID) $(os_field ID_LIKE); do
        case $id in
            arch) say "pacman -S --needed --noconfirm rust"; return ;;
            linuxmint | debian | ubuntu | rhel | centos) return ;;
            fedora) say "dnf install -y rust cargo"; return ;;
            opensuse* | suse | sles) say "zypper --non-interactive install rust cargo"; return ;;
            alpine) say "apk add rust cargo"; return ;;
            void) say "xbps-install -y rust cargo"; return ;;
        esac
    done
}

# Run a package command we asked about. stdin from the terminal: when this
# script is piped into sh, stdin is the script itself.
run_pkg() {
    # /dev/tty can exist without a controlling terminal (sudo/containers without
    # a tty): only use it if it really opens.
    if (exec </dev/tty) 2>/dev/null; then $1 </dev/tty; else $1 </dev/null; fi
}

# 0 if version $1 (e.g. "1.91.0") >= $2 (e.g. "1.89").
version_ge() {
    [ "$(printf '%s\n%s\n' "$2" "$1" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" = "$2" ]
}

need_root() { [ "$(id -u)" = 0 ] || die "run as root: sudo sh $(self) $*"; }

ours() { [ -f "$1" ] && grep -q "$MOD" "$1"; }

# dkms 3 prints "name/version, kernel, arch: state", old dkms "name, version, ...".
dkms_versions() {
    have dkms || return 0
    dkms status -m "$NAME" 2>/dev/null | sed -n "s|^$NAME[/,] *\([^,:]*\)[,:].*|\1|p" | sort -u
}

# Remove every dkms version and source tree of the module except $1 (all if empty):
# two installed versions would both be rebuilt and fight over the same module name.
# A version's sources go only once dkms has let go of it: dkms refuses to touch a
# version whose sources are missing ("broken"), so deleting them first strands it.
remove_dkms_module() {
    for v in $(dkms_versions); do
        [ "$v" = "${1:-}" ] && continue
        if dkms remove -m "$NAME" -v "$v" --all; then
            rm -rf "/usr/src/$NAME-$v"
        else
            say "warning: dkms remove $NAME/$v failed; kept /usr/src/$NAME-$v"
        fi
    done
    known=$(dkms_versions)
    for d in /usr/src/"$NAME"-*; do
        [ -d "$d" ] || continue
        v=${d#/usr/src/"$NAME"-}
        [ "$v" = "${1:-}" ] && continue
        printf '%s\n' "$known" | grep -qx "$v" || rm -rf "$d"
    done
}

# Remove modules built without dkms (build_plain), for every kernel.
remove_plain_builds() {
    for f in /lib/modules/*/updates/$MOD.ko; do
        [ -e "$f" ] || continue
        rm -f "$f"
        k=${f%/updates/*}; depmod -a "${k##*/}" || say "warning: depmod -a ${k##*/} failed"
    done
}

# Signature enforcement (module.sig_enforce=1) blocks unsigned modules even
# without lockdown, so check it first.
secure_boot_blocks() {
    [ "$(cat "$SYSFS/module/module/parameters/sig_enforce" 2>/dev/null)" = Y ] && return 0
    [ -r "$SYSFS/kernel/security/lockdown" ] && ! grep -q '\[none\]' "$SYSFS/kernel/security/lockdown"
}

# A runner path becomes one word of the "options" line in /etc/modprobe.d, and the
# module refuses relative paths and ':' inside a list entry (-EINVAL, so modprobe fails).
good_runner() {
    case $1 in /*) ;; *) return 1 ;; esac
    case $1 in *[[:space:]:]*) return 1 ;; esac
}

# Decide the module options. Neither WinBridge nor Wine is required to install:
# the module passes programs on (-ENOEXEC) until one of them exists.
find_runners() {
    if [ -n "$INTERP" ]; then
        good_runner "$INTERP" || die "--interpreter must be an absolute path without spaces or ':'"
    elif [ -x "$PREFIX/bin/winbridge-exec" ]; then
        INTERP=$PREFIX/bin/winbridge-exec
    elif have winbridge-exec && good_runner "$(command -v winbridge-exec)"; then
        INTERP=$(command -v winbridge-exec)
    else
        INTERP=$DEFAULT_INTERP
    fi
    if have wine; then
        w=$(command -v wine)
        if good_runner "$w"; then
            case ":$DEFAULT_WINE:" in *":$w:"*) ;; *) WINE_LIST="$w:$DEFAULT_WINE" ;; esac
        fi
    fi
    if [ -x "$INTERP" ]; then
        say "Windows programs will start with WinBridge ($INTERP)."
    elif have wine; then
        say "Windows programs will start with Wine ($(command -v wine))."
    else
        say "Neither WinBridge nor Wine is installed. The module installs, but Windows"
        say "programs only start once you install one of them."
        cmd=$(wine_cmd)
        if [ -n "$cmd" ] && ask "Install Wine now ($cmd)?"; then
            run_pkg "$cmd" || say "warning: installing Wine failed; install it later"
        fi
    fi
}

module_options() {
    o=
    [ "$INTERP" = "$DEFAULT_INTERP" ] || o="$o interpreter=$INTERP"
    [ "$WINE_LIST" = "$DEFAULT_WINE" ] || o="$o wine=$WINE_LIST"
    printf '%s' "$o"
}

ensure_headers() {
    has_headers "$KVER" && have make && return 0
    cmd=$(deps_cmd "$KVER")
    if [ -z "$cmd" ]; then
        die "kernel headers for $KVER (or make) are missing: install your distribution's
       kernel headers/devel package for exactly this kernel, plus gcc and make"
    fi
    say "Kernel headers for $KVER (or build tools) are missing. This command installs them:"
    say "  $cmd"
    ask "Run it now?" || die "headers are required"
    run_pkg "$cmd"
    has_headers "$KVER" || die "still no $(moddir "$KVER")/build after installing.
       Your running kernel may be older than the installed one: reboot, then run this again"
}

# The user who ran sudo/doas builds WinBridge; root only installs the result.
build_user() {
    BUILD_USER=${SUDO_USER:-${DOAS_USER:-root}}
    if [ "$BUILD_USER" = root ]; then
        say "warning: no sudo/doas user found; building WinBridge as root."
    fi
}

as_user() {
    if [ "$BUILD_USER" = root ]; then
        sh -c "$1"
    else
        # su without --login keeps our exported WB_* variables; HOME becomes the user's.
        su -s /bin/sh -c "$1" "$BUILD_USER"
    fi
}

USER_PATH='PATH="$HOME/.cargo/bin:$PATH"; export PATH; '

# git (to fetch the sources) and a C compiler (to build the module and WinBridge).
ensure_build_tools() {
    if have git && { have cc || have gcc; }; then return 0; fi
    cmd=$(tools_cmd)
    [ -n "$cmd" ] || die "install git and a C compiler (gcc), then run this again"
    say "The installer needs git and a C compiler. This command installs them:"
    say "  $cmd"
    ask "Run it now?" || die "git and gcc are required"
    run_pkg "$cmd"
}

# EXIT trap: the user removes their clone first, so root never walks a tree the
# user can still change (busybox rm follows a directory swapped for a symlink).
cleanup() {
    [ -n "$WB_TMP" ] || return 0
    [ "$BUILD_USER" = root ] || as_user 'rm -rf "$WB_TMP/src"' 2>/dev/null || true
    rm -rf "$WB_TMP"
}

# Clone the repository once, as the building user, into a temporary directory
# that is removed on exit. Sets SRC and WB_VER from the clone.
fetch_sources() {
    build_user
    ensure_build_tools
    WB_TMP=$(mktemp -d)
    trap cleanup EXIT
    # dash and busybox sh skip the EXIT trap when a signal kills them; exit instead.
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP
    # WB_TMP stays root's (root builds in WB_TMP/kbuild); the user owns only src.
    chmod 711 "$WB_TMP"
    mkdir "$WB_TMP/src"
    [ "$BUILD_USER" = root ] || chown "$BUILD_USER" "$WB_TMP/src"
    WB_REPO=$REPO_URL WB_REF=$REPO_REF
    export WB_TMP WB_REPO WB_REF
    say "Fetching $REPO_URL ($REPO_REF)..."
    as_user 'git clone --quiet --depth 1 --branch "$WB_REF" -- "$WB_REPO" "$WB_TMP/src"' ||
        die "could not clone $REPO_URL ($REPO_REF)"
    # Root builds and installs the module from its own copy, taken now: the clone
    # belongs to the user, and dkms runs dkms.conf as root. No symlinks.
    mkdir "$WB_TMP/kmod"
    for f in winbridge_binfmt.c wb_pe.h Makefile dkms.conf; do
        p=$WB_TMP/src/kmod/$f
        [ -f "$p" ] && [ ! -L "$p" ] || die "$REPO_URL ($REPO_REF) has no regular file kmod/$f"
        cp "$p" "$WB_TMP/kmod/$f"
    done
    modver=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"$/\1/p' "$WB_TMP/kmod/dkms.conf")
    case $modver in '' | */* | .*) die "bad PACKAGE_VERSION in kmod/dkms.conf" ;; esac
    SRC=/usr/src/$NAME-$modver
    WB_VER=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$WB_TMP/src/Cargo.toml" | head -n 1)
}

rust_version() {
    as_user "$USER_PATH"'rustc --version 2>/dev/null' | sed -n 's/^rustc \([0-9][0-9.]*\).*/\1/p'
}

ensure_rust() {
    v=$(rust_version)
    if [ -n "$v" ] && version_ge "$v" "$RUST_MIN" && as_user "$USER_PATH"'command -v cargo >/dev/null'; then
        return 0
    fi
    cmd=$(rust_cmd)
    if [ -n "$cmd" ]; then
        say "WinBridge needs Rust $RUST_MIN or newer (found: ${v:-none}). This command installs it:"
        say "  $cmd"
        if ask "Run it now?"; then
            run_pkg "$cmd"
            v=$(rust_version)
            if [ -n "$v" ] && version_ge "$v" "$RUST_MIN"; then return 0; fi
        fi
    fi
    die "WinBridge needs Rust $RUST_MIN or newer for user $BUILD_USER (found: ${v:-none}).
       Install it with rustup (https://rustup.rs) as $BUILD_USER, not as root:
         curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
       then run this installer again. Or skip WinBridge with --no-winbridge."
}

# Build WinBridge from the clone (fetch_sources first) and install it.
install_winbridge() {
    bin=$PREFIX/bin/winbridge
    if [ "$REINSTALL" = 0 ] && [ -x "$bin" ] && [ "$("$bin" --version 2>/dev/null)" = "winbridge $WB_VER" ]; then
        say "WinBridge $WB_VER is already installed ($bin)."
        return 0
    fi
    ensure_rust
    say "WinBridge $WB_VER: build it as $BUILD_USER, install $bin and $PREFIX/bin/winbridge-exec"
    ask "Continue?" || die "cancelled (use --no-winbridge to install only the module)"
    as_user "$USER_PATH"'cd "$WB_TMP/src" && cargo build --release --locked -p winbridge' ||
        die "building WinBridge failed (see above)"
    built=$WB_TMP/src/target/release/winbridge
    [ -f "$built" ] && [ ! -L "$built" ] || die "the build left no regular file at $built"
    mkdir -p "$PREFIX/bin" "${MANIFEST%/*}"
    install -m 755 "$built" "$bin"
    ln -sf winbridge "$PREFIX/bin/winbridge-exec"
    # Keep entries from an earlier --prefix so uninstall still finds them; newest first.
    { printf '%s\n' "$bin" "$PREFIX/bin/winbridge-exec"; cat "$MANIFEST" 2>/dev/null || true; } |
        awk '!seen[$0]++' >"$MANIFEST.new"
    mv "$MANIFEST.new" "$MANIFEST"
    say "installed $bin ($("$bin" --version 2>/dev/null || echo '?'))"
}

# Remove exactly what install_winbridge recorded (never user data).
uninstall_winbridge() {
    [ -f "$MANIFEST" ] || return 0
    while IFS= read -r f; do
        case ${f##*/} in winbridge | winbridge-exec) rm -f "$f" ;; esac
    done <"$MANIFEST"
    rm -f "$MANIFEST"
    rmdir "${MANIFEST%/*}" 2>/dev/null || true
    say "removed the WinBridge program files (your apps and prefixes in ~/.local/share/winbridge are kept)"
}

do_status() {
    say "kernel $KVER"
    if [ -f "$MANIFEST" ]; then
        say "winbridge:   $(head -n 1 "$MANIFEST") ($("$(head -n 1 "$MANIFEST")" --version 2>/dev/null || echo missing))"
    elif have winbridge; then
        say "winbridge:   $(command -v winbridge) (not installed by this installer)"
    else
        say "winbridge:   not installed"
    fi
    say "module $MOD:"
    for d in /usr/src/$NAME-*; do [ -d "$d" ] && say "sources:     $d"; done
    if [ -d /sys/module/$MOD ]; then
        say "loaded:      yes"
        say "handler:     $(cat /sys/module/$MOD/parameters/interpreter 2>/dev/null)"
        say "wine:        $(cat /sys/module/$MOD/parameters/wine 2>/dev/null)"
    else
        say "loaded:      no"
    fi
    if have dkms; then
        say "dkms:"; dkms status -m "$NAME" 2>/dev/null | sed 's/^/  /'
    else
        say "dkms:        not installed"
    fi
    for f in /lib/modules/*/updates/$MOD.ko; do [ -e "$f" ] && say "built:       $f (no dkms)"; done
    ours "$LOAD_CONF" && say "boot load:   $LOAD_CONF" || say "boot load:   no"
    ours "$OPT_CONF" && say "options:     $(grep "^options" "$OPT_CONF")"
    say "tainted:     $(cat /proc/sys/kernel/tainted)"
}

do_uninstall() {
    need_root uninstall
    say "This unloads $MOD and removes /usr/src/$NAME-*, its dkms builds, $LOAD_CONF and $OPT_CONF,"
    say "and the WinBridge program files listed in $MANIFEST (if any)."
    ask "Continue?" || exit 1
    if [ -d /sys/module/$MOD ]; then
        modprobe -r "$MOD" || die "could not unload $MOD (in use?). Nothing removed"
    fi
    remove_dkms_module
    remove_plain_builds
    for f in "$LOAD_CONF" "$OPT_CONF"; do ours "$f" && rm -f "$f"; done
    uninstall_winbridge
    say "removed. ./program.exe now goes to binfmt_misc (if a rule is registered) or fails as before."
}

build_plain() {
    tmp=$WB_TMP/kbuild  # removed with WB_TMP on exit
    mkdir -p "$tmp"
    cp "$WB_TMP/kmod"/* "$tmp"/
    llvm=
    grep -q '^CONFIG_CC_IS_CLANG=y' "$(moddir "$KVER")/build/.config" 2>/dev/null && llvm=LLVM=1
    make -C "$tmp" KDIR="$(moddir "$KVER")/build" $llvm
}

install_plain() {
    mkdir -p "$(moddir "$KVER")/updates"
    install -m 644 "$WB_TMP/kbuild/$MOD.ko" "$(moddir "$KVER")/updates/$MOD.ko"
    depmod -a "$KVER"
}

do_install() {
    need_root install
    fetch_sources
    [ "$WITH_WB" = 0 ] || install_winbridge
    find_runners
    [ "$USE_DKMS" = 1 ] && ! have dkms && USE_DKMS=0
    if secure_boot_blocks; then
        [ "$USE_DKMS" = 1 ] || die "Secure Boot/lockdown/module.sig_enforce only allows signed modules. Install dkms
       (it signs modules with its own key), then run this again"
        say "warning: only signed modules load (Secure Boot/lockdown/sig_enforce). dkms signs the module with /var/lib/dkms/mok.pub;"
        say "         enrol it once with 'mokutil --import /var/lib/dkms/mok.pub' and reboot, or loading fails."
    fi
    ensure_headers

    say "Plan:"
    if [ "$USE_DKMS" = 1 ]; then
        say "  write module sources to $SRC, dkms add + build for $KVER"
        say "  then remove earlier versions of the module, and dkms install for every kernel"
        say "  with headers (rebuilt automatically on kernel updates)"
    else
        say "  build for $KVER only, then remove earlier versions of the module and install"
        say "  to $(moddir "$KVER")/updates/ (re-run after kernel updates)"
    fi
    opts=$(module_options)
    [ -z "$opts" ] || say "  write $OPT_CONF:$opts"
    say "  write $LOAD_CONF (load at boot)"
    say "  load the module now. An unsigned out-of-tree module taints the kernel; that is expected."
    ask "Continue?" || exit 1

    # Build the new version before removing the old ones, so a kernel that cannot
    # build it keeps its working module.
    if [ "$USE_DKMS" = 1 ]; then
        # The same version number may hold newer sources (installed from a branch).
        if dkms_versions | grep -qx "$modver"; then
            dkms remove -m "$NAME" -v "$modver" --all || die "dkms remove $NAME/$modver failed; see 'dkms status'"
        fi
        rm -rf "$SRC"
        mkdir -p "$SRC"
        for f in winbridge_binfmt.c wb_pe.h Makefile dkms.conf; do
            install -m 644 "$WB_TMP/kmod/$f" "$SRC/$f"
        done
        dkms add -m "$NAME" -v "$modver"
        dkms build -m "$NAME" -v "$modver" -k "$KVER" ||
            die "building the module for $KVER failed (see above); earlier versions were left installed"
        remove_dkms_module "$modver"
        # A plain build left from --no-dkms would compete with the dkms one in updates/.
        remove_plain_builds
        done_k=
        for d in /lib/modules/*/ /usr/lib/modules/*/; do
            k=$(basename "$d")
            has_headers "$k" || continue
            case " $done_k " in *" $k "*) continue ;; esac
            done_k="$done_k $k"
            if [ "$k" = "$KVER" ]; then
                dkms install -m "$NAME" -v "$modver" -k "$k"
            else
                dkms install -m "$NAME" -v "$modver" -k "$k" || say "warning: build for $k failed; continuing"
            fi
        done
    else
        build_plain
        remove_dkms_module
        install_plain
    fi

    if [ -n "$opts" ]; then
        mkdir -p "${OPT_CONF%/*}"
        printf '# WinBridge kernel module: where WinBridge and Wine are\noptions %s%s\n' "$MOD" "$opts" >"$OPT_CONF"
    elif ours "$OPT_CONF"; then
        rm -f "$OPT_CONF"
    fi
    mkdir -p "${LOAD_CONF%/*}"
    printf '# WinBridge: recognise Windows programs at exec time (remove to stop loading at boot)\n%s\n' "$MOD" >"$LOAD_CONF"

    if [ -d /sys/module/$MOD ] && ! modprobe -r "$MOD"; then
        die "installed, but the old $MOD is still loaded (in use?); reboot to load the new one"
    fi
    modprobe "$MOD"
    [ -d /sys/module/$MOD ] || die "modprobe returned, but $MOD is not loaded"
    say "installed: $MOD loaded. Try: chmod +x program.exe && ./program.exe"
    say "uninstall: sudo sh $(self) uninstall"
}

main() {
    action=install
    while [ $# -gt 0 ]; do
        case $1 in
            install | uninstall | status) action=$1 ;;
            --yes | -y) YES=1 ;;
            --no-dkms) USE_DKMS=0 ;;
            --no-winbridge) WITH_WB=0 ;;
            --reinstall) REINSTALL=1 ;;
            --interpreter | --repo | --ref | --prefix)
                [ $# -ge 2 ] || die "$1 needs a value"
                case $1 in
                    --interpreter) INTERP=$2 ;;
                    --repo) REPO_URL=$2 ;;
                    --ref) REPO_REF=$2 ;;
                    --prefix)
                        case $2 in /*) PREFIX=${2%/} ;; *) die "--prefix must be absolute" ;; esac
                        case $2 in *[[:space:]]*) die "--prefix must not contain spaces" ;; esac ;;
                esac
                shift ;;
            -h | --help)
                [ -r "$0" ] && sed -n '3,/^$/p' "$0" | sed 's/^# \{0,1\}//' || say "see the comments at the top of the installer"
                exit 0 ;;
            *) die "unknown argument: $1 (try --help)" ;;
        esac
        shift
    done
    case $action in
        install) do_install ;;
        uninstall) do_uninstall ;;
        status) do_status ;;
    esac
}

# Tests source this file with WB_NO_MAIN=1 to call single functions.
[ -n "${WB_NO_MAIN:-}" ] || main "$@"
