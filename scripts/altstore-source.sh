#!/usr/bin/env bash
set -euo pipefail

channel="${1:?usage: altstore-source.sh <release|nightly> [previous.json]}"
previous="${2:-/dev/null}"
: "${FILE:?}" "${SIZE:?}" "${VERSION:?}" "${BUILD:?}" "${NOTES?}"

case "$channel" in
  release) name="Vleer" id="app.vleerapp.vleer" description="Stable releases of Vleer." ;;
  nightly) name="Vleer Nightly" id="app.vleerapp.vleer.nightly" description="Nightly builds of Vleer." ;;
  *)
    echo "unknown channel: $channel" >&2
    exit 1
    ;;
esac

plain=$(printf '%s\n' "$NOTES" | sed -E \
  -e 's/^### :[a-z_0-9-]+: *//' \
  -e 's/^- \[`[0-9a-f]+`\]\([^)]*\) - /- /' \
  -e 's/ by \[@[^]]+\]\([^)]*\)$//' \
  -e 's/\*\*([^*]+)\*\*/\1/g')

jq -n --arg name "$name" --arg id "$id" --arg description "$description" \
  --arg version "$VERSION" --arg build "$BUILD" --argjson size "$SIZE" \
  --arg url "https://cdn.vleer.app/${channel}/${FILE}" \
  --arg date "$(date -u +%FT%TZ)" --arg notes "$plain" \
  --slurpfile previous "$previous" '
    "Music, but without the subscription." as $tagline
    | "https://raw.githubusercontent.com/vleerapp/vleer/main/assets/images/icon-512.png" as $icon
    | {
        name: $name,
        identifier: $id,
        subtitle: $tagline,
        description: $description,
        iconURL: $icon,
        website: "https://vleer.app",
        tintColor: "#A058FF",
        apps: [{
          name: $name,
          bundleIdentifier: $id,
          developerName: "Vleer",
          subtitle: $tagline,
          localizedDescription: $tagline,
          iconURL: $icon,
          tintColor: "#A058FF",
          screenshots: [],
          appPermissions: {entitlements: [], privacy: {NSLocalNetworkUsageDescription: "Vleer connects to music servers on your local network."}},
          versions: ([{
            version: $version,
            buildVersion: $build,
            date: $date,
            localizedDescription: $notes,
            downloadURL: $url,
            size: $size,
            minOSVersion: "26.1"
          }] + [$previous[].apps[0].versions[] | select(.downloadURL != $url)])
        }],
        news: []
      }
  '
