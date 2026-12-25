# dupe

Finds duplicate photos and videos in a folder, keeps the best copy by rules you put in order, and moves the rest to a trash folder of your choice. It never deletes a file.

Built in Rust with [Native Shell](https://nsh.dev). Windows is the main target; it also runs on Linux and macOS.

- `core/`: scanning, matching, rules and trash moves, with no UI
- `src/`: the app's screens
