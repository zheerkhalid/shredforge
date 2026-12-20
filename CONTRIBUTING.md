# Contributing

## Build

Windows, with Rust stable and the MSVC toolchain.

```powershell
cargo build --release
cargo test --locked
```

## Rules

- Keep the safety refusals in the engine. The window and the command line are not enough on their own.
- A destructive job still asks first. A schedule may run later only for the Recycle Bin, free space, or the contents of one folder.
- Links are removed. They are never followed.
- Add or update a test when shredding, safety, or the command line changes.
- Do not commit secrets or local notes.

## Pull requests

Open the pull request against `main`. Say what changed and how you tested it.
