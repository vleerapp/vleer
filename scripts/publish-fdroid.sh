#!/usr/bin/env bash
set -euo pipefail

: "${ANDROID_KEYSTORE_PATH:?}" "${ANDROID_KEYSTORE_PASSWORD:?}" "${ANDROID_KEY_PASSWORD:?}"
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cp -R "$root/packaging/fdroid/." "$work/"
mkdir -p "$work/repo"
s3() {
  curl --silent --show-error \
    --aws-sigv4 "aws:amz:${S3_REGION}:s3" \
    --user "${S3_ACCESS_KEY_ID}:${S3_SECRET_ACCESS_KEY}" \
    "$@"
}

add_apk() {
  cp "$1" "$work/repo/vleer-$(shasum -a 256 "$1" | cut -c1-12).apk"
}

if [ "$#" -gt 0 ]; then
  for apk in "$@"; do
    add_apk "$apk"
  done
else
  for channel in release nightly; do
    status=$(s3 --output "$work/$channel.apk" --write-out '%{http_code}' "${S3_ENDPOINT:?}/$channel/Vleer.apk")
    case "$status" in
      200) add_apk "$work/$channel.apk" ;;
      404) echo "no $channel APK yet" ;;
      *)
        echo "downloading the $channel APK failed with HTTP $status" >&2
        exit 1
        ;;
    esac
  done
  urls=$(gh api --paginate "repos/${GITHUB_REPOSITORY:-vleerapp/vleer}/releases" \
    --jq '.[] | select((.draft or .prerelease) | not) | .assets[] | select(.name | endswith(".apk")) | .browser_download_url')
  for url in $urls; do
    curl --silent --show-error --fail --location --retry 3 --output "$work/history.apk" "$url"
    add_apk "$work/history.apk"
  done
fi
cp "$root/assets/images/icon-512.png" "$work/icon.png"
for id in app.vleerapp.vleer app.vleerapp.vleer.nightly; do
  mkdir -p "$work/metadata/$id/en-US"
  cp "$root/assets/images/icon-512.png" "$work/metadata/$id/en-US/icon.png"
done
cp "$ANDROID_KEYSTORE_PATH" "$work/keystore.p12"
chmod 600 "$work/config.yml" "$work/keystore.p12"

(cd "$work" && fdroid update)

if [ -z "${S3_ENDPOINT:-}" ]; then
  out="$root/target/fdroid"
  rm -rf "$out"
  mkdir -p "$out"
  cp -R "$work/repo" "$out/"
  echo "S3_ENDPOINT not set, dry run written to $out/repo"
  exit 0
fi

upload() {
  s3 --fail-with-body --upload-file "$work/repo/$1" "${S3_ENDPOINT}/fdroid/repo/$1"
}

files="$(cd "$work/repo" && find . -type f | sed 's|^\./||' | sort)"
is_index='^(entry|index)[^/]*$'

while IFS= read -r file; do
  echo "uploading $file"
  upload "$file"
done < <(grep -Ev "$is_index" <<<"$files"; grep -E "$is_index" <<<"$files")
