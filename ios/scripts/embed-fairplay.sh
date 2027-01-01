#!/usr/bin/env bash
set -euo pipefail

case "$PLATFORM_NAME" in
  iphonesimulator) KIND=ios-simulator ;;
  *) KIND=ios ;;
esac

SOURCE="$SRCROOT/FairPlay/$KIND"
if [ ! -d "$SOURCE" ]; then
  echo "warning: $SOURCE is missing, so Apple Music songs cannot be played. Run scripts/build-xcframework.sh."
  exit 0
fi

DESTINATION="$TARGET_BUILD_DIR/$FRAMEWORKS_FOLDER_PATH"
mkdir -p "$DESTINATION"
for framework in "$SOURCE"/*.framework; do
  name="$(basename "$framework")"
  stem="${name%.framework}"
  rm -rf "$DESTINATION/$name"
  cp -R "$framework" "$DESTINATION/$name"
  chmod 755 "$DESTINATION/$name/$stem"
  if [ "${CODE_SIGNING_ALLOWED:-YES}" != "NO" ] && [ -n "${EXPANDED_CODE_SIGN_IDENTITY:-}" ]; then
    codesign --force --sign "$EXPANDED_CODE_SIGN_IDENTITY" --timestamp=none "$DESTINATION/$name"
  fi
done
