#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SOURCE="$ROOT/assets/icons"
CATALOG="$ROOT/ios/Vleer/Icons.xcassets"

rm -rf "$CATALOG"
mkdir -p "$CATALOG"
cat > "$CATALOG/Contents.json" <<'JSON'
{
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
JSON

for svg in "$SOURCE"/*.svg; do
  name="$(basename "$svg" .svg)"
  set_dir="$CATALOG/$name.imageset"
  mkdir -p "$set_dir"
  sed 's/width="16" height="16"/width="26" height="26"/' "$svg" > "$set_dir/$name.svg"
  cat > "$set_dir/Contents.json" <<JSON
{
  "images" : [
    {
      "filename" : "$name.svg",
      "idiom" : "universal"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  },
  "properties" : {
    "preserves-vector-representation" : true,
    "template-rendering-intent" : "template"
  }
}
JSON
done

mkdir -p "$CATALOG/logo.imageset"
cp "$ROOT/assets/images/icon-512.png" "$CATALOG/logo.imageset/logo.png"
cat > "$CATALOG/logo.imageset/Contents.json" <<'JSON'
{
  "images" : [
    {
      "filename" : "logo.png",
      "idiom" : "universal"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
JSON

mkdir -p "$CATALOG/blank.imageset"
cat > "$CATALOG/blank.imageset/blank.svg" <<'SVG'
<svg width="26" height="26" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg">
<rect width="16" height="16" fill="none"/>
</svg>
SVG
cat > "$CATALOG/blank.imageset/Contents.json" <<'JSON'
{
  "images" : [
    {
      "filename" : "blank.svg",
      "idiom" : "universal"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  },
  "properties" : {
    "preserves-vector-representation" : true,
    "template-rendering-intent" : "template"
  }
}
JSON

FONTS="$ROOT/ios/Vleer/Fonts"
rm -rf "$FONTS"
mkdir -p "$FONTS"
cp "$ROOT"/assets/fonts/*.ttf "$FONTS/"

echo "synced $(ls "$CATALOG" | grep -c imageset) icons and $(ls "$FONTS" | wc -l | tr -d ' ') fonts"
