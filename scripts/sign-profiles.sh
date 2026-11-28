#!/bin/sh
# Validate profiles/*.json, merge them into dist/profiles.json and sign it.
# Usage: scripts/sign-profiles.sh <gpg-key-id>   (WINBRIDGE_BIN overrides the winbridge binary)
set -eu
key=${1:?usage: $0 <gpg-key-id>}
wb=${WINBRIDGE_BIN:-winbridge}
cd "$(dirname "$0")/.."
set -- profiles/*.json
[ -e "$1" ] || { echo "no profiles in profiles/ to publish" >&2; exit 1; }
mkdir -p dist
"$wb" profiles bundle "$@" -o dist/profiles.json
gpg --local-user "$key" --armor --output dist/profiles.json.asc --detach-sign dist/profiles.json
gpg --local-user "$key" --output dist/profiles.json.sig --detach-sign dist/profiles.json
gpg --export "$key" > dist/maintainer-key.gpg
sha256sum dist/profiles.json
echo "publish dist/profiles.json, dist/profiles.json.sig and dist/maintainer-key.gpg (key via a separate trusted channel)"
