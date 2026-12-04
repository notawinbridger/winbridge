#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
#
# WinBridge installer (command-line tool + kernel module), for any Linux
# distribution. Tested on Arch; package commands known for Arch, Debian,
# Ubuntu, Linux Mint (and LMDE), Fedora, RHEL-likes, openSUSE, Alpine, Void.
#
# Self-contained: the module sources (winbridge_binfmt.c, wb_pe.h, Makefile,
# dkms.conf) are embedded below in plain text. Read them before running this.
# WinBridge itself is built from its git repository as your normal user.
# Generated from kmod/installer.sh.in by `make -C kmod installer`; do not edit.
#
# Usage: sudo sh winbridge-kmod-installer.sh [install|uninstall|status] [options]
#
#   install      build WinBridge, build and load the module, load it at boot (default)
#   uninstall    remove the module and the WinBridge files this installer installed
#   status       show what is installed; needs no root
#   --yes        do not ask before changing the system
#   --no-winbridge   only install the kernel module (it then uses plain Wine)
#   --reinstall  rebuild WinBridge even if this version is installed
#   --repo URL   git repository of WinBridge (default below, REPO_URL)
#   --ref REF    tag or branch to build (default: v<installer version>)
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

NAME=winbridge-binfmt
MOD=winbridge_binfmt
VER=0.7.0
SRC=/usr/src/$NAME-$VER
LOAD_CONF=/etc/modules-load.d/winbridge.conf
OPT_CONF=/etc/modprobe.d/winbridge.conf
DEFAULT_INTERP=/usr/local/bin/winbridge-exec
REPO_URL="https://github.com/notawinbridger/winbridge.git"
REPO_REF="v$VER"
PREFIX=/usr/local
RUST_MIN=1.89
MANIFEST=/var/lib/winbridge-installer/installed-files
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
self() { case ${0##*/} in sh | dash | bash) echo "winbridge-kmod-installer.sh" ;; *) echo "$0" ;; esac; }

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
    if [ -r /dev/tty ]; then $1 </dev/tty; else $1 </dev/null; fi
}

# 0 if version $1 (e.g. "1.91.0") >= $2 (e.g. "1.89").
version_ge() {
    [ "$(printf '%s\n%s\n' "$2" "$1" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" = "$2" ]
}

need_root() { [ "$(id -u)" = 0 ] || die "run as root: sudo sh $(self) $*"; }

ours() { [ -f "$1" ] && grep -q "$MOD" "$1"; }

dkms_versions() {
    have dkms || return 0
    dkms status -m "$NAME" 2>/dev/null | sed -n 's|^[^/]*/\([^,:]*\)[,:].*|\1|p' | sort -u
}

secure_boot_blocks() {
    grep -q '\[none\]' /sys/kernel/security/lockdown 2>/dev/null && return 1
    [ -r /sys/kernel/security/lockdown ] && return 0
    [ "$(cat /sys/module/module/parameters/sig_enforce 2>/dev/null)" = Y ]
}

# Decide the module options. Neither WinBridge nor Wine is required to install:
# the module passes programs on (-ENOEXEC) until one of them exists.
find_runners() {
    if [ -n "$INTERP" ]; then
        case $INTERP in /*) ;; *) die "--interpreter must be an absolute path" ;; esac
    elif [ -x "$PREFIX/bin/winbridge-exec" ]; then
        INTERP=$PREFIX/bin/winbridge-exec
    elif have winbridge-exec; then
        INTERP=$(command -v winbridge-exec)
    else
        INTERP=$DEFAULT_INTERP
    fi
    if have wine; then
        w=$(command -v wine)
        case ":$DEFAULT_WINE:" in *":$w:"*) ;; *) WINE_LIST="$w:$DEFAULT_WINE" ;; esac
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

ensure_build_tools() {
    if have git && { have cc || have gcc; }; then return 0; fi
    cmd=$(tools_cmd)
    [ -n "$cmd" ] || die "install git and a C compiler (gcc), then run this again"
    say "Building WinBridge needs git and a C compiler. This command installs them:"
    say "  $cmd"
    ask "Run it now?" || die "git and gcc are required (or use --no-winbridge)"
    run_pkg "$cmd"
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

install_winbridge() {
    bin=$PREFIX/bin/winbridge
    if [ "$REINSTALL" = 0 ] && [ -x "$bin" ] && [ "$("$bin" --version 2>/dev/null)" = "winbridge $VER" ]; then
        say "WinBridge $VER is already installed ($bin)."
        return 0
    fi
    case $REPO_URL in
        */OWNER/*) say "warning: no WinBridge repository configured; skipping it (use --repo URL)."; return 0 ;;
    esac
    build_user
    ensure_build_tools
    ensure_rust
    say "WinBridge: clone $REPO_URL ($REPO_REF), build it as $BUILD_USER,"
    say "  install $bin and $PREFIX/bin/winbridge-exec"
    ask "Continue?" || die "cancelled (use --no-winbridge to install only the module)"
    WB_TMP=$(mktemp -d)
    trap 'rm -rf "$WB_TMP"' EXIT
    [ "$BUILD_USER" = root ] || chown "$BUILD_USER" "$WB_TMP"
    WB_REPO=$REPO_URL WB_REF=$REPO_REF
    export WB_TMP WB_REPO WB_REF
    as_user "$USER_PATH"'set -e; git clone --quiet --depth 1 --branch "$WB_REF" -- "$WB_REPO" "$WB_TMP/src"
        cd "$WB_TMP/src"; cargo build --release --locked -p winbridge' ||
        die "building WinBridge failed (see above)"
    mkdir -p "$PREFIX/bin" "${MANIFEST%/*}"
    install -m 755 "$WB_TMP/src/target/release/winbridge" "$bin"
    ln -sf winbridge "$PREFIX/bin/winbridge-exec"
    printf '%s\n' "$bin" "$PREFIX/bin/winbridge-exec" >"$MANIFEST"
    rm -rf "$WB_TMP"
    got=$("$bin" --version 2>/dev/null || true)
    [ "$got" = "winbridge $VER" ] || say "note: installed '$got', this installer is for $VER"
    say "installed $bin"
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
    say "installer $VER, kernel $KVER"
    if [ -f "$MANIFEST" ]; then
        say "winbridge:   $(head -n 1 "$MANIFEST") ($("$(head -n 1 "$MANIFEST")" --version 2>/dev/null || echo missing))"
    elif have winbridge; then
        say "winbridge:   $(command -v winbridge) (not installed by this installer)"
    else
        say "winbridge:   not installed"
    fi
    say "module $MOD:"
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
    say "This unloads $MOD and removes $SRC, its dkms builds, $LOAD_CONF and $OPT_CONF,"
    say "and the WinBridge program files listed in $MANIFEST (if any)."
    ask "Continue?" || exit 1
    if [ -d /sys/module/$MOD ]; then
        modprobe -r "$MOD" || die "could not unload $MOD (in use?). Nothing removed"
    fi
    for v in $(dkms_versions); do
        dkms remove -m "$NAME" -v "$v" --all || say "warning: dkms remove $NAME/$v failed"
    done
    rm -rf "/usr/src/$NAME-"*
    for f in /lib/modules/*/updates/$MOD.ko; do
        [ -e "$f" ] || continue
        rm -f "$f"
        k=${f%/updates/*}; depmod -a "${k##*/}"
    done
    for f in "$LOAD_CONF" "$OPT_CONF"; do ours "$f" && rm -f "$f"; done
    uninstall_winbridge
    say "removed. ./program.exe now goes to binfmt_misc (if a rule is registered) or fails as before."
}

build_plain() {
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    cp "$SRC"/* "$tmp"/
    llvm=
    grep -q '^CONFIG_CC_IS_CLANG=y' "$(moddir "$KVER")/build/.config" 2>/dev/null && llvm=LLVM=1
    make -C "$tmp" KDIR="$(moddir "$KVER")/build" $llvm
    mkdir -p "$(moddir "$KVER")/updates"
    install -m 644 "$tmp/$MOD.ko" "$(moddir "$KVER")/updates/$MOD.ko"
    depmod -a "$KVER"
}

do_install() {
    need_root install
    [ "$WITH_WB" = 0 ] || install_winbridge
    find_runners
    [ "$USE_DKMS" = 1 ] && ! have dkms && USE_DKMS=0
    if secure_boot_blocks; then
        [ "$USE_DKMS" = 1 ] || die "Secure Boot/lockdown only allows signed modules. Install dkms
       (it signs modules with its own key), then run this again"
        say "warning: Secure Boot/lockdown is on. dkms signs the module with /var/lib/dkms/mok.pub;"
        say "         enrol it once with 'mokutil --import /var/lib/dkms/mok.pub' and reboot, or loading fails."
    fi
    ensure_headers

    say "Plan:"
    say "  write module sources to $SRC"
    if [ "$USE_DKMS" = 1 ]; then
        say "  dkms add + install for every kernel with headers (rebuilt automatically on kernel updates)"
    else
        say "  build for $KVER only and install to $(moddir "$KVER")/updates/ (re-run after kernel updates)"
    fi
    opts=$(module_options)
    [ -z "$opts" ] || say "  write $OPT_CONF:$opts"
    say "  write $LOAD_CONF (load at boot)"
    say "  load the module now. An unsigned out-of-tree module taints the kernel; that is expected."
    ask "Continue?" || exit 1

    if dkms_versions | grep -qx "$VER"; then
        dkms remove -m "$NAME" -v "$VER" --all || say "warning: dkms remove $NAME/$VER failed; trying to add anyway"
    fi
    rm -rf "$SRC"
    mkdir -p "$SRC"
    write_sources "$SRC"

    if [ "$USE_DKMS" = 1 ]; then
        dkms add -m "$NAME" -v "$VER"
        done_k=
        for d in /lib/modules/*/ /usr/lib/modules/*/; do
            k=$(basename "$d")
            has_headers "$k" || continue
            case " $done_k " in *" $k "*) continue ;; esac
            done_k="$done_k $k"
            if [ "$k" = "$KVER" ]; then
                dkms install -m "$NAME" -v "$VER" -k "$k"
            else
                dkms install -m "$NAME" -v "$VER" -k "$k" || say "warning: build for $k failed; continuing"
            fi
        done
    else
        build_plain
    fi

    if [ -n "$opts" ]; then
        mkdir -p "${OPT_CONF%/*}"
        printf '# WinBridge kernel module: where WinBridge and Wine are\noptions %s%s\n' "$MOD" "$opts" >"$OPT_CONF"
    elif ours "$OPT_CONF"; then
        rm -f "$OPT_CONF"
    fi
    mkdir -p "${LOAD_CONF%/*}"
    printf '# WinBridge: recognise Windows programs at exec time (remove to stop loading at boot)\n%s\n' "$MOD" >"$LOAD_CONF"

    [ -d /sys/module/$MOD ] && modprobe -r "$MOD"
    modprobe "$MOD"
    [ -d /sys/module/$MOD ] || die "modprobe returned, but $MOD is not loaded"
    say "installed: $MOD loaded. Try: chmod +x program.exe && ./program.exe"
    say "uninstall: sudo sh $(self) uninstall"
}

# Module sources, written verbatim by write_sources DIR.
write_sources() {
cat >"$1/winbridge_binfmt.c" <<'WINBRIDGE_EOF'
// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * winbridge_binfmt - recognise Windows programs at execve() time and hand
 * them to the WinBridge userspace interpreter.
 *
 * This is a dispatcher, like binfmt_script and binfmt_misc: it inspects the
 * file header and, for a Windows GUI/CUI PE image (or a *.msi package),
 * restarts the exec with the first runner the caller can execute:
 *
 *  1. WinBridge (param "interpreter"):
 *	argv = [interpreter, path-of-program, original argv[1..]...]
 *  2. otherwise plain Wine (param "wine", a ':'-separated search list):
 *	argv = [wine, path-of-program, original argv[1..]...]
 *	argv = [wine, "msiexec", "/i", path-of-msi, original argv[1..]...]
 *	DLLs are not dispatched to plain Wine: it cannot run them.
 *
 * (original argv[0] dropped, as binfmt_misc does without the P flag).
 * Windows code never runs in the kernel; it runs in Wine in user space.
 * Anything not recognised, or with no runner installed, gets -ENOEXEC, so the
 * next handler (e.g. a binfmt_misc "MZ" rule) still gets its chance.
 *
 * load_winbridge() follows fs/binfmt_misc.c load_misc_binary() and
 * fs/binfmt_script.c load_script() of v6.18.66 and v7.3.6; the calls used
 * here are identical in both.
 */

#define pr_fmt(fmt) KBUILD_MODNAME ": " fmt

#include <linux/binfmts.h>
#include <linux/err.h>
#include <linux/file.h>
#include <linux/fs.h>
#include <linux/init.h>
#include <linux/limits.h>
#include <linux/minmax.h>
#include <linux/module.h>
#include <linux/slab.h>
#include <linux/string.h>
#include <linux/version.h>

#include "wb_pe.h"

static char *interpreter = "/usr/local/bin/winbridge-exec";
module_param(interpreter, charp, 0444);
MODULE_PARM_DESC(interpreter,
		 "WinBridge handler, tried first; empty to skip (default /usr/local/bin/winbridge-exec)");

static char *wine = "/usr/bin/wine:/usr/local/bin/wine:/opt/wine-stable/bin/wine:"
		    "/opt/wine-staging/bin/wine:/opt/wine-devel/bin/wine";
module_param(wine, charp, 0444);
MODULE_PARM_DESC(wine, "':'-separated Wine paths, tried in order when the WinBridge handler is absent");

#define WB_MAX_RUNNERS 8
/* Parsed once at init (the params are read-only): runners[0] may be WinBridge. */
static char *wine_list;
static const char *runners[WB_MAX_RUNNERS];
static int n_runners, first_wine;

/*
 * Open the first of runners[0..n) the caller can execute, resolved like execve()
 * in the caller's root and mount namespace. open_exec() applies every check the
 * exec would (regular file, MAY_EXEC, noexec mount), so a runner that exists but
 * cannot run is skipped instead of failing the exec with EACCES.
 */
static struct file *open_runner(int n, int *idx)
{
	int i;

	for (i = 0; i < n; i++) {
		struct file *file = open_exec(runners[i]);

		if (!IS_ERR(file)) {
			*idx = i;
			return file;
		}
	}
	return NULL;
}

/* Release an open_exec() file that did not become bprm->interpreter (fs/exec.c do_close_execat()). */
static void put_runner(struct file *file)
{
	/* Renamed in v6.14 (fs/exec.c do_close_execat); older distro kernels (5.15, 6.1, 6.8) use the old name. */
#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 14, 0)
	exe_file_allow_write_access(file);
#else
	allow_write_access(file);
#endif
	fput(file);
}

static int load_winbridge(struct linux_binprm *bprm)
{
	unsigned char nt[WB_NT_HDR_SIZE];
	loff_t size = i_size_read(file_inode(bprm->file));
	/* bprm->buf is zero-padded past EOF; classify only real file bytes. */
	size_t len = clamp_t(loff_t, size, 0, sizeof(bprm->buf));
	size_t need = wb_pe_need(bprm->buf, len);
	enum wb_kind kind;
	struct file *file;
	const char *run;
	bool is_wine;
	int retval, r;

	if (need > len && (loff_t)need <= size) {
		/* NT headers lie beyond bprm->buf: read just those bytes. */
		loff_t pos = need - WB_NT_HDR_SIZE;
		ssize_t n = kernel_read(bprm->file, nt, sizeof(nt), &pos);

		/* A read failure means "not recognised", not a failed exec. */
		kind = n > 0 ? wb_classify_nt(nt, n) : WB_NONE;
	} else {
		kind = wb_classify(bprm->buf, len, bprm->interp);
	}
	if (kind == WB_NONE)
		return -ENOEXEC;

	/*
	 * Opened before bprm is modified, so -ENOEXEC still lets the next handler
	 * try. DLLs only go to WinBridge: plain Wine cannot run them.
	 */
	file = open_runner(kind == WB_DLL ? first_wine : n_runners, &r);
	if (!file)
		return -ENOEXEC;
	run = runners[r];
	is_wine = r >= first_wine;

	pr_debug("%s: kind %d -> %s\n", bprm->interp, kind, run);

	/* The interpreter has to be able to open the program by path. */
	retval = -ENOENT;
	if (bprm->interp_flags & BINPRM_FLAGS_PATH_INACCESSIBLE)
		goto out;

	/* argv is built back to front: drop argv[0], push path, [msiexec /i,] runner. */
	retval = remove_arg_zero(bprm);
	if (retval)
		goto out;
	retval = copy_string_kernel(bprm->interp, bprm);
	if (retval < 0)
		goto out;
	bprm->argc++;
	if (is_wine && kind == WB_MSI) {
		retval = copy_string_kernel("/i", bprm);
		if (retval < 0)
			goto out;
		bprm->argc++;
		retval = copy_string_kernel("msiexec", bprm);
		if (retval < 0)
			goto out;
		bprm->argc++;
	}
	retval = copy_string_kernel(run, bprm);
	if (retval < 0)
		goto out;
	bprm->argc++;
	retval = bprm_change_interp(run, bprm);
	if (retval < 0)
		goto out;

	/*
	 * No have_execfd / execfd_creds: credentials come from the
	 * interpreter, so a setuid PE file gains nothing.
	 */
	bprm->interpreter = file;
	return 0;
out:
	/* free_bprm() does not release bprm->interpreter, so it is never set on failure. */
	put_runner(file);
	return retval;
}

static struct linux_binfmt winbridge_format = {
	.module		= THIS_MODULE,
	.load_binary	= load_winbridge,
};

static int add_runner(const char *path)
{
	if (path[0] != '/') {
		pr_err("runner path '%s' is not absolute\n", path);
		return -EINVAL;
	}
	if (strnlen(path, PATH_MAX) >= PATH_MAX) {
		pr_err("runner path too long\n");
		return -ENAMETOOLONG;
	}
	if (n_runners == WB_MAX_RUNNERS) {
		pr_err("more than %d runners\n", WB_MAX_RUNNERS);
		return -E2BIG;
	}
	runners[n_runners++] = path;
	return 0;
}

static int __init winbridge_binfmt_init(void)
{
	char *rest, *tok;
	int ret;

	if (interpreter && interpreter[0]) {
		ret = add_runner(interpreter);
		if (ret)
			return ret;
	}
	first_wine = n_runners;
	wine_list = kstrdup(wine ? wine : "", GFP_KERNEL);
	if (!wine_list)
		return -ENOMEM;
	rest = wine_list;
	while ((tok = strsep(&rest, ":"))) {
		if (!*tok)
			continue;
		ret = add_runner(tok);
		if (ret) {
			kfree(wine_list);
			return ret;
		}
	}
	/* Head of the list: consulted before binfmt_misc. */
	insert_binfmt(&winbridge_format);
	pr_info("loaded, %d runner(s), first %s\n", n_runners, n_runners ? runners[0] : "(none)");
	return 0;
}

static void __exit winbridge_binfmt_exit(void)
{
	unregister_binfmt(&winbridge_format);
	kfree(wine_list);
	pr_info("unloaded\n");
}

module_init(winbridge_binfmt_init);
module_exit(winbridge_binfmt_exit);

MODULE_LICENSE("GPL");
MODULE_AUTHOR("WinBridge Developer");
MODULE_DESCRIPTION("Run Windows PE/MSI programs through WinBridge or Wine at exec time");
MODULE_VERSION("0.7.0");
WINBRIDGE_EOF
cat >"$1/wb_pe.h" <<'WINBRIDGE_EOF'
/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * wb_pe.h - recognise Windows programs from their header bytes.
 *
 * Pure functions on caller-supplied buffers: no allocation, no I/O, no
 * kernel APIs. The same file builds in the kernel module and in the
 * userspace unit test (test/pe_test.c). Every byte is treated as hostile:
 * all reads are bounds-checked against the length the caller passes.
 *
 * Classification only. Nothing here loads or runs Windows code; that stays
 * in user space (Wine, started by winbridge-exec).
 */
#ifndef WB_PE_H
#define WB_PE_H

#ifdef __KERNEL__
#include <linux/types.h>
#else
#include <stddef.h>
#include <stdint.h>
typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
#endif

enum wb_kind {
	WB_NONE = 0,	/* not ours: let the next binfmt handler try */
	WB_EXE,		/* PE image, Windows GUI/CUI, not a DLL */
	WB_DLL,		/* PE image with IMAGE_FILE_DLL */
	WB_MSI,		/* OLE compound file named *.msi */
};

#define WB_DOS_HDR_SIZE		0x40u	/* IMAGE_DOS_HEADER */
#define WB_LFANEW_OFF		0x3cu
#define WB_LFANEW_MAX		0x10000u	/* 64 KiB, far beyond any real stub */
/* "PE\0\0" + IMAGE_FILE_HEADER (20) + optional header up to Subsystem (70) */
#define WB_NT_HDR_SIZE		(4u + 20u + 70u)

#define WB_MACHINE_I386		0x014cu
#define WB_MACHINE_AMD64	0x8664u
#define WB_FILE_DLL		0x2000u
#define WB_OPT_PE32		0x010bu
#define WB_OPT_PE32PLUS		0x020bu
/* Subsystem sits at offset 68 in both PE32 and PE32+ optional headers. */
#define WB_OPT_SUBSYSTEM_OFF	68u
#define WB_SUBSYS_GUI		2u
#define WB_SUBSYS_CUI		3u

static inline u16 wb_le16(const unsigned char *p)
{
	return (u16)(p[0] | (p[1] << 8));
}

static inline u32 wb_le32(const unsigned char *p)
{
	return (u32)p[0] | ((u32)p[1] << 8) | ((u32)p[2] << 16) |
	       ((u32)p[3] << 24);
}

/*
 * wb_pe_need - bytes from the start of the file needed to classify a PE.
 * @buf: first bytes of the file
 * @len: valid bytes in @buf (never more than the file size)
 *
 * Return: e_lfanew + WB_NT_HDR_SIZE, or 0 if this cannot be a PE (no "MZ",
 * DOS header truncated, or e_lfanew outside [0x40, WB_LFANEW_MAX]). The
 * NT headers then start at (return value - WB_NT_HDR_SIZE). Bounded by
 * WB_LFANEW_MAX + WB_NT_HDR_SIZE, so the addition cannot overflow.
 */
static inline size_t wb_pe_need(const unsigned char *buf, size_t len)
{
	u32 lfanew;

	if (!buf || len < WB_DOS_HDR_SIZE || buf[0] != 'M' || buf[1] != 'Z')
		return 0;
	lfanew = wb_le32(buf + WB_LFANEW_OFF);
	if (lfanew < WB_DOS_HDR_SIZE || lfanew > WB_LFANEW_MAX)
		return 0;
	return (size_t)lfanew + WB_NT_HDR_SIZE;
}

/*
 * wb_classify_nt - classify the NT headers of a PE file.
 * @nt: bytes starting at e_lfanew (the "PE\0\0" signature)
 * @len: valid bytes in @nt
 *
 * Return: WB_EXE, WB_DLL or WB_NONE.
 */
static inline enum wb_kind wb_classify_nt(const unsigned char *nt, size_t len)
{
	const unsigned char *opt;
	u16 machine, opt_size, chars, magic, subsys;

	if (!nt || len < WB_NT_HDR_SIZE)
		return WB_NONE;
	if (nt[0] != 'P' || nt[1] != 'E' || nt[2] != 0 || nt[3] != 0)
		return WB_NONE;

	machine = wb_le16(nt + 4);
	opt_size = wb_le16(nt + 20);
	chars = wb_le16(nt + 22);
	opt = nt + 24;

	/* Wine on this x86_64 host runs only x86 and x86-64 PE images. */
	if (machine != WB_MACHINE_I386 && machine != WB_MACHINE_AMD64)
		return WB_NONE;
	if (opt_size < WB_OPT_SUBSYSTEM_OFF + 2)
		return WB_NONE;
	magic = wb_le16(opt);
	if (magic != WB_OPT_PE32 && magic != WB_OPT_PE32PLUS)
		return WB_NONE;
	/* Native drivers, EFI images and the rest are not Windows programs. */
	subsys = wb_le16(opt + WB_OPT_SUBSYSTEM_OFF);
	if (subsys != WB_SUBSYS_GUI && subsys != WB_SUBSYS_CUI)
		return WB_NONE;

	return (chars & WB_FILE_DLL) ? WB_DLL : WB_EXE;
}

static inline int wb_has_msi_ext(const char *path)
{
	static const char ext[] = ".msi";
	size_t n = 0, i;

	if (!path)
		return 0;
	while (path[n])
		n++;
	if (n < sizeof(ext) - 1)
		return 0;
	path += n - (sizeof(ext) - 1);
	for (i = 0; i < sizeof(ext) - 1; i++) {
		char c = path[i];

		if (c >= 'A' && c <= 'Z')
			c = (char)(c - 'A' + 'a');
		if (c != ext[i])
			return 0;
	}
	return 1;
}

/*
 * wb_classify - classify a file from its first bytes and its path.
 * @buf: bytes from the start of the file
 * @len: valid bytes in @buf (never more than the file size)
 * @path: path of the program, used only for the ".msi" check; may be NULL
 *
 * If wb_pe_need() exceeds @len the PE headers are not in @buf and the
 * result is WB_NONE; callers with more of the file should read the NT
 * headers and call wb_classify_nt() directly.
 */
static inline enum wb_kind wb_classify(const unsigned char *buf, size_t len,
				       const char *path)
{
	static const unsigned char ole[8] = {
		0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1
	};
	size_t need, i;

	if (!buf)
		return WB_NONE;

	/* OLE magic alone also matches .doc/.xls: require the .msi name. */
	if (len >= sizeof(ole)) {
		for (i = 0; i < sizeof(ole) && buf[i] == ole[i]; i++)
			;
		if (i == sizeof(ole))
			return wb_has_msi_ext(path) ? WB_MSI : WB_NONE;
	}

	need = wb_pe_need(buf, len);
	if (!need || need > len)
		return WB_NONE;
	return wb_classify_nt(buf + need - WB_NT_HDR_SIZE, WB_NT_HDR_SIZE);
}

#endif /* WB_PE_H */
WINBRIDGE_EOF
cat >"$1/Makefile" <<'WINBRIDGE_EOF'
# SPDX-License-Identifier: GPL-2.0-or-later
#
# Build:  make [KDIR=/lib/modules/<version>/build] [W=1] [LLVM=1]
# Clean:  make clean
# Test:   make test   (userspace unit tests for wb_pe.h and the installer, host gcc)
# Installer: make installer   (regenerates winbridge-kmod-installer.sh)

# KBUILD_EXTMOD, not KERNELRELEASE: dkms appends KERNELRELEASE= to our make.
ifneq ($(KBUILD_EXTMOD),)

obj-m := winbridge_binfmt.o

else

# /lib/modules, not /usr/lib/modules: the latter is missing on distros without merged /usr.
KDIR ?= /lib/modules/$(shell uname -r)/build
# A clang-built kernel (CONFIG_CC_IS_CLANG) needs LLVM=1; dkms >= 3 passes it, dkms 2.8 and plain make do not.
ifeq ($(origin LLVM),undefined)
KBUILD_LLVM := $(if $(shell grep -s '^CONFIG_CC_IS_CLANG=y' $(KDIR)/.config),LLVM=1)
endif
HOSTCC ?= gcc
TEST_CFLAGS := -Wall -Wextra -Werror -O1 -g -fsanitize=address,undefined \
	-fno-sanitize-recover=all

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_LLVM) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_LLVM) clean
	rm -f test/pe_test

test/pe_test: test/pe_test.c wb_pe.h
	$(HOSTCC) $(TEST_CFLAGS) -I$(CURDIR) -o $@ $<

installer:
	sh mkinstaller.sh

test: test/pe_test
	./test/pe_test
	sh test/installer_test.sh

.PHONY: all clean test installer

endif
WINBRIDGE_EOF
cat >"$1/dkms.conf" <<'WINBRIDGE_EOF'
PACKAGE_NAME="winbridge-binfmt"
PACKAGE_VERSION="0.7.0"
BUILT_MODULE_NAME[0]="winbridge_binfmt"
DEST_MODULE_LOCATION[0]="/updates/dkms"
# dkms appends KERNELRELEASE=$kernelver -j<n> to MAKE[0].
MAKE[0]="make KDIR=$kernel_source_dir"
# No CLEAN: dkms 3.4.5 marks it deprecated and builds in a fresh copy.
AUTOINSTALL="yes"
WINBRIDGE_EOF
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
                    --prefix) case $2 in /*) PREFIX=${2%/} ;; *) die "--prefix must be absolute" ;; esac ;;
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
