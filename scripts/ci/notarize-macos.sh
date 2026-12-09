#!/usr/bin/env bash
set -euo pipefail

app=${1:?usage: notarize-macos.sh path/to/Medousa.app}
for required in APPLE_CERTIFICATE_P12_BASE64 APPLE_CERTIFICATE_PASSWORD \
    APPLE_NOTARY_KEY_P8_BASE64 APPLE_NOTARY_KEY_ID APPLE_NOTARY_ISSUER_ID; do
    if [[ -z "${!required:-}" ]]; then
        echo "Missing release secret: $required" >&2
        exit 1
    fi
done

umask 077
signing_dir=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/medousa-signing.XXXXXX")
keychain="$signing_dir/release.keychain-db"
cleanup() {
    security delete-keychain "$keychain" 2>/dev/null || true
    rm -rf "$signing_dir"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

printf '%s' "$APPLE_CERTIFICATE_P12_BASE64" | base64 -D > "$signing_dir/certificate.p12"
printf '%s' "$APPLE_NOTARY_KEY_P8_BASE64" | base64 -D > "$signing_dir/notary-key.p8"
keychain_password=$(openssl rand -hex 24)
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$signing_dir/certificate.p12" -k "$keychain" \
    -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple:,codesign: -s \
    -k "$keychain_password" "$keychain" >/dev/null

identity=$(security find-identity -v -p codesigning "$keychain" |
    awk '/"Developer ID Application: / && !found { print $2; found = 1 }')
if [[ -z "$identity" ]]; then
    echo 'The certificate archive must contain a valid Developer ID Application identity.' >&2
    exit 1
fi

codesign --force --sign "$identity" --keychain "$keychain" --timestamp \
    --options runtime "$app"
codesign --verify --strict --verbose=2 "$app"
ditto -c -k --keepParent "$app" "$signing_dir/Medousa.zip"
xcrun notarytool submit "$signing_dir/Medousa.zip" --wait --timeout 20m \
    --key "$signing_dir/notary-key.p8" --key-id "$APPLE_NOTARY_KEY_ID" \
    --issuer "$APPLE_NOTARY_ISSUER_ID" --output-format json > "$signing_dir/notary.json"
cat "$signing_dir/notary.json"
jq -e '.status == "Accepted"' "$signing_dir/notary.json" >/dev/null
xcrun stapler staple "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app"
