#!/bin/sh
# Installs the latest monirust release into /Applications, and links
# monirust-cli from one of the usual bin directories.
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
	local_bin=$HOME/.local/bin
	linked=
	kept=
	for dir in /opt/homebrew/bin /usr/local/bin "$local_bin"; do
		if [ "$dir" = "$local_bin" ]; then
			if [ ! -d "$dir" ]; then
				mkdir -p "$dir" 2>/dev/null || continue
			fi
		else
			[ -d "$dir" ] || continue
		fi
		[ -w "$dir" ] || continue
		target="$dir/monirust-cli"
		if [ -L "$target" ]; then
			link_target=$(readlink "$target" 2>/dev/null || true)
			case "$link_target" in
			*monirust.app/*) ;;
			*)
				kept=$target
				break
				;;
			esac
		elif [ -e "$target" ]; then
			kept=$target
			break
		fi
		if ln -sf "$cli" "$target" 2>/dev/null; then
			linked=$dir
			break
		fi
	done
	if [ -n "$kept" ]; then
		echo "Found an existing $kept that is not a symlink into a monirust.app; leaving it untouched."
		echo "To link this version, remove it and link manually:"
		echo "  ln -sf \"$cli\" \"$kept\""
	elif [ -n "$linked" ]; then
		echo "Linked $linked/monirust-cli to the app"
		case ":$PATH:" in
		*":$linked:"*) ;;
		*)
			echo "$linked is not on your PATH. Add it to your shell profile, for example:"
			echo "  export PATH=\"$linked:\$PATH\""
			;;
		esac
	else
		echo "monirust-cli is installed inside the app but not on your PATH."
		echo "To run it from a shell, either add this directory to PATH:"
		echo "  $(dirname "$cli")"
		echo "or create a link in a writable directory on your PATH, for example:"
		echo "  mkdir -p \"\$HOME/.local/bin\" && ln -sf \"$cli\" \"\$HOME/.local/bin/monirust-cli\""
	fi
fi
