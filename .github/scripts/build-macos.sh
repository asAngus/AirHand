#!/bin/bash
# Both macOS architectures and release channels must use the same signing identity.
set -euo pipefail
target=${1:?missing macOS target}
case "$target" in
  x86_64-apple-darwin|aarch64-apple-darwin) ;;
  *) echo "Unsupported macOS target" >&2; exit 1 ;;
esac

if [[ -z "${APPLE_SIGNING_IDENTITY:-}${APPLE_CERTIFICATE:-}${APPLE_CERTIFICATE_PASSWORD:-}" ]]; then
  unset APPLE_SIGNING_IDENTITY APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
  echo "::warning::No Developer ID configured. macOS may require approval again after an ad-hoc update."
  exec npx tauri build --target "$target"
fi

# A partially configured Developer ID must never silently yield an ad-hoc release.
: "${APPLE_CERTIFICATE:?missing signing certificate}" "${APPLE_CERTIFICATE_PASSWORD:?missing certificate password}"
[[ "${APPLE_SIGNING_IDENTITY:-}" == "Developer ID Application: "* ]] || {
  echo "Expected a Developer ID Application identity" >&2
  exit 1
}
if [[ -z "${APPLE_ID:-}${APPLE_PASSWORD:-}" ]]; then
  unset APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
else
  : "${APPLE_ID:?missing Apple ID}" "${APPLE_PASSWORD:?missing app-specific password}" "${APPLE_TEAM_ID:?missing Apple team}"
fi

config=$(node -p 'JSON.stringify({bundle:{macOS:{signingIdentity:process.env.APPLE_SIGNING_IDENTITY}}})')
npx tauri build --target "$target" --config "$config"
app="src-tauri/target/$target/release/bundle/macos/Airhand.app"
/usr/bin/codesign --verify --deep --strict "$app"
/usr/bin/codesign -dv --verbose=3 "$app" 2>&1 | grep -Fx "Authority=$APPLE_SIGNING_IDENTITY" >/dev/null
