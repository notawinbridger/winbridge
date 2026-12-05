#!/bin/sh
# Tests for install.sh (repository root) that need no root and change nothing.
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
S=$PWD/../install.sh; export S
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got '$2', want '$3'"; fail=1; fi; }

deps() { # $1 = os-release contents, $2 = kernel release
    printf '%s\n' "$1" >"$tmp/os-release"
    (OS_RELEASE="$tmp/os-release" WB_NO_MAIN=1 . "$S" && deps_cmd "$2")
}
check debian "$(deps 'ID=debian' 6.1.0-18-amd64)" "apt-get install -y linux-headers-6.1.0-18-amd64 build-essential dkms"
check ubuntu-like "$(deps 'ID=linuxmint
ID_LIKE="ubuntu debian"' 6.8.0-31-generic)" "apt-get install -y linux-headers-6.8.0-31-generic build-essential dkms"
check mint "$(deps 'NAME="Linux Mint"
ID=linuxmint
ID_LIKE="ubuntu debian"' 6.8.0-51-generic)" "apt-get install -y linux-headers-6.8.0-51-generic build-essential dkms"
check lmde "$(deps 'ID=linuxmint
ID_LIKE=debian' 6.1.0-28-amd64)" "apt-get install -y linux-headers-6.1.0-28-amd64 build-essential dkms"
check fedora "$(deps 'ID=fedora' 6.9.4-200.fc40.x86_64)" "dnf install -y kernel-devel-6.9.4-200.fc40.x86_64 gcc make dkms"
check rhel-like "$(deps 'ID="rocky"
ID_LIKE="rhel centos fedora"' 5.14.0-427.el9.x86_64)" "dnf install -y kernel-devel-5.14.0-427.el9.x86_64 gcc make"
check opensuse "$(deps 'ID="opensuse-tumbleweed"
ID_LIKE="opensuse suse"' 6.9.1-1-default)" "zypper --non-interactive install kernel-default-devel gcc make"
check alpine "$(deps 'ID=alpine' 6.6.30-0-lts)" "apk add linux-lts-dev build-base"
check void "$(deps 'ID=void' 6.6.32_1)" "xbps-install -y linux-headers base-devel dkms"
# Arch-likes read the kernel's pkgbase; a kernel that is not installed falls back to "linux".
check arch-fallback "$(deps 'ID=endeavouros
ID_LIKE=arch' 0.0.0-not-installed)" "pacman -S --needed --noconfirm linux-headers gcc make dkms"
check unknown "$(deps 'ID=gentoo' 6.6.30-gentoo)" ""

# The installer's idea of the module's Wine search list matches the module.
w=$(sed -n 's/^DEFAULT_WINE=//p' "$S")
c=$(tr -d '\n' <winbridge_binfmt.c | sed -n 's/.*static char \*wine = \(.*\);module_param(wine.*/\1/p' | sed 's/"[[:space:]]*"//g; s/"//g')
check "wine defaults match module" "$w" "$c"

opts() { # $1 = interpreter, $2 = wine list
    (WB_NO_MAIN=1 . "$S" && INTERP=$1 && WINE_LIST=${2:-$DEFAULT_WINE} && module_options)
}
check "options: defaults" "$(opts /usr/local/bin/winbridge-exec)" ""
check "options: interpreter" "$(opts /usr/bin/winbridge-exec)" " interpreter=/usr/bin/winbridge-exec"
check "options: wine" "$(opts /usr/local/bin/winbridge-exec /opt/w/bin/wine:/usr/bin/wine)" " wine=/opt/w/bin/wine:/usr/bin/wine"
check "wine package: debian" "$(printf 'ID=debian\n' >"$tmp/os-release"; OS_RELEASE="$tmp/os-release" WB_NO_MAIN=1 sh -c '. "$S" && wine_cmd')" "apt-get install -y wine"

fn() { # $1 = os-release contents, $2... = function and args
    printf '%s\n' "$1" >"$tmp/os-release"; shift
    (OS_RELEASE="$tmp/os-release" WB_NO_MAIN=1 . "$S" && "$@")
}
check "tools: mint" "$(fn 'ID=linuxmint' tools_cmd)" "apt-get install -y git build-essential"
check "rust: mint uses rustup" "$(fn 'ID=linuxmint
ID_LIKE=ubuntu' rust_cmd)" ""
check "rust: arch" "$(fn 'ID=arch' rust_cmd)" "pacman -S --needed --noconfirm rust"
check "wine: mint" "$(fn 'ID=linuxmint' wine_cmd)" "apt-get install -y wine"
ge() { fn 'ID=x' version_ge "$1" "$2" && echo yes || echo no; }
check "version 1.91.0 >= 1.89" "$(ge 1.91.0 1.89)" yes
check "version 1.89.0 >= 1.89" "$(ge 1.89.0 1.89)" yes
check "version 1.100.1 >= 1.89" "$(ge 1.100.1 1.89)" yes
check "version 1.75.0 < 1.89" "$(ge 1.75.0 1.89)" no

# The manifest only ever removes winbridge program files.
mkdir -p "$tmp/m/bin"; : >"$tmp/m/bin/winbridge"; : >"$tmp/m/bin/other"
printf '%s\n' "$tmp/m/bin/winbridge" "$tmp/m/bin/other" >"$tmp/m/manifest"
(WB_NO_MAIN=1 . "$S" && MANIFEST=$tmp/m/manifest && uninstall_winbridge >/dev/null)
check "manifest removes winbridge" "$([ -e "$tmp/m/bin/winbridge" ] && echo kept || echo removed)" removed
check "manifest keeps other files" "$([ -e "$tmp/m/bin/other" ] && echo kept || echo removed)" kept

# Installing again with another --prefix keeps the earlier files in the manifest (newest first).
mkdir -p "$tmp/wbt/src/target/release"
printf '#!/bin/sh\necho "winbridge 2"\n' >"$tmp/wbt/src/target/release/winbridge"
chmod +x "$tmp/wbt/src/target/release/winbridge"
(WB_NO_MAIN=1 . "$S" && ensure_rust() { :; } && as_user() { :; } && YES=1 && BUILD_USER=t &&
    WB_TMP=$tmp/wbt && WB_VER=1 && MANIFEST=$tmp/mf/manifest &&
    PREFIX=$tmp/p1 && install_winbridge && PREFIX=$tmp/p2 && install_winbridge) >/dev/null
check "manifest keeps earlier prefix" "$(cat "$tmp/mf/manifest" 2>/dev/null)" "$tmp/p2/bin/winbridge
$tmp/p2/bin/winbridge-exec
$tmp/p1/bin/winbridge
$tmp/p1/bin/winbridge-exec"

# dkms_versions: both dkms status formats; other lines are ignored.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/dkms" <<'EOF'
#!/bin/sh
echo "winbridge-binfmt/0.7.0, 6.9.1-arch1-1, x86_64: installed"
echo "winbridge-binfmt/0.6.0: added"
echo "winbridge-binfmt, 0.5.0, 6.1.0-18-amd64, x86_64: installed"
echo "WARNING: /lib/modules/x/updates/dkms/foo.ko, is odd"
EOF
chmod +x "$tmp/bin/dkms"
check "dkms versions" "$(PATH=$tmp/bin:$PATH; fn 'ID=x' dkms_versions | tr '\n' ' ')" "0.5.0 0.6.0 0.7.0 "

# Secure Boot: signature enforcement blocks even when lockdown is "none".
sb() { # $1 = sig_enforce, $2 = lockdown ("" = absent)
    rm -rf "$tmp/sys"; mkdir -p "$tmp/sys/module/module/parameters" "$tmp/sys/kernel/security"
    echo "$1" >"$tmp/sys/module/module/parameters/sig_enforce"
    [ -z "$2" ] || echo "$2" >"$tmp/sys/kernel/security/lockdown"
    (WB_NO_MAIN=1 . "$S" && SYSFS=$tmp/sys && secure_boot_blocks) && echo blocks || echo free
}
check "secure boot: sig_enforce, lockdown none" "$(sb Y '[none] integrity confidentiality')" blocks
check "secure boot: lockdown integrity" "$(sb N 'none [integrity] confidentiality')" blocks
check "secure boot: lockdown none" "$(sb N '[none] integrity confidentiality')" free
check "secure boot: no lockdown file" "$(sb N '')" free

# Package commands still run without a controlling terminal (/dev/tty exists but does not open).
if setsid -w true </dev/null 2>/dev/null; then
    check "run_pkg without a terminal" "$(setsid -w sh -c 'WB_NO_MAIN=1 . "$S" && run_pkg "echo ran"' 2>&1 </dev/null)" ran
fi

# Paths with spaces would break the modprobe.d options line.
sh "$S" --prefix "/opt/a b" status >/dev/null 2>&1 && rc=0 || rc=$?
check "prefix with a space refused" "$rc" 1
(WB_NO_MAIN=1 . "$S" && INTERP="/opt/a b/winbridge-exec" && find_runners) >/dev/null 2>&1 && rc=0 || rc=$?
check "interpreter with a space refused" "$rc" 1

# fetch_sources clones a repository and takes the module version from its dkms.conf.
mini=$tmp/mini
mkdir -p "$mini/kmod"
cp winbridge_binfmt.c wb_pe.h Makefile dkms.conf "$mini/kmod/"
printf '[workspace.package]\nversion = "9.8.7"\n' >"$mini/Cargo.toml"
git -C "$mini" init -q && git -C "$mini" add -A &&
    git -C "$mini" -c user.name=t -c user.email=t@t.invalid commit -qm t && git -C "$mini" tag t1
got=$(WB_NO_MAIN=1 . "$S" && REPO_URL=file://$mini && REPO_REF=t1 && fetch_sources >/dev/null 2>&1 &&
    cmp -s "$WB_TMP/src/kmod/wb_pe.h" wb_pe.h && echo "$SRC $WB_VER")
check "fetch_sources: version and sources" "$got" "/usr/src/winbridge-binfmt-$(sed -n 's/^PACKAGE_VERSION="\(.*\)"$/\1/p' dkms.conf) 9.8.7"
got=$( (WB_NO_MAIN=1 . "$S" && REPO_URL=file://$tmp/nothing && REPO_REF=t1 && fetch_sources) 2>&1 >/dev/null && echo rc=0 || echo "rc=$?")
check "fetch_sources: bad repository fails" "$(echo "$got" | grep -c 'could not clone')$(echo "$got" | tail -n 1)" "1rc=1"
# The temporary clone is removed when the installer is killed (Ctrl-C, SIGTERM), too.
# Only meaningful under dash/busybox: bash runs the EXIT trap on signals anyway.
for shell in dash "busybox sh"; do
    command -v "${shell%% *}" >/dev/null 2>&1 || { echo "skip temporary clone removed on SIGTERM ($shell not installed)"; continue; }
    rm -f "$tmp/wbtmp"
    MINI=$mini OUT=$tmp/wbtmp $shell -c 'WB_NO_MAIN=1 . "$S" && REPO_URL=file://$MINI && REPO_REF=t1 &&
        fetch_sources >/dev/null 2>&1 && echo "$WB_TMP" >"$OUT" && kill -TERM $$ && sleep 5' 2>/dev/null || true
    check "temporary clone removed on SIGTERM ($shell)" "$(d=$(cat "$tmp/wbtmp" 2>/dev/null); [ -n "$d" ] && [ ! -e "$d" ] && echo removed || echo "kept $d")" removed
done
# Root installs the module from its own copy, and refuses a symlinked file in the clone.
got=$(WB_NO_MAIN=1 . "$S" && REPO_URL=file://$mini && REPO_REF=t1 && fetch_sources >/dev/null 2>&1 &&
    cmp -s "$WB_TMP/kmod/dkms.conf" dkms.conf && [ ! -L "$WB_TMP/kmod/dkms.conf" ] && echo copied)
check "fetch_sources: module copied out of the clone" "$got" copied
git -C "$mini" rm -q kmod/wb_pe.h && ln -s /etc/hostname "$mini/kmod/wb_pe.h" && git -C "$mini" add kmod/wb_pe.h &&
    git -C "$mini" -c user.name=t -c user.email=t@t.invalid commit -qm link && git -C "$mini" tag t2
got=$( (WB_NO_MAIN=1 . "$S" && REPO_URL=file://$mini && REPO_REF=t2 && fetch_sources) 2>&1 >/dev/null && echo rc=0 || echo "rc=$?")
check "fetch_sources: symlinked module file refused" "$(echo "$got" | grep -c 'no regular file kmod/wb_pe.h')$(echo "$got" | tail -n 1)" "1rc=1"
# A wine found on PATH that the module would refuse is left out of the options.
got=$(WB_NO_MAIN=1 . "$S" && good_runner "/usr/bin/wine" && ! good_runner "bin/wine" && ! good_runner "/a b/wine" &&
    ! good_runner "/a:b/wine" && echo ok)
check "runner paths the module accepts" "$got" ok

# Opt-in (slow, ~2 min): clone and build WinBridge from a git repo into a temp prefix.
if [ -n "${WB_TEST_E2E:-}" ]; then
    repo=$tmp/repo
    mkdir "$repo"
    (cd .. && tar --exclude=./target --exclude=./.git --exclude=./gui/build --exclude=./kmod/vm/out -cf - .) | tar -xf - -C "$repo"
    git -C "$repo" init -q && git -C "$repo" add -A &&
        git -C "$repo" -c user.name=t -c user.email=t@t.invalid commit -qm t && git -C "$repo" tag e2e
    (WB_NO_MAIN=1 . "$S" && YES=1 && REPO_URL=file://$repo && REPO_REF=e2e && PREFIX=$tmp/prefix &&
        MANIFEST=$tmp/prefix/manifest && fetch_sources && install_winbridge) >"$tmp/e2e.log" 2>&1 || tail -20 "$tmp/e2e.log"
    check "e2e: built from git" "$("$tmp/prefix/bin/winbridge" --version 2>&1 || true) $(readlink "$tmp/prefix/bin/winbridge-exec")" "winbridge 0.10.0 winbridge"
    check "e2e: manifest" "$(cat "$tmp/prefix/manifest" 2>/dev/null)" "$tmp/prefix/bin/winbridge
$tmp/prefix/bin/winbridge-exec"
fi

# Bad arguments are refused before anything happens.
sh "$S" --bogus >/dev/null 2>&1 && rc=0 || rc=$?
check "unknown argument refused" "$rc" 1

exit $fail
