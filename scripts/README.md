# Building and checking dupe

## On Windows

You need [Rust](https://rustup.rs), Visual Studio Build Tools with the C++ workload and the Windows SDK, and LLVM for the app's tests (`winget install LLVM.LLVM`).

```powershell
cargo test --workspace             # the engine and the app
cargo run                          # the app
nsh package --target windows       # .nsh\out\Dupe\, a .zip, and an installer if Inno Setup 6 is installed
```

`nsh` comes from [nsh.dev](https://nsh.dev/docs/installation). To see how files really behave on your machine:

```powershell
cargo run --manifest-path scripts\windows-probe\Cargo.toml -- --other D:\
```

## From Linux

```sh
rustup target add x86_64-pc-windows-gnu
sudo apt-get install g++-mingw-w64-x86-64-posix wine64 wine

scripts/check-windows.sh                         # builds the app, runs the engine's tests under Wine
scripts/check-windows.sh --core                  # the engine alone, for a quick answer
scripts/check-windows.sh --app-tests             # the app's tests too, which take long to build
scripts/check-windows.sh --core --lint trash::   # with clippy, and only the tests named trash::
```

It builds in `target/windows` (about 4 GB), so it leaves the Linux build alone. The result is a real Windows program, built with the GNU tools where a release is built with Microsoft's. `nsh package --target windows` does not work on Linux without accepting the licence of Microsoft's SDK; the Windows job in `.github/workflows/ci.yml` makes the package instead.

To look at the Windows app (this also needs `xvfb`, `imagemagick` and, to click, `xdotool`):

```sh
scripts/shot-windows.sh out.png
scripts/shot-windows.sh out.png xdotool mousemove 244 375 click 1
```

The first run fetches a newer Wine into `~/.cache/dupe` (2 GB), because Ubuntu's cannot draw the app. Layout, colours and clicks can be judged from these pictures. These cannot:

- text: Wine has no Segoe UI, so letters and line breaks differ
- icons and other vector drawings: Wine leaves them out
- a crash, until it is seen elsewhere: a text element with nothing in it is enough to crash Wine's text layout

## What a pass under Wine means

`scripts/check-windows.sh --probe` prints this list for the Wine you have. What it says about Windows is what Windows is documented to do; the last step of the Windows job checks that against the real thing.

**Wine 9 answers as Windows does**, so a test of these means something:

- `std::fs::rename` replaces an existing file; `MoveFileExW` without the replace flag refuses with error 183, also when only the case differs
- renaming, deleting or opening a file that another program holds: error 32
- names that differ only in case are one file, accented letters included
- paths over 260 characters through `std`
- a trailing dot is dropped from a name, and `?` is refused
- read-only files, hard links and file indexes

**Wine 9 answers differently**, so only Windows can settle these. The engine's tests also run under the newer Wine, which can make junctions: `WINE=~/.cache/dupe/winehq-12.0-rc3/bin/wine scripts/check-windows.sh --core`.

| | Wine 9 | Windows |
|---|---|---|
| Reading bytes another program has locked | works | error 33 |
| Renaming a folder with an open file in it | works | error 5 |
| Renaming `a.jpg` to `A.JPG` | nothing changes | the name changes |
| Names that are not valid Unicode | refused | kept |
| Offline and recall attributes (OneDrive) | not stored | stored |
| Hidden and system attributes | stored, but `std::fs::copy` drops them | copied |
| Junctions (`mklink /J`) | cannot be made | a reparse point |
| `photo.jpg:stream` | a second file | a hidden stream of the first |
| Setting a created time | ignored | kept |
| Long paths in programs that do not ask for them | work | error 3 |
| Renaming from one drive letter to another | works if both are on one Linux disk | error 17 |

ffmpeg is not found under Wine, so the tests that need it skip themselves there.
