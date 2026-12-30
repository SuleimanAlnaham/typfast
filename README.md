<div align="center">
  <img src="assets/taypfast.png" alt="TaypFast application icon" width="128" height="128">
  <h1>TaypFast</h1>
  <p><strong>Fast desktop speech tools for Windows.</strong></p>
  <p>A Rust workspace for speech recognition, translation, text delivery, and native Windows integration.</p>
</div>

---

## About

TaypFast is a Windows desktop application project built in Rust. Its workspace brings together the app, speech and translation services, Windows-specific behavior, model-artifact integrity checks, and small development probes.

The current implementation includes local speech recognition using a pinned TinyASR engine, microphone capture, language handling, text and translation workflows, persistent settings and history, and Windows UI integrations such as hotkeys, an overlay, and the system tray. Availability of a feature can depend on its configuration and the models installed on the machine.

TaypFast is under active development. The architecture documents describe design decisions and planned gates; a proposal in those documents should not be read as a shipped feature. This repository does not currently include a root license file. Review the licenses of the project and its dependencies before redistributing a build.

## Project highlights

- **Windows-native desktop experience** — Rust application code with Windows-specific window, hotkey, overlay, target, and tray integrations.
- **Local speech recognition** — TinyASR is pinned to a specific upstream Git revision. Model files are described by a manifest with expected sizes and SHA-256 hashes.
- **Speech and language workflows** — The speech crate contains audio capture, recognition, model management, and translation support. Actual behavior depends on the selected mode, model availability, and configuration.
- **Persistent app data** — Settings, history, and pending items are managed by the app data layer using SQLite and JSON settings.
- **Reproducible Rust workspace** — `Cargo.lock` pins resolved dependencies, while workspace manifests organize the app and supporting crates.
- **Windows installer source** — An Inno Setup definition is provided under `installer/`.

## Workspace layout

| Path | Purpose |
| --- | --- |
| `crates/typefast-app/` | Desktop application, UI, application data, and backend orchestration |
| `crates/typefast-speech/` | Audio capture, speech engine integration, model handling, and translation |
| `crates/typefast-windows/` | Windows hotkeys, overlay, window targeting, and tray integration |
| `tools/artifacts/` | Model artifact integrity and validation helpers |
| `tools/gate0/` | Toolchain and dependency probe |
| `tools/speech-spike/` | Speech capture and recognition research utility |
| `models/tinyasr.json` | Pinned model snapshot metadata, sizes, and SHA-256 digests |
| `assets/` | TaypFast application icon in PNG and Windows ICO formats |
| `installer/TaypFast.iss` | Inno Setup installer definition |
| `ARCHITECTURE.md` | Earlier feasibility and architecture review |
| `ARCHITECTURE_v2.md` | Current architecture revision and implementation gates |

## Requirements

Building the desktop application requires:

- Windows 11 x64
- Rust stable with the `x86_64-pc-windows-msvc` target
- Visual Studio Build Tools with the MSVC C++ x64 tools and a Windows 11 SDK
- Git, for the pinned TinyASR Git dependency
- Network access for the initial dependency fetch

The first build may use several gigabytes of Cargo cache space. TinyASR's upstream Git history contains large model binaries. Builds that compile native dependencies may also require the corresponding Windows SDK and compiler components.

## Build

Run commands from the repository root in PowerShell. Install the target if it is not already present:

```powershell
rustup target add x86_64-pc-windows-msvc
```

Build the desktop app:

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc -p typefast-app
```

The executable is written to:

```text
target/x86_64-pc-windows-msvc/release/typefast-app.exe
```

The app's Windows resource script embeds `assets/taypfast.ico` when the Windows SDK resource compiler (`rc.exe`) is available. The icon is also used by the installer definition.

### Build the workspace tools

The workspace includes independent development and research packages. For example:

```powershell
cargo run --locked --target x86_64-pc-windows-msvc -p typefast-gate0
cargo build --locked --release --target x86_64-pc-windows-msvc -p typefast-speech-spike
```

See [the speech spike guide](tools/speech-spike/README.md) for its model inputs, run modes, and benchmark interpretation. These tools are not the main desktop app.

## Models and runtime data

`models/tinyasr.json` records a pinned TinyASR Hub snapshot and the expected compressed and expanded sizes and SHA-256 digests for its four runtime artifacts. The model binaries are not committed to this repository. The app's default model location is under the current user's local application data; settings can provide a custom path.

The manifest records the Hub license metadata for that snapshot. Model terms, upstream engine terms, and all other dependency licenses must be reviewed independently before distributing the application. Do not replace the pinned TinyASR Git dependency with a registry package based only on a matching version number; the workspace manifest intentionally pins a Git revision.

## Packaging

The installer definition is [installer/TaypFast.iss](installer/TaypFast.iss). It expects the release app binary at `target/x86_64-pc-windows-msvc/release/typefast-app.exe` and uses the application icon at `assets/taypfast.ico`. Open the script with Inno Setup after building the release executable.

Generated build output and distribution files are intentionally excluded from Git. Create release artifacts from source for the target Windows environment rather than committing local compiler output.

## Development notes

- Keep `Cargo.lock` in the repository and use `--locked` for repeatable builds.
- Build and test commands should be run on Windows with the MSVC toolchain; some crates call Windows APIs directly.
- Do not commit model weights, local recordings, user transcripts, credentials, or machine-specific build output.
- Read [ARCHITECTURE_v2.md](ARCHITECTURE_v2.md) for the current design direction, evidence, open questions, and implementation gates. [ARCHITECTURE.md](ARCHITECTURE.md) preserves the earlier review.
- The existing Gate 0 evidence and Gate 1 research results are scoped to the exact environment and procedures described in the respective documents; they are not a general compatibility or accuracy guarantee.

## Contributing

Contributions are welcome. Before opening a change, describe the user-facing problem, keep changes focused, and include the Windows environment and exact commands used to validate them. Avoid including private audio or transcript data in issues and pull requests.

For substantial architecture or dependency changes, consult the current architecture document first and explain how the change affects Windows support, model handling, privacy, and redistribution.

## License

No root `LICENSE` file is currently present. Until a project license is added, do not assume that the repository is licensed for reuse or redistribution. Third-party dependencies and model artifacts may have separate terms.
