use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::Path,
    time::Instant,
};
use tinyasr::{Event, Files, Models, Session, Transcription, Word, lid};

/// Single word with timestamps relative to the **original** audio file timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimedWord {
    pub start: f32,
    pub end: f32,
    pub language: String,
    pub text: String,
    #[serde(default)]
    pub join: bool,
}

/// Grouping presets for organizing word-level timestamps into subtitle/display segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TranscriptionPreset {
    OneWord,
    TwoWords,
    ThreeWords,
    #[default]
    SmartSentences,
}

impl TranscriptionPreset {
    pub fn all() -> &'static [TranscriptionPreset] {
        &[
            TranscriptionPreset::OneWord,
            TranscriptionPreset::TwoWords,
            TranscriptionPreset::ThreeWords,
            TranscriptionPreset::SmartSentences,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            TranscriptionPreset::OneWord => "One Word",
            TranscriptionPreset::TwoWords => "Two Words",
            TranscriptionPreset::ThreeWords => "Three Words",
            TranscriptionPreset::SmartSentences => "Smart Sentences",
        }
    }

    pub fn short_desc(self) -> &'static str {
        match self {
            TranscriptionPreset::OneWord => "1 word per timestamp",
            TranscriptionPreset::TwoWords => "2 words per timestamp",
            TranscriptionPreset::ThreeWords => "3 words per timestamp",
            TranscriptionPreset::SmartSentences => "Intelligent short sentences",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscriptSegment {
    pub index: usize,
    pub start: f32,
    pub end: f32,
    pub language: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileTranscript {
    pub full_text: String,
    pub language: String,
    pub duration_s: f32,
    #[serde(default)]
    pub source_start_s: f32,
    #[serde(default)]
    pub source_end_s: f32,
    #[serde(default)]
    pub total_duration_s: f32,
    #[serde(default)]
    pub preset: TranscriptionPreset,
    #[serde(default)]
    pub words: Vec<TimedWord>,
    pub segments: Vec<TranscriptSegment>,
}

/// Formats seconds as `HH:MM:SS` (always showing hours when `always_hours` is true,
/// otherwise `MM:SS` for clips under 1 hour).
pub fn format_ts_clock(secs: f32, always_hours: bool) -> String {
    let total_s = secs.max(0.0).round() as u64;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    if always_hours || h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_ts_display(secs: f32) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let h = total_ms / 3_600_000;
    let m = (total_ms % 3_600_000) / 60_000;
    let s = (total_ms % 60_000) / 1000;
    let ms = (total_ms % 1000) / 10;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}.{ms:02}")
    } else {
        format!("{m:02}:{s:02}.{ms:02}")
    }
}

pub fn format_ts_srt(secs: f32) -> String {
    let total_ms = (secs.max(0.0) * 1000.0).round() as u64;
    let h = total_ms / 3_600_000;
    let m = (total_ms % 3_600_000) / 60_000;
    let s = (total_ms % 60_000) / 1000;
    let ms = total_ms % 1000;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

fn join_timed_words(words: &[TimedWord]) -> String {
    let mut out = String::new();
    for w in words {
        if !w.join && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out.trim().to_owned()
}

fn is_sentence_end(s: &str) -> bool {
    let t = s.trim_end();
    t.ends_with('.')
        || t.ends_with('?')
        || t.ends_with('!')
        || t.ends_with('؟')
        || t.ends_with('。')
        || t.ends_with('！')
        || t.ends_with('？')
        || t.ends_with('…')
}

fn is_clause_pause(s: &str) -> bool {
    let t = s.trim_end();
    t.ends_with(',')
        || t.ends_with('،')
        || t.ends_with(';')
        || t.ends_with('؛')
        || t.ends_with(':')
        || t.ends_with('—')
}

/// Groups word-level tokens into segments according to `preset` while preserving
/// exact start/end timestamps relative to the original audio timeline.
pub fn apply_preset(words: &[TimedWord], preset: TranscriptionPreset) -> Vec<TranscriptSegment> {
    if words.is_empty() {
        return Vec::new();
    }

    let build_seg = |idx: usize, slice: &[TimedWord]| -> TranscriptSegment {
        let start = slice.first().map(|w| w.start).unwrap_or(0.0);
        let end = slice.last().map(|w| w.end).unwrap_or(start).max(start);
        let lang = slice
            .first()
            .map(|w| w.language.clone())
            .unwrap_or_default();
        TranscriptSegment {
            index: idx + 1,
            start,
            end,
            language: lang,
            text: join_timed_words(slice),
        }
    };

    // Merge attached punctuation tokens (`join == true`) onto their preceding word so
    // `OneWord` / `TwoWords` / `ThreeWords` never emit orphan "." or "," segments.
    let mut grouped_units: Vec<Vec<TimedWord>> = Vec::new();
    for w in words {
        if w.text.trim().is_empty() {
            continue;
        }
        if w.join && !grouped_units.is_empty() {
            grouped_units.last_mut().unwrap().push(w.clone());
        } else {
            grouped_units.push(vec![w.clone()]);
        }
    }
    if grouped_units.is_empty() {
        return Vec::new();
    }

    let mut segments: Vec<TranscriptSegment> = Vec::new();

    match preset {
        TranscriptionPreset::OneWord
        | TranscriptionPreset::TwoWords
        | TranscriptionPreset::ThreeWords => {
            let chunk_size = match preset {
                TranscriptionPreset::OneWord => 1,
                TranscriptionPreset::TwoWords => 2,
                TranscriptionPreset::ThreeWords => 3,
                _ => unreachable!(),
            };
            for chunk in grouped_units.chunks(chunk_size) {
                let flat: Vec<TimedWord> = chunk.iter().flatten().cloned().collect();
                let seg = build_seg(segments.len(), &flat);
                if !seg.text.is_empty() {
                    segments.push(seg);
                }
            }
        }
        TranscriptionPreset::SmartSentences => {
            const MAX_WORDS: usize = 8;
            const MAX_CHARS: usize = 54;
            const PAUSE_SPLIT_S: f32 = 0.42;
            const HARD_PAUSE_S: f32 = 0.75;

            let mut cur: Vec<TimedWord> = Vec::new();
            let mut cur_units = 0usize;
            let mut cur_chars = 0usize;
            let mut prev_end: Option<f32> = None;
            let mut prev_lang: Option<String> = None;

            for unit in &grouped_units {
                let unit_start = unit.first().map(|w| w.start).unwrap_or(0.0);
                let unit_end = unit.last().map(|w| w.end).unwrap_or(unit_start);
                let unit_lang = unit.first().map(|w| w.language.as_str()).unwrap_or("");
                let unit_text = join_timed_words(unit);
                let unit_len = unit_text.chars().count();

                let gap = prev_end.map(|pe| (unit_start - pe).max(0.0)).unwrap_or(0.0);
                let lang_changed = prev_lang
                    .as_deref()
                    .is_some_and(|pl| !pl.eq_ignore_ascii_case(unit_lang));

                if !cur.is_empty() {
                    let should_break = lang_changed
                        || gap >= HARD_PAUSE_S
                        || (gap >= PAUSE_SPLIT_S && cur_units >= 3)
                        || cur_units >= MAX_WORDS
                        || (cur_chars + unit_len + 1 > MAX_CHARS && cur_units >= 3);
                    if should_break {
                        let seg = build_seg(segments.len(), &cur);
                        if !seg.text.is_empty() {
                            segments.push(seg);
                        }
                        cur.clear();
                        cur_units = 0;
                        cur_chars = 0;
                    }
                }

                cur.extend(unit.iter().cloned());
                cur_units += 1;
                cur_chars += unit_len + 1;
                prev_end = Some(unit_end);
                prev_lang = Some(unit_lang.to_owned());

                let end_break = is_sentence_end(&unit_text)
                    || (is_clause_pause(&unit_text) && (cur_units >= 4 || cur_chars >= 32));
                if end_break {
                    let seg = build_seg(segments.len(), &cur);
                    if !seg.text.is_empty() {
                        segments.push(seg);
                    }
                    cur.clear();
                    cur_units = 0;
                    cur_chars = 0;
                }
            }

            if !cur.is_empty() {
                let seg = build_seg(segments.len(), &cur);
                if !seg.text.is_empty() {
                    segments.push(seg);
                }
            }
        }
    }

    segments
}

/// Computes normalized RMS/peak waveform bars (`0.0..=1.0`) for timeline display.
pub fn compute_waveform_peaks(samples: &[f32], bars: usize) -> Vec<f32> {
    let bars = bars.max(1);
    if samples.is_empty() {
        return vec![0.0; bars];
    }
    let mut peaks = Vec::with_capacity(bars);
    let mut max_val = 0.0f32;
    let total = samples.len();
    for i in 0..bars {
        let start = i * total / bars;
        let end = ((i + 1) * total / bars).max(start + 1).min(total);
        let mut pk = 0.0f32;
        // Stride lightly for very long files so peak extraction stays < 2ms
        let step = ((end - start) / 256).max(1);
        let mut idx = start;
        while idx < end {
            let v = samples[idx].abs();
            if v > pk {
                pk = v;
            }
            idx += step;
        }
        if pk > max_val {
            max_val = pk;
        }
        peaks.push(pk);
    }
    if max_val > 1e-5 {
        for p in &mut peaks {
            *p = (*p / max_val).powf(0.75).clamp(0.04, 1.0);
        }
    } else {
        peaks.fill(0.04);
    }
    peaks
}

impl FileTranscript {
    /// Re-groups segments instantaneously using `preset` while keeping all timestamps
    /// synchronized with the original audio file.
    pub fn regroup(&mut self, preset: TranscriptionPreset) {
        self.preset = preset;
        if !self.words.is_empty() {
            self.segments = apply_preset(&self.words, preset);
        }
    }

    pub fn to_txt(&self, include_timestamps: bool) -> String {
        if !include_timestamps || self.segments.is_empty() {
            return self.full_text.clone();
        }
        let mut out = String::new();
        for seg in &self.segments {
            out.push_str(&format!(
                "[{} -> {}] ({}) {}\n",
                format_ts_display(seg.start),
                format_ts_display(seg.end),
                seg.language.to_uppercase(),
                seg.text
            ));
        }
        out
    }

    pub fn to_srt(&self) -> String {
        let mut out = String::new();
        for (i, seg) in self.segments.iter().enumerate() {
            out.push_str(&format!(
                "{}\n{} --> {}\n{}\n\n",
                i + 1,
                format_ts_srt(seg.start),
                format_ts_srt(seg.end),
                seg.text
            ));
        }
        out
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).map_err(Into::into)
    }
}

/// Removes any leftover `verify-*.wav` temp files from prior runs.
pub fn cleanup_temp_audio(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if s.starts_with("verify-") && s.ends_with(".wav") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub struct LoadedPack {
    pub filename: String,
    pub langs: Vec<String>,
    model: Models,
}

pub struct Engine {
    lid: lid::Model,
    packs: Vec<LoadedPack>,
    has_para: bool,
    pub skipped: Vec<(String, String)>,
}

fn lang_matches(code: &str, requested: &str) -> bool {
    let a = code.trim();
    let b = requested.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let eq_ci = |x: &str, y: &str| {
        x.len() == y.len()
            && x.bytes().zip(y.bytes()).all(|(c1, c2)| {
                c1.eq_ignore_ascii_case(&c2)
                    || (matches!(c1, b'-' | b'_') && matches!(c2, b'-' | b'_'))
            })
    };
    if eq_ci(a, b) {
        return true;
    }
    let base_a = a.split(['-', '_']).next().unwrap_or(a);
    let base_b = b.split(['-', '_']).next().unwrap_or(b);
    eq_ci(base_a, base_b)
}

impl Engine {
    /// Strict Gate 1 loader for the 4 pinned manifest artifacts (`ar` + `en-ru-uk`).
    pub fn load(dir: &Path) -> Result<Self> {
        let files = typefast_artifacts::load(dir, tinyasr::version())?;
        let get = |key: &str| {
            files
                .get(key)
                .map(Vec::as_slice)
                .ok_or_else(|| anyhow!("Missing artifact {key}"))
        };
        let vad = get("silero_vad.onnx.gz")?;
        let mut detector =
            lid::Model::from_bytes(get("tinylid.bin.gz")?).map_err(anyhow::Error::msg)?;
        detector.set_vad(vad).map_err(anyhow::Error::msg)?;
        detector.set_threads(4);

        let load_one = |key: &str, required_lang: &str| -> Result<LoadedPack> {
            let mut m = Models::load(Files {
                asr: get(key)?,
                vad,
            })
            .map_err(anyhow::Error::msg)?;
            let langs: Vec<String> = m.langs().into_iter().map(str::to_owned).collect();
            ensure!(
                langs.iter().any(|l| lang_matches(l, required_lang)),
                "Unexpected language pack {key}"
            );
            m.set_threads(4);
            Ok(LoadedPack {
                filename: key.to_owned(),
                langs,
                model: m,
            })
        };

        Ok(Self {
            lid: detector,
            packs: vec![
                load_one("ar.tzf.gz", "ar")?,
                load_one("en-ru-uk.tzf.gz", "en")?,
            ],
            has_para: false,
            skipped: Vec::new(),
        })
    }

    /// Dynamic loader for desktop app: loads `silero_vad.onnx.gz`, `tinylid.bin.gz`,
    /// optional `tinypar.tpar.gz`, and every valid `*.tzf.gz` pack in `dir`.
    pub fn load_dynamic(dir: &Path, use_para: bool) -> Result<Self> {
        let installed = typefast_artifacts::load_installed(dir, tinyasr::version())?;
        ensure!(
            !installed.packs.is_empty(),
            "No language packs (.tzf.gz) installed in {}. Open Speech Models to download one from HuggingFace.",
            dir.display()
        );
        let vad = installed.vad.as_slice();
        let mut detector =
            lid::Model::from_bytes(&installed.lid).map_err(anyhow::Error::msg)?;
        detector.set_vad(vad).map_err(anyhow::Error::msg)?;
        detector.set_threads(4);

        let para_bytes = if use_para {
            installed.para.as_deref()
        } else {
            None
        };
        let mut has_para = false;
        let mut packs = Vec::new();
        let mut skipped = installed.skipped;

        for (filename, asr_bytes) in installed.packs {
            match Models::load(Files {
                asr: &asr_bytes,
                vad,
            }) {
                Ok(mut m) => {
                    if let Some(p) = para_bytes
                        && m.set_para(Some(p)).is_ok()
                    {
                        has_para = true;
                    }
                    m.set_threads(4);
                    let langs: Vec<String> = m.langs().into_iter().map(str::to_owned).collect();
                    packs.push(LoadedPack {
                        filename,
                        langs,
                        model: m,
                    });
                }
                Err(e) => {
                    skipped.push((filename, e.to_owned()));
                }
            }
        }

        ensure!(
            !packs.is_empty(),
            "None of the installed language packs could be loaded by TinyASR."
        );

        Ok(Self {
            lid: detector,
            packs,
            has_para,
            skipped,
        })
    }

    pub fn loaded_pack_names(&self) -> Vec<String> {
        self.packs.iter().map(|p| p.filename.clone()).collect()
    }

    pub fn has_paragraph_model(&self) -> bool {
        self.has_para
    }

    /// Pre-warms TinyASR's worker thread pools, Silero VAD, TinyLID, and decoder packs
    /// immediately after loading so the very first dictation and double-check respond
    /// instantaneously with zero cold-start delay or dropped onset speech.
    pub fn warmup(&self) {
        let silence = vec![0.0f32; 4_800];
        let _ = self.lid.speech(&silence);
        let candidates = self.candidate_langs();
        let _ = self.lid.detect(&silence, &candidates);
        for pack in &self.packs {
            if let Some(lang) = pack.langs.first() {
                if let Ok(mut s) = Session::new(&pack.model, lang, Default::default()) {
                    let _ = s.push(&silence);
                    let _ = s.finish();
                }
                if let Ok(mut t) = Transcription::new(&pack.model, lang, tinyasr::DEFAULT_BEAM) {
                    t.push(&silence);
                    t.finish();
                    let _ = t.flatten().count();
                }
            }
        }
    }

    /// Returns unique base/available language codes across all loaded packs, sorted cleanly.
    pub fn available_languages(&self) -> Vec<String> {
        let mut out = Vec::new();
        for p in &self.packs {
            for l in &p.langs {
                let base = l.split(['-', '_']).next().unwrap_or(l).to_ascii_lowercase();
                if !out.contains(&base) {
                    out.push(base);
                }
            }
        }
        out.sort();
        out
    }

    /// Finds the best loaded model pack and resolved language code for `lang`.
    fn resolve_pack(&self, lang: &str) -> Result<(&Models, String)> {
        for p in &self.packs {
            if let Some(found) = p.langs.iter().find(|l| l.eq_ignore_ascii_case(lang.trim())) {
                return Ok((&p.model, found.clone()));
            }
        }
        for p in &self.packs {
            if let Some(found) = p.langs.iter().find(|l| lang_matches(l, lang)) {
                return Ok((&p.model, found.clone()));
            }
        }
        Err(anyhow!(
            "Detected language '{lang}', which is not in your installed packs ({}). Download it in Speech Models or pick a manual language.",
            self.available_languages().join(", ")
        ))
    }

    fn candidate_langs(&self) -> Vec<&str> {
        let mut codes: Vec<&str> = Vec::new();
        for p in &self.packs {
            for l in &p.langs {
                codes.push(l.as_str());
            }
        }
        codes
    }

    pub fn recording(&self, manual: Option<&str>) -> Result<Recording<'_>> {
        self.recording_with_limit(manual, 30)
    }

    /// `max_seconds == 0` enables **unlimited** recording duration.
    pub fn recording_with_limit(
        &self,
        manual: Option<&str>,
        max_seconds: u64,
    ) -> Result<Recording<'_>> {
        let max_samples = if max_seconds == 0 {
            None
        } else {
            Some(max_seconds.clamp(5, 3600) as usize * 16_000)
        };
        let available = self.available_languages();
        let effective_manual = match manual {
            Some(l) => Some(l.to_owned()),
            None if available.len() == 1 => Some(available[0].clone()),
            None => None,
        };
        let mut r = Recording {
            engine: self,
            manual: manual.is_some(),
            max_samples,
            audio: Vec::new(),
            live: None,
            active_lang: None,
            words: Vec::new(),
            open: Vec::new(),
            tail: Vec::new(),
            next_check: 9_600,
            partials: 0,
        };
        if let Some(lang) = effective_manual {
            r.start(&lang)?;
        }
        Ok(r)
    }

    /// Transcribes preloaded 16 kHz mono f32 samples immediately (used for WAV import).
    pub fn transcribe_samples(
        &self,
        samples: &[f32],
        manual: Option<&str>,
    ) -> Result<Report> {
        let mut r = self.recording_with_limit(manual, 0)?;
        for chunk in samples.chunks(1600) {
            r.push(chunk)?;
        }
        r.finalize(Instant::now(), true, None, true)
    }

    /// Transcribes a full audio file from start to end using TinyASR's chunked
    /// full-context `Transcription` pass with `SmartSentences` preset.
    pub fn transcribe_file_detailed(
        &self,
        samples: &[f32],
        manual: Option<&str>,
        mixed_language: bool,
        on_progress: impl FnMut(f32, &str),
    ) -> Result<FileTranscript> {
        let total_s = samples.len() as f32 / 16_000.0;
        self.transcribe_range_detailed(
            samples,
            0.0,
            total_s,
            manual,
            mixed_language,
            TranscriptionPreset::SmartSentences,
            on_progress,
        )
    }

    /// Transcribes ONLY the selected range `[start_s, end_s]` of `samples` while keeping
    /// **every word and segment timestamp strictly synchronized with the original audio file**
    /// (i.e. offset by `start_sample / 16_000.0`, never reset to zero).
    #[allow(clippy::too_many_arguments)]
    pub fn transcribe_range_detailed(
        &self,
        samples: &[f32],
        start_s: f32,
        end_s: f32,
        manual: Option<&str>,
        mixed_language: bool,
        preset: TranscriptionPreset,
        mut on_progress: impl FnMut(f32, &str),
    ) -> Result<FileTranscript> {
        ensure!(!samples.is_empty(), "Audio file is empty");
        let total_duration_s = samples.len() as f32 / 16_000.0;
        let start_sample = ((start_s.max(0.0) * 16_000.0).round() as usize).min(samples.len());
        let end_sample = ((end_s.max(0.0) * 16_000.0).round() as usize).min(samples.len());
        ensure!(
            end_sample > start_sample + 1_600,
            "Selected segment is too short (select at least 0.1 seconds)."
        );
        let base_offset_s = start_sample as f32 / 16_000.0;
        let actual_end_s = end_sample as f32 / 16_000.0;
        let range_duration_s = actual_end_s - base_offset_s;
        let range_samples = &samples[start_sample..end_sample];

        let candidates = self.candidate_langs();
        on_progress(
            0.05,
            &format!(
                "Analyzing {} – {}…",
                format_ts_clock(base_offset_s, false),
                format_ts_clock(actual_end_s, false)
            ),
        );

        let use_mixed = manual.is_none()
            && mixed_language
            && self.available_languages().len() >= 2
            && range_samples.len() >= 32_000;

        if use_mixed {
            let raw_segs = split_speech_segments(range_samples);
            if raw_segs.len() >= 2 {
                let mut raw: Vec<((usize, usize), Option<(String, String)>)> =
                    Vec::with_capacity(raw_segs.len());
                let mut distinct_bases: Vec<String> = Vec::new();
                let mut lang_counts: std::collections::HashMap<String, (usize, String)> =
                    std::collections::HashMap::new();

                for (s, e) in raw_segs {
                    let slice = &range_samples[s..e];
                    let mut det = None;
                    if slice.len() >= 8_000
                        && let Some((l, p)) = self.lid.detect(slice, &candidates)
                        && p >= 0.45
                        && let Ok((_, resolved)) = self.resolve_pack(&l)
                    {
                        let base = resolved
                            .split(['-', '_'])
                            .next()
                            .unwrap_or(&resolved)
                            .to_ascii_lowercase();
                        if !distinct_bases.contains(&base) {
                            distinct_bases.push(base.clone());
                        }
                        let entry = lang_counts
                            .entry(base.clone())
                            .or_insert_with(|| (0, resolved.clone()));
                        entry.0 += slice.len();
                        det = Some((resolved, base));
                    }
                    raw.push(((s, e), det));
                }

                if distinct_bases.len() >= 2
                    && let Some(dominant) = lang_counts
                        .into_iter()
                        .max_by_key(|(_, (len, _))| *len)
                        .map(|(b, (_, r))| (r, b))
                {
                    let mut filled: Vec<((usize, usize), String, String)> =
                        Vec::with_capacity(raw.len());
                    for i in 0..raw.len() {
                        let (range, det) = &raw[i];
                        let (r, b) = if let Some(d) = det {
                            d.clone()
                        } else {
                            filled
                                .last()
                                .map(|(_, r, b)| (r.clone(), b.clone()))
                                .or_else(|| raw[i + 1..].iter().find_map(|(_, d)| d.clone()))
                                .unwrap_or_else(|| dominant.clone())
                        };
                        filled.push((*range, r, b));
                    }

                    let mut merged: Vec<(usize, usize, String)> = Vec::new();
                    for ((s, e), resolved, base) in filled {
                        if let Some(last) = merged.last_mut() {
                            let lb = last
                                .2
                                .split(['-', '_'])
                                .next()
                                .unwrap_or(&last.2)
                                .to_ascii_lowercase();
                            if lb == base && s.saturating_sub(last.1) <= 16_000 {
                                last.1 = e;
                                continue;
                            }
                        }
                        merged.push((s, e, resolved));
                    }

                    let total_parts = merged.len().max(1);
                    let mut timed_words: Vec<TimedWord> = Vec::new();
                    for (idx, (s, e, lang_code)) in merged.into_iter().enumerate() {
                        // Absolute offset in the ORIGINAL audio file
                        let seg_abs_offset_s = base_offset_s + (s as f32 / 16_000.0);
                        let frac = 0.1 + 0.88 * (idx as f32 / total_parts as f32);
                        on_progress(
                            frac,
                            &format!(
                                "Transcribing segment {}/{} ({})…",
                                idx + 1,
                                total_parts,
                                lang_code.to_uppercase()
                            ),
                        );
                        let (model, resolved) = self.resolve_pack(&lang_code)?;
                        let mut tr = Transcription::new(model, &resolved, tinyasr::DEFAULT_BEAM)
                            .map_err(anyhow::Error::msg)?;
                        tr.push(&range_samples[s..e]);
                        tr.finish();
                        for piece in tr {
                            for w in piece {
                                let w_start = seg_abs_offset_s + w.start;
                                let w_end = (seg_abs_offset_s + w.end).max(w_start);
                                timed_words.push(TimedWord {
                                    start: w_start,
                                    end: w_end,
                                    language: resolved.clone(),
                                    text: w.text,
                                    join: w.join,
                                });
                            }
                        }
                    }
                    if !timed_words.is_empty() {
                        let segments = apply_preset(&timed_words, preset);
                        let full_text = join_timed_words(&timed_words);
                        distinct_bases.sort();
                        on_progress(1.0, "Done");
                        return Ok(FileTranscript {
                            full_text,
                            language: distinct_bases.join("+"),
                            duration_s: range_duration_s,
                            source_start_s: base_offset_s,
                            source_end_s: actual_end_s,
                            total_duration_s,
                            preset,
                            words: timed_words,
                            segments,
                        });
                    }
                }
            }
        }

        // Single-language full-context chunked pass over ONLY the selected range
        let lang_code = if let Some(m) = manual {
            m.to_owned()
        } else if self.available_languages().len() == 1 {
            self.available_languages()[0].clone()
        } else {
            let lid_slice = &range_samples[..range_samples.len().min(30 * 16_000)];
            self.lid
                .detect(lid_slice, &candidates)
                .map(|(l, _)| l)
                .ok_or_else(|| anyhow!("No speech detected in the selected audio segment."))?
        };
        let (model, resolved) = self.resolve_pack(&lang_code)?;
        on_progress(
            0.15,
            &format!(
                "Transcribing {} – {} ({})…",
                format_ts_clock(base_offset_s, false),
                format_ts_clock(actual_end_s, false),
                resolved.to_uppercase()
            ),
        );
        let mut tr =
            Transcription::new(model, &resolved, tinyasr::DEFAULT_BEAM).map_err(anyhow::Error::msg)?;
        let total = range_samples.len();
        let step = 16_000 * 5;
        let mut pos = 0usize;
        let mut timed_words: Vec<TimedWord> = Vec::new();

        while pos < total {
            let next = (pos + step).min(total);
            tr.push(&range_samples[pos..next]);
            pos = next;
            if pos >= total {
                tr.finish();
            }
            for piece in tr.by_ref() {
                for w in piece {
                    // Add base_offset_s so every word retains its exact original-file timestamp
                    let w_start = base_offset_s + w.start;
                    let w_end = (base_offset_s + w.end).max(w_start);
                    timed_words.push(TimedWord {
                        start: w_start,
                        end: w_end,
                        language: resolved.clone(),
                        text: w.text,
                        join: w.join,
                    });
                }
            }
            let frac = 0.15 + 0.83 * (pos as f32 / total as f32);
            on_progress(
                frac,
                &format!(
                    "Transcribing {} / {}…",
                    format_ts_clock(base_offset_s + pos as f32 / 16_000.0, false),
                    format_ts_clock(actual_end_s, false)
                ),
            );
        }

        ensure!(
            !timed_words.is_empty(),
            "No words were recognized in the selected audio segment."
        );
        let segments = apply_preset(&timed_words, preset);
        let full_text = join_timed_words(&timed_words);
        on_progress(1.0, "Done");
        Ok(FileTranscript {
            full_text,
            language: resolved,
            duration_s: range_duration_s,
            source_start_s: base_offset_s,
            source_end_s: actual_end_s,
            total_duration_s,
            preset,
            words: timed_words,
            segments,
        })
    }
}

pub struct Recording<'a> {
    engine: &'a Engine,
    manual: bool,
    max_samples: Option<usize>,
    audio: Vec<f32>,
    live: Option<Session<'a>>,
    active_lang: Option<String>,
    words: Vec<Word>,
    open: Vec<Word>,
    tail: Vec<Word>,
    next_check: usize,
    partials: usize,
}

pub struct Report {
    pub streamed: String,
    pub batch: String,
    pub lang: String,
    pub early: Option<String>,
    pub score: Option<f32>,
    pub release_ms: f64,
    pub batch_ms: f64,
    pub partials: usize,
    pub seconds: f32,
    pub peak: f32,
    pub verified: bool,
}

impl Report {
    /// Returns the best final text (batch/verified when present and not truncated relative to
    /// the live streamed transcript; otherwise streamed).
    pub fn best_text(&self) -> &str {
        let batch = self.batch.trim();
        let streamed = self.streamed.trim();
        if batch.is_empty() {
            return streamed;
        }
        if !streamed.is_empty() {
            let s_words = streamed.split_whitespace().count();
            let b_words = batch.split_whitespace().count();
            let s_chars = streamed.chars().count();
            let b_chars = batch.chars().count();
            // Guard against any truncated batch/double-check pass losing part of a long recording.
            if (s_words >= 5 && b_words * 100 < s_words * 55)
                || (s_chars >= 25 && b_chars * 100 < s_chars * 55)
            {
                return streamed;
            }
        }
        batch
    }
}

fn text<'a>(words: impl IntoIterator<Item = &'a Word>) -> String {
    let mut result = String::new();
    for w in words {
        if !w.join && !result.is_empty() {
            result.push(' ');
        }
        result.push_str(&w.text);
    }
    result
}

impl<'a> Recording<'a> {
    fn start(&mut self, lang: &str) -> Result<()> {
        let (model, resolved) = self.engine.resolve_pack(lang)?;
        self.live = Some(
            Session::new(model, &resolved, Default::default()).map_err(anyhow::Error::msg)?,
        );
        self.active_lang = Some(resolved);
        Ok(())
    }

    fn accept(&mut self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Commit(words) => {
                    self.words.extend(words);
                    self.open.clear();
                    self.tail.clear();
                }
                Event::Replace(words) => {
                    self.words = words;
                    self.open.clear();
                    self.tail.clear();
                }
                Event::Partial { open, tail } => {
                    self.open = open;
                    self.tail = tail;
                    self.partials += 1;
                }
                Event::Eou { .. } => (),
            }
        }
    }

    pub fn push(&mut self, samples: &[f32]) -> Result<()> {
        if let Some(limit) = self.max_samples {
            ensure!(
                self.audio.len() + samples.len() <= limit,
                "Recording exceeds {} seconds",
                limit / 16_000
            );
        }
        self.audio.extend_from_slice(samples);
        let events = if let Some(live) = &mut self.live {
            live.push(samples)
        } else {
            if self.audio.len() < self.next_check {
                return Ok(());
            }
            self.next_check = self.audio.len() + 4_000;
            let speech = self
                .engine
                .lid
                .speech(&self.audio)
                .ok_or_else(|| anyhow!("VAD unavailable"))?;
            let min_prob = if speech.len() >= 24_000 {
                0.0
            } else if speech.len() >= 16_000 {
                0.65
            } else if speech.len() >= 9_600 {
                0.85
            } else {
                return Ok(());
            };
            let candidates = self.engine.candidate_langs();
            let Some((lang, prob)) = self.engine.lid.detect(&self.audio, &candidates) else {
                return Ok(());
            };
            if prob < min_prob {
                return Ok(());
            }
            if self.engine.resolve_pack(&lang).is_err() {
                return Ok(());
            }
            self.start(&lang)?;
            self.live.as_mut().unwrap().push(&self.audio)
        };
        self.accept(events);
        Ok(())
    }

    pub fn language(&self) -> Option<&str> {
        self.active_lang.as_deref()
    }

    pub fn partial_text(&self) -> String {
        text(
            self.words
                .iter()
                .chain(self.open.iter())
                .chain(self.tail.iter()),
        )
    }

    pub fn finish(self, release: Instant) -> Result<Report> {
        self.finalize(release, true, None, false)
    }

    /// Attempts adaptive mixed-language decoding (e.g. Arabic + English in the same recording)
    /// by splitting at natural low-energy pauses and running TinyLID per segment.
    /// Every speech segment is preserved (short or low-confidence segments inherit the nearest
    /// detected language) so nothing from start to end is ever dropped.
    /// Returns `Some((combined_text, language_tag))` when 2+ distinct languages are confidently detected.
    fn try_mixed_decode(&self, audio: &[f32]) -> Option<(String, String)> {
        if self.engine.available_languages().len() < 2 || audio.len() < 32_000 {
            return None;
        }
        let segments = split_speech_segments(audio);
        if segments.len() < 2 {
            return None;
        }
        let candidates = self.engine.candidate_langs();
        let mut raw: Vec<((usize, usize), Option<(String, String)>)> =
            Vec::with_capacity(segments.len());
        let mut distinct_bases: Vec<String> = Vec::new();
        let mut lang_counts: std::collections::HashMap<String, (usize, String)> =
            std::collections::HashMap::new();

        for (start, end) in segments {
            let slice = &audio[start..end];
            let mut detected = None;
            if slice.len() >= 9_600
                && let Some((lang, prob)) = self.engine.lid.detect(slice, &candidates)
                && prob >= 0.48
                && let Ok((_, resolved)) = self.engine.resolve_pack(&lang)
            {
                let base = resolved
                    .split(['-', '_'])
                    .next()
                    .unwrap_or(&resolved)
                    .to_ascii_lowercase();
                if !distinct_bases.contains(&base) {
                    distinct_bases.push(base.clone());
                }
                let entry = lang_counts
                    .entry(base.clone())
                    .or_insert_with(|| (0, resolved.clone()));
                entry.0 += slice.len();
                detected = Some((resolved, base));
            }
            raw.push(((start, end), detected));
        }

        if distinct_bases.len() < 2 {
            return None;
        }

        let dominant = lang_counts
            .into_iter()
            .max_by_key(|(_, (len, _))| *len)
            .map(|(base, (_, resolved))| (resolved, base))?;

        // Fill any short/uncertain segment with the nearest detected language so zero audio is dropped.
        let mut resolved_segs: Vec<((usize, usize), String, String)> =
            Vec::with_capacity(raw.len());
        for i in 0..raw.len() {
            let (range, det) = &raw[i];
            let (resolved, base) = if let Some(d) = det {
                d.clone()
            } else {
                resolved_segs
                    .last()
                    .map(|(_, r, b)| (r.clone(), b.clone()))
                    .or_else(|| raw[i + 1..].iter().find_map(|(_, d)| d.clone()))
                    .unwrap_or_else(|| dominant.clone())
            };
            resolved_segs.push((*range, resolved, base));
        }

        // Merge consecutive segments with the same language for better acoustic context
        let mut merged: Vec<(usize, usize, String)> = Vec::new();
        for ((start, end), resolved, base) in resolved_segs {
            if let Some(last) = merged.last_mut() {
                let last_base = last
                    .2
                    .split(['-', '_'])
                    .next()
                    .unwrap_or(&last.2)
                    .to_ascii_lowercase();
                if last_base == base && start.saturating_sub(last.1) <= 16_000 {
                    last.1 = end;
                    continue;
                }
            }
            merged.push((start, end, resolved));
        }

        let mut parts = Vec::new();
        for (start, end, lang_code) in merged {
            let (model, resolved) = self.engine.resolve_pack(&lang_code).ok()?;
            let mut batch = Transcription::new(model, &resolved, tinyasr::DEFAULT_BEAM).ok()?;
            batch.push(&audio[start..end]);
            batch.finish();
            let bw = batch.flatten().collect::<Vec<_>>();
            let t = text(bw.iter());
            if !t.trim().is_empty() {
                parts.push(t.trim().to_owned());
            }
        }
        if parts.is_empty() {
            return None;
        }
        distinct_bases.sort();
        Some((parts.join(" "), distinct_bases.join("+")))
    }

    pub(crate) fn finalize(
        mut self,
        release: Instant,
        compare: bool,
        verify_tmp_dir: Option<&Path>,
        mixed_language: bool,
    ) -> Result<Report> {
        let early = self.active_lang.clone();
        if let Some(s) = &mut self.live {
            let events = s.finish();
            self.accept(events);
        }
        let mut streamed = text(self.words.iter());

        // Double-check directly in memory without slow disk write+reload round-trips on long audio.
        let verified = verify_tmp_dir.is_some() && !self.audio.is_empty();
        let audio_owned: Vec<f32> = std::mem::take(&mut self.audio);
        let audio_ref = audio_owned.as_slice();
        let has_streamed = !streamed.trim().is_empty();

        let (lang, score) = if self.manual {
            let has_energy = has_streamed || audio_ref.iter().any(|s| s.abs() > 0.012);
            ensure!(
                has_energy
                    || self
                        .engine
                        .lid
                        .speech(audio_ref)
                        .is_some_and(|x| !x.is_empty()),
                "No speech detected. Check your microphone."
            );
            (early.clone().unwrap(), None)
        } else if self.engine.available_languages().len() == 1 {
            let has_energy = has_streamed || audio_ref.iter().any(|s| s.abs() > 0.012);
            ensure!(
                has_energy
                    || self
                        .engine
                        .lid
                        .speech(audio_ref)
                        .is_some_and(|x| !x.is_empty()),
                "No speech detected. Check your microphone."
            );
            (
                early
                    .clone()
                    .unwrap_or_else(|| self.engine.available_languages()[0].clone()),
                Some(1.0),
            )
        } else {
            let candidates = self.engine.candidate_langs();
            match self.engine.lid.detect(audio_ref, &candidates) {
                Some((lang, p)) => (lang, Some(p)),
                None => {
                    if let Some(prev_lang) = early.clone() {
                        (prev_lang, None)
                    } else if has_streamed {
                        (self.engine.available_languages()[0].clone(), None)
                    } else {
                        return Err(anyhow!(
                            "No speech detected. Try speaking nearer to the microphone."
                        ));
                    }
                }
            }
        };

        let (model, resolved_lang) = self.engine.resolve_pack(&lang)?;
        if self.live.is_none() {
            self.start(&resolved_lang)?;
            let s = self.live.as_mut().unwrap();
            let mut events = s.push(audio_ref);
            events.extend(s.finish());
            self.accept(events);
            streamed = text(self.words.iter());
        }
        let release_ms = release.elapsed().as_secs_f64() * 1000.;
        let start = Instant::now();

        // Adaptive mixed-language Auto mode (e.g. Arabic + English in one recording)
        let mixed_result = if !self.manual && mixed_language {
            self.try_mixed_decode(audio_ref)
        } else {
            None
        };

        let (batch, final_lang) = if let Some((mixed_text, mixed_tag)) = mixed_result {
            (mixed_text, mixed_tag)
        } else {
            let lang_changed = early
                .as_deref()
                .is_some_and(|l| !lang_matches(l, &resolved_lang));
            let b = if compare || verified || lang_changed || streamed.trim().is_empty() {
                let mut decoded = String::new();
                // For very long recordings (> 90s), chunk at natural pauses (~30s windows)
                // so double-check stays fast, smooth, and bounded in memory.
                const CHUNK_THRESHOLD: usize = 90 * 16_000;
                const CHUNK_TARGET: usize = 30 * 16_000;
                if audio_ref.len() > CHUNK_THRESHOLD {
                    let mut parts = Vec::new();
                    let mut pos = 0usize;
                    while pos < audio_ref.len() {
                        let remaining = audio_ref.len() - pos;
                        let end = if remaining <= CHUNK_TARGET + 16_000 {
                            audio_ref.len()
                        } else {
                            let ideal = (pos + CHUNK_TARGET).min(audio_ref.len());
                            let search_lo = ideal.saturating_sub(5 * 16_000).max(pos + 16_000);
                            let search_hi = (ideal + 5 * 16_000).min(audio_ref.len());
                            find_quiet_split(audio_ref, search_lo, search_hi).unwrap_or(ideal)
                        };
                        if let Ok(mut batch) =
                            Transcription::new(model, &resolved_lang, tinyasr::DEFAULT_BEAM)
                        {
                            batch.push(&audio_ref[pos..end]);
                            batch.finish();
                            let bw = batch.flatten().collect::<Vec<_>>();
                            let t = text(bw.iter());
                            if !t.trim().is_empty() {
                                parts.push(t.trim().to_owned());
                            }
                        }
                        pos = end;
                    }
                    decoded = parts.join(" ");
                } else if let Ok(mut batch) =
                    Transcription::new(model, &resolved_lang, tinyasr::DEFAULT_BEAM)
                {
                    batch.push(audio_ref);
                    batch.finish();
                    let bw = batch.flatten().collect::<Vec<_>>();
                    decoded = text(bw.iter());
                }
                decoded
            } else {
                String::new()
            };
            (b, resolved_lang)
        };
        let batch_ms = start.elapsed().as_secs_f64() * 1000.;
        Ok(Report {
            streamed,
            batch,
            lang: final_lang,
            early,
            score,
            release_ms,
            batch_ms,
            partials: self.partials,
            seconds: audio_ref.len() as f32 / 16000.,
            peak: audio_ref.iter().fold(0f32, |p, x| p.max(x.abs())),
            verified,
        })
    }
}

/// Splits 16 kHz mono audio into speech segments at natural low-energy pauses (>= 0.28s).
/// Adds small padding around each segment so word starts/ends are never clipped.
fn split_speech_segments(audio: &[f32]) -> Vec<(usize, usize)> {
    const WIN: usize = 320; // 20 ms
    const MIN_PAUSE_WINS: usize = 14; // 280 ms pause
    const MIN_SEG_SAMPLES: usize = 9_600; // 0.6 s
    const PAD: usize = 2_400; // 150 ms padding

    if audio.len() < MIN_SEG_SAMPLES * 2 {
        return vec![(0, audio.len())];
    }

    let mut energies = Vec::with_capacity(audio.len() / WIN);
    let mut max_rms = 0.0f32;
    for chunk in audio.chunks_exact(WIN) {
        let sum_sq: f32 = chunk.iter().map(|s| s * s).sum();
        let rms = (sum_sq / WIN as f32).sqrt();
        if rms > max_rms {
            max_rms = rms;
        }
        energies.push(rms);
    }
    if max_rms < 0.005 {
        return vec![(0, audio.len())];
    }

    let thresh = (max_rms * 0.09).clamp(0.004, 0.035);
    let mut raw: Vec<(usize, usize)> = Vec::new();
    let mut in_speech = false;
    let mut seg_start = 0usize;
    let mut quiet_run = 0usize;

    for (i, &rms) in energies.iter().enumerate() {
        if rms >= thresh {
            if !in_speech {
                in_speech = true;
                seg_start = i * WIN;
            }
            quiet_run = 0;
        } else if in_speech {
            quiet_run += 1;
            if quiet_run >= MIN_PAUSE_WINS {
                let seg_end = (i - quiet_run + 1) * WIN;
                if seg_end > seg_start {
                    raw.push((seg_start, seg_end));
                }
                in_speech = false;
                quiet_run = 0;
            }
        }
    }
    if in_speech {
        raw.push((seg_start, audio.len()));
    }

    // Merge tiny fragments with their neighbors so TinyLID always gets enough context
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (s, e) in raw {
        let ps = s.saturating_sub(PAD);
        let pe = (e + PAD).min(audio.len());
        if let Some(last) = out.last_mut()
            && (pe - ps < MIN_SEG_SAMPLES || last.1 >= ps)
        {
            last.1 = pe;
        } else {
            out.push((ps, pe));
        }
    }
    if out.is_empty() {
        out.push((0, audio.len()));
    }
    out
}

/// Finds the quietest 20 ms window inside `[lo, hi)` so long double-check chunks split cleanly
/// between words rather than mid-syllable.
fn find_quiet_split(audio: &[f32], lo: usize, hi: usize) -> Option<usize> {
    const WIN: usize = 320;
    let hi = hi.min(audio.len());
    if hi <= lo + WIN {
        return None;
    }
    let mut best_pos = lo;
    let mut best_energy = f32::MAX;
    let mut idx = lo;
    while idx + WIN <= hi {
        let energy: f32 = audio[idx..idx + WIN].iter().map(|s| s * s).sum();
        if energy < best_energy {
            best_energy = energy;
            best_pos = idx + WIN / 2;
        }
        idx += WIN;
    }
    Some(best_pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_audio_on_pause() {
        let mut audio = vec![0.0f32; 16_000 * 3];
        // Speech burst 1: 0.2s..1.2s
        for (i, s) in audio[3_200..19_200].iter_mut().enumerate() {
            *s = (i as f32 * 0.1).sin() * 0.5;
        }
        // Silence: 1.2s..1.8s (600ms)
        // Speech burst 2: 1.8s..2.8s
        for (i, s) in audio[28_800..44_800].iter_mut().enumerate() {
            *s = (i as f32 * 0.15).sin() * 0.5;
        }
        let segs = split_speech_segments(&audio);
        assert_eq!(segs.len(), 2);
        assert!(segs[0].1 < segs[1].0 + 4_800);
    }

    #[test]
    fn best_text_keeps_streamed_when_batch_is_truncated() {
        let report = Report {
            streamed: "this is a long spoken sentence with many words that must all be kept".into(),
            batch: "this is a".into(),
            lang: "en".into(),
            early: Some("en".into()),
            score: Some(0.95),
            release_ms: 10.0,
            batch_ms: 20.0,
            partials: 12,
            seconds: 15.0,
            peak: 0.7,
            verified: true,
        };
        assert_eq!(report.best_text(), report.streamed);
    }

    #[test]
    fn best_text_prefers_complete_batch() {
        let report = Report {
            streamed: "hello world this is a test of the system".into(),
            batch: "Hello world, this is a test of the system.".into(),
            lang: "en".into(),
            early: Some("en".into()),
            score: Some(0.95),
            release_ms: 10.0,
            batch_ms: 20.0,
            partials: 5,
            seconds: 4.0,
            peak: 0.7,
            verified: true,
        };
        assert_eq!(report.best_text(), report.batch);
    }

    #[test]
    fn find_quiet_split_selects_silence() {
        let mut audio = vec![0.4f32; 16_000 * 2];
        // Insert silence around 1.0s
        audio[15_000..17_000].fill(0.0);
        let split = find_quiet_split(&audio, 8_000, 24_000).unwrap();
        assert!((15_000..=17_000).contains(&split));
    }

    #[test]
    fn presets_preserve_original_timestamps() {
        let mk = |t: &str, s: f32, e: f32, join: bool| TimedWord {
            start: s,
            end: e,
            language: "en".into(),
            text: t.into(),
            join,
        };
        let words = vec![
            mk("Hello", 45.0, 45.4, false),
            mk("world", 45.45, 45.9, false),
            mk(".", 45.9, 45.95, true),
            mk("This", 46.5, 46.8, false),
            mk("is", 46.85, 47.0, false),
            mk("TypeFast", 47.05, 47.6, false),
        ];

        let one = apply_preset(&words, TranscriptionPreset::OneWord);
        assert_eq!(one.len(), 5);
        assert!((one[0].start - 45.0).abs() < 1e-4);
        assert_eq!(one[1].text, "world.");
        assert!((one[4].end - 47.6).abs() < 1e-4);

        let two = apply_preset(&words, TranscriptionPreset::TwoWords);
        assert_eq!(two.len(), 3);
        assert_eq!(two[0].text, "Hello world.");
        assert!((two[0].start - 45.0).abs() < 1e-4);
        assert!((two[0].end - 45.95).abs() < 1e-4);

        let three = apply_preset(&words, TranscriptionPreset::ThreeWords);
        assert_eq!(three.len(), 2);
        assert_eq!(three[1].text, "is TypeFast");

        let smart = apply_preset(&words, TranscriptionPreset::SmartSentences);
        assert_eq!(smart.len(), 2);
        assert_eq!(smart[0].text, "Hello world.");
        assert_eq!(smart[1].text, "This is TypeFast");
        assert!((smart[1].start - 46.5).abs() < 1e-4);
    }

    #[test]
    fn waveform_peaks_and_clock_formatting() {
        let mut s = vec![0.0f32; 16_000];
        s[4_000..8_000].fill(0.8);
        let peaks = compute_waveform_peaks(&s, 16);
        assert_eq!(peaks.len(), 16);
        assert!(peaks.iter().all(|&p| (0.0..=1.0).contains(&p)));
        assert_eq!(format_ts_clock(45.0, true), "00:00:45");
        assert_eq!(format_ts_clock(155.0, false), "02:35");
        assert_eq!(format_ts_clock(3665.0, false), "01:01:05");
    }
}
