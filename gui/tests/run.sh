#!/bin/sh
# Run the GUI tests against the real winbridge CLI in a throwaway WINBRIDGE_HOME.
# Usage: tests/run.sh <path-to-winbridge> <path-to-tst_gui>
set -eu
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
exec "$tst" -platform offscreen -input "$(dirname "$0")"
