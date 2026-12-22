#!/bin/sh
# Builds the same small, LGPL-only ffmpeg and ffprobe as build.sh, for Windows x64.
#
# Usage, in an MSYS2 UCRT64 shell: build-windows.sh <output directory>
# Needs: curl make diffutils tar xz, and from mingw-w64-ucrt-x86_64: gcc nasm pkgconf libvpx opus
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

# windows-source.sha256 pins the release. To update, replace the name and the digest in it.
archive=$(sed 's/.* //' "$here/windows-source.sha256")
curl -fsSL --retry 3 -o "$archive" "https://ffmpeg.org/releases/$archive"
sha256sum -c "$here/windows-source.sha256"
mkdir -p "$out/licences/source"
# The LGPL asks for the source of exactly this build. It is shipped beside the programs.
cp "$archive" "$here/build-windows.sh" "$here/configure-flags.txt" "$here/windows-source.sha256" \
    "$out/licences/source/"
tar xf "$archive"
cd "${archive%.tar.xz}"
# FFmpeg 8 removed libpostproc, and with it the switch. On Windows the programs read their
# input through an open file (fd:), not a path.
# shellcheck disable=SC2046 # one flag per word
./configure $(grep -v '^--disable-postproc$' "$here/configure-flags.txt") --enable-protocol=fd \
    --pkg-config-flags=--static --extra-ldflags=-static
make -j"$(nproc)" ffmpeg.exe ffprobe.exe
if ! ./ffmpeg.exe -hide_banner -L | grep -q "GNU Lesser General Public"; then
    echo "This build is not under the LGPL" >&2
    exit 1
fi
strip ffmpeg.exe ffprobe.exe
# Anything else would have to be shipped too, and be readable from inside the sandbox.
for library in $(objdump -p ffmpeg.exe ffprobe.exe | sed -n 's/^\tDLL Name: //p' | tr 'A-Z' 'a-z' | sort -u); do
    case $library in
        api-ms-win-crt-*.dll | bcrypt.dll | kernel32.dll | shell32.dll) ;;
        *)
            echo "This build needs $library" >&2
            exit 1
            ;;
    esac
done
cp ffmpeg.exe ffprobe.exe "$out/"
cp COPYING.LGPLv2.1 LICENSE.md "$out/licences/"

# Read by scripts/generate_third_party.py, so that the notices and the SBOM name what was built in.
package=mingw-w64-ucrt-x86_64
licences=$MINGW_PREFIX/share/licenses
component() {
    version=$(pacman -Q "$package-$1" | cut -d ' ' -f 2)
    cp "$3" "$out/licences/$1.txt"
    printf ',\n{"name": "%s", "version": "%s", "license": "%s", "purl": "pkg:alpm/msys/%s@%s", "texts": ["%s.txt"]}' \
        "$1" "$version" "$2" "$package-$1" "$(echo "$version" | sed 's/:/%3A/g; s/+/%2B/g')" "$1"
}
{
    version=$(cat RELEASE)
    printf '[\n{"name": "ffmpeg", "version": "%s", "license": "LGPL-2.1-or-later", "purl": "pkg:generic/ffmpeg@%s", "texts": ["COPYING.LGPLv2.1"]}' \
        "$version" "$version"
    # MSYS2 leaves this one out of its package.
    component libvpx BSD-3-Clause "$here/libvpx-LICENSE.txt"
    component opus BSD-3-Clause "$licences/opus/COPYING"
    component crt ZPL-2.1 "$licences/crt/COPYING.MinGW-w64-runtime.txt"
    component libwinpthread "MIT AND BSD-3-Clause" "$licences/libwinpthread/COPYING"
    component gcc "GPL-3.0-or-later WITH GCC-exception-3.1" "$licences/gcc/COPYING.RUNTIME"
    printf '\n]\n'
} > "$out/licences/components.json"
