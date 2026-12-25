#!/usr/bin/env bash
# Builds dupe for Windows on Linux and runs the engine's tests under Wine.
#
#   scripts/check-windows.sh [--core] [--app-tests] [--lint] [--probe] [test arguments]
#
#   --core        leave the app out: much quicker, for work on core/ alone
#   --app-tests   also run the app's own tests, which take long to build
#   --lint        also run clippy on the code only Windows compiles
#   --probe       also list where this Wine differs from Windows
#
# Test arguments go to `cargo test`, such as a test's name. Everything is built
# in target/windows, apart from the Linux build. WINE names another Wine to use.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# shellcheck source=scripts/wine-env.sh
. "$root/scripts/wine-env.sh"

app=1 app_tests=0 lint=0 probe=0
while [ $# -gt 0 ]; do
    case $1 in
    --core) app=0 ;;
    --app-tests) app_tests=1 ;;
    --lint) lint=1 ;;
    --probe) probe=1 ;;
    -h | --help)
        sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p}' "${BASH_SOURCE[0]}"
        exit 0
        ;;
    *) break ;;
    esac
    shift
done

target=x86_64-pc-windows-gnu
out=$root/target/windows

command -v x86_64-w64-mingw32-g++ >/dev/null ||
    fail "The Windows compiler is missing: sudo apt-get install g++-mingw-w64-x86-64-posix"
wine=${WINE:-wine}
command -v "$wine" >/dev/null || fail "Wine is missing: sudo apt-get install wine64 wine"
rustup target list --installed 2>/dev/null | grep -qx "$target" ||
    fail "Rust cannot build for Windows yet: rustup target add $target"

wine_setup "$wine" "$(dirname "$(command -v "$wine")")/wineserver"

# Full debug information makes dupe.exe a gigabyte; line numbers are enough here.
export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=$wine

failed=()
step() {
    local name=$1 start=$SECONDS
    shift
    printf '\n==> %s\n' "$name"
    if "$@"; then
        printf '    ok, %d s\n' $((SECONDS - start))
    else
        printf '    FAILED, %d s\n' $((SECONDS - start))
        failed+=("$name")
        return 1
    fi
}

cd "$root" || exit 1
for_windows=(--target "$target" --target-dir "$out")

if [ $app = 1 ]; then
    step "Build the app for Windows" cargo build --workspace "${for_windows[@]}"
    lint_what=(--workspace)
else
    lint_what=(-p dupe-core)
fi
if [ $lint = 1 ]; then
    step "Check the code Windows compiles" \
        cargo clippy "${lint_what[@]}" --all-targets "${for_windows[@]}" -- -D warnings
fi
# Built on their own first, so that the time limit is for the tests alone.
run_tests() {
    local package=$1 whose=$2
    shift 2
    step "Build the $whose tests for Windows" \
        cargo test -p "$package" "${for_windows[@]}" --no-run &&
        step "Run the $whose tests under Wine" \
            timeout 900 cargo test -p "$package" "${for_windows[@]}" "$@"
}
run_tests dupe-core "engine's" "$@"
[ $app_tests = 1 ] && run_tests dupe "app's" "$@"
if [ $probe = 1 ]; then
    printf '\n==> Where this Wine differs from Windows\n'
    cargo run --quiet --manifest-path scripts/windows-probe/Cargo.toml "${for_windows[@]}" \
        -- --other 'Z:\dev\shm' || true
fi

echo
if [ ${#failed[@]} -gt 0 ]; then
    say "Failed:"
    printf '  %s\n' "${failed[@]}"
    exit 1
fi
[ $app = 1 ] && say "Built: $out/$target/debug/dupe.exe"
say "Passed."
