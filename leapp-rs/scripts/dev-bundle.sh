#!/usr/bin/env bash
# Builds a signed dev app bundle: target/Leapp RS.dev.app. Run it in leapp-rs/ (or anywhere: it
# moves to leapp-rs/ itself). It is idempotent. It touches the login keychain the first time
# (it adds a self-signed code-signing certificate). Never run it from a test.
set -euo pipefail

cd "$(dirname "$0")/.."

CERT_NAME="Leapp RS Local Signing"
APP="target/Leapp RS.dev.app"

cargo build --release -p leapp-app

VERSION="$(cargo metadata --no-deps --format-version 1 |
  python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "leapp-app"))')"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/leapp-app "$APP/Contents/MacOS/leapp-app"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.leapp-rs.dev</string>
  <key>CFBundleName</key><string>Leapp RS</string>
  <key>CFBundleExecutable</key><string>leapp-app</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# No `-v`: it hides an identity that is not yet trusted, so a second run would import a duplicate.
LOGIN_KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"
# Pinned: the OpenSSL 3 of Homebrew writes a PKCS12 (AES, PBKDF2) that `security import` rejects.
# The LibreSSL of macOS writes the older format that it reads.
OPENSSL=/usr/bin/openssl

IDENTITIES="$(security find-identity -p codesigning "$LOGIN_KEYCHAIN")"
if grep -qF "\"$CERT_NAME\"" <<<"$IDENTITIES"; then
  echo "Using the existing signing certificate \"$CERT_NAME\"."
else
  echo "No signing certificate \"$CERT_NAME\": creating a self-signed one in the login keychain."
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  cat > "$TMP/cert.conf" <<CONF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $CERT_NAME
[ext]
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
basicConstraints = critical, CA:false
CONF
  "$OPENSSL" req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -keyout "$TMP/key.pem" -out "$TMP/cert.pem" -config "$TMP/cert.conf"
  P12_PASS="$("$OPENSSL" rand -hex 16)"
  P12_PASS="$P12_PASS" "$OPENSSL" pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" \
    -out "$TMP/cert.p12" -passout env:P12_PASS
  security import "$TMP/cert.p12" -k "$LOGIN_KEYCHAIN" -P "$P12_PASS" -T /usr/bin/codesign
  echo "macOS will now ask for your login password, to trust \"$CERT_NAME\" for code signing only."
  security add-trusted-cert -r trustRoot -p codeSign -k "$LOGIN_KEYCHAIN" "$TMP/cert.pem"
  echo "Created and trusted \"$CERT_NAME\"."
fi

codesign --force --sign "$CERT_NAME" "$APP"
echo "Built $APP (version $VERSION). Open it with: open \"$APP\""
