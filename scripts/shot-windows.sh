#!/usr/bin/env bash
# Runs the Windows build of dupe under Wine, off screen, and takes a picture.
#
#   scripts/shot-windows.sh <out.png> [command to run once the app has drawn]
#
# The command can click or type, and a second picture is taken after it:
#
#   scripts/shot-windows.sh out.png xdotool mousemove 244 375 click 1
#
# SCREEN sets the size of the screen (1440x1000), DUPE_EXE another build to run.
#
# The app needs a newer Wine than Ubuntu's: 9.0 and 11.0 cannot make the kind of
# swap chain it draws with. Unless WINE names one, the first run fetches 12.0-rc3
# from WineHQ (150 MB, 1 GB unpacked) into ~/.cache/dupe. Nothing is installed.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# shellcheck source=scripts/wine-env.sh
. "$root/scripts/wine-env.sh"

case ${1:-} in
'' | -*)
    sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p}' "${BASH_SOURCE[0]}"
    exit 2
    ;;
esac
picture=$1
shift

for tool in Xvfb import identify; do
    command -v $tool >/dev/null || fail "$tool is missing: sudo apt-get install xvfb imagemagick xdotool"
done

fetch_wine() {
    local base=https://dl.winehq.org/wine-builds/ubuntu/pool/main/w/wine work
    local version='12.0~rc3~noble-1'
    work=$(mktemp -d "$cache/fetch.XXXXXX") || return 1
    say "Fetching Wine 12.0-rc3 (150 MB) from dl.winehq.org"
    # The checksums are those of WineHQ's signed package list.
    (
        cd "$work" || exit 1
        curl -fsS --retry 3 -O "$base/wine-devel-amd64_${version}_amd64.deb" \
            -O "$base/wine-devel_${version}_amd64.deb" &&
            sha256sum --quiet -c - <<SUMS &&
07c1b73a832d2a20bcea13cce1a75314e7d52792aa1396827e77675504e44742  wine-devel-amd64_${version}_amd64.deb
f5d39d2b8e4885151dd99b67251df0f5814ac42fc3bcbef42e9bcc27e8cd8585  wine-devel_${version}_amd64.deb
SUMS
            dpkg-deb -x "wine-devel-amd64_${version}_amd64.deb" root &&
            dpkg-deb -x "wine-devel_${version}_amd64.deb" root &&
            mv root/opt/wine-devel "$cache/winehq-12.0-rc3"
    )
    local result=$?
    rm -rf "$work"
    return $result
}

mkdir -p "$cache"
# One picture at a time: Wine ties a prefix's desktop to one screen.
exec 8>"$cache/shot.lock"
flock 8

if [ -z "${WINE:-}" ]; then
    WINE=$cache/winehq-12.0-rc3/bin/wine
    [ -x "$WINE" ] || fetch_wine 8>&- || fail "Could not fetch Wine. Set WINE to a Wine 12 of your own."
fi
wineserver=$(dirname "$(command -v "$WINE")")/wineserver
wine_setup "$WINE" "$wineserver" 8>&-

exe=${DUPE_EXE:-$root/target/windows/x86_64-pc-windows-gnu/debug/dupe.exe}
[ -f "$exe" ] || fail "There is no $exe yet. Run scripts/check-windows.sh first."

work=$(mktemp -d)
app='' screen=''
finish() {
    [ -n "$app" ] && kill "$app" 2>/dev/null
    "$wineserver" -k 2>/dev/null
    [ -n "$screen" ] && kill "$screen" 2>/dev/null
    rm -rf "$work"
}
trap finish EXIT

Xvfb -displayfd 3 -screen 0 "${SCREEN:-1440x1000}x24" 3>"$work/display" >/dev/null 2>&1 8>&- &
screen=$!
for _ in $(seq 50); do
    [ -s "$work/display" ] && break
    sleep 0.1
done
[ -s "$work/display" ] || fail "Xvfb did not start."
DISPLAY=:$(cat "$work/display")
export DISPLAY

RUST_LOG=${RUST_LOG:-warn} RUST_BACKTRACE=1 "$WINE" "$exe" >"$work/log" 2>&1 8>&- &
app=$!

# Waits until the screen shows more than an empty window, and stops changing.
settle() {
    local colours last='' now
    for _ in $(seq 60); do
        sleep 0.5
        kill -0 "$app" 2>/dev/null || return 1
        import -window root "$work/shot.png" 2>/dev/null || continue
        read -r colours now < <(identify -format '%k %#\n' "$work/shot.png")
        [ "${colours:-0}" -gt 8 ] && [ "$now" = "$last" ] && return 0
        last=$now
    done
    return 1
}

crashed() { grep -q 'starting debugger' "$work/log"; }

result=0
if ! settle; then
    result=1
    crashed || say "The app did not draw, or never stopped changing."
elif [ $# -gt 0 ]; then
    "$@" 8>&- || result=1
    sleep 1
    settle || true
fi
if crashed; then
    result=1
    # Wine's debugger takes a while to read a program this large.
    for _ in $(seq 60); do
        kill -0 "$app" 2>/dev/null || break
        sleep 1
    done
    say "The app crashed. If it runs on Linux, suspect Wine first."
fi
[ -f "$work/shot.png" ] && cp "$work/shot.png" "$picture" && say "Picture: $picture"
grep -v libEGL "$work/log"
exit $result
