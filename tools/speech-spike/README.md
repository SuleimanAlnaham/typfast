# Gate 1 • Speech spike

Build in release mode from the workspace root. Use a local folder with the four
compressed Hub artifacts from the [manifest](../../models/tinyasr.json).
The gate checks full hashes before loading both packs, TinyLID and VAD.
The prior research directory is temporary and may be removed by Windows.

```powershell
cargo build --release --locked --offline -p typefast-speech-spike
$models = Join-Path $env:TEMP 'tf-research-c2e03f26'
$exe = '.\target\release\typefast-speech-spike.exe'
& $exe $models guided
```

In guided mode, press Enter and wait for LISTENING before reading each
prompt. Press Enter again to stop. Type q then Enter to quit. The limit is
30 seconds per turn. Use the Windows default microphone. Check desktop
microphone access and the selected input if capture fails. The prompts are
shown here too for consoles with limited Arabic support.

1. صباح الخير، أريد أن أرسل التقرير إلى فريق العمل قبل الاجتماع غدا.
2. Please send the updated project report to the team before the meeting tomorrow morning.

Guided mode writes a gate1-TIMESTAMP-PID.metrics file next to the executable.
Recognition text is shown only on an interactive terminal. Do not use
terminal session recording for private speech. No audio files, transcript
files, network calls, system hotkeys or external insertion are used.

## Other runs

```powershell
& $exe $models mic
& $exe $models mic ar
& $exe $models mic en
& $exe $models guided ar
& $exe $models guided en
& $exe $models wav .\sample.wav en .\reference.txt 3
```

The last command replays a PCM16 WAV in real time three times. Use a short
UTF-8 reference file, or a FLEURS transcript list keyed by the WAV stem.
The expected language selects scoring only. Audio is downmixed and converted
to 16 kHz. The microphone converter keeps filter overlap across blocks.
The worker stops on callback queue overflow or stream failure.

## How to read the measurements

Both recognizers use four threads. Auto mode waits for 1.5 s of VAD-selected
speech, then tries unrestricted TinyLID, replays the buffered prefix and
continues feeding Session. A short utterance may defer the entire decode
until stop. Final LID runs on the complete clip. A disagreement flags review
and the batch pass uses the final language. Unsupported final languages
return an error rather than forcing English. The 0.60 review threshold is
provisional. Manual mode still checks silence but skips detection.

Release measures elapsed time from stop input or the scheduled WAV end
through final streamed string assembly including final LID. Batch decode is
a subsequent independent Transcription pass using that final language,
excluding LID. Results are printed together after comparison. Neither number
measures external insertion. Partial counts count events, not words.

Arabic CER uses non-space characters. English WER uses whitespace tokens.
Scoring lowercases, drops Arabic vowel marks and tatweel, joins apostrophes
and treats other punctuation as separators. Edit distance is divided by
reference length. A prompt score assumes the speaker read it verbatim.

## Public smoke test

[Google FLEURS](https://huggingface.co/datasets/google/fleurs) (CC BY 4.0),
[FluidInference conversion](https://huggingface.co/datasets/FluidInference/fleurs-full/tree/1cca811bb8ea4d370345f108f00518167040282c).
Three paced runs per clip on Windows 11 x64 MSVC, i9-13900HX, Rust 1.101.0.
These clips were previously used in research. This is not a held-out accuracy
study. System load was uncontrolled.

| Clip | Early / final | Live and batch errors | Median release | Median batch decode |
|---|---|---|---:|---:|
| ar_eg_0000 | ar / ar | 0/84 characters | 1090.8 ms | 684.7 ms |
| en_us_0000 | en / en | 1/19 words | 208.4 ms | 553.3 ms |

All six runs produced partial events before completion. A separate integration
test passed automatic Arabic → English → Arabic recognition in one process
and rejected two seconds of silence in automatic and manual modes.
To repeat it, put ar_eg_0000.wav and en_us_0000.wav next to the gzip files.

```powershell
$env:TYPEFAST_FIXTURES = $models
cargo test --release --offline --locked -p typefast-speech-spike -- --include-ignored
```

More speakers,
short clips, noisy speech and repeated warm trials are needed before setting
performance thresholds or choosing streaming over batch.
