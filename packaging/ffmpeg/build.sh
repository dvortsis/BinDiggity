#!/bin/sh
# Builds the small, LGPL-only ffmpeg and ffprobe that BinDiggity runs in its sandbox, from the
# distribution's own source package, so that they get its security updates.
#
# Usage: build.sh <output directory>
# Needs source package entries in apt and: build-essential dpkg-dev nasm pkg-config libvpx-dev libopus-dev
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
apt-get source --only-source ffmpeg
mkdir -p "$out/licences/source"
# The LGPL asks for the source of exactly this build. It is shipped beside the programs.
find . -maxdepth 1 -type f -exec cp {} "$out/licences/source/" \;
cp "$here/build.sh" "$here/configure-flags.txt" "$out/licences/source/"
cd ffmpeg-*/
# shellcheck disable=SC2046 # one flag per word
./configure $(cat "$here/configure-flags.txt") --pkg-config-flags=--static --extra-ldflags=-static
make -j"$(nproc)" ffmpeg ffprobe
if ! ./ffmpeg -hide_banner -L | grep -q "GNU Lesser General Public"; then
    echo "This build is not under the LGPL" >&2
    exit 1
fi
strip ffmpeg ffprobe
cp ffmpeg ffprobe "$out/"
cp COPYING.LGPLv2.1 LICENSE.md "$out/licences/"
for library in libvpx-dev libopus-dev libc6-dev; do
    cp "/usr/share/doc/$library/copyright" "$out/licences/$library.txt"
done

# Read by scripts/generate_third_party.py, so that the notices and the SBOM name what was built in.
version() { dpkg-query -W -f '${Version}' "$1"; }
ffmpeg_version=$(sed -n 's/^Version: //p' "$out"/licences/source/ffmpeg_*.dsc | head -n 1)
distribution=$(. /etc/os-release && echo "$ID")
component() {
    printf '{"name": "%s", "version": "%s", "license": "%s", "purl": "pkg:deb/%s/%s@%s", "texts": ["%s"]}' \
        "$1" "$2" "$3" "$distribution" "$1" "$(echo "$2" | sed 's/:/%3A/g; s/+/%2B/g')" "$4"
}
{
    echo '['
    component ffmpeg "$ffmpeg_version" LGPL-2.1-or-later COPYING.LGPLv2.1; echo ,
    component libvpx "$(version libvpx-dev)" BSD-3-Clause libvpx-dev.txt; echo ,
    component opus "$(version libopus-dev)" BSD-3-Clause libopus-dev.txt; echo ,
    component glibc "$(version libc6-dev)" LGPL-2.1-or-later libc6-dev.txt; echo
    echo ']'
} > "$out/licences/components.json"
