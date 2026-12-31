#!/bin/sh
# Installs the WingVIn beside this file for this user, as install.sh does after a build. No root, nothing outside your home.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}/WingVIn
[ "$(id -u)" != 0 ] || { echo 'Run this as your own user, not as root.' >&2; exit 1; }
[ "$(uname -sm)" = 'Linux x86_64' ] || { echo 'WingVIn runs on 64-bit Linux on an Intel or AMD processor.' >&2; exit 1; }
"$here/pengvin" --version >/dev/null || { echo 'The program does not start here. Its missing libraries:' >&2; ldd "$here/pengvin" | grep 'not found' >&2; exit 1; }
if [ -e "$data/staging/source" ]; then echo "$data/staging/source is left from an earlier try: move it away first." >&2; exit 1; fi
mkdir -p "$data/staging"
cp -r "$here/source" "$data/staging/source"
cd "$data/staging/source"
"$here/pengvin" install --source "$PWD" --staged
echo 'WingVIn is in your application menu. The launcher sets up the graphics driver (Graphics Components), which builds it here.'
