#!/usr/bin/env bash
# End-to-end test of the IBus engine against a real ibus-daemon.
# Needs: ibus, python3-gi, gir1.2-ibus-1.0, and write access to /usr/share/ibus/component.
# Run inside a private D-Bus session: dbus-run-session -- tests/linux/run.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=${COWRITER_BIN:-$here/../../target/debug/cowriter}
bin=$(realpath "$bin")
tmp=$(mktemp -d)
export HOME=$tmp XDG_CONFIG_HOME=$tmp/.config XDG_CACHE_HOME=$tmp/.cache XDG_DATA_HOME=$tmp/.local/share
mkdir -p "$XDG_CONFIG_HOME/cowriter"
printf '[backend]\nkind = "ollama"\nurl = "http://127.0.0.1:11434"\nmodel = "test"\n' >"$XDG_CONFIG_HOME/cowriter/config.toml"

${SUDO:-} tee /usr/share/ibus/component/cowriter-test.xml >/dev/null <<XML
<?xml version="1.0" encoding="utf-8"?>
<component>
    <name>org.freedesktop.IBus.Cowriter</name>
    <description>Cowriter (test)</description>
    <exec>/usr/bin/env RUST_LOG=cowriter=debug $bin --ibus</exec>
    <version>0.0.0</version><author>test</author><license>GPL</license>
    <homepage>https://github.com/MTGMAD/cowriter</homepage><textdomain>cowriter</textdomain>
    <engines><engine>
        <name>cowriter</name><language>en</language><license>GPL</license><author>test</author>
        <layout>us</layout><longname>Cowriter</longname><description>test</description>
        <icon>input-keyboard</icon><rank>0</rank>
    </engine></engines>
</component>
XML

python3 "$here/fake_server.py" &
server=$!
G_MESSAGES_DEBUG=all ibus-daemon --xim=no --panel=disable --emoji-extension=disable -v >"$tmp/daemon.log" 2>&1 &
daemon=$!
trap 'kill ${engine:-} $server $daemon 2>/dev/null || true; ${SUDO:-} rm -f /usr/share/ibus/component/cowriter-test.xml' EXIT
sleep 2  # let the daemon and the stand-in server start
# Start the engine ourselves so its output is captured (IBus would start it otherwise).
RUST_LOG=cowriter=debug "$bin" --ibus >"$tmp/engine.out" 2>&1 &
engine=$!
sleep 1
ibus list-engine 2>/dev/null | grep -i cowriter || echo "IBus does not list the cowriter engine"
status=0
python3 "$here/ibus_client.py" || status=$?
if [ $status -ne 0 ]; then
    echo "--- cowriter log"; cat "$XDG_DATA_HOME/cowriter/logs/cowriter.log" || true
    echo "--- engine output"; cat "$tmp/engine.out" || true
    echo "--- ibus-daemon log"; cat "$tmp/daemon.log" || true
fi
exit $status
