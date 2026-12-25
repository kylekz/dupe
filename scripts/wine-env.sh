# shellcheck shell=bash
# Sourced by the other scripts: a Wine set up to run dupe and its tests.
#
# wine_setup <wine> <wineserver> picks a prefix for that version of Wine, makes
# it if it is new, and exports what Wine needs. Prefixes are shared between
# checkouts, because one takes 700 MB.

cache="${XDG_CACHE_HOME:-$HOME/.cache}/dupe"

say() { printf '%s\n' "$*"; }
fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

wine_setup() {
    local wine=$1 wineserver=$2 version runtime
    version=$("$wine" --version 2>/dev/null | cut -d' ' -f1)
    [ -n "$version" ] || fail "$wine does not run."

    # Without a UTF-8 locale Wine cannot open names such as été.jpg or 🏖.jpg.
    export LC_ALL=C.UTF-8
    export WINEDEBUG="${WINEDEBUG:--all}"
    # No menu entries on this desktop, and no offers to install .NET or a browser.
    export WINEDLLOVERRIDES="winemenubuilder.exe=d;mscoree,mshtml="
    export WINEPREFIX="${DUPE_WINEPREFIX:-$cache/$version}"

    # Debian and Ubuntu's Wine 9 crashes at start without this folder, which a
    # container has no login session to make.
    runtime=/run/user/$(id -u)
    if [ ! -d "$runtime" ]; then
        mkdir -m 700 "$runtime" 2>/dev/null || true
    fi

    mkdir -p "$(dirname "$WINEPREFIX")"
    (
        flock 9
        [ -e "$WINEPREFIX/.dupe-ready" ] && exit 0
        say "Setting up $version in $WINEPREFIX"
        mkdir -p "$WINEPREFIX"
        # Wine's services outlive the command that starts them: 9>&- keeps the
        # lock out of their hands.
        timeout 180 "$wine" wineboot -i >"$WINEPREFIX/setup.log" 2>&1 9>&- || true
        "$wineserver" -k 2>/dev/null 9>&- || true
        # A crash prints where it happened and ends, where a dialog would wait
        # for a click.
        timeout 60 "$wine" reg add 'HKCU\Software\Wine\WineDbg' /v ShowCrashDialog \
            /t REG_DWORD /d 0 /f >>"$WINEPREFIX/setup.log" 2>&1 9>&- || true
        if [ "$(timeout 60 "$wine" cmd /c 'echo ready' 2>/dev/null 9>&- | tr -d '\r\n ')" = ready ]; then
            touch "$WINEPREFIX/.dupe-ready"
        fi
    ) 9>"$WINEPREFIX.lock"
    [ -e "$WINEPREFIX/.dupe-ready" ] || fail "Wine did not start. See $WINEPREFIX/setup.log.
Debian and Ubuntu's Wine needs the folder $runtime: sudo install -d -m 700 -o $(id -un) $runtime"
}
