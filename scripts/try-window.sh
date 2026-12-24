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
    --view KEY              First view: all, cpu, memory, disk, network, energy, gpu
    --pref KEY -TYPE VALUE  Any other preference, as `defaults write` takes it
    --minutes N             Stop by itself after N minutes (default 30)
  look RUN                  List what can be pressed, the open sheet, the rows
  press RUN LABEL           Press a button or a menu item: "View > CPU"
    --outside               Also when it may act on real processes or other apps,
                            or is not known not to
  row RUN TEXT [ACTION]     select (default), expand or collapse the row with
                            a cell that says exactly TEXT: a name or a PID
  search RUN TEXT           Type TEXT in the search field; "" clears it
  shot RUN FILE.png [sheet] Capture the window with its sheet, or the sheet only
  close RUN                 Press the close button: the copy goes on only with
                            its menu bar item, --pref ShowInMenuBar -bool true
  menu RUN [SECONDS]        Open the menu of that item, for 5 seconds by default,
                            and list its rows, which are of REAL apps
  measure RUN [SECONDS] [closed]
                            Instructions, CPU and memory, over 60 seconds by
                            default, 12 at least; fails when a window was
                            covered or, with `closed`, when it was sampled as
                            if it were not. Compare two builds by their
                            instructions, as CPU also varies with the clock
                            speed and the kind of core. Both vary with what the
                            Mac does, and more just after opening: measure
                            again, and trust no difference within the spread
  stop RUN                  Quit the copy and remove all it left
  self-test                 Check the rule that decides what `press` refuses
  clean                     Remove what earlier runs of this script left, and
                            the builds of --against in this checkout

The copy has its own bundle identifier and preferences, and no automatic update
check or What's New sheet. It opens behind the app in use, but monirust asks to
come forward when it opens. It shows, and can quit, the REAL processes of this
Mac: select only rows that are yours, and publish no capture of real data.

`press`, `row`, `search` and `look` act on the first copy, built from this
checkout, and leave memory in use in it: measure copies that nobody has driven.

With the screen locked, only menu items, `measure`, `stop` and `clean` work, and
`shot` while the display is still awake: macOS gives no image once it sleeps.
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

driver() { "$dir/driver" "$@"; }

# Pids of the processes whose executable is inside $1. Asked again each time:
# a stored pid can end and go to another process, or change when it reopens.
# Without the driver, which is made first, no copy was opened.
pids() { [[ ! -x $dir/driver ]] || driver pids "$1"; }

# Whether `start` is still at work on the run. Without its pid it is not known,
# and the run is left alone.
starting() {
	local starter
	[[ -d $dir && ! -e $dir/ready ]] || return 1
	starter=$(cat "$dir/starter" 2>/dev/null) || return 0
	[[ -z $starter ]] || kill -0 "$starter" 2>/dev/null
}

pid_of() {
	local pid
	pid=$(pids "$dir/$1/monirust.app")
	[[ $pid =~ ^[0-9]+$ ]] || fail "run $run has no single '$1' copy running"
	echo "$pid"
}

# Every file that macOS keeps under an identifier that starts with $1.
files_of() {
	find ~/Library/{Preferences,Preferences/ByHost,Caches,HTTPStorages,WebKit,Cookies,"Saved Application State"} \
		-maxdepth 1 -name "$1.*" 2>/dev/null || true
}

# Paths of the Launch Services registrations that start with $1.
registered() {
	"$register" -dump | sed -nE 's/^path: +(.*) \(0x[0-9a-f]+\)$/\1/p' | grep -F "$1" || true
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
	left=$(pids "$dir")
	# The driver is in the folder, and finds again what would not end.
	[[ $left ]] || rm -rf "$dir" 2>/dev/null || true
	left=$([[ -z $left ]] || echo "$left"; files_of "$prefix.$run"; registered "$dir/"; [[ ! -e $dir ]] || echo "$dir")
	[[ -z $left ]] || { printf 'try-window: could not remove:\n%s\n' "$left" >&2; return 1; }
}

# Removes the run $1 minutes after it opened, or when `start` was killed.
watch() {
	local end=0
	while sleep 2 && [[ -d $dir ]]; do
		if starting; then continue; fi
		[[ ! -e $dir/ready ]] || ((end)) || end=$((SECONDS + $1 * 60))
		((SECONDS < end)) || { remove; return; }
	done
}

# Builds the source folder $1 into the target folder $2. For a subshell.
build() {
	cd "$1"
	CARGO_TARGET_DIR=$2 exec cargo build --locked --bin monirust ${release:+--release} >&2
}

# Ends the builds, each with its own process group, and removes the run.
abandon() {
	local job
	for job in $builds; do kill -- "-$job" 2>/dev/null || true; done
	remove
}

# Assembles the copy $1 from the binary $2 and the source folder $3.
assemble() {
	local id=$prefix.$run.$1 contents=$dir/$1/monirust.app/Contents version
	version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$3/Cargo.toml" | head -n 1)
	mkdir -p "$contents/MacOS"
	cp "$2" "$contents/MacOS/monirust"
	sed -e "s/@VERSION@/$version/" -e "s/@IDENTIFIER@/$id/" "$root/scripts/Info.plist" > "$contents/Info.plist"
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
	local release='' ref='' lang=en view=all minutes=30 prefs=() copies=(this) target sha old copy
	while (($#)); do
		case $1 in --against | --lang | --view | --minutes) (($# >= 2)) || fail "$1 needs a value" ;; esac
		case $1 in
		--release) release=1; shift ;;
		--against) ref=$2; shift 2 ;;
		--lang) lang=$2; shift 2 ;;
		--view) view=$2; shift 2 ;;
		--pref) (($# >= 4)) || fail "--pref needs KEY -TYPE VALUE"; prefs+=("${@:2:3}"); shift 4 ;;
		--minutes) minutes=$2; shift 2 ;;
		*) fail "unknown option $1" ;;
		esac
	done
	[[ $lang == en || $lang == es ]] || fail "--lang is en or es"
	[[ $minutes =~ ^[1-9][0-9]{0,3}$ ]] || fail "--minutes is a whole number"
	grep -qxF "    key: \"$view\"," "$root/src/views.rs" || fail "there is no view '$view'"

	target=${CARGO_TARGET_DIR:-$root/target}
	local profile=${release:+release}
	profile=${profile:-debug}
	builds=''    # Not local: `abandon` runs after this function.
	[[ -z $ref ]] || sha=$(git -C "$root" rev-parse --verify --end-of-options "$ref^{commit}") || fail "unknown ref $ref"

	# The folder comes before the builds, so that `clean` sees them.
	use "$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')"
	trap abandon EXIT
	trap 'exit 130' INT TERM HUP
	mkdir -m 700 "$dir"
	echo $$ > "$dir/starter"
	set -m    # Own process groups: the watcher outlives this shell, and a build ends whole.
	(trap '' HUP; trap - EXIT INT TERM; watch "$minutes") </dev/null >/dev/null 2>&1 &
	(build "$root" "$target") &
	builds=$!
	if [[ $ref ]]; then
		# An export, not a git worktree, which would be registered in the repository.
		old=$target/try-against/$sha
		mkdir -p "$old"
		git -C "$root" archive "$sha" | tar -x -C "$old"
		(build "$old" "$old/target") &
		builds+=" $!"
		copies+=(against)
	fi
	set +m
	local job
	for job in $builds; do wait "$job" || fail "the build failed"; done
	builds=''
	swiftc -O "$root/scripts/try-window.swift" -o "$dir/driver"
	driver self-test
	driver permissions
	assemble this "$target/$profile/monirust" "$root"
	[[ -z $ref ]] || assemble against "$old/target/$profile/monirust" "$old"
	for copy in "${copies[@]}"; do launch "$copy"; done
	touch "$dir/ready"
	trap - EXIT
	echo "RUN $run: $profile build, $view view, stops by itself after $minutes min"
	for copy in "${copies[@]}"; do echo "$copy: pid $(pid_of "$copy")"; done
}

refreshes() { grep -c '^sample ' "$dir/$1/log" || true; }

measure() {
	local seconds=${1:-60} closed=${2:-} copy pid count number=0 processes=() copies=() before=() counts=() bad=''
	[[ $seconds =~ ^[1-9][0-9]{1,3}$ && $seconds -ge 12 ]] || fail "SECONDS is a whole number from 12"
	[[ -z $closed || $closed == closed ]] || fail "measure takes SECONDS and closed"
	[[ -z $closed || ! -d $dir/against ]] || fail "a closed window is measured in a run without --against"
	for copy in this against; do
		[[ $copy == this || -d $dir/$copy ]] || continue
		pid=$(pid_of "$copy")
		copies+=("$copy")
		processes+=("$copy=$pid")
		[[ -z $closed ]] || continue
		# One beside the other enough for both to be seen, and in front.
		driver place "$pid" $((60 + ${#copies[@]} * 120)) $((80 + ${#copies[@]} * 120)) ||
			echo "measuring the window of '$copy' where it is"
	done
	sleep 6    # What moving them costs is not measured.
	for copy in "${copies[@]}"; do before+=("$(refreshes "$copy")"); done
	driver measure "$seconds" "${processes[@]}"
	seconds=$((seconds / 6 * 6))
	for copy in "${copies[@]}"; do
		count=$(($(refreshes "$copy") - before[number]))
		counts+=("$count")
		number=$((number + 1))
		if [[ $closed ]]; then
			((count == 0)) || bad="the window of '$copy' was sampled $count times"
			continue
		fi
		echo "$copy: refreshed $count times of $((seconds / 2))"
		# Nine of ten, and one that falls on the edge.
		(((count + 1) * 20 >= seconds * 9)) || bad="the window of '$copy' was covered, hidden or slow"
	done
	count=$((counts[0] - ${counts[1]:-counts[0]}))
	((${count#-} * 10 <= counts[0] + 10)) || bad=${bad:-the copies did not refresh as often as each other}
	[[ -z $bad ]] || fail "NOT VALID: $bad"
}

clean() {
	local name kept='' busy='' failed=0 old=${CARGO_TARGET_DIR:-$root/target}/try-against
	# A run is known by any of the things that it can leave.
	for name in $({
		ls -d "$folder".* 2>/dev/null
		registered "$folder."
		files_of "$prefix"
	} | sed -nE "s#.*(monirust-try|monirust\.try)\.([0-9a-f]{8}).*#\2#p" | sort -u); do
		use "$name"
		if starting || [[ -n $(pids "$dir") ]]; then
			kept+=" $name"
		else
			if remove; then echo "removed run $name"; else failed=1; fi
		fi
	done
	for name in "$folder".*; do
		dir=$name
		if starting; then busy=1; fi
	done
	if [[ $busy ]]; then
		echo "a run is starting: kept the builds of --against"
	elif [[ -d $old ]]; then
		mv "$old" "$old.$$"    # At once, so that a run that starts now makes its own.
		rm -rf "$old.$$"
	fi
	[[ -z $kept ]] || echo "still open or starting, left alone (use stop):$kept"
	return $failed
}

command=${1:---help}
(($# == 0)) || shift
case $command in
start) start "$@" ;;
look | close) use "${1:-}"; pid=$(pid_of this); driver "$command" "$pid" ;;
menu) use "${1:-}"; pid=$(pid_of this); driver menu "$pid" "${2:-5}" ;;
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
	screencapture -x -o ${alone[@]+"${alone[@]}"} -l "$window" "$2" ||
		fail "macOS gave no image; it gives none while the display is asleep"
	echo "$2"
	;;
measure) use "${1:-}"; measure "${@:2}" ;;
stop)
	use "${1:-}"
	[[ -d $dir || -n $(files_of "$prefix.$run") ]] || fail "there is no run $run"
	remove
	echo "stopped run $run; nothing left"
	;;
self-test)
	swiftc "$root/scripts/try-window.swift" -o "$temporary/monirust-self-test.$$"
	trap 'rm -f "$temporary/monirust-self-test.$$"' EXIT
	"$temporary/monirust-self-test.$$" self-test
	;;
clean) clean ;;
-h | --help | help) usage ;;
*) usage >&2; exit 2 ;;
esac
