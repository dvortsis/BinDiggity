#!/bin/sh
# Installs or updates BinDiggity for the current user, without root, and starts it as a service.
set -eu
umask 022

usage() {
    cat <<END
Usage: ./install.sh [--data FOLDER] [--port PORT]

  --data FOLDER   Where BinDiggity keeps everything. A new folder on a local disk with a lot of
                  space, not on a network share. Default: ~/.local/share/bindiggity/UsenetData
  --port PORT     Port on this computer. Default: 8765

Run it again from a newer download to update. Settings and data stay as they are.
END
}

fail() {
    echo "$*" >&2
    exit 1
}

source=$(dirname "$(readlink -f "$0")")
program=$HOME/.local/lib/bindiggity
config=$HOME/.config/bindiggity/bindiggity.conf
units=$HOME/.config/systemd/user
applications=$HOME/.local/share/applications

data=
port=
while [ $# -gt 0 ]; do
    case $1 in
        --data | --port)
            [ -n "${2:-}" ] || fail "$1 needs a value."
            if [ "$1" = --data ]; then data=$2; else port=$2; fi
            shift 2
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            usage >&2
            exit 2
            ;;
    esac
done

[ "$(id -u)" -ne 0 ] || fail "Run this as the user who will use BinDiggity, not as root."
[ "$source" != "$program" ] || fail "Run this from a new download, not from the installed copy."
version=$("$source/bindiggity-app" --version) ||
    fail "This download does not run here. It needs a 64-bit PC (x86-64) and a current Linux distribution."
if [ -f "$config" ] && [ -n "$data$port" ]; then
    fail "BinDiggity already has settings. Change them in $config and restart the service."
fi
case $port in *[!0-9]*) fail "--port needs a number." ;; esac
case $data in
    '' | /*) ;;
    *) data=$PWD/$data ;;
esac

# An update replaces the program folder, so nothing else may be in it.
root=${data:-$HOME/.local/share/bindiggity/UsenetData}
if [ -f "$config" ]; then
    # shellcheck source=/dev/null
    set_root=$(BINDIGGITY_DATA_ROOT='' && . "$config" && printf '%s' "$BINDIGGITY_DATA_ROOT")
    root=${set_root:-$root}
fi
case $(readlink -m "$root")/ in
    "$(readlink -m "$program")"/* | "$(readlink -m "$program.new")"/* | "$(readlink -m "$program.old")"/*)
        fail "The data folder $root is inside the program folder $program, which an update replaces. Choose or move it to another folder first."
        ;;
esac

if [ ! -f "$config" ]; then
    mkdir -p "$(dirname "$config")"
    quoted=$(printf '%s' "${data:-$HOME/.local/share/bindiggity/UsenetData}" | sed "s/'/'\\\\''/g")
    (
        umask 077
        cat >"$config" <<END
# Settings for BinDiggity. Apply changes with: systemctl --user restart bindiggity
BINDIGGITY_DATA_ROOT='$quoted'
BINDIGGITY_BIND=127.0.0.1:${port:-8765}

# To use it from other devices, set up an HTTPS reverse proxy as described in
# docs/INSTALL.md, and fill in these lines:
#BINDIGGITY_MODE=docker
#BINDIGGITY_DEDICATED_HOSTNAME=usenet.example.org
#BINDIGGITY_HOSTNAME_IS_DEDICATED=true
#BINDIGGITY_ADMIN_PASSWORD_HASH_FILE='$HOME/.config/bindiggity/admin.hash'
END
    )
fi

# The new copy is complete before the old one stops.
mkdir -p "$(dirname "$program")" "$HOME/.local/bin" "$units" "$applications"
rm -rf "$program.new" "$program.old"
cp -R "$source" "$program.new"
systemctl --user stop bindiggity 2>/dev/null || true
[ ! -d "$program" ] || mv "$program" "$program.old"
mv "$program.new" "$program"
rm -rf "$program.old"
ln -sf "$program/bindiggity" "$HOME/.local/bin/bindiggity"
cp "$program/bindiggity.service" "$units/bindiggity.service"
cat >"$applications/bindiggity.desktop" <<END
[Desktop Entry]
Type=Application
Name=BinDiggity
Comment=Browse and download Usenet binaries
Exec="$program/bindiggity" open
Icon=$program/ui/branding/favicons/favicon-192.png
Terminal=false
Categories=Network;
END
echo "Installed $version in $program"

if ! systemctl --user daemon-reload 2>/dev/null; then
    echo "There is no systemd for this user here, so BinDiggity was not started as a service."
    echo "Sign in directly as this user (not with su or sudo) and run this again,"
    echo "or start it by hand: $program/bindiggity run"
    exit 0
fi
systemctl --user enable --quiet bindiggity
systemctl --user restart bindiggity
if ! loginctl enable-linger 2>/dev/null &&
    [ "$(loginctl show-user "$(id -un)" -P Linger 2>/dev/null)" != yes ]; then
    echo "It stops when you sign out. To keep it running: sudo loginctl enable-linger $(id -un)"
fi
echo "Starting..."
link=$("$program/bindiggity" link) || exit 1
echo
echo "BinDiggity is running. Open this link in a browser on this computer. It works once:"
echo "  $link"
echo "Later, use the BinDiggity icon or: $HOME/.local/bin/bindiggity open"
