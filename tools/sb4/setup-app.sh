#!/bin/sh
# macOS: makes the setup program a player can start with a double-click.
#
#   sh tools/sb4/setup-app.sh <setup program> <version> <out folder>
#
# <setup program> is `sb4` built with a release's source in it (SB4_SETUP_SOURCE, the `gui`
# feature; see tools/sb4/src/setup.rs). It is put into "<out folder>/Cosmic Co-op Setup.app", an app
# with the star as its icon, signed ad hoc (with no Apple developer account: the first start
# still has to be allowed in System Settings, Privacy & Security), and that app into
# "<out folder>/Cosmic-Co-op-Setup-v<version>-macos-arm64.zip", which is the release's file.
#
# Why an app in a zip: the program alone, as version 1.0.0 was published, lost its permission to
# run when it was downloaded, so a double-click did not start it, and Finder has no way to give
# it back. A zip keeps the permission, and an app is what Finder starts.
#
# Needs a Mac: sips, iconutil, plutil, codesign and ditto come with macOS.
set -eu

[ $# -eq 3 ] || { echo "usage: sh tools/sb4/setup-app.sh <setup program> <version> <out folder>" >&2; exit 2; }
program=$1
version=${2#v}
out=$3
here=$(cd "$(dirname "$0")" && pwd)

[ "$(uname -s)" = Darwin ] || { echo "the setup app is made on macOS only" >&2; exit 1; }
[ -f "$program" ] || { echo "no setup program at $program" >&2; exit 1; }
case $version in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "not a version: $2 (such as 1.0.1 or v1.0.1)" >&2; exit 2 ;;
esac
# What macOS is told the version is: three numbers, without what a trial's tag adds (-rc1).
numbers=${version%%-*}

mkdir -p "$out"
out=$(cd "$out" && pwd)
app="$out/Cosmic Co-op Setup.app"
zip="$out/Cosmic-Co-op-Setup-v$version-macos-arm64.zip"
rm -rf "$app" "$zip"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

cp "$program" "$app/Contents/MacOS/faceship-setup"
chmod 755 "$app/Contents/MacOS/faceship-setup"

# The icon, in the sizes macOS asks for, from the setup window's own star. An app without one
# still starts, so a failure here is said and passed over.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
icons="$work/AppIcon.iconset"
mkdir "$icons"
icon=yes
for size in 16 32 128 256 512; do
    twice=$((size * 2))
    sips -z "$size" "$size" "$here/setup-icon.png" --out "$icons/icon_${size}x${size}.png" >/dev/null 2>&1 || icon=no
    sips -z "$twice" "$twice" "$here/setup-icon.png" --out "$icons/icon_${size}x${size}@2x.png" >/dev/null 2>&1 || icon=no
done
if [ "$icon" = yes ] && iconutil -c icns -o "$app/Contents/Resources/AppIcon.icns" "$icons"; then
    :
else
    echo "the app's icon could not be made: the app has none" >&2
    rm -f "$app/Contents/Resources/AppIcon.icns"
fi

# What the system is to know of the app. Its identifier follows the project's address on GitHub,
# as FaceShip.app's does (tools/sb4/src/bundle.rs). The three folders are the ones setup looks in
# for the player's copy of the game: macOS asks the player before it lets an app read them, with
# these words.
looks="Setup looks here for your copy of the game: a disc image or an extracted folder."
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>Cosmic Co-op Setup</string>
	<key>CFBundleExecutable</key>
	<string>faceship-setup</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>io.github.zaluigi.cosmic-co-op-r.setup</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Cosmic Co-op Setup</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$numbers</string>
	<key>CFBundleVersion</key>
	<string>$numbers</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.utilities</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSDesktopFolderUsageDescription</key>
	<string>$looks</string>
	<key>NSDocumentsFolderUsageDescription</key>
	<string>$looks</string>
	<key>NSDownloadsFolderUsageDescription</key>
	<string>$looks</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist" >/dev/null

# Signed ad hoc, as a whole (the program alone was signed by the linker; an app's signature also
# covers its Info.plist and its icon, and Apple Silicon starts nothing whose signature is broken).
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

# ditto, not zip: it keeps the permission to run, and Finder's own unpacking reads it back.
ditto -c -k --keepParent "$app" "$zip"
echo "made $zip"
