#!/bin/sh
# Run the GUI tests against the real winbridge CLI in a throwaway WINBRIDGE_HOME.
# Usage: tests/run.sh <path-to-winbridge> <path-to-tst_gui>
set -eu
[ $# -eq 2 ] && [ -x "$1" ] && [ -x "$2" ] || {
    echo "usage: $0 <path-to-winbridge> <path-to-tst_gui> (build the CLI first; ctest: -DWINBRIDGE_CLI=...)" >&2
    exit 2
}
wb=$(realpath "$1"); tst=$(realpath "$2")
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
export WINBRIDGE_HOME="$home" WINBRIDGE_BIN="$wb"
mkdir -p "$home/apps"
# Fixture: one registered app (registering does not start Wine) and one profile.
cp /usr/lib/wine/x86_64-windows/cmd.exe "$home/apps/fixture.exe"
"$wb" configure --global >/dev/null
printf '%s' '{"name":"Fixture profile","exe_name":"fixture.exe"}' > "$home/p.json"
"$wb" profiles add "$home/p.json" >/dev/null
"$wb" add "$home/apps/fixture.exe" --name Fixture >/dev/null
# Not exec: the EXIT trap must still remove the throwaway home (set -e keeps the exit status).
"$tst" -platform offscreen -input "$(dirname "$0")"
# Backend tests that need a scripted CLI.
WINBRIDGE_BIN="$(realpath "$(dirname "$0")/fake/winbridge")" "$tst" -platform offscreen -input "$(dirname "$0")/fake/split_utf8.qml"
