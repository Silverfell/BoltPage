#!/bin/bash

# BoltPage Icon Update Script
# Converts boltpage_icon.png to all required icon sizes and formats for Tauri

set -euo pipefail

# Check if ImageMagick is installed (prefer IMv7 `magick`, fallback to `convert`)
IM_CMD=""
if command -v magick &> /dev/null; then
    IM_CMD="magick"
elif command -v convert &> /dev/null; then
    IM_CMD="convert"
else
    echo "❌ Error: ImageMagick is not installed!"
    echo "Please install ImageMagick first:"
    echo "  macOS: brew install imagemagick"
    echo "  Ubuntu/Debian: sudo apt-get install imagemagick"
    echo "  Windows: Download from https://imagemagick.org/"
    exit 1
fi

# Check if source icon exists
SOURCE_ICON="boltpage_icon.png"
if [[ ! -f "$SOURCE_ICON" ]]; then
    echo "❌ Error: $SOURCE_ICON not found in the current directory!"
    echo "Please place $SOURCE_ICON in the root directory and run this script again."
    exit 1
fi

# Create icons directory if it doesn't exist
ICONS_DIR="src-tauri/icons"
mkdir -p "$ICONS_DIR"

echo "🔄 Converting $SOURCE_ICON to all required icon formats..."

echo "📱 Creating base icon.png..."
"$IM_CMD" "$SOURCE_ICON" -resize 1024x1024 "$ICONS_DIR/icon.png"

echo "🍎 Creating macOS icon.icns..."
TEMP_DIR=$(mktemp -d)
mkdir -p "$TEMP_DIR/icon.iconset"

"$IM_CMD" "$SOURCE_ICON" -resize 16x16 "$TEMP_DIR/icon.iconset/icon_16x16.png"
"$IM_CMD" "$SOURCE_ICON" -resize 32x32 "$TEMP_DIR/icon.iconset/icon_16x16@2x.png"
"$IM_CMD" "$SOURCE_ICON" -resize 32x32 "$TEMP_DIR/icon.iconset/icon_32x32.png"
"$IM_CMD" "$SOURCE_ICON" -resize 64x64 "$TEMP_DIR/icon.iconset/icon_32x32@2x.png"
"$IM_CMD" "$SOURCE_ICON" -resize 128x128 "$TEMP_DIR/icon.iconset/icon_128x128.png"
"$IM_CMD" "$SOURCE_ICON" -resize 256x256 "$TEMP_DIR/icon.iconset/icon_128x128@2x.png"
"$IM_CMD" "$SOURCE_ICON" -resize 256x256 "$TEMP_DIR/icon.iconset/icon_256x256.png"
"$IM_CMD" "$SOURCE_ICON" -resize 512x512 "$TEMP_DIR/icon.iconset/icon_256x256@2x.png"
"$IM_CMD" "$SOURCE_ICON" -resize 512x512 "$TEMP_DIR/icon.iconset/icon_512x512.png"
"$IM_CMD" "$SOURCE_ICON" -resize 1024x1024 "$TEMP_DIR/icon.iconset/icon_512x512@2x.png"

iconutil -c icns "$TEMP_DIR/icon.iconset" -o "$ICONS_DIR/icon.icns"

echo "🪟 Creating Windows icon.ico..."
"$IM_CMD" "$SOURCE_ICON" -resize 256x256 "$ICONS_DIR/icon.ico"

echo "📐 Creating standard PNG sizes..."
"$IM_CMD" "$SOURCE_ICON" -resize 32x32 "$ICONS_DIR/32x32.png"
"$IM_CMD" "$SOURCE_ICON" -resize 64x64 "$ICONS_DIR/64x64.png"
"$IM_CMD" "$SOURCE_ICON" -resize 128x128 "$ICONS_DIR/128x128.png"
"$IM_CMD" "$SOURCE_ICON" -resize 256x256 "$ICONS_DIR/128x128@2x.png"

echo "🏪 Creating Windows Store icons..."
"$IM_CMD" "$SOURCE_ICON" -resize 30x30 "$ICONS_DIR/Square30x30Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 44x44 "$ICONS_DIR/Square44x44Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 71x71 "$ICONS_DIR/Square71x71Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 89x89 "$ICONS_DIR/Square89x89Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 107x107 "$ICONS_DIR/Square107x107Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 142x142 "$ICONS_DIR/Square142x142Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 150x150 "$ICONS_DIR/Square150x150Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 284x284 "$ICONS_DIR/Square284x284Logo.png"
"$IM_CMD" "$SOURCE_ICON" -resize 310x310 "$ICONS_DIR/Square310x310Logo.png"

# Windows Store logo
"$IM_CMD" "$SOURCE_ICON" -resize 50x50 "$ICONS_DIR/StoreLogo.png"

echo "👋 Updating the welcome screen..."
cp "$SOURCE_ICON" src/assets/boltpage_icon.png

rm -rf "$TEMP_DIR"

echo "✅ Icon conversion complete!"
echo ""
echo "📁 Icons created in: $ICONS_DIR/"
echo "🎯 Ready for Tauri build!"
echo ""
echo "💡 Tip: Run this script whenever you update boltpage_icon.png"
echo "💡 Tip: The icons will be automatically used in your next build"

