#!/bin/bash
# Signs the universal Mac build with your Developer ID, notarizes it and
# staples the tickets: first the .app, then the .dmg made from it.
#
#   scripts/sign-mac.sh "Developer ID Application: Your Name (TEAMID)" <notarytool profile>
#
# or with RW_SIGN_IDENTITY and RW_NOTARY_PROFILE set instead of the two
# arguments. The profile is one you made once with
#   xcrun notarytool store-credentials <profile>
# Nothing here looks up identities or reads the keychain itself: codesign and
# notarytool use what you give them.

set -euo pipefail

ID="${1:-${RW_SIGN_IDENTITY:-}}"
PROFILE="${2:-${RW_NOTARY_PROFILE:-}}"
if [ -z "$ID" ] || [ -z "$PROFILE" ]; then
    sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
fi

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

step() { printf '\n==> %s\n' "$*"; }

step "Building the universal app (ad-hoc signed by the build)"
cargo tauri build --target universal-apple-darwin --config app/tauri.bundle.json --bundles app
APP="target/universal-apple-darwin/release/bundle/macos/RockWheel.app"

# Inside out: the two helpers, the Last.fm helper's own app, then the bundle
# with its main executable. Hardened runtime and a secure timestamp on each,
# as notarization requires; the Apple events entitlement only on the app
# itself.
step "Signing with $ID"
sign() { codesign --force --timestamp --options runtime -s "$ID" "$@"; }
sign "$APP/Contents/MacOS/ipodpatcher"
sign "$APP/Contents/MacOS/rw-helper"
sign "$APP/Contents/Library/LoginItems/RockWheel Last.fm.app"
sign --entitlements app/Entitlements.plist "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

# The app's root command runs the helper only if, without its signature, it
# hashes to what the build recorded: check that signing kept it so
step "Checking the signed helper against the build's record"
CHECK=$(mktemp -d)
cp "$APP/Contents/MacOS/rw-helper" "$CHECK/rw-helper"
codesign --force -s - "$CHECK/rw-helper" >/dev/null 2>&1
codesign --remove-signature "$CHECK/rw-helper"
GOT=$(shasum -a 256 "$CHECK/rw-helper" | cut -c1-64)
rm -rf "$CHECK"
if [ "$GOT" != "$(tr -d '[:space:]' < app/binaries/rw-helper.sha256)" ]; then
    echo "the signed rw-helper doesn't match app/binaries/rw-helper.sha256" >&2
    exit 1
fi

step "Notarizing the app"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
ditto -c -k --keepParent "$APP" "$WORK/app.zip"
xcrun notarytool submit "$WORK/app.zip" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$APP"

step "Making, signing and notarizing the disk image (made without mounting anything)"
DMG=$(cargo xtask dmg "$APP" | tail -1)
codesign --force --timestamp -s "$ID" "$DMG"
xcrun notarytool submit "$DMG" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$DMG"

step "Checking"
codesign --verify --deep --strict --verbose=2 "$APP"
spctl --assess --type execute --verbose=4 "$APP"
spctl --assess --type open --context context:primary-signature --verbose=4 "$DMG"
xcrun stapler validate "$APP"
xcrun stapler validate "$DMG"
printf '\nDone:\n  %s\n  %s\n' "$APP" "$DMG"
