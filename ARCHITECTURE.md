# TypeFast • Windows 11 feasibility and architecture review

29 December 2026 · Decision requested · Research only

**Recommendation** — Build a Rust desktop application using Win32 through the windows crate, Rich Edit for document input, and a separate non-activating overlay. Use TinyLID with Silero VAD before selecting a TinyASR pack. Start with Arabic and English. Both workflows use the same recording, routing, recognition and persistence services. Only their destinations differ.

The most important constraint is that **each TinyASR recognizer accepts one language**. Automatic switching between recordings is feasible. Within a recording, a switch at a pause requires another routing decision. A borrowed English term in an Arabic sentence remains an accuracy risk.

**Evidence key** — *Measured* means observed on this Windows host. *Verified* means supported by the linked source or documentation. *Proposed* describes a design awaiting approval. *Open* identifies a test or assumption. *Limit* describes a constraint that the design must respect. All milestones are future work.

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

## 2. Windows GUI decision

**Verified** — [GPUI](https://docs.rs/gpui/latest/gpui/) supports Windows, custom GPU rendering and animation. Its [window options](https://docs.rs/gpui/latest/gpui/struct.WindowOptions.html) include focus and titlebar controls. Reviewed the Windows backend at the revision recorded by the published 0.3.0 crate. The [window implementation](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform_windows/src/window.rs) sets topmost tool styles for popups, hides their border, supports showing without activation and integrates AccessKit. Its [event handler](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform_windows/src/events.rs) handles character input, IME and WM_GETOBJECT, and explicitly returns MA_ACTIVATE for WM_MOUSEACTIVATE. An initially unfocused popup can therefore activate on click. The crate includes Windows manifest resources. Packaging, Narrator behavior and Arabic caret movement were not exercised.

**Proposed** — Use the [windows Rust bindings](https://github.com/microsoft/windows-rs) directly as the native UI layer for both windows. This gives one message pump and control over activation, accessibility and DPI without maintaining a GPUI backend patch. Use native accessible controls, [MSFTEDIT_CLASS](https://learn.microsoft.com/en-us/windows/win32/controls/about-rich-edit-controls) in plain-text mode, Direct2D and DirectWrite for custom visuals. Keep all application behavior in Rust. Treat Windows system components including Rich Edit and SQLite as OS APIs. No custom C/C++ application code. The trade-off is more manual layout, theme and accessibility work. GPUI remains viable for the main window if the native layout prototype fails review.

Main shell — Dashboard shows engine, model health, microphone, language mode, counts, recent text and updates. Editor provides record/stop, cancel, multiline editing, copy, clear, explicit save and UTF-8 export. History, Models, Settings and About share the same navigation and keyboard order. Append completed editor sessions at an explicit paragraph boundary without overwriting concurrent edits. Offer per-paragraph direction override, preserve logical Unicode order and undo. Tray and startup are opt-in. Closing to tray must be visible in settings.

Overlay — Create a separate WS_POPUP tool window with [WS_EX_NOACTIVATE](https://learn.microsoft.com/en-us/windows/win32/winmsg/extended-window-styles), handle WM_MOUSEACTIVATE with MA_NOACTIVATE and use [SWP_NOACTIVATE](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos) when repositioning. Anchor to the target monitor work area, handle display changes and per-monitor DPI v2. Animate real amplitude and elapsed time during capture, show indeterminate processing and only report language once known. Stop animation timers at idle. Show brief sent feedback or a persistent selectable queue. Edit intentionally opens the accessible main editor. Offer equivalent keyboard and main-window queue controls for users who cannot interact with a non-activating overlay.

**Open** — Prototype mixed RTL/LTR selection, punctuation, bidi caret and undo, IME, Narrator, high contrast, reduced motion, multiple monitors and clicks while another process has focus. Verify resource embedding, signing and installation on a clean Windows 11 VM.

## 3. Workspace and execution model

**Proposed** — One Cargo workspace and lockfile. Keep language policy independent of engine bindings and Windows.

| Crate | Responsibility |
|---|---|
| typefast-core | IDs, typed commands and effects, session reducer, engine contracts, language evidence, routing policy, pending queue rules |
| typefast-speech | CPAL capture, conversion, VAD integration, detector and engine adapters, loaded-model ownership |
| typefast-data | SQLite wrapper, migrations, history, pending recovery, settings, catalog, downloader, integrity and installation |
| typefast-windows | HWNDs, UI controls, overlay, message pump, hotkeys, tray, startup, UI Automation, delivery and clipboard |
| typefast-app | Binary, dependency wiring, lifecycle, worker supervision, diagnostics and shutdown |

Adapters depend on core. Only app wires concrete implementations. Keep fixtures, contract tests, Windows harnesses and packaging outside production modules. Restrict unsafe calls to reviewed OS boundaries. No dynamic loading of repository code.

The GUI thread owns windows and consumes immutable view updates. A coordinator serializes commands, owns state and tags every effect with a session ID and generation. Bounded channels connect an audio owner, CPU inference worker, database owner, downloader and separate COM worker. Wake the UI through posted events, coalesce levels, and never drop completion events. Ignore stale generations. Limit v1 to one active recording or recognition job, independently of any number of pending results.

**Proposed transitions**

    Idle → Starting → Recording → Processing → Detecting → Routing
      → Loading if needed → Transcribing → Persisting → Delivering
      → EditorApplied | SentUnconfirmed | Pending → Completed → Idle

    Starting / Recording → DeviceFailure | Cancelled
    Detecting → NoSpeech | Uncertain | Detected
    Routing / Loading → ModelUnavailable | LoadFailed
    Transcribing → InferenceFailed | Cancelled
    Persisting → Saved | StorageFailedWithText
    Delivering → TargetUnavailable | DeliveryFailed | PartialOrUnknown → Pending

Uncertainty, storage errors and delivery failures each have explicit recovery actions. A stop during startup cancels. Ignore repeated stop while processing. Cancel invalidates delivery before stopping work. Pending entries live outside the transient session state. Shutdown unregisters hotkeys, stops capture, cancels downloads, drains safe persistence work and releases models after active borrows end. Never claim instant cancellation inside a blocking backend call.

**Audio lifecycle** — Snapshot the target at shortcut time and start capture without waiting for a slow accessibility provider. A late or ambiguous snapshot disables automatic delivery. Capture selected device format to a preallocated bounded ring. Downmix and resample off the callback thread with continuous filter state. Detect overflow, disconnection and format changes explicitly. Preserve original timing through VAD. Set a visible recording limit based on memory, warn before stopping and finalize available audio on reaching the limit. Mono 16 kHz f32 costs about 3.84 MB per minute before copies. Release streams and buffers on every exit. No raw audio files by default. If retention is later enabled, separate it from history with explicit consent and expiry. Startup cleanup touches only owned, expired staging files. Deletion cannot guarantee physical erasure.

**Open** — Measure callback jitter, peak memory including decoder copies, device switching, suspend/resume, overload, worker cancellation and UI responsiveness. Treat a hung accessibility provider as unavailable. A deadline can reject stale results but cannot forcibly stop a blocked COM call.

## 4. Detection, routing and extensibility

**Verified** — TinyLID exposes speech ranges, prediction scores, top candidates and detect. With VAD attached, detect considers up to the first 30 seconds of speech. Restricting candidates can still produce a winner outside the true language. TinyASR Models::langs gives recognized codes. Session supports live results, Transcription provides completed-recording decoding, and Word includes timing and joining information. Both recognizers require one code. Context phrases exist, with their effect on Arabic still open.

**Proposed contracts** — Register factories by stable engine ID, reject duplicates and advertise engine version, accepted formats, CPU/runtime requirements, sample formats, detection strategy, streaming, language selection, timestamps, vocabulary and acceleration. Intersect these capabilities with verified model metadata at load. Unknown means unavailable. Use object-safe synchronous worker contracts with owned inputs and an event sink. Keep borrowed TinyASR sessions inside the worker. Expose optional detector and streaming interfaces separately. A result carries text, spans, engine, immutable model revision, detected and requested languages, optional score with source and delivery-independent timings.

1. Normalize speech and reject VAD-confirmed silence. Manual mode validates a chosen label and skips automatic LID. Never record a manual choice as a detected language.
2. For TinyASR run unrestricted TinyLID before choosing an installed pack. Retain raw label, score and evidence duration. If estimating a top-two margin, compute both values from one distribution via predict and top. Do not mix restricted and unrestricted scores.
3. Classify insufficient speech, low score or narrow margin as uncertain. Tune per detector on held-out short utterances, noise and dialects. A fixed 0.70 cutoff would have rejected the correctly detected synthetic clip. Leave thresholds provisional until calibrated.
4. Filter installed, verified revisions by language mappings, required features, memory and hardware. Respect explicit engine/model locks. With routing enabled, rank by configured preference, validated language quality, warm residency then stable IDs. A confident but unavailable language triggers an install or override prompt. Never silently substitute English for clearly detected Arabic.
5. For uncertain speech prefer a compatible automatic multilingual decoder when available. Otherwise try the configured fallback if installed and mark it as fallback. Require review before external insertion on uncertainty. If unavailable, offer manual selection or cancel while audio remains in memory. Default to automatic language, English fallback, routing on and mixed mode on.
6. For mixed mode, evaluate sufficiently long speech regions separated by pauses, require sustained evidence to switch, merge adjacent same-language regions and preserve original offsets. Keep short ambiguous words with surrounding speech. Expose segment labels only when supported by evidence. Recompute language each new session. Log only decision codes, model IDs and timing by default.

**Model ownership** — Keep the small detector warm and cache one ASR pack by engine, revision and execution settings. Reuse when possible. An active job leases its revision. Defer unloading, replacement and removal until leases finish. Offer idle eviction and explicit unload. Allow a second warm pack only after profiling memory and switching latency.

**Future Whisper** — Evaluate [Candle's Whisper example](https://github.com/huggingface/candle/tree/main/candle-examples/examples/whisper) behind a separate adapter. Validate tokenizer, feature extraction, model licenses, language tokens and CPU backend on Windows. A backend that can identify language during decoding may own detection and return evidence directly when already selected. Avoid loading a large model solely for LID. Register through the same factory and manifest, then run shared contract tests. No Whisper runtime or capabilities are assumed or required for v1.

**Limit** — Pack coverage does not imply simultaneous multilingual decoding. Test switches at pauses separately from inline technical vocabulary. Keep mixed routing experimental until it improves held-out results over single-language decoding.

## 5. Windows delivery and pending results

**Verified** — [RegisterHotKey](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey) supports MOD_NOREPEAT and can fail on a conflict. [GetGUIThreadInfo](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguithreadinfo) supplies native focus context. [GetFocusedElement](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomation-getfocusedelement) and [CompareElements](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomation-compareelements) support accessibility identity checks. Follow [Microsoft's MTA guidance](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading) and keep UI Automation objects on the worker. [KEYEVENTF_UNICODE](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-keybdinput) targets foreground input. [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) reports accepted events and is subject to integrity restrictions.

**Proposed decision sequence**

1. Register Ctrl+Space and a separate configurable pending shortcut, initially Ctrl+Shift+Space. Report conflicts, including IME conflicts, and keep the old binding if reassignment fails. Provide disable and reset.
2. Capture foreground HWND, process and thread, focused child, focus-change generation and focused UIA identity. Confirm stable foreground around the query. Inspect enabled state, keyboard focus, [password flag](https://learn.microsoft.com/en-us/windows/win32/api/uiautomationclient/nf-uiautomationclient-iuiautomationelement-get_currentispassword), editable control semantics and read-only status. A text pattern, caret or window title alone is insufficient. Do not read existing document content. Never store raw accessibility objects in history.
3. Permit a narrowly tested native Edit or Rich Edit path when accessibility is unavailable and native focus, editable styles and password safeguards are conclusive. Deny protected, read-only, ambiguous, elevated or changed targets. Missing evidence goes to pending. Never force foreground restoration.
4. Immediately before sending, wait for modifier release with a deadline, compare the original element, check focus generation again and reject stale targets. Encode UTF-16 down/up pairs with zero virtual key. Preserve surrogate pairs. Route risky multiline or control-key content to review where Enter could submit. Limit batch size and recheck focus between batches.
5. Full event count means sent, with acceptance by the destination unconfirmed. Keep a recoverable last-result view. Partial delivery means unknown content at the target. Keep the complete text, warn about duplication and never automatically replay. Zero accepted events goes to pending. Separate dispatch status from verified insertion.

**Pending workflow** — Give each result a stable ID and persist it before external delivery. A new recording never replaces a queued item. Show a numbered selector, preview, Copy, Paste, Edit and Dismiss. Paste arms only that ID for a short visible interval. The user focuses a destination, then presses the pending shortcut to confirm. Re-snapshot and revalidate that destination. The shortcut also works directly on the selected result when already focused. Timeout or Escape disarms without deleting. Never type merely because focus moved. Copy leaves the entry intact. Editing creates a draft tied to its ID. Require confirmation to clear all.

Clipboard fallback is explicit. Offer Copy for manual paste into opaque editors, with a warning that Windows clipboard history or sync may retain text. An optional confirmed Ctrl+V path requires a validated target and successful clipboard ownership. Do not overwrite rich clipboard data silently, restore stale content over a user change or claim reliable paste acknowledgment. Keep the entry available on contention or uncertainty.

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

**Measured** — A temporary Rust probe opened the Windows system winsqlite3.dll, reported SQLite 3.53.4 and created an in-memory [FTS5](https://www.sqlite.org/fts5.html) virtual table successfully. This does not establish support on every Windows 11 build.

**Proposed** — Use a small Rust wrapper over system SQLite with prepared parameters, RAII statements, versioned transactional migrations, foreign keys and a single database owner. Probe FTS5 at startup. Fall back to explicit substring search with a visible limitation on unsupported builds. Require FTS5 across the supported release matrix or revisit the provider before release. Keep the database under per-user LocalAppData. Use atomic versioned Serde JSON settings and validate them before application.

| Store | Main fields and behavior |
|---|---|
| sessions | UUID, UTC creation time, recording and processing durations, source, outcome, optional application identifier only with consent |
| transcripts | Session ID, text, edits, engine, immutable model revision, requested and detected labels, optional score and source, fallback reason, delivery state |
| segments | Ordered time ranges, label, score and selected model for mixed speech |
| pending | Independent ID, protected payload, optional history link, creation order, status and last attempt |
| installations | Verified artifacts, active and previous revisions, path, byte counts and check timestamps |

Index timestamp, language and model. Maintain FTS transactionally with edits and deletes. Keep original Unicode and a separate normalized search representation. Test Arabic diacritics and letter forms. Support paged filters, copy, edit, selected deletion, clear and UTF-8 export. Protect pending payloads with user-scoped Windows DPAPI. History with ordinary FTS remains searchable plaintext on disk. Disclose this, offer history disable and expiry, and exclude transcript strings, device audio, target titles and clipboard contents from logs.

**Recovery** — Persist pending independently of optional history. Clearing history must explicitly explain remaining pending items. Offer a separate delete-all action. Record dispatch intent before sending. Recover interrupted attempts as uncertain and never auto-resend after restart. On database failure, retain text in memory, surface the loss-of-durability warning and offer retry, copy or export before exit. Minimize sensitive duplication in journals and backups. No guarantee of secure physical deletion.

## 8. Dependency and distribution review

**Verified scope** — Queried crates.io package metadata for the stable versions below on the review date. These are candidate versions, not a tested lockfile. Only the upstream TinyASR and system SQLite probes ran. Release recency alone does not establish compatibility or security.

| Component | Proposed decision and reason | Remaining validation |
|---|---|---|
| [windows 0.101.0](https://crates.io/crates/windows/0.101.0) | Enable only used APIs for COM, UIA, shell, audio integration, rendering, input and system services | Compile feature set, handle ownership and clean VM tests |
| [gpui 0.3.0](https://crates.io/crates/gpui/0.3.0) | Evaluated, defer due to click activation and editor verification cost | Reconsider for main shell only |
| [cpal 0.18.2](https://docs.rs/cpal/0.18.2/cpal/) | Windows capture candidate with Rust callbacks | WASAPI device matrix, conversion quality and callback deadlines |
| [reqwest 0.13.6](https://docs.rs/reqwest/latest/reqwest/blocking/) | Blocking client on dedicated download workers, never on GUI | Check TLS backend and transitive native code. Consider WinHTTP through windows if needed |
| [Tokio 1.55.1](https://crates.io/crates/tokio/1.55.1) | Defer direct runtime ownership. Standard threads and bounded channels fit synchronous inference | Networking may still bring Tokio transitively |
| [serde 1.0.230](https://crates.io/crates/serde/1.0.230), [serde_json 1.0.157](https://crates.io/crates/serde_json/1.0.157), [tracing 0.1.45](https://crates.io/crates/tracing/0.1.45) | Versioned settings, Hub metadata, allowlisted structured diagnostics | Migration, redaction and log rotation tests |
| [flate2 1.2.0](https://crates.io/crates/flate2/1.2.0), [sha2 0.11.3](https://crates.io/crates/sha2/0.11.3) | Rust gzip backend and streamed integrity checking | Audit enabled features and decompression bounds |
| [rusqlite 0.44.0](https://crates.io/crates/rusqlite/0.44.0) | Evaluated as ergonomic alternative. Prefer system SQLite to avoid shipping a bundled C engine | Reassess if a supported system binding removes manual FFI maintenance |
| [candle-transformers 0.11.1](https://crates.io/crates/candle-transformers/0.11.1) | Future Whisper feasibility candidate only | Verify Windows CPU build, runtime dependencies and accuracy |

**Licensing** — The [inspected source license](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/LICENSE) and Hub model metadata indicate Apache-2.0. Preserve applicable notices, licenses and modification records under [Apache section 4](https://www.apache.org/licenses/LICENSE-2.0). Independently check derived weights, Silero, TinyLID, fonts, icons and every transitive dependency before redistribution. GPL-3.0 permits commerce but distribution of covered combined works can require corresponding source and GPL-compatible terms. Review [GPL sections 5 and 6](https://gcc.gnu.org/onlinedocs/libstdc%2B%2B/manual/appendix_gpl.html) before introducing any covered component. This is a release review requirement, not commercial clearance.

**Proposed distribution** — Target x64 Windows 11 MSVC first. Embed icon, version, DPI and asInvoker manifest. Produce a signed per-user MSI with stable upgrade identity, rollback and startup registration cleanup. Use declarative installer metadata with no script-based runtime. Preserve user history by default on uninstall and offer explicit data removal. Test offline launch, upgrade from a previous schema, interrupted installation and uninstall on clean machines. Signing credentials and minimum supported OS build remain open.

## 9. Milestones and release gates

| Gate | Deliverable after approval | Evidence required to advance |
|---|---|---|
| 1 — Platform risks | MSVC executable, Rich Edit and non-activating overlay prototypes, repeatable ASR harness | No focus change on passive show or queue clicks, accessible navigation, Arabic/English selection and copy, pinned model smoke tests |
| 2 — Foundation | Workspace, reducer, configuration, workers, catalog and database | Deterministic state, registry, history, migration, queue restart and failure tests |
| 3 — Local speech | Capture, conversion, detector, routing, TinyASR, unload and cancellation | Live device tests, repeated Arabic→English→Arabic sessions, silence, short speech, noise, accents, mixed phrases and missing packs |
| 4 — Global dictation | Hotkeys, overlay, UIA, Unicode, pending and clipboard flow | Notepad Arabic and English, focus changes within one browser window, no-input queue, three pending items, password and elevated targets, partial-send recovery |
| 5 — Editor and shell | Dashboard, editor, history, settings, tray and About | RTL/LTR editing, undo, export, concurrent edit safety, privacy controls and keyboard access |
| 6 — Model operations | Downloads, revision checks, activation and recovery | Resume, cancellation, rollback, corrupt artifacts, switching without restart and network-disabled dictation |
| 7 — Release | Packaging, profiling, accessibility, dependency and license audit | Clean Windows installation, upgrade, uninstall, crash recovery and signed release checklist |

Measure cold and warm startup, model loading, LID, decoding, stop-to-result, dispatch latency, peak working set, idle CPU, callback overhead and dropped samples. Report sample counts, CPU, device, model hashes and p50/p95 separately for cold and warm paths. Track language confusion and abstention, wrong-target events, Arabic character error and English word error on held-out data. A wrong-target insertion blocks release. Require a second adapter contract test to exercise model switching without changing the coordinator. Until a second real backend passes, cross-engine behavior remains unverified.

**Approval requested** — Confirm the Win32/Rich Edit UI, the TinyLID-first two-pack baseline, experimental pause-based mixed mode and explicit shortcut confirmation after Paste. Implementation begins only after architecture validation.
