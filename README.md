# Dupe

Finds duplicate photos and videos in a folder, keeps the best copy by rules you put in order, and moves the rest to a trash folder of your choice. It never deletes a file by itself.

Windows is the main target. It also runs on Linux, and should build on macOS.

## Using it

1. Choose a folder, or drop one on the window.
2. Say what counts as a duplicate: identical files, the same picture resized or re-saved, or similar shots too (those always wait for your pick).
3. Look through the review. Each group says which rule decided. Click a copy to keep it instead, or press Compare to look closer.
4. Press Move. Undo puts everything back, and so does the trash folder's page later on.

**Where duplicates go.** By default to `!trash` inside the folder you scan. You can rename it, use one beside each file, or pick any other folder. Dupe remembers this for each folder, and later scans leave the trash folder out. The files take up space until you empty it.

**Rules**, in their first order: higher resolution, original metadata, better format, larger file, clean filename. Preferred folder and older file are there to switch on. The first rule that separates the copies decides. When all tie, nothing moves until you pick.

**Videos.** Re-saved videos are only found when [ffmpeg](https://ffmpeg.org) is installed: `winget install ffmpeg`. Without it, Dupe still finds identical ones.

## Good to know

- It would rather miss a copy than take two pictures for one. Resized screenshots and pages of text are left alone, as a changed digit might not show.
- A photo with light retouching, exported small (about 1600 pixels or less), can pass for a copy of its original. The larger original is then kept. Look through "Resized or re-saved" before moving if you keep such exports.
- RAW files are only matched when identical, so RAW and JPEG pairs stay together.
- Files that OneDrive keeps only in the cloud are skipped, as reading them would download them.
- A Live Photo's clip or an `.xmp` file stays where it is when its photo moves.

## The code

Rust, with [Native Shell](https://nsh.dev) for the window. `core/` is the engine (scanning, matching, rules, trash) and has no UI; `src/` holds the screens. [src/ui/README.md](src/ui/README.md) explains the controls, [scripts/README.md](scripts/README.md) how to build and check it.

```sh
cargo run            # the app
cargo test --workspace
```
