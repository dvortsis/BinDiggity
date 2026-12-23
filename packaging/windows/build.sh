#!/bin/sh
# Puts the finished parts together as the installer and the portable zip.
#
# Usage: build.sh <programs> <interface> <ffmpeg> <output folder>
#   programs   Cargo's release folder
#   interface  frontend/dist
#   ffmpeg     what packaging/ffmpeg/build-windows.sh made
# Needs makensis and Python 3, and `cargo fetch` and `npm ci` done for the licence notices.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
name=BinDiggity-$version-windows-x64
mkdir -p "$4"
out=$(cd "$4" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python=$(command -v python || command -v python3)
app=$work/$name-portable
mkdir -p "$app/third-party/ffmpeg"

cp "$1/BinDiggity.exe" "$1/bindiggity-app.exe" "$1/bindiggity-media-worker.exe" "$app/"
cp "$3/ffmpeg.exe" "$3/ffprobe.exe" "$app/"
cp -R "$2" "$app/ui"
cp "$root/LICENSE" "$app/LICENSE.txt"
"$python" "$root/scripts/generate_third_party.py" --target x86_64-pc-windows-msvc \
    --extra "$3/licences/components.json" --out "$app/third-party"
cp -R "$3/licences/." "$app/third-party/ffmpeg/"

# Git Bash and MSYS2 do not translate a path inside an option.
native() { if command -v cygpath >/dev/null; then cygpath -w "$1"; else echo "$1"; fi; }
makensis -V2 -WX "-DVERSION=$version" "-DPAYLOAD=$(native "$app")" \
    "-DOUTPUT=$(native "$out/$name-setup.exe")" "$(native "$here/installer.nsi")"
cd "$work"
"$python" -m zipfile -c "$out/$name-portable.zip" "$name-portable"
ls -l "$out"
