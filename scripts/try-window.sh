#!/bin/bash
# Tries monirust's window in a throwaway copy, one command at a time.
# The usage text below is the reference. try-window.swift drives the window.
set -euo pipefail

usage() {
	cat <<'TEXT'
Usage: scripts/try-window.sh COMMAND

  start [options]           Build, open a copy, print its RUN identifier
    --release               Optimised build, for measuring
    --against REF           Open a second copy built from REF, for measuring
    --lang en|es            Language of the window (default en)
    --view KEY              First view: all, cpu, memory, disk, network, energy
    --pref KEY -TYPE VALUE  Any other preference, as `defaults write` takes it
    --minutes N             Stop by itself after N minutes (default 30)
  look RUN                  List what can be pressed, the open sheet, the rows
  press RUN LABEL           Press a button or a menu item: "View > CPU"
    --outside               Also when it may act on real processes or other apps
  row RUN TEXT [ACTION]     select (default), expand or collapse the row with
                            a cell that says exactly TEXT: a name or a PID
  search RUN TEXT           Type TEXT in the search field; "" clears it
  shot RUN FILE.png [sheet] Capture the window with its sheet, or the sheet only
  measure RUN [SECONDS]     CPU and memory, over 60 seconds by default
  stop RUN                  Quit the copy and remove all it left
  clean                     Remove what earlier runs of this script left, and
                            the builds of --against in this checkout

The copy has its own bundle identifier and preferences, and no automatic update
check or What's New sheet. Nothing here activates it, but its window can come
forward. It shows, and can quit, the REAL processes of this Mac: select only
rows that are yours, and publish no capture of real data.

`start` waits for the window. `press`, `row`, `search` and `look` act on the
first copy (the one built from this checkout), and leave memory in use in it:
measure copies that nobody has driven. `measure` says how many times each copy
refreshed: a covered window refreshes less, and does not count.
With the screen locked macOS hides windows from the accessibility API: only
menu items, `shot`, `measure` and `stop` work.
TEXT
}

fail() { echo "try-window: $*" >&2; exit 1; }

root=$(cd "$(dirname "$0")/.." && pwd -P)
temporary=$(cd "$(getconf DARWIN_USER_TEMP_DIR)" && pwd -P)
folder=$temporary/monirust-try    # .RUN
prefix=io.github.alberba.monirust.try    # .RUN.COPY
register=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

# Sets the run that the other functions work on.
use() {
	[[ ${1:-} =~ ^[0-9a-f]{8}$ ]] || fail "give the RUN that start printed"
	run=$1 dir=$folder.$1
}

# Pids of the processes whose executable is inside $1. Asked again each time:
# a stored pid can end and go to another process, or change when it reopens.
pids() {
	ps -axo pid=,comm= | awk -v inside="$1/" '{ pid = $1; sub(/^ *[0-9]+ /, ""); if (index($0, inside) == 1) print pid }'
}

pid_of() {
	local pid
	pid=$(pids "$dir/$1/monirust.app")
	[[ $pid =~ ^[0-9]+$ ]] || fail "run $run has no single '$1' copy running"
	echo "$pid"
}

driver() { "$dir/driver" "$@"; }

# Every file that macOS keeps under an identifier that starts with $1.
files_of() {
	find ~/Library/{Preferences,Preferences/ByHost,Caches,HTTPStorages,WebKit,Cookies,"Saved Application State"} \
		-maxdepth 1 -name "$1.*" 2>/dev/null || true
}

# Paths of the Launch Services registrations of the run folders $1.
registered() {
	"$register" -dump | sed -nE 's/^path: +(.*) \(0x[0-9a-f]+\)$/\1/p' | grep -F "$1." || true
}

# Quits the copies of the current run and removes what they left. Prints what
# could not be removed and then fails.
remove() {
	local pid copy file left
	for pid in $(pids "$dir"); do kill "$pid" 2>/dev/null || true; done
	for _ in {1..25}; do [[ -z $(pids "$dir") ]] && break; sleep 0.2; done
	for pid in $(pids "$dir"); do kill -9 "$pid" 2>/dev/null || true; done
	for copy in this against; do
		"$register" -u "$dir/$copy/monirust.app" >/dev/null 2>&1 || true
		defaults delete "$prefix.$run.$copy" >/dev/null 2>&1 || true
	done
	sleep 0.5    # The preferences daemon writes a little later.
	files_of "$prefix.$run" | while IFS= read -r file; do rm -rf "$file" || true; done
	rm -rf "$dir" 2>/dev/null || true
	left=$(pids "$dir"; files_of "$prefix.$run"; registered "$dir"; [[ ! -e $dir ]] || echo "$dir")
	[[ -z $left ]] || { printf 'try-window: could not remove:\n%s\n' "$left" >&2; return 1; }
}

# Removes the run when its time is up, or when `start` was killed half way.
watch() {
	local starter=$1 end=$((SECONDS + $2 * 60))
	while sleep 2 && [[ -d $dir ]]; do
		if ((SECONDS > end)) || { [[ ! -e $dir/ready ]] && ! kill -0 "$starter" 2>/dev/null; }; then
			remove
			return
		fi
	done
}

# Builds the source folder $1 into the target folder $2.
build() { (cd "$1" && CARGO_TARGET_DIR=$2 cargo build --locked --bin monirust ${release:+--release}) >&2; }

# Assembles the copy $1 from the binary $2 and the source folder $3.
assemble() {
	local id=$prefix.$run.$1 contents=$dir/$1/monirust.app/Contents version
	version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$3/Cargo.toml" | head -n 1)
	mkdir -p "$contents/MacOS"
	cp "$2" "$contents/MacOS/monirust"
	# The entries of bundle.sh that change how the app behaves.
	cat > "$contents/Info.plist" <<-PLIST
		<?xml version="1.0" encoding="UTF-8"?>
		<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
		<plist version="1.0"><dict>
		<key>CFBundleDevelopmentRegion</key><string>en</string>
		<key>CFBundleExecutable</key><string>monirust</string>
		<key>CFBundleIdentifier</key><string>$id</string>
		<key>CFBundleLocalizations</key><array><string>en</string><string>es</string></array>
		<key>CFBundleName</key><string>monirust</string>
		<key>CFBundlePackageType</key><string>APPL</string>
		<key>CFBundleShortVersionString</key><string>$version</string>
		<key>CFBundleVersion</key><string>$version</string>
		<key>NSHighResolutionCapable</key><true/>
		<key>NSPrincipalClass</key><string>NSApplication</string>
		<key>NSSupportsAutomaticGraphicsSwitching</key><true/>
		</dict></plist>
	PLIST
	codesign --force --sign - "$dir/$1/monirust.app" 2>/dev/null
	defaults write "$id" CheckForUpdatesAutomatically -bool false
	defaults write "$id" LastSeenVersion -string "$version"
	defaults write "$id" AppleLanguages -array "$lang"
	defaults write "$id" SelectedView -string "$view"
	local index
	for ((index = 0; index < ${#prefs[@]}; index += 3)); do
		defaults write "$id" "${prefs[@]:index:3}"
	done
}

# Opens the copy $1 behind the app in use, and waits for its window. The app
# writes a line to `log` on each refresh, which `measure` counts.
launch() {
	open -n -g --env MONIRUST_DEBUG=1 --stderr "$dir/$1/log" "$dir/$1/monirust.app"
	local end=$((SECONDS + 15))
	while ((SECONDS < end)); do
		if driver window "$(pids "$dir/$1/monirust.app")" main >/dev/null 2>&1; then return; fi
		sleep 0.2
	done
	fail "the window of '$1' did not open in 15 seconds"
}

start() {
	local release='' ref='' lang=en view=all minutes=30 prefs=() copies=(this) target sha old
	while (($#)); do
		case $1 in
		--release) release=1; shift ;;
		--against) ref=${2:?}; shift 2 ;;
		--lang) lang=${2:?}; shift 2 ;;
		--view) view=${2:?}; shift 2 ;;
		--pref) (($# >= 4)) || fail "--pref needs KEY -TYPE VALUE"; prefs+=("${@:2:3}"); shift 4 ;;
		--minutes) minutes=${2:?}; shift 2 ;;
		*) fail "unknown option $1" ;;
		esac
	done
	[[ $lang == en || $lang == es ]] || fail "--lang is en or es"
	[[ $minutes =~ ^[1-9][0-9]{0,3}$ ]] || fail "--minutes is a whole number"
	grep -q "^    key: \"$view\",$" "$root/src/views.rs" || fail "there is no view '$view'"

	target=${CARGO_TARGET_DIR:-$root/target}
	local profile=${release:+release}
	profile=${profile:-debug}
	local other='' failed=''
	if [[ $ref ]]; then
		# An export, not a git worktree, which would be registered in the repository.
		sha=$(git -C "$root" rev-parse --verify --end-of-options "$ref^{commit}") || fail "unknown ref $ref"
		old=$target/try-against/$sha
		mkdir -p "$old"
		git -C "$root" archive "$sha" | tar -x -C "$old"
		build "$old" "$old/target" &
		other=$!
		copies+=(against)
	fi
	build "$root" "$target" || failed=1
	[[ -z $other ]] || wait "$other" || failed=1
	[[ -z $failed ]] || fail "the build failed"

	use "$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')"
	trap 'remove' EXIT
	trap 'exit 130' INT TERM HUP
	mkdir -m 700 "$dir"
	set -m    # Its own process group, so that it outlives this shell.
	(trap '' HUP; trap - EXIT INT TERM; watch $$ "$minutes") </dev/null >/dev/null 2>&1 &
	set +m
	swiftc -O "$root/scripts/try-window.swift" -o "$dir/driver"
	driver permissions
	assemble this "$target/$profile/monirust" "$root"
	[[ -z $ref ]] || assemble against "$old/target/$profile/monirust" "$old"
	local copy
	for copy in "${copies[@]}"; do launch "$copy"; done
	touch "$dir/ready"
	trap - EXIT
	echo "RUN $run: $profile build, $view view, stops by itself after $minutes min"
	for copy in "${copies[@]}"; do echo "$copy: pid $(pid_of "$copy")"; done
}

measure() {
	local seconds=${1:-60} copy pid number=0 processes=() before=()
	[[ $seconds =~ ^[0-9]{1,4}$ ]] || fail "SECONDS is a whole number"
	pid_of this >/dev/null
	for copy in this against; do
		[[ -d $dir/$copy ]] || continue
		pid=$(pid_of "$copy")
		processes+=("$copy=$pid")
		# One beside the other enough for both to be seen, and in front.
		driver place "$pid" $((60 + number * 120)) $((80 + number * 120)) || echo "measuring the windows where they are"
		number=$((number + 1))
	done
	sleep 6    # What moving them costs is not measured.
	for copy in this against; do
		[[ -d $dir/$copy ]] && before+=("$(grep -c '^sample ' "$dir/$copy/log")")
	done
	driver measure "$seconds" "${processes[@]}"
	number=0
	for copy in this against; do
		[[ -d $dir/$copy ]] || continue
		local count=$(($(grep -c '^sample ' "$dir/$copy/log") - before[number]))
		echo "$copy: refreshed $count times"
		((count * 3 >= seconds)) || echo "NOT VALID: the window of '$copy' was covered or hidden"
		number=$((number + 1))
	done
}

clean() {
	local name kept='' failed=0
	# A run is known by any of the things that it can leave.
	for name in $({
		ls -d "$folder".* 2>/dev/null
		registered "$folder"
		files_of "$prefix"
	} | sed -nE "s#.*(monirust-try|monirust\.try)\.([0-9a-f]{8}).*#\2#p" | sort -u); do
		use "$name"
		if [[ -n $(pids "$dir") ]]; then
			kept+=" $name"
		else
			remove || failed=1
			echo "removed run $name"
		fi
	done
	rm -rf "${CARGO_TARGET_DIR:-$root/target}/try-against"
	[[ -z $kept ]] || echo "still open, left alone (use stop):$kept"
	return $failed
}

command=${1:---help}
(($# == 0)) || shift
case $command in
start) start "$@" ;;
look) use "${1:-}"; pid=$(pid_of this); driver look "$pid" ;;
press | row | search)
	(($# >= 2)) || fail "$command needs RUN and a text"
	use "$1"
	pid=$(pid_of this)
	driver "$command" "$pid" "${@:2}"
	;;
shot)
	use "${1:-}"
	[[ ${2:-} == *.png ]] || fail "shot needs a FILE.png"
	pid=$(pid_of this)
	window=$(driver window "$pid" "${3:-main}")
	alone=()
	[[ ${3:-} != sheet ]] || alone=(-a)
	sleep 1    # Rows still slide into place after a change.
	screencapture -x -o ${alone[@]+"${alone[@]}"} -l "$window" "$2"
	echo "$2"
	;;
measure) use "${1:-}"; measure "${@:2}" ;;
stop) use "${1:-}"; remove; echo "stopped run $run; nothing left" ;;
clean) clean ;;
-h | --help | help) usage ;;
*) usage >&2; exit 2 ;;
esac
