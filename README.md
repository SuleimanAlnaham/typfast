# typfast

<div align="center">
  <img src="assets/taypfast.png" alt="TaypFast application icon" width="112" height="112">
  <h1>TaypFast</h1>
  <p><strong>Speech recognition and translation for Windows.</strong></p>
  <p>A Rust desktop application with local speech and translation model support.</p>
</div>

<div align="center">
  <img src="assets/app%20preview.gif" alt="TaypFast app preview" width="720">
</div>

## What it does

TaypFast captures speech, recognizes it locally, and can translate the resulting text with a separately selected translation model. In short: **audio → speech recognition → text translation**. Translation models receive text; the translation step is not speech-to-speech.

The app also includes Windows hotkeys, an on-screen overlay, text delivery, settings, and searchable history. This project is under active development, so support depends on the installed models and runtime components.

## Languages and models

The application is written primarily in **Rust (2024 edition)**. Its speech and translation features use the following upstream models, selected in the app's model settings:

| Role | Model | Format | License information |
| --- | --- | --- | --- |
| Speech recognition | [TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) language packs | `.tzf.gz` | Apache 2.0 is stated for the pinned TinyASR revision in the model card and project architecture review. |
| Spoken language detection | TinyLID, included with TinyASR | `.bin.gz` | Part of the TinyASR model snapshot. |
| Voice activity detection | Silero VAD, included with TinyASR | `.onnx.gz` | Silero VAD is identified as MIT-licensed in the TinyASR model card. |
| Translation, preferred | [Tencent HY-MT1.5-1.8B](https://huggingface.co/tencent/HY-MT1.5-1.8B-GGUF) | GGUF | Tencent HY Community License; this is not Apache 2.0. Review the [official terms](https://huggingface.co/tencent/HY-MT1.5-1.8B/blob/main/License.txt), including territory and redistribution conditions. |
| Translation, alternative | [M2M100-418M](https://huggingface.co/Xenova/m2m100_418M), based on [Meta M2M100](https://huggingface.co/facebook/m2m100_418M) | Quantized ONNX | The upstream Meta model is marked MIT. Check the ONNX conversion repository's terms before redistributing its files. |
| Translation, alternative | [NLLB-200 distilled 600M](https://huggingface.co/Xenova/nllb-200-distilled-600M), based on [Meta NLLB-200](https://huggingface.co/facebook/nllb-200-distilled-600M) | Quantized ONNX | CC-BY-NC 4.0 (non-commercial); this is not Apache 2.0. |

Speech model metadata, including the pinned TinyASR revision and artifact hashes, is in [`models/tinyasr.json`](models/tinyasr.json). Translation model choices and download sources are defined in [`crates/typefast-speech/src/translate.rs`](crates/typefast-speech/src/translate.rs). Model files are downloaded separately and are not included in this repository.

### License summary

The speech model snapshot is recorded as Apache 2.0, but **the translation models do not all share that license**. M2M100's upstream model is marked MIT; Tencent HY-MT has its own community terms; and NLLB is marked CC-BY-NC 4.0. In particular, NLLB's non-commercial restriction means it should not be described as Apache-compatible or used in a commercial distribution without separate permission. Always read the exact terms for the model files and revisions you download.

The repository currently has no root `LICENSE` file, so no license for TaypFast's own source code is declared here. Do not infer the project's license from the licenses of its dependencies or models. A complete release also needs review of the Rust dependencies, runtime components, icon, and model notices.

## Technology

- **Language:** Rust, edition 2024
- **Desktop and Windows integration:** GPUI and Windows APIs, with dedicated crates for the app, speech services, and Windows behavior
- **Speech:** TinyASR, TinyLID, and Silero VAD
- **Translation:** GGUF through a local `llama.cpp` executable, or ONNX models through the app's local ONNX runtime integration
- **Data:** SQLite for app records and JSON for settings
- **Packaging:** Inno Setup script at [`installer/TaypFast.iss`](installer/TaypFast.iss)

## Repository map

| Path | Contents |
| --- | --- |
| `crates/typefast-app/` | Desktop UI, application backend, settings, and history |
| `crates/typefast-speech/` | Audio capture, speech recognition, translation, and model downloads |
| `crates/typefast-windows/` | Hotkeys, overlay, window targeting, and system tray |
| `tools/artifacts/` | Model manifest and artifact integrity checks |
| `tools/gate0/` | Build and dependency probe |
| `tools/speech-spike/` | Speech capture research tool and usage guide |
| `models/tinyasr.json` | Pinned TinyASR artifact metadata and SHA-256 digests |
| `assets/` | PNG and Windows ICO app icon |
| `installer/` | Inno Setup installer source |
| `ARCHITECTURE_v2.md` | Current architecture direction and development gates |

## Build on Windows

Requirements: Windows 11 x64, Rust stable, Git, the MSVC Rust target, Visual Studio Build Tools with the x64 C++ tools, and a Windows 11 SDK. The first build needs network access to fetch dependencies and may use several gigabytes of Cargo cache space.

From PowerShell at the repository root:

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --locked --release --target x86_64-pc-windows-msvc -p typefast-app
```

The app executable is created at `target/x86_64-pc-windows-msvc/release/typefast-app.exe`. The Windows resource compiler embeds the icon when `rc.exe` is available. The installer script expects this release executable and Inno Setup.

For the development utilities, see [`tools/speech-spike/README.md`](tools/speech-spike/README.md) and the commands documented in [`ARCHITECTURE_v2.md`](ARCHITECTURE_v2.md). Generated `target/` and `dist/` files are ignored by Git.

## Data and privacy

Speech recognition and translation models run locally once their required model and runtime files are installed. Model downloads contact Hugging Face. The application also has translation paths that start local inference processes. Review your selected models and their terms before use; do not place private recordings or transcripts in public issues.

## Contributing

Keep changes focused and describe what you changed and how you checked it. For architecture, model, or dependency changes, include the relevant Windows environment and review the associated upstream licenses and redistribution requirements.


## Metadata
- **Author**: SuleimanAlnaham
- **Repository**: SuleimanAlnaham/typfast

---
*Updated by Format Studio*
