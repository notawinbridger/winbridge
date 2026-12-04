#!/usr/bin/env bash
# Boot a kernel in QEMU with a tiny initramfs and test winbridge_binfmt.ko inside the guest.
# Nothing module-related touches the host kernel. See README.md.
set -euo pipefail

usage() {
	cat <<EOF
usage: $0 [--kernel IMAGE] [--kver VERSION] [--ko MODULE.ko] [--no-module] [--timeout SECONDS]
  --kernel   kernel image to boot (default /boot/vmlinuz-linux)
  --kver     kernel release (default: read from the image with file(1), else uname -r)
  --ko       prebuilt module (default: kmod/winbridge_binfmt.ko, built with
             make -C kmod KDIR=/usr/lib/modules/<kver>/build)
  --no-module  boot without the module; run only the module-independent checks
  --timeout  QEMU wall-clock limit (default 180)
EOF
}

die() { echo "run.sh: $*" >&2; exit 2; }

VM_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
KMOD_DIR=$(dirname "$VM_DIR")
KERNEL=/boot/vmlinuz-linux
KVER=
KO=
NO_MODULE=0
TIMEOUT=180

while [ $# -gt 0 ]; do
	case $1 in
	--kernel) KERNEL=${2:?}; shift 2 ;;
	--kver) KVER=${2:?}; shift 2 ;;
	--ko) KO=${2:?}; shift 2 ;;
	--no-module) NO_MODULE=1; shift ;;
	--timeout) TIMEOUT=${2:?}; shift 2 ;;
	-h|--help) usage; exit 0 ;;
	*) usage >&2; exit 2 ;;
	esac
done

[ -r "$KERNEL" ] || die "kernel image $KERNEL is not readable by $(id -un); copy it somewhere readable (needs root) and pass --kernel"
if [ -z "$KVER" ]; then
	KVER=$(file -b "$KERNEL" | sed -n 's/.*version \([^ ,]*\).*/\1/p')
	[ -n "$KVER" ] || KVER=$(uname -r)
fi

for tool in gcc qemu-system-x86_64 timeout; do
	command -v "$tool" >/dev/null || die "$tool not found"
done
[ -f /usr/lib/libc.a ] || die "static glibc (/usr/lib/libc.a) not found; static init cannot be built"

# --- module ---
if [ "$NO_MODULE" = 0 ]; then
	if [ -z "$KO" ]; then
		[ -f "$KMOD_DIR/winbridge_binfmt.c" ] && [ -f "$KMOD_DIR/Makefile" ] ||
			die "module sources not found in $KMOD_DIR (winbridge_binfmt.c, Makefile); use --no-module to test the harness alone"
		KDIR=/usr/lib/modules/$KVER/build
		[ -d "$KDIR" ] || die "kernel headers for $KVER not found at $KDIR"
		# always run make: it is incremental, and kbuild rebuilds when KDIR changes
		make -C "$KMOD_DIR" KDIR="$KDIR" >&2 || die "module build failed"
		KO=$KMOD_DIR/winbridge_binfmt.ko
	fi
	[ -f "$KO" ] || die "module $KO not found"
	case $KO in *.ko) ;; *) die "$KO: pass an uncompressed .ko" ;; esac
	if command -v modinfo >/dev/null; then
		vermagic=$(modinfo -F vermagic "$KO" | cut -d' ' -f1)
		[ "$vermagic" = "$KVER" ] || die "$KO was built for '$vermagic', kernel is '$KVER'"
	fi
fi

# --- initramfs ---
WORK=$(mktemp -d -p "${XDG_RUNTIME_DIR:-/tmp}" wbvm.XXXXXX)
trap 'rm -rf "$WORK"' EXIT
ROOT=$WORK/root
mkdir -p "$ROOT"/{dev,proc,sys,t,samples}

CFLAGS=(-static -O2 -Wall -Wextra -Werror)
gcc "${CFLAGS[@]}" -o "$ROOT/init" "$VM_DIR/init.c"
gcc "${CFLAGS[@]}" -o "$ROOT/fakeinterp" "$VM_DIR/fakeinterp.c"
cp "$ROOT/fakeinterp" "$ROOT/fakeinterp-sh"

WINE=/usr/lib/wine
# secedit.exe: small console exe in both arches; shfolder.dll: DLL, CUI subsystem;
# vga.dll: subsystem native(1), must not be claimed
cp "$WINE/x86_64-windows/secedit.exe" "$ROOT/samples/x64.exe"
cp "$WINE/x86_64-windows/shfolder.dll" "$ROOT/samples/x64.dll"
cp "$WINE/i386-windows/secedit.exe" "$ROOT/samples/i386.exe"
cp "$WINE/x86_64-windows/vga.dll" "$ROOT/samples/native.dll"
[ "$NO_MODULE" = 1 ] || cp "$KO" "$ROOT/winbridge_binfmt.ko"

INITRD=$WORK/initrd.cpio
if command -v cpio >/dev/null; then
	(cd "$ROOT" && find . | LC_ALL=C sort | cpio -o -H newc -R 0:0 --quiet) >"$INITRD"
elif command -v bsdcpio >/dev/null; then
	(cd "$ROOT" && find . | LC_ALL=C sort | bsdcpio -o -H newc -R 0:0 --quiet) >"$INITRD"
elif command -v bsdtar >/dev/null; then
	(cd "$ROOT" && bsdtar --format newc --uid 0 --gid 0 -cf - .) >"$INITRD"
else
	die "no cpio, bsdcpio or bsdtar found"
fi

# --- boot ---
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
	ACCEL=(-enable-kvm -cpu host)
	echo "run.sh: using KVM" >&2
else
	ACCEL=(-cpu max)
	echo "run.sh: /dev/kvm not accessible, using TCG (slow)" >&2
fi

mkdir -p "$VM_DIR/out"
LOG=$VM_DIR/out/console-$KVER.log
[ "$NO_MODULE" = 0 ] || LOG=$VM_DIR/out/console-$KVER-nomod.log
echo "run.sh: booting $KERNEL ($KVER), console log: $LOG" >&2
rc=0
timeout -k 10 "$TIMEOUT" qemu-system-x86_64 "${ACCEL[@]}" \
	-kernel "$KERNEL" -initrd "$INITRD" \
	-nographic -no-reboot -m 512 \
	-append "console=ttyS0 panic=-1 quiet" \
	</dev/null >"$LOG" 2>&1 || rc=$?
tr -d '\r' <"$LOG" >"$LOG.tmp" && mv "$LOG.tmp" "$LOG"

grep -ao 'WBTEST .*' "$LOG" || true
if grep -aq 'WBTEST RESULT PASS$' "$LOG"; then
	exit 0
fi
if grep -aq 'WBTEST RESULT FAIL$' "$LOG"; then
	exit 1
fi
if [ "$rc" = 124 ] || [ "$rc" = 137 ]; then
	echo "run.sh: TIMEOUT after ${TIMEOUT}s" >&2
elif grep -q 'Kernel panic' "$LOG"; then
	echo "run.sh: KERNEL PANIC" >&2
else
	echo "run.sh: no WBTEST RESULT line (qemu exit $rc)" >&2
fi
echo "---- last 50 console lines ----" >&2
tail -n 50 "$LOG" >&2
exit 3
