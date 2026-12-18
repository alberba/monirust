#!/bin/sh
# Installs the latest monirust release into /Applications, and links
# monirust-cli from a writable directory already on PATH.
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

cli="$dest/monirust.app/Contents/MacOS/monirust-cli"
if [ -x "$cli" ]; then
	old_ifs=$IFS
	linked=
	IFS=:
	for dir in $PATH; do
		IFS=$old_ifs
		case "$dir" in
		/*) ;;
		*) continue ;;
		esac
		[ -d "$dir" ] && [ -w "$dir" ] || continue
		# Keep an unrelated regular file; replace a previous symlink.
		if [ -e "$dir/monirust-cli" ] && [ ! -L "$dir/monirust-cli" ]; then
			continue
		fi
		if ln -sf "$cli" "$dir/monirust-cli" 2>/dev/null; then
			linked=$dir
			break
		fi
	done
	IFS=$old_ifs
	if [ -n "$linked" ]; then
		echo "Linked $linked/monirust-cli to the app"
	else
		echo "monirust-cli is installed inside the app but not on your PATH."
		echo "To run it from a shell, either add this directory to PATH:"
		echo "  $(dirname "$cli")"
		echo "or create a link in a writable directory on your PATH, for example:"
		echo "  mkdir -p \"\$HOME/.local/bin\" && ln -sf \"$cli\" \"\$HOME/.local/bin/monirust-cli\""
	fi
fi
