#!/bin/bash
# Packs a Windows package folder as an update and publishes it (crates/pengvin-update).
# usage: publish-update-windows.sh <package folder> <private key file> <version> [note ...]
#        packs and signs into <package folder>/../update-out, sends nothing
#        TO=<clone of the packages' Radicle project> publish-update-windows.sh ...     then puts it there and pushes
#        ZIP=<the whole package as a zip> beside TO=...     puts it there too, for a first install (README.md)
# The project's id stands in crates/pengvin-update/src/update-from.txt, the public half of the key in update-key.txt.
set -euo pipefail
here=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
[ $# -ge 3 ] || { sed -n 3,6p "$0"; exit 2; }
package=$(readlink -f "$1") key=$(readlink -f "$2") version=$3; shift 3
out=$(dirname "$package")/update-out
if [ -e "$out" ]; then echo "$out exists: move it away first"; exit 1; fi
(cd "$here" && cargo run --release -p pengvin-update --bin pengvin-publish -- pack "$package" "$out" "$key" "$version" "$@")
[ -n "${TO:-}" ] || { echo "packed in $out; nothing sent"; exit 0; }
cd "$TO"
branch=$(git symbolic-ref --short HEAD)
# One commit without a past: the old parts are not carried along for ever.
# Its README stays.
git checkout -q --orphan next
git rm -rqf --ignore-unmatch . ':!README.md'
cp "$out"/* .
[ -z "${ZIP:-}" ] || cp "$ZIP" WingVIn-windows-x64.zip
git add -A
git commit -qm "- WingVIn $version."
git branch -qM next "$branch"
git push -f rad "$branch"
echo "sent $version"
