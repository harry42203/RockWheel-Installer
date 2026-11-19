#!/bin/bash
# Signs the universal Mac build with your Developer ID, notarizes it and
# staples the tickets: first the .app, then the app's update made from it
# (RockWheel-mac.app.tar.gz and its updater signature), then the .dmg.
#
#   RW_UPDATER_KEY=<updater private key file> scripts/sign-mac.sh "Developer ID Application: Your Name (TEAMID)" <notarytool profile>
#
# or with RW_SIGN_IDENTITY and RW_NOTARY_PROFILE set instead of the two
# arguments. The profile is one you made once with
#   xcrun notarytool store-credentials <profile>
# RW_UPDATER_KEY_PASSWORD holds the updater key's password, if it has one.
# The build is `cargo xtask build`'s: the release path, which refuses a
# test build's settings and the updater's placeholder public key.
#
#   scripts/sign-mac.sh --no-notarize "Developer ID Application: …" <built .app>…
#
# signs apps already built (RockWheel.app, RockWheel Test.app), in place, the
# same way, and stops there: no build, no notarization, no disk image. For
# test builds on this Mac: with one identity and the bundles' fixed
# identifiers, macOS's privacy settings (removable volumes, Automation) know
# each build as the same app.
# Nothing here looks up identities or reads the keychain itself: codesign and
# notarytool use what you give them.

set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

step() { printf '\n==> %s\n' "$*"; }

# Inside out: the two helpers, the Last.fm helper's own app, then the bundle
# with its main executable. Hardened runtime and a secure timestamp on each,
# as notarization requires; the Apple events entitlement only on the app
# itself.
sign_app() {
    local app="$1"
    step "Signing $app with $ID"
    sign() { codesign --force --timestamp --options runtime -s "$ID" "$@"; }
    sign "$app/Contents/MacOS/ipodpatcher"
    sign "$app/Contents/MacOS/rw-helper"
    sign "$app/Contents/Library/LoginItems/RockWheel Last.fm.app"
    sign --entitlements app/Entitlements.plist "$app"
    codesign --verify --deep --strict --verbose=2 "$app"

    # The app's root command runs the helper only if, without its signature,
    # it hashes to what the build recorded: check that signing kept it so
    step "Checking the signed helper against the build's record"
    local check
    check=$(mktemp -d)
    cp "$app/Contents/MacOS/rw-helper" "$check/rw-helper"
    codesign --force -s - "$check/rw-helper" >/dev/null 2>&1
    codesign --remove-signature "$check/rw-helper"
    local got
    got=$(shasum -a 256 "$check/rw-helper" | cut -c1-64)
    rm -rf "$check"
    if [ "$got" != "$(tr -d '[:space:]' < app/binaries/rw-helper.sha256)" ]; then
        echo "the signed rw-helper doesn't match app/binaries/rw-helper.sha256" >&2
        exit 1
    fi
    codesign -d -r- "$app" 2>&1 | sed -n 's/^designated => /  designated requirement: /p'
}

if [ "${1:-}" = "--no-notarize" ]; then
    shift
    ID="${1:-${RW_SIGN_IDENTITY:-}}"
    [ $# -gt 0 ] && shift
    if [ -z "$ID" ] || [ $# -eq 0 ]; then
        awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0" >&2
        exit 2
    fi
    for APP in "$@"; do
        sign_app "$APP"
    done
    printf '\nSigned, not notarized:\n'
    printf '  %s\n' "$@"
    exit 0
fi

ID="${1:-${RW_SIGN_IDENTITY:-}}"
PROFILE="${2:-${RW_NOTARY_PROFILE:-}}"
if [ -z "$ID" ] || [ -z "$PROFILE" ]; then
    awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0" >&2
    exit 2
fi

if [ -z "${RW_UPDATER_KEY:-}" ] || [ ! -f "$RW_UPDATER_KEY" ]; then
    echo "RW_UPDATER_KEY must name the updater's private key file: the app's update is signed with it" >&2
    exit 2
fi

step "Building the universal app (ad-hoc signed by the build)"
cargo xtask build --target universal-apple-darwin --config app/tauri.bundle.json --bundles app
APP="target/universal-apple-darwin/release/bundle/macos/RockWheel.app"
sign_app "$APP"

step "Notarizing the app"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
ditto -c -k --keepParent "$APP" "$WORK/app.zip"
xcrun notarytool submit "$WORK/app.zip" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$APP"

step "The app's update: the notarized app as a .tar.gz, signed for the updater"
UPDATE=$(cargo xtask updater-archive "$APP" | tail -1)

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
printf '\nDone:\n  %s\n  %s\n  %s (and .sig)\n' "$APP" "$DMG" "$UPDATE"
