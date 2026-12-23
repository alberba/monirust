#!/bin/sh
# Builds target/release/monirust.app: the window binary wrapped in an app
# bundle, plus monirust-cli inside Contents/MacOS, so macOS shows it with its
# own name and icon in the Dock and the CLI ships with the app.
#
# Usage: scripts/bundle.sh
# Needs only the Rust toolchain and the tools that ship with macOS.
#
# By default the binary is built for this Mac's architecture. With
# MONIRUST_UNIVERSAL=1 it is built for both Apple Silicon and Intel and merged
# into one universal binary (release builds; needs both Rust targets, see
# .github/workflows/release.yml).
set -eu

cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
app=target/release/monirust.app
iconset=target/release/AppIcon.iconset

if [ "${MONIRUST_UNIVERSAL:-}" = 1 ]; then
	for target in aarch64-apple-darwin x86_64-apple-darwin; do
		cargo build --locked --release --bin monirust --bin monirust-cli --target "$target"
	done
	binary=target/release/monirust-universal
	lipo -create -output "$binary" \
		target/aarch64-apple-darwin/release/monirust \
		target/x86_64-apple-darwin/release/monirust
	cli=target/release/monirust-cli-universal
	lipo -create -output "$cli" \
		target/aarch64-apple-darwin/release/monirust-cli \
		target/x86_64-apple-darwin/release/monirust-cli
else
	cargo build --locked --release --bin monirust --bin monirust-cli
	binary=target/release/monirust
	cli=target/release/monirust-cli
fi
cargo run --locked --release --quiet --example render_icon -- assets/icon.svg "$iconset"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/monirust"
cp "$cli" "$app/Contents/MacOS/monirust-cli"
iconutil --convert icns --output "$app/Contents/Resources/AppIcon.icns" "$iconset"
rm -rf "$iconset"

sed -e "s/@VERSION@/$version/" -e "s/@IDENTIFIER@/io.github.alberba.monirust/" \
	scripts/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" > /dev/null

# Ad hoc signature: seals the bundle so macOS accepts it on this Mac. It is
# not a Developer ID signature; see the README for downloaded copies.
codesign --force --sign - "$app/Contents/MacOS/monirust-cli"
codesign --force --sign - "$app"

echo "Built $app"
