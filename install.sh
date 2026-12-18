#!/bin/sh
# Installs the latest monirust release into /Applications.
#
#   curl -fsSL https://raw.githubusercontent.com/alberba/monirust/main/install.sh | sh
#
# To install a specific version instead: MONIRUST_VERSION=v0.1.0 sh install.sh
# Needs only the tools that ship with macOS; no Rust toolchain.
set -eu

repo=alberba/monirust
version=${MONIRUST_VERSION:-latest}

if [ "$(uname -s)" != Darwin ]; then
	echo "monirust runs on macOS only." >&2
	exit 1
fi

if [ "$version" = latest ]; then
	base=https://github.com/$repo/releases/latest/download
else
	base=https://github.com/$repo/releases/download/$version
fi

dest=/Applications
if [ ! -w "$dest" ]; then
	dest=$HOME/Applications
	mkdir -p "$dest"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading monirust ($version)..."
curl -fsSL -o "$tmp/monirust.zip" "$base/monirust.zip"
curl -fsSL -o "$tmp/monirust.zip.sha256" "$base/monirust.zip.sha256"
(cd "$tmp" && shasum -a 256 -c monirust.zip.sha256 > /dev/null) || {
	echo "The download does not match its checksum; nothing was installed." >&2
	exit 1
}

ditto -x -k "$tmp/monirust.zip" "$tmp/extracted"

# Replace an earlier copy only once the new one is ready.
rm -rf "$dest/monirust.app"
mv "$tmp/extracted/monirust.app" "$dest/monirust.app"

echo "Installed $dest/monirust.app"
