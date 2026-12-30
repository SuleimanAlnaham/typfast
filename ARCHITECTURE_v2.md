# TypeFast • Windows 11 architecture, revision 2

29 December 2026 · Proposed for implementation · Items marked *Proposed* are untested

**Recommendation** — Rust core. Tauri 2 (WebView2) for the main window, a small native Win32 non-activating overlay, TinyASR with TinyLID and Silero VAD. **Recognize while the user is still speaking**, then clean up the text and insert it. Start with Arabic and English. Fully offline by default.

The most important constraint is that **each TinyASR recognizer accepts one language**. Automatic switching between recordings is feasible. Within a recording, a switch at a pause requires another routing decision. A borrowed English term in an Arabic sentence remains an accuracy risk.

**Evidence key** — *Measured* means observed on this Windows host. *Verified* means supported by the linked source or documentation. *Proposed* describes a design awaiting approval. *Open* identifies a test or assumption. *Limit* describes a constraint that the design must respect. All milestones are future work.

## Rules for the implementing AI agent

1. Build one gate at a time (section 9). Stop and report evidence before starting the next.
2. Depend on TinyASR only by git revision: `tinyasr = { git = "https://github.com/dkaraush/tinyasr", rev = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84" }`. **Never use crates.io `tinyasr 0.1.0`**: its published manifest says GPL-3.0-or-later.
3. Commit `Cargo.lock`. Do not invent APIs; read the pinned source. If it differs from this document, stop and report.
4. Never mark an *Open* or *Proposed* item as verified without a test result.
5. Never log transcript text, audio, window titles or clipboard contents.

## 1. Evidence from the actual engine and artifacts

**Verified** — Inspected [TinyASR at c2e03f26](https://github.com/dkaraush/tinyasr/tree/c2e03f26442ab2e4b9e14c3919a85eede2f86d84), including its [Cargo manifest](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/Cargo.toml), [Rust exports](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/src/lib.rs), [file recognizer](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/src/file.rs), [streaming recognizer](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/src/session.rs) and [language detector](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/src/lid/mod.rs). Package 0.1.0 uses Rust 2024, default std, rlib/staticlib, optional C API and no Cargo dependencies. Use the rlib. Pin the commit and record its API version independently of the package number.

The [Hub model card](https://huggingface.co/TelegramMessenger/TinyASR) distinguishes runtime packs from training checkpoints. The [inspected revision](https://huggingface.co/TelegramMessenger/TinyASR/tree/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models) has 38 compressed TZF packs plus three supporting artifacts. The host decompresses the runtime files. TinyASR parses the supported Silero ONNX data itself. No Python, external ONNX process, training scripts or float checkpoints are needed for this path.

**Measured** — Retrieved these four files by full revision, checked compressed SHA-256 against [Hub blob metadata](https://huggingface.co/api/models/TelegramMessenger/TinyASR?blobs=true), decompressed and loaded them. Hash prefixes below are for identification only.

| File under models/ | Download bytes | Expanded bytes | SHA-256 prefix | Observed use |
|---|---:|---:|---|---|
| tinylid.bin.gz | 3,877,996 | 4,443,098 | 40237963 | 79 returned language labels |
| silero_vad.onnx.gz | 1,936,861 | 2,204,103 | 4f4fd094 | Speech filtering and recognition |
| ar.tzf.gz | 31,288,180 | 47,732,701 | ab77dcb6 | ar and 11 regional labels |
| en-ru-uk.tzf.gz | 33,400,935 | 38,257,705 | 5215d4e6 | en, ru, uk |

Use labels returned by the loaded artifacts. The card advertises 78 spoken languages for TinyLID. A count of output labels need not equal a count of distinct languages. The Arabic pack exposes ar, ar-EG, ar-Levantine, ar-Gulf, ar-IQ, ar-MA, ar-DZ, ar-TN, ar-LY, ar-SD, ar-YE and ar-MR. This does not establish automatic dialect selection. Other English packs exist. The tested pack is a baseline, with comparative quality still open. The inventory includes id-ms.tzf.gz for later Indonesian validation.

**Verified** — The repository moved from GPL-3.0 to Apache-2.0 on 29 December 2026 (commit ded454f). The pinned commit is Apache-2.0. Earlier commits, the published crate and some third-party descriptions say GPL. At the pin, the repository's `tinylid.bin.gz` and `ar.tzf.gz` differ in compressed hash from the Hub files in the table (expanded sizes match; content equality not established). Choose one download source, confirm its license at that revision, and record its hashes in the manifest.

### Windows inference measurements

**Measured** — Windows build 26300, Intel Core i9-13900HX, rustc 1.101.0. An isolated upstream release library compiled for x86_64-pc-windows-msvc. Linking an executable failed because link.exe was missing. Added the x86_64-pc-windows-gnu Rust standard library and ran the probe with the installed MinGW toolchain. No application was built. The tests read files locally with no microphone capture.

Rust probe method — Read mono 16 kHz signed PCM16, divide by 32768 into f32. Load lid::Model, attach VAD, request four threads for both models, run two seconds of digital silence, then detect with an empty candidate list. Load the expected pack in advance for timing isolation. Pass the **returned code** directly to Transcription::new with DEFAULT_BEAM (4), push the entire clip, finish and exhaust the iterator. Measure detection and decoding separately with Instant. Each row repeats one clip on loaded models and includes its first recognition pass.

| Input | Seconds | Runs | Label and score | Median VAD + LID | Median decode |
|---|---:|---:|---|---:|---:|
| FLEURS ar_eg_0000 | 8.160 | 3 | ar 0.9343 | 65.9 ms | 271.9 ms |
| FLEURS en_us_0000 | 10.560 | 3 | en 0.9297 | 68.4 ms | 226.9 ms |
| Windows synthetic English | 5.125 | 5 | en 0.6488 | 43.5 ms | 129.4 ms |

Source recordings and references from [Google FLEURS](https://huggingface.co/datasets/google/fleurs), CC BY 4.0, via the [FluidInference WAV conversion](https://huggingface.co/datasets/FluidInference/fleurs-full/tree/1cca811bb8ea4d370345f108f00518167040282c). The Arabic words matched by inspection after ignoring punctuation and a diacritic. English differed in punctuation, casing and final “years” versus “year”. The synthetic sentence matched. Digital silence returned None. Model load calls including local file reads took 37–43 ms for LID with VAD, 234–302 ms for Arabic and 207–270 ms for the English-bearing pack across three observations each. Filesystem caching was uncontrolled.

**Limit** — These are feasibility measurements on two human utterances and one synthetic utterance. They establish neither accuracy rates nor end-to-end latency. The probe preselected files and did not exercise the proposed router. No mixed speech, live input, automatic pack switching, target insertion, UI, memory profiling, startup or installer tests ran. The Rust library build alone does not certify an MSVC application.

## 2. GUI decision and design

**Proposed (changed from revision 1)** — Use Tauri 2 for Dashboard, Editor, History, Dictionary, Models, Settings and About. Hand-building these in Win32, Rich Edit and Direct2D costs much layout, theming and accessibility work and makes a polished result hard to reach, especially with an AI agent. WebView2 handles bidirectional editing, IME and animation well. Trade-offs: a web front end (HTML/CSS/TypeScript), higher memory use and a second technology. All audio, recognition, storage and delivery stay in Rust.

Keep the **overlay native** (Direct2D/DirectWrite): WS_POPUP, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, MA_NOACTIVATE and SWP_NOACTIVATE. It must appear without waiting for WebView2 and never take focus. Create the main WebView only when opened and release it after closing to tray, if measurements show a worthwhile memory saving. Allow no remote content; restrict IPC commands and set a strict content security policy.

**Screens and behavior** — Dashboard shows engine, model health, microphone, language mode, counts and recent text. Editor provides record/stop, cancel, copy, clear, explicit save, UTF-8 export, per-paragraph direction and undo, and never overwrites concurrent edits. Tray and startup are opt-in, and close-to-tray is visible in Settings. The pending queue is also available by keyboard and in the main window for users who cannot use the overlay.

**Design system**
- Overlay: centered pill near the bottom of the target monitor, about 48 px high. States: listening (live level bars and timer), processing, inserted, needs attention. Live preview text is optional, off by default.
- One accent color, neutral surfaces, light and dark themes, Windows accent optional. Mica on the main window if the prototype renders it reliably.
- Segoe UI Variable, with a tested Arabic fallback. 4/8 px spacing scale. Transitions 120–180 ms; honor reduced motion and high contrast.
- First run: choose microphone, hotkey and languages, download models, try a sentence.
- Errors state what happened and offer one next action. Color is never the only signal.

**Open** — Prototype RTL/LTR editing, Narrator, high contrast, multiple monitors, DPI changes, overlay clicks while another process has focus, and WebView2 cold-open time.

## 3. Workspace and execution model

**Proposed** — One Cargo workspace and lockfile. Keep language policy independent of engine bindings and Windows.

| Crate | Responsibility |
|---|---|
| typefast-core | IDs, typed commands and effects, session reducer, engine contracts, language evidence, routing policy, pending queue rules |
| typefast-speech | CPAL capture, conversion, VAD integration, detector and engine adapters, loaded-model ownership |
| typefast-data | SQLite wrapper, migrations, history, pending recovery, settings, catalog, downloader, integrity and installation |
| typefast-windows | Native overlay, message pump, keyboard hook and hotkeys, tray, startup, UI Automation, delivery and clipboard |
| typefast-text | Dictionary replacements, filler and command processing, optional refiner trait |
| typefast-ui | Tauri 2 shell and web front end; typed IPC only |
| typefast-app | Binary, dependency wiring, lifecycle, worker supervision, diagnostics and shutdown |

Adapters depend on core. Only app wires concrete implementations. Keep fixtures, contract tests, Windows harnesses and packaging outside production modules. Restrict unsafe calls to reviewed OS boundaries. No dynamic loading of repository code.

The GUI thread owns windows and consumes immutable view updates. A coordinator serializes commands, owns state and tags every effect with a session ID and generation. Bounded channels connect an audio owner, CPU inference worker, database owner, downloader and separate COM worker. Wake the UI through posted events, coalesce levels, and never drop completion events. Ignore stale generations. Limit v1 to one active recording or recognition job, independently of any number of pending results.

**Proposed transitions**

    Idle → Starting → Recording (detect language, then decode live)
      → Finalizing → Refining → Delivering → Persisting history
      → EditorApplied | SentUnconfirmed | Pending → Completed → Idle

    Starting / Recording → DeviceFailure | Cancelled
    Detecting → NoSpeech | Uncertain | Detected
    Routing / Loading → ModelUnavailable | LoadFailed
    Transcribing → InferenceFailed | Cancelled
    Persisting → Saved | StorageFailedWithText (pending entries persist before delivery)
    Delivering → TargetUnavailable | DeliveryFailed | PartialOrUnknown → Pending

Uncertainty, storage errors and delivery failures each have explicit recovery actions. A stop during startup cancels. Ignore repeated stop while processing. Cancel invalidates delivery before stopping work. Pending entries live outside the transient session state. Shutdown unregisters hotkeys, stops capture, cancels downloads, drains safe persistence work and releases models after active borrows end. Never claim instant cancellation inside a blocking backend call.

**Audio lifecycle** — Snapshot the target at shortcut time and start capture without waiting for a slow accessibility provider. A late or ambiguous snapshot disables automatic delivery. Capture selected device format to a preallocated bounded ring. Downmix and resample off the callback thread with continuous filter state. Detect overflow, disconnection and format changes explicitly. Preserve original timing through VAD. Set a visible recording limit based on memory, warn before stopping and finalize available audio on reaching the limit. Mono 16 kHz f32 costs about 3.84 MB per minute before copies. Release streams and buffers on every exit. No raw audio files by default. If retention is later enabled, separate it from history with explicit consent and expiry. Startup cleanup touches only owned, expired staging files. Deletion cannot guarantee physical erasure.

**Open** — Measure callback jitter, peak memory including decoder copies, device switching, suspend/resume, overload, worker cancellation and UI responsiveness. Treat a hung accessibility provider as unavailable. A deadline can reject stale results but cannot forcibly stop a blocked COM call.

## 4. Recognition pipeline, routing and accuracy

**Verified** — At the pin, TinyASR exposes `Session` (live Commit and Partial events), `Transcription` (completed recordings), `set_context_phrases` on both (biases the full-context pass, not greedy streaming text), thread control, and optional paragraph formatting (`set_para`). Both recognizers require one language code. TinyLID with VAD considers up to the first 30 seconds of speech.

**Proposed live pipeline (the main speed change)**
1. On key press, start capture into a ring buffer. Keep the detector and last-used pack warm. An optional always-open microphone with a 300 ms pre-roll is off by default, because Windows shows the microphone as in use.
2. In manual mode, start a Session at once. In auto mode, buffer until about 1.5–2 s of speech, run TinyLID, start the Session and feed it the buffered audio.
3. Decode during recording. On release, call `finish`, so only the unfinished tail should remain to process.
4. Before delivery, run TinyLID on the whole recording (short clips: first and only detection). If it confidently disagrees, re-decode with `Transcription` in the right pack.
5. Compare `Session` output against `Transcription` on held-out audio. Use whichever is accurate enough; keep the batch pass for long or low-confidence audio if it measurably helps.

**Routing**
- Reject VAD-confirmed silence. Manual choice skips automatic detection and is never recorded as detected.
- Calibrate score and margin thresholds on short utterances, noise and dialects. A fixed 0.70 would have rejected the correct synthetic clip.
- When uncertain, use the **last-used language**, mark the result and require review before external insertion. Never silently substitute English for clearly detected Arabic.
- A confident but missing language prompts an install or manual override.
- Offer a language toggle hotkey (Auto / Arabic / English). Short utterances are where detection is weakest.
- **Mixed-language mode is experimental, off by default and after v1.** Revision 1 enabled it by default while calling it experimental.

**Accuracy work**
- Personal dictionary: per-language phrases passed to `set_context_phrases`, plus exact post-replacements. Test boost strength for false insertions. Arabic effect is *Open*.
- Audio: let the user pick the device, warn on clipping or very low level, use a quality resampler. Do not add noise suppression without measuring its effect on error rate.
- Arabic sentences with English terms remain a known limit. Measure it early with your own recordings.
- Evaluate `id-ms` for Indonesian when needed.

## 4a. Text refinement (the Typeless-like part)

Recognition alone is not Typeless. The product also removes fillers, handles self-corrections and formats text.

- **Level 0, Raw:** recognizer output plus dictionary replacements.
- **Level 1, Clean (default, offline, rules):** remove unambiguous fillers per language, collapse stutters, fix spacing, apply explicit commands such as "new line". Rules must never remove words that can carry meaning (for example Arabic يعني).
- **Level 2, Polish (opt-in):** an LLM behind a `Refiner` trait, using either a local runtime or the user's own cloud API key. Text only, never audio. Show clearly when text leaves the device. The prompt treats the transcript as data, not instructions, and must not answer or translate it. Deadline about 1.5 s; on timeout, error or a large length change, insert the Level 1 text.

Keep the raw transcript with the refined one and offer "undo refinement". Per-app tone, voice editing of selected text and translation are later features.

**Proposed contracts** — Register factories by stable engine ID, reject duplicates and advertise engine version, accepted formats, CPU/runtime requirements, sample formats, detection strategy, streaming, language selection, timestamps, vocabulary and acceleration. Intersect these capabilities with verified model metadata at load. Unknown means unavailable. Use object-safe synchronous worker contracts with owned inputs and an event sink. Keep borrowed TinyASR sessions inside the worker. Expose optional detector and streaming interfaces separately. A result carries text, spans, engine, immutable model revision, detected and requested languages, optional score with source and delivery-independent timings.

**Model ownership** — Keep the small detector warm and cache up to two ASR packs (Arabic and English; confirm memory by measurement) by engine, revision and execution settings. Reuse when possible. An active job leases its revision. Defer unloading, replacement and removal until leases finish. Offer idle eviction and explicit unload.

**Future Whisper** — Evaluate [Candle's Whisper example](https://github.com/huggingface/candle/tree/main/candle-examples/examples/whisper) behind a separate adapter. Validate tokenizer, feature extraction, model licenses, language tokens and CPU backend on Windows. A backend that can identify language during decoding may own detection and return evidence directly when already selected. Avoid loading a large model solely for LID. Register through the same factory and manifest, then run shared contract tests. No Whisper runtime or capabilities are assumed or required for v1.

**Limit** — Pack coverage does not imply simultaneous multilingual decoding. Test switches at pauses separately from inline technical vocabulary. Keep mixed routing experimental until it improves held-out results over single-language decoding.

## 5. Windows delivery and pending results

**Verified** — [RegisterHotKey](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey) supports MOD_NOREPEAT and can fail on a conflict. [GetGUIThreadInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguithreadinfo) supplies native focus context. [GetFocusedElement](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomation-getfocusedelement) and [CompareElements](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomation-compareelements) support accessibility identity checks. Follow [Microsoft's MTA guidance](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading) and keep UI Automation objects on the worker. [KEYEVENTF_UNICODE](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-keybdinput) targets foreground input. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) reports accepted events and is subject to integrity restrictions.

**Proposed decision sequence**

1. **Changed hotkey.** Default: hold Right Ctrl to talk, double-tap for hands-free, Esc to cancel; all configurable. Ctrl+Space collides with IME switching and editor autocomplete, and RegisterHotKey does not report key release. Use a WH_KEYBOARD_LL hook on a dedicated thread with a message loop, do no work in the callback, ignore injected events, pass keys through, and cancel if another key is pressed with Right Ctrl. Test reinstallation after hook timeout and suspend. Keep RegisterHotKey for ordinary chord shortcuts, including pending (Ctrl+Shift+Space).
2. Snapshot foreground window, process, focused child and UIA element. Check password, enabled and read-only state. Do not read document content.
3. Never insert into password fields, elevated targets or a changed target. For editable controls that pass these checks, insert. Many browser, Electron and terminal editors expose poor accessibility data: let the user allow such an app explicitly (per executable), with the password check still applied whenever it can be determined. Otherwise queue the result. Without this, ordinary use would constantly end in the queue.
4. Wait for modifiers to be released and recheck focus. Short single-line text: SendInput with KEYEVENTF_UNICODE. Long or multiline text: clipboard paste, only when the current clipboard is empty or plain text. Mark the data with ExcludeClipboardContentFromMonitorProcessing, send Ctrl+V, then restore only if the clipboard sequence number shows no newer change. Paste completion cannot be confirmed, so test the restore delay per application; otherwise queue. In terminals, never send newlines automatically.
5. Full event count means sent, not accepted. Partial delivery: keep the text, warn about duplication, never replay automatically. Zero accepted events: queue.

**Pending workflow** — Give each result a stable ID and persist it before external delivery. A new recording never replaces a queued item. Show a numbered selector, preview, Copy, Paste, Edit and Dismiss. Paste arms only that ID for a short visible interval. The user focuses a destination, then presses the pending shortcut to confirm. Re-snapshot and revalidate that destination. The shortcut also works directly on the selected result when already focused. Timeout or Escape disarms without deleting. Never type merely because focus moved. Copy leaves the entry intact. Editing creates a draft tied to its ID. Require confirmation to clear all.

Outside step 4, clipboard use is an explicit Copy, with a warning that history or sync may retain text. Never overwrite rich clipboard data silently. Keep the entry available on contention or uncertainty.

**Limit** — Focus can change between validation and input dispatch. Windows cannot atomically bind SendInput to an arbitrary field. Offer pending-only mode for sensitive use. UIA provider quality, remote desktops, browser editors, elevated windows and custom controls require per-target testing. Never bypass UIPI.

## 6. Model catalog, downloads and rollback

**Verified** — The [Hub API](https://huggingface.co/docs/hub/en/api) returned revision, filenames, sizes and LFS digests for this public repository without credentials. Revision-specific resolve downloads worked. This establishes availability at inspection time. Range resume, redirect expiry and compatibility of future revisions remain open.

**Proposed** — Ship a reviewed compatibility manifest with the app. Each entry identifies publisher, repository, exact revision, runtime/API range, required artifacts and hashes, expanded size limits, language maps, capabilities, hardware, license and smoke-test expectations. Separate upstream discovery from approval. A new upstream SHA is a candidate. Label it installable only after a trusted manifest approves its exact contents. Start with manifest updates delivered by signed app releases. A separately signed catalog can follow.

- Query only allowlisted repositories on demand or on a configurable schedule with backoff. Show installed, available and unreviewed revisions separately, disk usage, dependencies, download bytes, later/update actions and failure recovery. No network calls needed for installed-model dictation. Offline mode also disables scheduled checks.
- Use one coordinated job per artifact digest, bounded concurrency, timeouts, cancellation and capped exponential retries. Stage under the destination volume. Resume only on matching revision, validator and valid 206 Content-Range. Restart on a full response or mismatch. Re-resolve expired URLs. Never log signed URLs.
- Verify exact length and full compressed SHA-256 against the trusted manifest before bounded decompression. Reject unsafe paths, oversized output and unexpected formats. Load-test with the pinned adapter, compare actual language labels and run a known fixture before activation. Do not execute downloaded content.
- Flush and publish an immutable revision directory on the same volume. Then transactionally switch the active revision in SQLite. Recover orphan staging directories on startup. If activation or a subsequent load fails, revert to the previous verified revision. Retain old files until no active leases reference them. Deduplicate VAD and LID by digest and account for rollback space before download.

**Open** — Fault-inject power loss across publication and database commit, low disk, corrupted gzip, interrupted range requests, duplicate requests, removable storage and locked model files. File publication and SQLite commit are separate operations, so startup reconciliation is required.

## 7. Local data and privacy

**Measured** — A temporary Rust probe opened the Windows system winsqlite3.dll (SQLite 3.53.4) and created an FTS5 table. This does not cover every Windows 11 build.

**Proposed (changed)** — Use rusqlite 0.44.0 with the `bundled` feature. It avoids hand-written FFI and gives the same SQLite and FTS5 on every machine; the cost is compiling SQLite C code. Use prepared statements, transactional migrations, foreign keys and one database owner. Keep the database under per-user LocalAppData. Store settings as versioned JSON, written atomically and validated. Keep any API key in Windows Credential Manager, never in settings.

| Store | Main fields and behavior |
|---|---|
| sessions | UUID, UTC creation time, recording and processing durations, source, outcome, optional application identifier only with consent |
| dictionary | Phrase, language, replacement, boost, enabled |
| transcripts | Session ID, raw text, refined text, refinement level, edits, engine, immutable model revision, requested and detected labels, optional score and source, fallback reason, delivery state |
| segments | Ordered time ranges, label, score and selected model for mixed speech |
| pending | Independent ID, protected payload, optional history link, creation order, status and last attempt |
| installations | Verified artifacts, active and previous revisions, path, byte counts and check timestamps |

Index timestamp, language and model. Maintain FTS transactionally with edits and deletes. Keep original Unicode and a separate normalized search representation. Test Arabic diacritics and letter forms. Support paged filters, copy, edit, selected deletion, clear and UTF-8 export. Protect pending payloads with user-scoped Windows DPAPI. History with ordinary FTS remains searchable plaintext on disk. Disclose this, offer history disable and expiry, and exclude transcript strings, device audio, target titles and clipboard contents from logs.

**Recovery** — Persist pending independently of optional history. Clearing history must explicitly explain remaining pending items. Offer a separate delete-all action. Record dispatch intent before sending. Recover interrupted attempts as uncertain and never auto-resend after restart. On database failure, retain text in memory, surface the loss-of-durability warning and offer retry, copy or export before exit. Minimize sensitive duplication in journals and backups. No guarantee of secure physical deletion.

## 8. Dependency and distribution review

**Verified scope** — The crate versions below (not Tauri) exist in the crates.io index on the review date. These are candidate versions, not a tested lockfile. Only the upstream TinyASR and system SQLite probes ran. Release recency alone does not establish compatibility or security.

| Component | Proposed decision and reason | Remaining validation |
|---|---|---|
| [windows 0.101.0](https://crates.io/crates/windows/0.101.0) | Overlay, hooks, UIA, input, clipboard | Compile feature set, handle ownership, clean VM tests |
| Tauri 2 | Main window shell; pin the exact version at Gate 0 | WebView2 memory and startup, IPC permissions, license audit |
| [cpal 0.18.2](https://docs.rs/cpal/0.18.2/cpal/) | Windows capture candidate with Rust callbacks | WASAPI device matrix, conversion quality and callback deadlines |
| [reqwest 0.13.6](https://docs.rs/reqwest/latest/reqwest/blocking/) | Blocking client on dedicated download workers, never on GUI | Check TLS backend and transitive native code. Consider WinHTTP through windows if needed |
| [Tokio 1.55.1](https://crates.io/crates/tokio/1.55.1) | Defer direct runtime ownership. Standard threads and bounded channels fit synchronous inference | Networking may still bring Tokio transitively |
| [serde 1.0.230](https://crates.io/crates/serde/1.0.230), [serde_json 1.0.157](https://crates.io/crates/serde_json/1.0.157), [tracing 0.1.45](https://crates.io/crates/tracing/0.1.45) | Versioned settings, Hub metadata, allowlisted structured diagnostics | Migration, redaction and log rotation tests |
| [flate2 1.2.0](https://crates.io/crates/flate2/1.2.0), [sha2 0.11.3](https://crates.io/crates/sha2/0.11.3) | Rust gzip backend and streamed integrity checking | Audit enabled features and decompression bounds |
| [rusqlite 0.44.0](https://crates.io/crates/rusqlite/0.44.0) | Selected, `bundled` feature | MSVC build and FTS5 test |
| [candle-transformers 0.11.1](https://crates.io/crates/candle-transformers/0.11.1) | Future Whisper feasibility candidate only | Verify Windows CPU build, runtime dependencies and accuracy |

**Licensing** — The [inspected source license](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/LICENSE) and Hub model metadata indicate Apache-2.0. Preserve applicable notices, licenses and modification records under [Apache section 4](https://www.apache.org/licenses/LICENSE-2.0). Independently check derived weights, Silero, TinyLID, fonts, icons and every transitive dependency before redistribution. GPL-3.0 permits commerce but distribution of covered combined works can require corresponding source and GPL-compatible terms. Review [GPL sections 5 and 6](https://gcc.gnu.org/onlinedocs/libstdc%2B%2B/manual/appendix_gpl.html) before introducing any covered component. This is a release review requirement, not commercial clearance.

**Proposed distribution** — Target x64 Windows 11 MSVC first. Embed icon, version, DPI and asInvoker manifest. Produce a signed per-user MSI with stable upgrade identity, rollback and startup registration cleanup. Use declarative installer metadata with no script-based runtime. Preserve user history by default on uninstall and offer explicit data removal. Test offline launch, upgrade from a previous schema, interrupted installation and uninstall on clean machines. Signing credentials and minimum supported OS build remain open.

## 9. Milestones and release gates

| Gate | Deliverable | Evidence required to advance |
|---|---|---|
| 0 — Toolchain | Visual Studio Build Tools (MSVC, Windows SDK), pinned dependencies | MSVC executable links and runs; link.exe was missing in revision 1 |
| 1 — Speech spike | Console harness: mic → live Session → text | Arabic and English on your own recordings; live versus batch error rate and release-to-text time |
| 2 — Dictation slice | Hold key, overlay, insert into Notepad, pending queue | Focus never stolen; password, elevated and changed targets blocked |
| 3 — Real applications | UIA, app allowlist, clipboard path | Browser, Word, VS Code, chat app, terminal |
| 4 — Quality | Routing, dictionary, Level 1 cleanup | Held-out Arabic CER and English WER; no meaning-changing removals |
| 5 — Product UI | Tauri dashboard, editor, history, settings, onboarding, tray | RTL/LTR editing, keyboard access, privacy controls |
| 6 — Model operations | Download, verify, activate, roll back | Resume, corrupt files, offline dictation |
| 7 — Release | Signed per-user installer, audits | Clean install, upgrade, uninstall, crash recovery |
| Later | Level 2 polish, mixed mode, other engines | Each shows a measured gain |

**Proposed targets** (not measured; revise after Gate 1), for a mid-range laptop with warm models, Level 1, utterances up to 30 s: overlay visible within 100 ms of key press; release to inserted text p95 under 700 ms; idle CPU under 1%. Set memory limits after measuring WebView2 and two packs. Also test on a low-end CPU: the measurements here come from an i9-13900HX.

Measure cold and warm startup, model loading, LID, decoding, stop-to-result, dispatch latency, peak working set, idle CPU, callback overhead and dropped samples. Report sample counts, CPU, device, model hashes and p50/p95 separately for cold and warm paths. Track language confusion and abstention, wrong-target events, Arabic character error and English word error on held-out data. A wrong-target insertion blocks release. Require a second adapter contract test to exercise model switching without changing the coordinator. Until a second real backend passes, cross-engine behavior remains unverified.

**Decisions to confirm** — Tauri for the main window, hold Right Ctrl as the default key, per-app insertion allowlist, clipboard paste for long text, and whether Level 2 may use a cloud service.
