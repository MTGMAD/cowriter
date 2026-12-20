#!/bin/sh
# Builds Cowriter.app and installs it in ~/Applications.
# Usage: ./scripts/make-mac-app.sh
set -eu

cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
BUNDLE_ID="io.github.mtgmad.cowriter"

echo "Building Cowriter $VERSION..."
cargo build --release -p cowriter

APP="target/Cowriter.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/cowriter "$APP/Contents/MacOS/Cowriter"

# App icon, from assets/icon-1024.png.
ICONSET="target/AppIcon.iconset"
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z $size $size assets/icon-1024.png --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) assets/icon-1024.png --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Cowriter</string>
  <key>CFBundleDisplayName</key><string>Cowriter</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>Cowriter</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHumanReadableCopyright</key><string>GPL-3.0-or-later</string>
</dict>
</plist>
PLIST

# Sign with a local certificate that stays the same between builds, so macOS
# keeps the permissions you granted. Made once, in your login keychain.
IDENTITY="Cowriter Local Signing"
if [ -n "${CI:-}" ]; then
  IDENTITY=-  # build machines can't answer keychain prompts
elif ! security find-certificate -c "$IDENTITY" >/dev/null 2>&1; then
  echo "Creating a local signing certificate (one time only)..."
  TMP=$(mktemp -d)
  cat > "$TMP/cert.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $IDENTITY
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
  /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$TMP/cert.cnf" \
    -keyout "$TMP/key.pem" -out "$TMP/cert.pem" 2>/dev/null &&
  /usr/bin/openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
    -name "$IDENTITY" -passout pass:cowriter -out "$TMP/id.p12" &&
  security import "$TMP/id.p12" -k "$HOME/Library/Keychains/login.keychain-db" \
    -P cowriter -T /usr/bin/codesign >/dev/null ||
    echo "Could not create the signing certificate."
  rm -rf "$TMP"
fi
[ "$IDENTITY" != - ] && echo "Signing (if macOS asks to use the key, click Always Allow)..."
if ! codesign --force --sign "$IDENTITY" --identifier "$BUNDLE_ID" "$APP" 2>/dev/null; then
  echo "Note: signing with the local certificate failed; using a temporary signature."
  echo "      macOS may ask for permissions again after this update."
  codesign --force --sign - --identifier "$BUNDLE_ID" "$APP"
fi

mkdir -p "$HOME/Applications"
pkill -x Cowriter 2>/dev/null || true
rm -rf "$HOME/Applications/Cowriter.app"
cp -R "$APP" "$HOME/Applications/"

echo
echo "Installed: $HOME/Applications/Cowriter.app"
echo "Open it with:  open ~/Applications/Cowriter.app"
echo "Logs:          ~/Library/Logs/Cowriter/cowriter.log"
