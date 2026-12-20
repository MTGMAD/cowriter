#!/usr/bin/env bash
# Installs Cowriter on Ubuntu (GNOME) as an input source.
#
#   ./scripts/install-linux.sh      (from the source code: builds it)
#   ./install.sh                    (from a downloaded release)
#
# It installs build tools (asks for your password once), builds Cowriter,
# downloads its model, registers it with IBus and adds it to GNOME's input
# sources. Then pick "Cowriter" from the keyboard menu in the top bar.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)

PREFIX=/usr/local
BIN="$PREFIX/bin/cowriter"
SHARE="$PREFIX/share/cowriter"
COMPONENT=/usr/share/ibus/component/cowriter.xml

say() { printf '\n\033[1m%s\033[0m\n' "$*"; }

if [ -x "$HERE/cowriter" ]; then
    # A downloaded release: the program is already built.
    say "1/6  Installing what Cowriter needs (your password may be asked)..."
    sudo apt-get update -qq
    sudo apt-get install -y -qq ibus libgomp1 >/dev/null
    say "2/6  Using the included build."
    built="$HERE/cowriter"
    icon="$HERE/icon.png"
else
    cd "$HERE/.."
    say "1/6  Installing build tools (your password may be asked)..."
    sudo apt-get update -qq
    sudo apt-get install -y -qq build-essential cmake clang libclang-dev pkg-config git curl ibus >/dev/null

    if ! command -v cargo >/dev/null 2>&1; then
        if [ -x "$HOME/.cargo/bin/cargo" ]; then
            export PATH="$HOME/.cargo/bin:$PATH"
        else
            say "     Installing Rust..."
            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
            export PATH="$HOME/.cargo/bin:$PATH"
        fi
    fi

    say "2/6  Building Cowriter (takes a few minutes the first time)..."
    cargo build --release -p cowriter
    built=target/release/cowriter
    icon=assets/icon-1024.png
fi

say "3/6  Installing..."
pkill -x cowriter 2>/dev/null || true
sudo install -Dm755 "$built" "$BIN"
sudo install -Dm644 "$icon" "$SHARE/icon.png"

say "4/6  Downloading the model (one time only)..."
"$BIN" --download-model

say "5/6  Registering with IBus..."
# Keep the keyboard layout the user already has (the first one in GNOME).
layout=us
variant=
first=$(gsettings get org.gnome.desktop.input-sources sources 2>/dev/null |
    grep -o "('xkb', '[^']*')" | head -n1 | sed "s/('xkb', '\(.*\)')/\1/" || true)
if [ -n "$first" ]; then
    layout=${first%%+*}
    [ "$first" != "$layout" ] && variant=${first#*+}
fi
sudo tee "$COMPONENT" >/dev/null <<EOF
<?xml version="1.0" encoding="utf-8"?>
<component>
    <name>org.freedesktop.IBus.Cowriter</name>
    <description>Cowriter: AI autocomplete as you type</description>
    <exec>$BIN --ibus</exec>
    <version>0.1.0</version>
    <author>Cowriter contributors</author>
    <license>GPL-3.0-or-later</license>
    <homepage>https://github.com/MTGMAD/cowriter</homepage>
    <textdomain>cowriter</textdomain>
    <engines>
        <engine>
            <name>cowriter</name>
            <language>en</language>
            <license>GPL-3.0-or-later</license>
            <author>Cowriter contributors</author>
            <layout>$layout</layout>
            <layout_variant>$variant</layout_variant>
            <longname>Cowriter</longname>
            <description>AI autocomplete as you type. Tab accepts a word.</description>
            <icon>$SHARE/icon.png</icon>
            <symbol>✎</symbol>
            <rank>0</rank>
        </engine>
    </engines>
</component>
EOF
ibus write-cache >/dev/null 2>&1 || true
ibus restart >/dev/null 2>&1 || true

say "6/6  Adding Cowriter to your input sources..."
sources=$(gsettings get org.gnome.desktop.input-sources sources 2>/dev/null || echo "@a(ss) []")
if ! grep -q "('ibus', 'cowriter')" <<<"$sources"; then
    case "$sources" in
        *"[]"*) new="[('ibus', 'cowriter')]" ;;
        *) new="${sources%]}, ('ibus', 'cowriter')]" ;;
    esac
    new=${new#@a(ss) }
    gsettings set org.gnome.desktop.input-sources sources "$new"
fi

say "Done. Click the keyboard menu in the top bar and choose Cowriter."
echo "(Or press Super+Space.) Then type in any app. Tab accepts a word, Esc hides."
