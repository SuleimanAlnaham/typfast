#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod data;
mod icons;
mod text_input;

use backend::{Backend, BackendCmd, BackendEvent};
use data::{
    Database, DeliveryMode, HistoryItem, PILL_THEMES, PendingItem, PillDisplayMode, Settings,
    ShortcutSetting, ThemeMode, format_bytes, format_relative_time, pill_theme_by_id,
};
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementId, Entity, FontWeight, MouseButton, PathBuilder,
    Pixels, Render, ScrollHandle, SharedString, Window, WindowBounds, WindowOptions, canvas, div,
    point, prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;
use std::{cell::Cell, cell::RefCell, collections::HashMap, rc::Rc, time::Duration};
use text_input::TextInput;
use typefast_speech::{
    engine::{FileTranscript, TranscriptionPreset, format_ts_clock, format_ts_display},
    hub::{self, ArtifactKind, DownloadProgress, HubCatalog, HubFile},
    translate::{
        self, TranslateCatalogEntry, TranslateDownloadProgress, TranslateSelectionMode,
    },
};

#[derive(Clone, Copy)]
enum WaveformDrag {
    Start,
    End,
    Move {
        anchor_s: f32,
        orig_start_s: f32,
        orig_end_s: f32,
    },
    Scrub,
    Volume,
}

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    accent: u32,
    app_bg: u32,
    sidebar_bg: u32,
    sidebar_border: u32,
    card_bg: u32,
    card_border: u32,
    surface_alt: u32,
    surface_border: u32,
    text_primary: u32,
    text_secondary: u32,
    text_muted: u32,
    accent_bg: u32,
    accent_border: u32,
    accent_text: u32,
    ok_bg: u32,
    ok_border: u32,
    ok_text: u32,
    warn_bg: u32,
    warn_border: u32,
    warn_text: u32,
    err_bg: u32,
    err_border: u32,
    err_text: u32,
    track_bg: u32,
}

fn mix_rgb(base: u32, tint: u32, t: f32) -> u32 {
    let br = ((base >> 16) & 0xff) as f32;
    let bg = ((base >> 8) & 0xff) as f32;
    let bb = (base & 0xff) as f32;
    let tr = ((tint >> 16) & 0xff) as f32;
    let tg = ((tint >> 8) & 0xff) as f32;
    let tb = (tint & 0xff) as f32;
    let r = (br + (tr - br) * t).round().clamp(0.0, 255.0) as u32;
    let g = (bg + (tg - bg) * t).round().clamp(0.0, 255.0) as u32;
    let b = (bb + (tb - bb) * t).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

impl Palette {
    fn new(dark: bool, accent: u32) -> Self {
        if dark {
            Self {
                dark: true,
                accent,
                app_bg: 0x101116,
                sidebar_bg: 0x14151c,
                sidebar_border: 0x222430,
                card_bg: 0x181a23,
                card_border: 0x262938,
                surface_alt: 0x1f222e,
                surface_border: 0x2d3142,
                text_primary: 0xf0f2f8,
                text_secondary: 0xb3b9cc,
                text_muted: 0x878fa6,
                accent_bg: mix_rgb(0x181a23, accent, 0.20),
                accent_border: mix_rgb(0x181a23, accent, 0.55),
                accent_text: mix_rgb(accent, 0xffffff, 0.58),
                ok_bg: 0x13261d,
                ok_border: 0x1f4b34,
                ok_text: 0x6ee7a8,
                warn_bg: 0x2a2112,
                warn_border: 0x5b441b,
                warn_text: 0xfcd34d,
                err_bg: 0x2a161a,
                err_border: 0x5d252e,
                err_text: 0xfca5a5,
                track_bg: 0x282b3b,
            }
        } else {
            Self {
                dark: false,
                accent,
                app_bg: 0xf7f8fb,
                sidebar_bg: 0xffffff,
                sidebar_border: 0xe8eaf0,
                card_bg: 0xffffff,
                card_border: 0xe6e8ef,
                surface_alt: 0xf8f9fc,
                surface_border: 0xedf0f6,
                text_primary: 0x252438,
                text_secondary: 0x555e70,
                text_muted: 0x7b8291,
                accent_bg: mix_rgb(0xffffff, accent, 0.12),
                accent_border: mix_rgb(0xffffff, accent, 0.34),
                accent_text: mix_rgb(accent, 0x000000, 0.22),
                ok_bg: 0xeaf7ef,
                ok_border: 0xc6ead5,
                ok_text: 0x1e7e46,
                warn_bg: 0xfffbeb,
                warn_border: 0xfde68a,
                warn_text: 0x92400e,
                err_bg: 0xfef2f2,
                err_border: 0xfecaca,
                err_text: 0xb91c1c,
                track_bg: 0xe4e7ef,
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Dashboard,
    Editor,
    Files,
    History,
    Models,
    TranslateModels,
    Shortcuts,
    Appearance,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureTarget {
    Trigger,
    Pending,
    Translate,
}

#[derive(Clone, PartialEq, Eq)]
enum EngineStatus {
    Loading,
    Ready {
        packs: Vec<String>,
        languages: Vec<String>,
        has_para: bool,
        load_ms: u64,
    },
    Missing(String),
}

struct Toast {
    message: String,
    is_error: bool,
}

struct TypeFast {
    page: Page,
    settings: Settings,
    db: Option<Database>,
    backend: Backend,

    // Runtime state
    engine_status: EngineStatus,
    engine_warnings: Vec<String>,
    devices: Vec<String>,
    hotkey_active: bool,
    hotkey_error: Option<String>,
    recording: bool,
    finalizing: bool,
    verifying: bool,
    capturing_shortcut: Option<CaptureTarget>,
    rec_elapsed: f32,
    rec_level: f32,
    rec_lang: Option<String>,
    rec_partial: String,
    last_detected: Option<(String, Option<f32>)>,
    last_delivery: Option<String>,

    // History & Pending
    history_items: Vec<HistoryItem>,
    history_count: i64,
    history_lang_filter: String,
    history_search: Entity<TextInput>,
    confirm_clear_history: bool,
    pending_items: Vec<PendingItem>,

    // Editor
    editor_input: Entity<TextInput>,

    // HuggingFace Models
    catalog: HubCatalog,
    catalog_fetching: bool,
    catalog_error: Option<String>,
    catalog_fetched_once: bool,
    repo_input: Entity<TextInput>,
    models_dir_input: Entity<TextInput>,
    model_search_input: Entity<TextInput>,
    download_progress: Option<DownloadProgress>,
    download_error: Option<String>,

    // Independent Translate Models state
    translate_catalog: Vec<TranslateCatalogEntry>,
    translate_fetching: Option<String>,
    translate_progress: Option<TranslateDownloadProgress>,
    translate_error: Option<String>,
    translate_status: Option<(String, String, String, bool, String)>,
    translate_missing: Option<String>,
    last_translation: Option<(String, String, String, String)>,
    expanded_translate_models: std::collections::HashSet<String>,
    translate_lang_search: Entity<TextInput>,

    // Toast
    toast: Option<Toast>,
    toast_ticks: u32,

    // Audio File Transcription & Interactive Waveform Timeline
    file_loading_audio: bool,
    file_busy: bool,
    file_progress: f32,
    file_status: String,
    file_name: Option<String>,
    file_duration_s: f32,
    file_peaks: Vec<f32>,
    file_sel_start_s: f32,
    file_sel_end_s: f32,
    file_playhead_s: f32,
    file_playing: bool,
    file_volume: f32,
    file_preset: TranscriptionPreset,
    file_transcript: Option<FileTranscript>,
    file_error: Option<String>,
    file_search_input: Entity<TextInput>,
    file_search_active_match: usize,
    file_translate_menu_open: bool,
    file_seg_inputs: Vec<(usize, Entity<TextInput>)>,
    file_seg_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    main_scroll: ScrollHandle,
    main_scroll_bounds: Rc<Cell<Bounds<Pixels>>>,
    file_search_bar_bounds: Rc<Cell<Bounds<Pixels>>>,
    waveform_drag: Option<WaveformDrag>,
    waveform_bounds: Rc<Cell<Bounds<Pixels>>>,
    scrubber_bounds: Rc<Cell<Bounds<Pixels>>>,
    volume_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl TypeFast {
    fn new(cx: &mut Context<Self>) -> Self {
        let settings = data::load_settings();
        let models_dir = data::effective_models_dir(&settings);
        let db = Database::open(&data::db_path()).ok();
        let (history_items, history_count, pending_items) = match &db {
            Some(d) => (
                d.list_history("", None, 100).unwrap_or_default(),
                d.count_history(),
                d.list_pending().unwrap_or_default(),
            ),
            None => (Vec::new(), 0, Vec::new()),
        };

        let backend = backend::spawn(settings.clone());
        let catalog = hub::pinned_catalog(&models_dir);
        let translate_dir = data::effective_translate_models_dir(&settings);
        let translate_catalog = translate::default_catalog(&translate_dir);
        backend.send(BackendCmd::TranslateReloadEngine {
            models_dir: translate_dir,
            mode: settings.translate_selection_mode,
            manual_id: settings.translate_manual_model.clone(),
        });

        let editor_input = cx.new(|cx| {
            TextInput::new(
                "Your transcription will appear here. Click to type or edit directly…",
                true,
                cx,
            )
        });

        let history_search = cx.new(|cx| TextInput::new("Search history…", false, cx));
        let repo_input = cx.new(|cx| {
            let mut input = TextInput::new("owner/model (e.g. TelegramMessenger/TinyASR)", false, cx);
            input.set_text(settings.hf_repo.clone(), cx);
            input
        });
        let models_dir_input = cx.new(|cx| {
            let mut input = TextInput::new(
                format!("Default: {}", data::default_models_dir().display()),
                false,
                cx,
            );
            input.set_text(settings.models_dir.clone(), cx);
            input
        });
        let model_search_input =
            cx.new(|cx| TextInput::new("Filter language packs (e.g. arabic, fr, ja, en)…", false, cx));
        let file_search_input =
            cx.new(|cx| TextInput::new("Find words in transcript…", false, cx));
        let translate_lang_search =
            cx.new(|cx| TextInput::new("Search language (e.g. Arabic, Spanish, fr)…", false, cx));
        let w_trlang = cx.entity().downgrade();
        translate_lang_search.update(cx, |input, _| {
            input.on_change = Some(Box::new(move |_val, _win, cx| {
                let _ = w_trlang.update(cx, |_this, cx| {
                    cx.notify();
                });
            }));
        });

        // Wire live transcript search callback
        let w_fsearch = cx.entity().downgrade();
        file_search_input.update(cx, |input, _| {
            let w_chg = w_fsearch.clone();
            input.on_change = Some(Box::new(move |_val, _win, cx| {
                let _ = w_chg.update(cx, |this, cx| {
                    this.file_search_active_match = 0;
                    cx.notify();
                });
            }));
            input.on_submit = Some(Box::new(move |val, _win, cx| {
                let query = val.to_owned();
                let _ = w_fsearch.update(cx, |this, cx| {
                    this.jump_file_search_match_with_query(&query, 1, cx);
                });
            }));
        });

        // Wire live search input callback (pass query string directly to avoid re-entrant read panic)
        let view_weak = cx.entity().downgrade();
        history_search.update(cx, |input, _| {
            let w = view_weak.clone();
            input.on_change = Some(Box::new(move |val, _win, cx| {
                let query = val.to_owned();
                let _ = w.update(cx, |this, cx| {
                    this.reload_history_with_query(&query);
                    cx.notify();
                });
            }));
        });

        let w_repo = cx.entity().downgrade();
        repo_input.update(cx, |input, _| {
            input.on_submit = Some(Box::new(move |val, _win, cx| {
                let repo = val.to_owned();
                let _ = w_repo.update(cx, |this, cx| {
                    this.fetch_catalog_for(repo, cx);
                });
            }));
        });

        let w_filter = cx.entity().downgrade();
        model_search_input.update(cx, |input, _| {
            input.on_change = Some(Box::new(move |_val, _win, cx| {
                let _ = w_filter.update(cx, |_, cx| {
                    cx.notify();
                });
            }));
        });

        let w_dir = cx.entity().downgrade();
        models_dir_input.update(cx, |input, _| {
            input.on_submit = Some(Box::new(move |_val, _win, cx| {
                let _ = w_dir.update(cx, |this, cx| {
                    this.apply_models_dir(cx);
                });
            }));
        });

        // Start lightweight background event pump
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let ok = this.update(cx, |app, cx| {
                    app.poll_backend(cx);
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        let dark = settings.theme_mode == ThemeMode::Dark;
        let accent = settings.accent_rgb;
        editor_input.update(cx, |i, _| i.set_appearance(dark, accent));
        history_search.update(cx, |i, _| i.set_appearance(dark, accent));
        repo_input.update(cx, |i, _| i.set_appearance(dark, accent));
        models_dir_input.update(cx, |i, _| i.set_appearance(dark, accent));
        model_search_input.update(cx, |i, _| i.set_appearance(dark, accent));
        file_search_input.update(cx, |i, _| i.set_appearance(dark, accent));
        translate_lang_search.update(cx, |i, _| i.set_appearance(dark, accent));

        Self {
            page: Page::Dashboard,
            settings,
            db,
            backend,
            engine_status: EngineStatus::Loading,
            engine_warnings: Vec::new(),
            devices: Vec::new(),
            hotkey_active: false,
            hotkey_error: None,
            recording: false,
            finalizing: false,
            verifying: false,
            capturing_shortcut: None,
            rec_elapsed: 0.0,
            rec_level: 0.0,
            rec_lang: None,
            rec_partial: String::new(),
            last_detected: None,
            last_delivery: None,
            history_items,
            history_count,
            history_lang_filter: "all".into(),
            history_search,
            confirm_clear_history: false,
            pending_items,
            editor_input,
            catalog,
            catalog_fetching: false,
            catalog_error: None,
            catalog_fetched_once: false,
            repo_input,
            models_dir_input,
            model_search_input,
            download_progress: None,
            download_error: None,
            translate_catalog,
            translate_fetching: None,
            translate_progress: None,
            translate_error: None,
            translate_status: None,
            translate_missing: None,
            last_translation: None,
            expanded_translate_models: std::collections::HashSet::new(),
            translate_lang_search,
            toast: None,
            toast_ticks: 0,
            file_loading_audio: false,
            file_busy: false,
            file_progress: 0.0,
            file_status: String::new(),
            file_name: None,
            file_duration_s: 0.0,
            file_peaks: Vec::new(),
            file_sel_start_s: 0.0,
            file_sel_end_s: 0.0,
            file_playhead_s: 0.0,
            file_playing: false,
            file_volume: 0.9,
            file_preset: TranscriptionPreset::SmartSentences,
            file_transcript: None,
            file_error: None,
            file_search_input,
            file_search_active_match: 0,
            file_translate_menu_open: false,
            file_seg_inputs: Vec::new(),
            file_seg_bounds: Rc::new(RefCell::new(HashMap::new())),
            main_scroll: ScrollHandle::new(),
            main_scroll_bounds: Rc::new(Cell::new(Bounds::default())),
            file_search_bar_bounds: Rc::new(Cell::new(Bounds::default())),
            waveform_drag: None,
            waveform_bounds: Rc::new(Cell::new(Bounds::default())),
            scrubber_bounds: Rc::new(Cell::new(Bounds::default())),
            volume_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
        });
        self.toast_ticks = if is_error { 140 } else { 85 };
        cx.notify();
    }

    fn is_dark(&self) -> bool {
        self.settings.theme_mode == ThemeMode::Dark
    }

    fn apply_input_appearance(&mut self, cx: &mut Context<Self>) {
        let dark = self.is_dark();
        let accent = self.settings.accent_rgb;
        self.editor_input
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        self.history_search
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        self.repo_input
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        self.models_dir_input
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        self.model_search_input
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        self.file_search_input
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        self.translate_lang_search
            .update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        for (_, seg_input) in &self.file_seg_inputs {
            seg_input.update(cx, |i, cx| {
                i.set_appearance(dark, accent);
                cx.notify();
            });
        }
    }

    fn save_and_sync_settings(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = data::save_settings(&self.settings) {
            self.show_toast(format!("Failed to save settings: {e}"), true, cx);
        }
        self.apply_input_appearance(cx);
        self.backend
            .send(BackendCmd::UpdateSettings(self.settings.clone()));
        cx.notify();
    }

    fn reload_history(&mut self, cx: &App) {
        let q = self.history_search.read(cx).text().to_owned();
        self.reload_history_with_query(&q);
    }

    fn reload_history_with_query(&mut self, q: &str) {
        let Some(db) = &self.db else { return };
        let lang = if self.history_lang_filter == "all" {
            None
        } else {
            Some(self.history_lang_filter.as_str())
        };
        self.history_items = db.list_history(q, lang, 120).unwrap_or_default();
        self.history_count = db.count_history();
    }

    fn reload_pending(&mut self) {
        if let Some(db) = &self.db {
            self.pending_items = db.list_pending().unwrap_or_default();
        }
    }

    fn installed_languages(&self) -> Vec<String> {
        match &self.engine_status {
            EngineStatus::Ready { languages, .. } => languages.clone(),
            _ => Vec::new(),
        }
    }

    fn fetch_catalog_for(&mut self, repo: String, cx: &mut Context<Self>) {
        let repo = repo.trim().to_owned();
        if repo.is_empty() {
            self.show_toast("Enter a HuggingFace repository (e.g. TelegramMessenger/TinyASR)", true, cx);
            return;
        }
        self.settings.hf_repo = repo.clone();
        self.save_and_sync_settings(cx);
        self.catalog_error = None;
        self.catalog_fetched_once = true;
        self.backend.send(BackendCmd::FetchCatalog {
            repo,
            models_dir: data::effective_models_dir(&self.settings),
        });
        cx.notify();
    }

    fn apply_models_dir(&mut self, cx: &mut Context<Self>) {
        let new_dir = self.models_dir_input.read(cx).text().trim().to_owned();
        self.settings.models_dir = new_dir;
        self.save_and_sync_settings(cx);
        let dir = data::effective_models_dir(&self.settings);
        hub::refresh_installed_flags(&mut self.catalog, &dir);
        self.backend.send(BackendCmd::ReloadEngine {
            models_dir: dir,
            use_para: self.settings.use_paragraph_model,
        });
        self.show_toast("Reloading speech engine from updated models folder…", false, cx);
    }

    fn download_core_pack(&mut self, cx: &mut Context<Self>) {
        if self.download_progress.is_some() {
            return;
        }
        let models_dir = data::effective_models_dir(&self.settings);
        let core_names = [
            "tinylid.bin.gz",
            "silero_vad.onnx.gz",
            "tinypar.tpar.gz",
            "ar.tzf.gz",
            "en-ru-uk.tzf.gz",
        ];
        let to_download: Vec<HubFile> = self
            .catalog
            .files
            .iter()
            .filter(|f| core_names.contains(&f.filename.as_str()) && !f.is_installed())
            .cloned()
            .collect();
        if to_download.is_empty() {
            self.show_toast("Core pack (AR + EN + VAD + LID) is already installed.", false, cx);
            return;
        }
        self.download_error = None;
        self.page = Page::Models;
        self.backend.send(BackendCmd::DownloadFiles {
            repo: self.catalog.repo.clone(),
            revision: self.catalog.revision.clone(),
            files: to_download,
            models_dir,
        });
        cx.notify();
    }

    fn download_single_pack(&mut self, file: HubFile, cx: &mut Context<Self>) {
        if self.download_progress.is_some() {
            self.show_toast("Wait for the active download to finish or cancel it first.", true, cx);
            return;
        }
        let models_dir = data::effective_models_dir(&self.settings);
        let mut batch = Vec::new();
        // Automatically ensure required core runtime files are included if missing
        for req in ["tinylid.bin.gz", "silero_vad.onnx.gz"] {
            if file.filename != req
                && let Some(core) = self
                    .catalog
                    .files
                    .iter()
                    .find(|f| f.filename == req && !f.is_installed())
            {
                batch.push(core.clone());
            }
        }
        batch.push(file);
        self.download_error = None;
        self.backend.send(BackendCmd::DownloadFiles {
            repo: self.catalog.repo.clone(),
            revision: self.catalog.revision.clone(),
            files: batch,
            models_dir,
        });
        cx.notify();
    }

    fn toggle_record(&mut self, cx: &mut Context<Self>) {
        if self.recording {
            self.backend.send(BackendCmd::StopRecording);
            self.finalizing = true;
            cx.notify();
        } else {
            self.backend
                .send(BackendCmd::StartRecording { from_hotkey: false });
        }
    }

    fn poll_backend(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        if self.toast_ticks > 0 {
            self.toast_ticks -= 1;
            if self.toast_ticks == 0 {
                self.toast = None;
                dirty = true;
            }
        }
        let events = self.backend.event_rx.drain();
        for ev in events {
            dirty = true;
            match ev {
                BackendEvent::DevicesUpdated(d) => {
                    self.devices = d;
                }
                BackendEvent::EngineLoading => {
                    self.engine_status = EngineStatus::Loading;
                    self.engine_warnings.clear();
                }
                BackendEvent::EngineReady {
                    packs,
                    languages,
                    has_para,
                    skipped,
                    load_ms,
                } => {
                    self.engine_warnings = skipped
                        .into_iter()
                        .map(|(f, e)| format!("Skipped {f}: {e}"))
                        .collect();
                    self.engine_status = EngineStatus::Ready {
                        packs,
                        languages,
                        has_para,
                        load_ms,
                    };
                    let dir = data::effective_models_dir(&self.settings);
                    hub::refresh_installed_flags(&mut self.catalog, &dir);
                }
                BackendEvent::EngineMissing { message } => {
                    self.engine_status = EngineStatus::Missing(message);
                    let dir = data::effective_models_dir(&self.settings);
                    hub::refresh_installed_flags(&mut self.catalog, &dir);
                }
                BackendEvent::RecordingStarted => {
                    self.recording = true;
                    self.finalizing = false;
                    self.verifying = false;
                    self.rec_elapsed = 0.0;
                    self.rec_level = 0.0;
                    self.rec_lang = None;
                    self.rec_partial.clear();
                }
                BackendEvent::RecordingTick {
                    elapsed_secs,
                    level,
                    language,
                    partial,
                    finalizing,
                    verifying,
                } => {
                    self.rec_elapsed = elapsed_secs;
                    self.rec_level = level;
                    self.rec_lang = language;
                    self.rec_partial = partial;
                    self.finalizing = finalizing;
                    self.verifying = verifying;
                }
                BackendEvent::TranscriptReady {
                    text,
                    language,
                    score,
                    duration_s,
                    source,
                    from_hotkey,
                    delivered,
                    queued_pending,
                    verified,
                } => {
                    self.recording = false;
                    self.finalizing = false;
                    self.verifying = false;
                    self.rec_level = 0.0;
                    self.rec_partial.clear();
                    self.last_detected = Some((language.clone(), score));
                    self.last_delivery = Some(delivered.clone());

                    if !from_hotkey || !queued_pending {
                        self.editor_input.update(cx, |input, cx| {
                            input.append_text(&text, cx);
                        });
                    }

                    if self.settings.save_history
                        && let Some(db) = &self.db
                    {
                        let _ = db.add_history(&language, duration_s, &source, &text, &delivered);
                        self.reload_history(cx);
                    }
                    let ver_tag = if verified { " · verified" } else { "" };
                    if queued_pending
                        && let Some(db) = &self.db
                    {
                        let _ = db.add_pending(&language, &text);
                        self.reload_pending();
                        self.show_toast(
                            format!(
                                "Saved to pending queue ({language}{ver_tag}). Focus target & press {} to paste.",
                                self.settings.pending_shortcut.display_name()
                            ),
                            false,
                            cx,
                        );
                    } else if delivered == "inserted" {
                        self.show_toast(
                            format!("Inserted ({language}, {duration_s:.1}s{ver_tag})"),
                            false,
                            cx,
                        );
                    } else {
                        self.show_toast(
                            format!("Transcribed ({language}, {duration_s:.1}s{ver_tag})"),
                            false,
                            cx,
                        );
                    }
                    // Optional real-time translation on the independent translation engine
                    if self.settings.translate_enabled && !text.trim().is_empty() {
                        self.backend.send(BackendCmd::TranslateText {
                            text,
                            target_lang: self.settings.translate_target_lang.clone(),
                        });
                    }
                }
                BackendEvent::RecordingStopped { reason } => {
                    self.recording = false;
                    self.finalizing = false;
                    self.verifying = false;
                    self.rec_level = 0.0;
                    self.rec_partial.clear();
                    if let Some(r) = reason {
                        let is_err = !r.to_lowercase().contains("cancelled");
                        self.show_toast(r, is_err, cx);
                    }
                }
                BackendEvent::CatalogFetching => {
                    self.catalog_fetching = true;
                    self.catalog_error = None;
                }
                BackendEvent::CatalogLoaded(cat) => {
                    self.catalog_fetching = false;
                    self.catalog_error = None;
                    let count = cat.files.len();
                    self.catalog = cat;
                    self.show_toast(
                        format!("Loaded {count} files from HuggingFace ({})", self.catalog.repo),
                        false,
                        cx,
                    );
                }
                BackendEvent::CatalogError(err) => {
                    self.catalog_fetching = false;
                    self.catalog_error = Some(err.clone());
                    self.show_toast(format!("HuggingFace fetch failed: {err}"), true, cx);
                }
                BackendEvent::DownloadProgress(p) => {
                    self.download_progress = Some(p);
                    self.download_error = None;
                }
                BackendEvent::DownloadFinished { installed } => {
                    self.download_progress = None;
                    self.download_error = None;
                    let dir = data::effective_models_dir(&self.settings);
                    hub::refresh_installed_flags(&mut self.catalog, &dir);
                    self.show_toast(
                        format!(
                            "Installed {} file(s) from HuggingFace. Loading engine…",
                            installed.len()
                        ),
                        false,
                        cx,
                    );
                }
                BackendEvent::DownloadError(err) => {
                    self.download_progress = None;
                    self.download_error = Some(err.clone());
                    self.show_toast(err, true, cx);
                }
                BackendEvent::ModelDeleted(name) => {
                    let dir = data::effective_models_dir(&self.settings);
                    hub::refresh_installed_flags(&mut self.catalog, &dir);
                    self.show_toast(format!("Removed {name}"), false, cx);
                }
                BackendEvent::TranslateCatalogFetching { model_id } => {
                    self.translate_fetching = Some(model_id);
                    self.translate_error = None;
                }
                BackendEvent::TranslateCatalogLoaded(entry) => {
                    self.translate_fetching = None;
                    self.translate_error = None;
                    let name = entry.name.clone();
                    let id = entry.id.clone();
                    let count = entry.files.len();
                    if let Some(slot) = self.translate_catalog.iter_mut().find(|e| e.id == entry.id) {
                        *slot = entry;
                    } else {
                        self.translate_catalog.push(entry);
                    }
                    self.expanded_translate_models.insert(id);
                    self.show_toast(format!("Loaded {count} files from HuggingFace for {name}"), false, cx);
                }
                BackendEvent::TranslateCatalogError { model_id: _, error } => {
                    self.translate_fetching = None;
                    self.translate_error = Some(error.clone());
                    self.show_toast(error, true, cx);
                }
                BackendEvent::TranslateDownloadProgress(prog) => {
                    self.translate_progress = Some(prog);
                }
                BackendEvent::TranslateDownloadFinished { model_id, installed } => {
                    self.translate_progress = None;
                    let tdir = data::effective_translate_models_dir(&self.settings);
                    translate::refresh_installed_flags(&mut self.translate_catalog, &tdir);
                    self.show_toast(
                        format!("Downloaded {} file(s) for {model_id}", installed.len()),
                        false,
                        cx,
                    );
                }
                BackendEvent::TranslateDownloadError { model_id: _, error } => {
                    self.translate_progress = None;
                    self.translate_error = Some(error.clone());
                    self.show_toast(error, true, cx);
                }
                BackendEvent::TranslateModelDeleted(model_id) => {
                    let tdir = data::effective_translate_models_dir(&self.settings);
                    translate::refresh_installed_flags(&mut self.translate_catalog, &tdir);
                    self.show_toast(format!("Removed {model_id}"), false, cx);
                }
                BackendEvent::TranslateEngineReady {
                    model_id,
                    model_name,
                    format,
                    runtime_ready,
                    note,
                } => {
                    self.translate_status =
                        Some((model_id, model_name, format, runtime_ready, note));
                    self.translate_missing = None;
                }
                BackendEvent::TranslateEngineMissing { message } => {
                    self.translate_status = None;
                    self.translate_missing = Some(message);
                }
                BackendEvent::TranslationReady {
                    original,
                    translated,
                    target_lang,
                    model_name,
                } => {
                    self.last_translation = Some((original, translated.clone(), target_lang.clone(), model_name));
                    self.show_toast(format!("Translated → {target_lang}"), false, cx);
                }
                BackendEvent::TranslationError { error } => {
                    self.show_toast(format!("Translation: {error}"), true, cx);
                }
                BackendEvent::HotkeyStatus { active, error } => {
                    self.hotkey_active = active;
                    self.hotkey_error = error;
                }
                BackendEvent::CapturedTrigger(shortcut) => {
                    self.capturing_shortcut = None;
                    let name = shortcut.display_name();
                    let mode = shortcut.mode_label();
                    self.settings.trigger_shortcut = shortcut;
                    self.save_and_sync_settings(cx);
                    self.show_toast(format!("Dictation shortcut set to {name} ({mode})"), false, cx);
                }
                BackendEvent::CapturedPending(shortcut) => {
                    self.capturing_shortcut = None;
                    let name = shortcut.display_name();
                    self.settings.pending_shortcut = shortcut;
                    self.save_and_sync_settings(cx);
                    self.show_toast(format!("Paste pending shortcut set to {name}"), false, cx);
                }
                BackendEvent::CapturedTranslate(shortcut) => {
                    self.capturing_shortcut = None;
                    let name = shortcut.display_name();
                    self.settings.translate_shortcut = shortcut;
                    self.save_and_sync_settings(cx);
                    self.show_toast(format!("Transcribe + Translate shortcut set to {name}"), false, cx);
                }
                BackendEvent::Toast { message, is_error } => {
                    self.show_toast(message, is_error, cx);
                }
                BackendEvent::PendingPasteRequested => {
                    if let Some(first) = self.pending_items.first().cloned() {
                        self.backend.send(BackendCmd::DeliverText {
                            text: first.text.clone(),
                        });
                        if let Some(db) = &self.db {
                            let _ = db.delete_pending(first.id);
                            self.reload_pending();
                        }
                    } else {
                        let editor_txt = self.editor_input.read(cx).text().trim().to_owned();
                        if !editor_txt.is_empty() {
                            self.backend.send(BackendCmd::DeliverText { text: editor_txt });
                        }
                    }
                }
                BackendEvent::TrayOpenRequested => {
                    typefast_windows::tray::show_main_window();
                }
                BackendEvent::TrayQuitRequested => {
                    cx.quit();
                }
                BackendEvent::FileTranscribeStarted { filename } => {
                    self.file_busy = true;
                    self.file_progress = 0.02;
                    self.file_status = format!("Decoding {filename}…");
                    self.file_name = Some(filename);
                    self.file_error = None;
                    self.page = Page::Files;
                }
                BackendEvent::FileTranscribeProgress { fraction, status } => {
                    self.file_progress = fraction.clamp(0.0, 1.0);
                    self.file_status = status;
                }
                BackendEvent::FileTranscribeDone {
                    filename,
                    transcript,
                } => {
                    self.file_busy = false;
                    self.file_progress = 1.0;
                    self.file_status = "Completed".into();
                    self.file_name = Some(filename.clone());
                    self.file_error = None;
                    if self.settings.save_history
                        && let Some(db) = &self.db
                    {
                        let _ = db.add_history(
                            &transcript.language,
                            transcript.duration_s,
                            "file",
                            &transcript.full_text,
                            "transcribed",
                        );
                        self.reload_history(cx);
                    }
                    let count = transcript.segments.len();
                    let dur = transcript.duration_s;
                    self.file_transcript = Some(transcript);
                    self.rebuild_file_seg_inputs(cx);
                    self.file_search_active_match = 0;
                    self.page = Page::Files;
                    self.show_toast(
                        format!("Transcribed {filename} ({count} segments, {dur:.1}s)"),
                        false,
                        cx,
                    );
                }
                BackendEvent::FileTranscribeError(err) => {
                    self.file_loading_audio = false;
                    self.file_busy = false;
                    self.file_error = Some(err);
                    self.page = Page::Files;
                }
                BackendEvent::AudioFileLoading { filename } => {
                    self.file_loading_audio = true;
                    self.file_busy = false;
                    self.file_playing = false;
                    self.file_name = Some(filename.clone());
                    self.file_status = format!("Decoding waveform for {filename}…");
                    self.file_error = None;
                    self.file_transcript = None;
                    self.file_seg_inputs.clear();
                    self.file_seg_bounds.borrow_mut().clear();
                    self.file_search_active_match = 0;
                    self.page = Page::Files;
                }
                BackendEvent::AudioFileLoaded {
                    filename,
                    duration_s,
                    peaks,
                } => {
                    self.file_loading_audio = false;
                    self.file_name = Some(filename.clone());
                    self.file_duration_s = duration_s.max(0.1);
                    self.file_peaks = peaks;
                    self.file_sel_start_s = 0.0;
                    self.file_sel_end_s = duration_s.max(0.1);
                    self.file_playhead_s = 0.0;
                    self.file_playing = false;
                    self.file_error = None;
                    self.file_status.clear();
                    self.page = Page::Files;
                    self.show_toast(
                        format!(
                            "Loaded {filename} ({}) — select a segment & choose a preset",
                            format_ts_clock(duration_s, false)
                        ),
                        false,
                        cx,
                    );
                }
                BackendEvent::AudioPlaybackTick {
                    playing,
                    position_s,
                } => {
                    self.file_playing = playing;
                    self.file_playhead_s = position_s.clamp(0.0, self.file_duration_s.max(0.0));
                }
            }
        }
        if dirty {
            cx.notify();
        }
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.capturing_shortcut.is_some() {
            self.capturing_shortcut = None;
            self.backend.send(BackendCmd::CancelCapture);
        }
        self.page = page;
        self.confirm_clear_history = false;
        if page == Page::Models && !self.catalog_fetched_once && !self.catalog_fetching {
            let repo = self.repo_input.read(cx).text().to_owned();
            if !repo.trim().is_empty() {
                self.fetch_catalog_for(repo, cx);
            }
        }
        if page == Page::History {
            self.reload_history(cx);
        }
        cx.notify();
    }

    // ── Reusable UI helpers ──────────────────────────────────────────────────

    fn nav_icon(&self, page: Page, color: u32) -> impl IntoElement {
        const ICON_SIZE: f32 = 18.0;
        const STROKE_W: f32 = 1.5;
        let icon = match page {
            Page::Dashboard => Some(icons::dashboard()),
            Page::Models => Some(icons::models()),
            Page::Shortcuts => Some(icons::shortcut()),
            Page::Appearance => Some(icons::appearance()),
            Page::Settings => Some(icons::setting()),
            _ => None,
        };
        if let Some(icon) = icon {
            return div()
                .w(px(ICON_SIZE))
                .h(px(ICON_SIZE))
                .flex_shrink_0()
                .child(icons::icon_element(icon, color))
                .into_any_element();
        }
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let x = bounds.origin.x;
                let y = bounds.origin.y;
                let w = bounds.size.width;
                let h = bounds.size.height;
                let cx = x + w * 0.5;
                let cy = y + h * 0.5;
                let mut paint_stroke = |p: PathBuilder| {
                    if let Ok(built) = p.build() {
                        window.paint_path(built, rgb(color));
                    }
                };
                match page {
                    Page::Editor => {
                        let mut doc = PathBuilder::stroke(px(STROKE_W));
                        doc.move_to(point(x + px(2.5), y + px(1.5)));
                        doc.line_to(point(x + w - px(2.5), y + px(1.5)));
                        doc.line_to(point(x + w - px(2.5), y + h - px(1.5)));
                        doc.line_to(point(x + px(2.5), y + h - px(1.5)));
                        doc.close();
                        paint_stroke(doc);
                        for (row, end_pad) in [(5.5, 5.5), (9.0, 5.5), (12.5, 8.0)] {
                            let mut ln = PathBuilder::stroke(px(STROKE_W));
                            ln.move_to(point(x + px(5.5), y + px(row)));
                            ln.line_to(point(x + w - px(end_pad), y + px(row)));
                            paint_stroke(ln);
                        }
                    }
                    Page::Files => {
                        let heights = [4.5, 9.5, 14.5, 9.5, 4.5];
                        let spacing = px(3.4);
                        let start_x = cx - spacing * 2.0;
                        for (i, bh) in heights.iter().enumerate() {
                            let bx = start_x + spacing * i as f32;
                            let half = px(*bh * 0.5);
                            let mut bar = PathBuilder::stroke(px(STROKE_W));
                            bar.move_to(point(bx, cy - half));
                            bar.line_to(point(bx, cy + half));
                            paint_stroke(bar);
                        }
                    }
                    Page::History => {
                        let r = px(7.5);
                        let steps = 24;
                        let mut ring = PathBuilder::stroke(px(STROKE_W));
                        for i in 0..=steps {
                            let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                            let pt = point(cx + r * ang.cos(), cy + r * ang.sin());
                            if i == 0 {
                                ring.move_to(pt);
                            } else {
                                ring.line_to(pt);
                            }
                        }
                        paint_stroke(ring);
                        let mut hands = PathBuilder::stroke(px(STROKE_W));
                        hands.move_to(point(cx, cy - px(4.0)));
                        hands.line_to(point(cx, cy));
                        hands.line_to(point(cx + px(3.2), cy + px(1.8)));
                        paint_stroke(hands);
                    }
                    Page::TranslateModels => {
                        // Clean globe / bidirectional language icon matching unified 1.5px stroke
                        let r = px(7.2);
                        let steps = 24;
                        let mut ring = PathBuilder::stroke(px(STROKE_W));
                        for i in 0..=steps {
                            let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                            let pt = point(cx + r * ang.cos(), cy + r * ang.sin());
                            if i == 0 {
                                ring.move_to(pt);
                            } else {
                                ring.line_to(pt);
                            }
                        }
                        paint_stroke(ring);
                        let mut eq = PathBuilder::stroke(px(STROKE_W));
                        eq.move_to(point(cx - r, cy));
                        eq.line_to(point(cx + r, cy));
                        paint_stroke(eq);
                        let mut mer = PathBuilder::stroke(px(STROKE_W));
                        for i in 0..=steps {
                            let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                            let pt = point(cx + r * 0.48 * ang.cos(), cy + r * ang.sin());
                            if i == 0 {
                                mer.move_to(pt);
                            } else {
                                mer.line_to(pt);
                            }
                        }
                        paint_stroke(mer);
                    }
                    _ => {}
                }
            },
        )
        .w(px(ICON_SIZE))
        .h(px(ICON_SIZE))
        .flex_shrink_0()
        .into_any_element()
    }

    fn nav_item(
        &self,
        id: &'static str,
        name: &'static str,
        page: Page,
        badge: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let selected = self.page == page;
        let dark = self.is_dark();
        let accent = self.settings.accent_rgb;
        let pal = self.palette();
        let bg = if selected {
            pal.accent_bg
        } else if dark {
            0x181924
        } else {
            0xffffff
        };
        let hover_bg = if selected {
            bg
        } else if dark {
            0x222436
        } else {
            0xf4f5f8
        };
        let fg = if selected {
            if dark { pal.accent_text } else { accent }
        } else if dark {
            0xa8adc2
        } else {
            0x555e70
        };
        div()
            .id(ElementId::Name(id.into()))
            .w_full()
            .px_3()
            .py_2p5()
            .rounded_lg()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .bg(rgb(bg))
            .hover(move |s| s.bg(rgb(hover_bg)))
            .text_sm()
            .text_color(rgb(fg))
            .font_weight(if selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(self.nav_icon(page, fg))
                    .child(name),
            )
            .when_some(badge, |el, b| {
                el.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .bg(if selected {
                            rgb(accent)
                        } else if dark {
                            rgb(0x282a3e)
                        } else {
                            rgb(0xedf0f5)
                        })
                        .text_xs()
                        .text_color(if selected {
                            rgb(0xffffff)
                        } else if dark {
                            rgb(0xcbd0e4)
                        } else {
                            rgb(0x555e70)
                        })
                        .child(b),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_page(page, cx);
            }))
    }

    fn btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        bg_hex: u32,
        fg_hex: u32,
        hover_hex: u32,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(ElementId::Name(id.into()))
            .px_4()
            .py_2()
            .rounded_lg()
            .cursor_pointer()
            .bg(rgb(bg_hex))
            .hover(move |s| s.bg(rgb(hover_hex)))
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(fg_hex))
            .flex()
            .items_center()
            .justify_center()
            .child(label.into())
            .on_click(cx.listener(move |this, _, w, cx| {
                on_click(this, w, cx);
            }))
    }

    fn primary_btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let accent = self.settings.accent_rgb;
        let fg = if accent == 0xe5e7eb { 0x111827 } else { 0xffffff };
        self.btn(id, label, accent, fg, accent, on_click, cx)
    }

    fn secondary_btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        if self.is_dark() {
            self.btn(id, label, 0x26283b, 0xe5e7f5, 0x32354d, on_click, cx)
        } else {
            self.btn(id, label, 0xf0f2f7, 0x344054, 0xe4e7ef, on_click, cx)
        }
    }

    fn danger_btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        if self.is_dark() {
            self.btn(id, label, 0x3a1c22, 0xfca5a5, 0x4c242c, on_click, cx)
        } else {
            self.btn(id, label, 0xfee2e2, 0xb91c1c, 0xfecaca, on_click, cx)
        }
    }

    fn pill_btn(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let dark = self.is_dark();
        let accent = self.settings.accent_rgb;
        let bg = if active {
            accent
        } else if dark {
            0x26283b
        } else {
            0xf0f2f7
        };
        let hover_bg = if active {
            accent
        } else if dark {
            0x32354d
        } else {
            0xe3e7f0
        };
        let fg = if active {
            if accent == 0xe5e7eb { 0x111827 } else { 0xffffff }
        } else if dark {
            0xcbd0e4
        } else {
            0x475467
        };
        div()
            .id(ElementId::Name(id.into()))
            .px_3()
            .py_1p5()
            .rounded_full()
            .cursor_pointer()
            .bg(rgb(bg))
            .hover(move |s| s.bg(rgb(hover_bg)))
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(fg))
            .child(label.into())
            .on_click(cx.listener(move |this, _, w, cx| on_click(this, w, cx)))
    }

    fn palette(&self) -> Palette {
        Palette::new(self.is_dark(), self.settings.accent_rgb)
    }

    fn level_meter(&self) -> impl IntoElement {
        let pal = self.palette();
        let pct = (self.rec_level.sqrt().clamp(0.0, 1.0) * 100.0) as f32;
        div()
            .w_full()
            .h(px(8.))
            .rounded_full()
            .bg(rgb(pal.track_bg))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(pct / 100.0))
                    .rounded_full()
                    .bg(if self.finalizing {
                        rgb(0xf59e0b)
                    } else if self.rec_level > 0.92 {
                        rgb(0xef4444)
                    } else {
                        rgb(pal.accent)
                    }),
            )
    }

    fn status_badge(&self) -> impl IntoElement {
        let pal = self.palette();
        let (label, bg, fg) = if self.recording {
            (
                if self.verifying {
                    "Double-checking…".to_owned()
                } else if self.finalizing {
                    "Processing…".to_owned()
                } else {
                    format!("Listening · {:02}:{:02}", self.rec_elapsed as u64 / 60, self.rec_elapsed as u64 % 60)
                },
                pal.warn_bg,
                pal.warn_text,
            )
        } else {
            match &self.engine_status {
                EngineStatus::Loading => ("Loading models…".to_owned(), pal.accent_bg, pal.accent_text),
                EngineStatus::Ready { languages, .. } => {
                    (format!("Offline ready · {} lang", languages.len()), pal.ok_bg, pal.ok_text)
                }
                EngineStatus::Missing(_) => ("Models needed".to_owned(), pal.err_bg, pal.err_text),
            }
        };
        div()
            .px_3()
            .py_1p5()
            .rounded_full()
            .bg(rgb(bg))
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(fg))
            .child(label)
    }

    // ── Pages ────────────────────────────────────────────────────────────────

    fn render_dashboard(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let has_engine = matches!(self.engine_status, EngineStatus::Ready { .. });
        let core_ready_text = match &self.engine_status {
            EngineStatus::Ready { packs, load_ms, .. } => {
                format!("{} pack(s) · {load_ms} ms", packs.len())
            }
            EngineStatus::Loading => "Loading…".into(),
            EngineStatus::Missing(_) => "Not installed".into(),
        };
        let lang_card_val = if self.settings.language_mode == "auto" {
            match &self.last_detected {
                Some((l, Some(p))) => format!("Auto (last: {l} {:.0}%)", p * 100.0),
                _ => "Automatic".into(),
            }
        } else {
            format!("Manual: {}", self.settings.language_mode.to_uppercase())
        };
        let mic_val = if self.settings.microphone.is_empty() {
            "Default input".to_owned()
        } else {
            self.settings.microphone.chars().take(24).collect()
        };
        let hk_val = if !self.settings.hotkey_enabled {
            "Disabled".to_owned()
        } else if self.hotkey_active {
            format!("{} active", self.settings.trigger_shortcut.display_name())
        } else {
            "Unavailable".to_owned()
        };

        let pending = self.pending_items.clone();
        let recent: Vec<HistoryItem> = self.history_items.iter().take(6).cloned().collect();

        div()
            .flex()
            .flex_col()
            .gap_5()
            .w_full()
            // Hero card
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(if self.recording {
                        rgb(mix_rgb(pal.accent, 0x000000, 0.24))
                    } else if has_engine {
                        rgb(pal.accent)
                    } else {
                        rgb(0x343252)
                    })
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xffffff))
                                            .child(if self.recording {
                                                if self.finalizing {
                                                    "Finalizing transcription…"
                                                } else {
                                                    "Listening to your microphone"
                                                }
                                            } else if has_engine {
                                                "Ready when you are"
                                            } else {
                                                "Download speech models to get started"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(rgb(0xe8e4ff))
                                            .child(if self.recording {
                                                if !self.rec_partial.is_empty() {
                                                    self.rec_partial.clone()
                                                } else if self.settings.max_seconds == 0 {
                                                    format!(
                                                        "Elapsed: {:.1}s (Unlimited) · Press Stop or Esc to cancel",
                                                        self.rec_elapsed
                                                    )
                                                } else {
                                                    format!(
                                                        "Elapsed: {:.1}s / {}s · Press Stop or Esc to cancel",
                                                        self.rec_elapsed, self.settings.max_seconds
                                                    )
                                                }
                                            } else if has_engine {
                                                format!(
                                                    "Click Start dictation or use {} ({}) anywhere to speak locally.",
                                                    self.settings.trigger_shortcut.display_name(),
                                                    self.settings.trigger_shortcut.mode_label()
                                                )
                                            } else {
                                                "Fetch Arabic, English, VAD & TinyLID straight from HuggingFace (TelegramMessenger/TinyASR).".to_owned()
                                            }),
                                    ),
                            ),
                    )
                    .when(self.recording, |el| {
                        el.child(self.level_meter())
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .when(has_engine, |el| {
                                el.child(self.btn(
                                    "dash-rec-btn",
                                    if self.recording {
                                        "■  Stop & transcribe"
                                    } else {
                                        "●  Start dictation"
                                    },
                                    0xffffff,
                                    mix_rgb(pal.accent, 0x000000, 0.25),
                                    mix_rgb(0xffffff, pal.accent, 0.10),
                                    |this, _, cx| {
                                        this.page = Page::Editor;
                                        this.toggle_record(cx);
                                    },
                                    cx,
                                ))
                                .child(self.btn(
                                    "dash-open-editor",
                                    "Open editor",
                                    mix_rgb(pal.accent, 0xffffff, 0.16),
                                    0xffffff,
                                    mix_rgb(pal.accent, 0xffffff, 0.26),
                                    |this, _, cx| this.set_page(Page::Editor, cx),
                                    cx,
                                ))
                                .child(self.btn(
                                    "dash-models-btn",
                                    "Manage HuggingFace models",
                                    0x7c6de6,
                                    0xffffff,
                                    0x8a7df0,
                                    |this, _, cx| this.set_page(Page::Models, cx),
                                    cx,
                                ))
                            })
                            .when(!has_engine, |el| {
                                el.child(self.btn(
                                    "dash-dl-core",
                                    if self.download_progress.is_some() {
                                        "Downloading models…"
                                    } else {
                                        "Download Core Pack (AR + EN · ~71 MB)"
                                    },
                                    0xffffff,
                                    0x343252,
                                    0xeceaf7,
                                    |this, _, cx| this.download_core_pack(cx),
                                    cx,
                                ))
                                .child(self.btn(
                                    "dash-browse-hf",
                                    "Browse HuggingFace catalog",
                                    0x4c4a72,
                                    0xffffff,
                                    0x5e5c8a,
                                    |this, _, cx| this.set_page(Page::Models, cx),
                                    cx,
                                ))
                            }),
                    ),
            )
            // Live status cards
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(stat_card("Speech engine", &core_ready_text, pal))
                    .child(stat_card("Language", &lang_card_val, pal))
                    .child(stat_card("Microphone", &mic_val, pal))
                    .child(stat_card("Global hotkey", &hk_val, pal)),
            )
            // Download progress if running
            .when_some(self.download_progress.clone(), |el, p| {
                el.child(self.render_download_card(&p, cx))
            })
            // Pending queue banner
            .when(!pending.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .rounded_xl()
                        .bg(rgb(pal.warn_bg))
                        .border_1()
                        .border_color(rgb(pal.warn_border))
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(pal.warn_text))
                                        .child(format!(
                                            "Pending delivery queue ({}) — focus target & press {}",
                                            pending.len(),
                                            self.settings.pending_shortcut.display_name()
                                        )),
                                )
                                .child(self.secondary_btn(
                                    "pending-clear-all",
                                    "Dismiss all",
                                    |this, _, cx| {
                                        if let Some(db) = &this.db {
                                            let _ = db.clear_pending();
                                            this.reload_pending();
                                            this.show_toast("Cleared pending queue", false, cx);
                                        }
                                    },
                                    cx,
                                )),
                        )
                        .children(pending.into_iter().take(4).map(|item| {
                            let id = item.id;
                            let txt_copy = item.text.clone();
                            let txt_load = item.text.clone();
                            let txt_paste = item.text.clone();
                            div()
                                .w_full()
                                .min_w_0()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(pal.card_bg))
                                .border_1()
                                .border_color(rgb(pal.warn_border))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_sm()
                                        .text_color(rgb(pal.text_primary))
                                        .child(format!(
                                            "[{}] {} ({})",
                                            item.language,
                                            item.text,
                                            format_relative_time(item.created_at)
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_shrink_0()
                                        .gap_2()
                                        .child(self.secondary_btn(
                                            format!("pend-copy-{id}"),
                                            "Copy",
                                            move |this, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    txt_copy.clone(),
                                                ));
                                                this.show_toast("Copied to clipboard", false, cx);
                                            },
                                            cx,
                                        ))
                                        .child(self.secondary_btn(
                                            format!("pend-edit-{id}"),
                                            "Edit",
                                            move |this, _, cx| {
                                                this.editor_input.update(cx, |i, cx| {
                                                    i.set_text(txt_load.clone(), cx);
                                                });
                                                this.set_page(Page::Editor, cx);
                                            },
                                            cx,
                                        ))
                                        .child(self.primary_btn(
                                            format!("pend-arm-{id}"),
                                            "Arm Paste",
                                            move |this, _, cx| {
                                                this.backend.send(BackendCmd::DeliverText {
                                                    text: txt_paste.clone(),
                                                });
                                                if let Some(db) = &this.db {
                                                    let _ = db.delete_pending(id);
                                                    this.reload_pending();
                                                }
                                                cx.notify();
                                            },
                                            cx,
                                        ))
                                        .child(self.danger_btn(
                                            format!("pend-del-{id}"),
                                            "×",
                                            move |this, _, cx| {
                                                if let Some(db) = &this.db {
                                                    let _ = db.delete_pending(id);
                                                    this.reload_pending();
                                                    cx.notify();
                                                }
                                            },
                                            cx,
                                        )),
                                )
                        })),
                )
            })
            // Recent activity
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Recent activity ({})", self.history_count)),
                            )
                            .when(self.history_count > 0, |el| {
                                el.child(self.secondary_btn(
                                    "dash-view-history",
                                    "View all",
                                    |this, _, cx| this.set_page(Page::History, cx),
                                    cx,
                                ))
                            }),
                    )
                    .when(recent.is_empty(), |el| {
                        el.child(
                            div()
                                .py_4()
                                .text_sm()
                                .text_color(rgb(pal.text_muted))
                                .child("Your saved transcriptions will appear here after you dictate or transcribe a WAV file."),
                        )
                    })
                    .children(recent.into_iter().map(|item| {
                        let id = item.id;
                        let copy_text = item.text.clone();
                        let edit_text = item.text.clone();
                        div()
                            .w_full()
                            .min_w_0()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(pal.surface_alt))
                            .border_1()
                            .border_color(rgb(pal.surface_border))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .text_sm()
                                            .text_color(rgb(pal.text_primary))
                                            .child(item.text),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "{} · {:.1}s · {} · {}",
                                                item.language.to_uppercase(),
                                                item.duration_s,
                                                item.source,
                                                format_relative_time(item.created_at)
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .gap_2()
                                    .child(self.secondary_btn(
                                        format!("rec-copy-{id}"),
                                        "Copy",
                                        move |this, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_text.clone(),
                                            ));
                                            this.show_toast("Copied to clipboard", false, cx);
                                        },
                                        cx,
                                    ))
                                    .child(self.secondary_btn(
                                        format!("rec-open-{id}"),
                                        "Open",
                                        move |this, _, cx| {
                                            this.editor_input.update(cx, |i, cx| {
                                                i.set_text(edit_text.clone(), cx);
                                            });
                                            this.set_page(Page::Editor, cx);
                                        },
                                        cx,
                                    )),
                            )
                    })),
            )
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let langs = self.installed_languages();
        let current_text = self.editor_input.read(cx).text().to_owned();
        let word_count = current_text.split_whitespace().count();
        let char_count = current_text.chars().count();
        let mut lang_pills = Vec::with_capacity(langs.len());
        for l in langs {
            let label = l.to_uppercase();
            let active = self.settings.language_mode.eq_ignore_ascii_case(&l);
            let lc = l.clone();
            lang_pills.push(self.pill_btn(
                format!("ed-lang-{l}"),
                label,
                active,
                move |this, _, cx| {
                    this.settings.language_mode = lc.clone();
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            // Recording banner
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(if self.recording {
                        rgb(mix_rgb(pal.accent, 0x000000, 0.24))
                    } else {
                        rgb(pal.accent)
                    })
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xffffff))
                                            .child(if self.verifying {
                                                "Double-checking audio for accuracy…"
                                            } else if self.finalizing {
                                                "Finishing recognition…"
                                            } else if self.recording {
                                                "Recording live — speak naturally"
                                            } else {
                                                "Dictate into your editor"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0xe8e4ff))
                                            .child(if self.recording {
                                                let lim = if self.settings.max_seconds == 0 {
                                                    "∞ Unlimited".to_owned()
                                                } else {
                                                    format!(
                                                        "{:02}:{:02}",
                                                        self.settings.max_seconds / 60,
                                                        self.settings.max_seconds % 60
                                                    )
                                                };
                                                format!(
                                                    "{:02}:{:02} / {lim} · Language: {}",
                                                    self.rec_elapsed as u64 / 60,
                                                    self.rec_elapsed as u64 % 60,
                                                    self.rec_lang.as_deref().unwrap_or("detecting…")
                                                )
                                            } else {
                                                format!(
                                                    "Click Start recording, use {}, or import a PCM16 WAV file.",
                                                    self.settings.trigger_shortcut.display_name()
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(self.btn(
                                        "ed-rec-btn",
                                        if self.recording {
                                            "■  Stop"
                                        } else {
                                            "●  Start recording"
                                        },
                                        0xffffff,
                                        mix_rgb(pal.accent, 0x000000, 0.25),
                                        mix_rgb(0xffffff, pal.accent, 0.10),
                                        |this, _, cx| this.toggle_record(cx),
                                        cx,
                                    ))
                                    .when(self.recording, |el| {
                                        el.child(self.btn(
                                            "ed-cancel-btn",
                                            "Cancel",
                                            0xef4444,
                                            0xffffff,
                                            0xdc2626,
                                            |this, _, _| {
                                                this.backend.send(BackendCmd::CancelRecording);
                                            },
                                            cx,
                                        ))
                                    })
                                    .child(self.btn(
                                        "ed-wav-btn",
                                        "Import audio",
                                        0x7c6de6,
                                        0xffffff,
                                        0x8a7df0,
                                        |this, _, _| {
                                            this.backend.send(BackendCmd::PickWavAndTranscribe);
                                        },
                                        cx,
                                    )),
                            ),
                    )
                    .when(self.recording, |el| el.child(self.level_meter())),
            )
            // Live partial preview while recording
            .when(self.recording && !self.rec_partial.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.accent_bg))
                        .border_1()
                        .border_color(rgb(pal.accent_border))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(pal.accent_text))
                                .child("Live preview"),
                        )
                        .child(
                            div()
                                .text_base()
                                .text_color(rgb(pal.text_primary))
                                .child(self.rec_partial.clone()),
                        ),
                )
            })
            // Language selector + actions toolbar
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Language:"),
                            )
                            .child(self.pill_btn(
                                "ed-lang-auto",
                                "Auto",
                                self.settings.language_mode == "auto",
                                |this, _, cx| {
                                    this.settings.language_mode = "auto".into();
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .children(lang_pills),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.secondary_btn(
                                "ed-copy",
                                "Copy",
                                |this, _, cx| {
                                    let t = this.editor_input.read(cx).text().to_owned();
                                    if t.trim().is_empty() {
                                        this.show_toast("Nothing to copy yet", true, cx);
                                        return;
                                    }
                                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                                    this.show_toast("Copied transcript to clipboard", false, cx);
                                },
                                cx,
                            ))
                            .child(self.secondary_btn(
                                "ed-save",
                                "Save to history",
                                |this, _, cx| {
                                    let t = this.editor_input.read(cx).text().trim().to_owned();
                                    if t.is_empty() {
                                        this.show_toast("Editor is empty", true, cx);
                                        return;
                                    }
                                    let lang = this
                                        .last_detected
                                        .as_ref()
                                        .map(|(l, _)| l.clone())
                                        .unwrap_or_else(|| this.settings.language_mode.clone());
                                    if let Some(db) = &this.db {
                                        let _ = db.add_history(&lang, 0.0, "manual", &t, "saved");
                                        this.reload_history(cx);
                                        this.show_toast("Saved to history", false, cx);
                                    }
                                },
                                cx,
                            ))
                            .child(self.secondary_btn(
                                "ed-arm",
                                "Arm paste",
                                |this, _, cx| {
                                    let t = this.editor_input.read(cx).text().trim().to_owned();
                                    if t.is_empty() {
                                        this.show_toast("Editor is empty", true, cx);
                                        return;
                                    }
                                    this.backend.send(BackendCmd::DeliverText { text: t });
                                },
                                cx,
                            ))
                            .child(self.danger_btn(
                                "ed-clear",
                                "Clear",
                                |this, _, cx| {
                                    this.editor_input.update(cx, |i, cx| i.clear(cx));
                                    this.show_toast("Editor cleared", false, cx);
                                },
                                cx,
                            )),
                    ),
            )
            // Editable input box
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Adaptive editor (auto-wraps lines · Arabic & English · Ctrl+A/C/V/X · Enter for new line):"),
                            )
                            .when(self.settings.verify_transcript, |el| {
                                el.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(rgb(pal.ok_bg))
                                        .text_xs()
                                        .text_color(rgb(pal.ok_text))
                                        .child("Double-check pass ON (temp audio auto-deleted)"),
                                )
                            }),
                    )
                    .child(self.editor_input.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(pal.text_muted))
                            .child(format!("{word_count} words · {char_count} characters"))
                            .child(match &self.last_detected {
                                Some((l, Some(p))) => format!(
                                    "Last detected: {} ({:.0}%){}",
                                    l.to_uppercase(),
                                    p * 100.0,
                                    self.last_delivery
                                        .as_deref()
                                        .map(|d| format!(" · {d}"))
                                        .unwrap_or_default()
                                ),
                                Some((l, None)) => format!("Manual language: {}", l.to_uppercase()),
                                None => "Arabic · English · Multilingual Unicode".into(),
                            }),
                    ),
            )
    }

    fn handle_timeline_drag(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = self.waveform_drag else {
            return;
        };
        let dur = self.file_duration_s.max(0.1);
        let frac_in = |bounds: Bounds<Pixels>| -> f32 {
            let w: f32 = bounds.size.width.into();
            if w <= 1.0 {
                return 0.0;
            }
            let rel: f32 = (x - bounds.origin.x).into();
            (rel / w).clamp(0.0, 1.0)
        };
        let min_span = 0.5f32.min(dur);
        match drag {
            WaveformDrag::Start => {
                let t = frac_in(self.waveform_bounds.get()) * dur;
                self.file_sel_start_s = t.clamp(0.0, (self.file_sel_end_s - min_span).max(0.0));
                self.file_playhead_s = self.file_sel_start_s;
            }
            WaveformDrag::End => {
                let t = frac_in(self.waveform_bounds.get()) * dur;
                self.file_sel_end_s = t.clamp((self.file_sel_start_s + min_span).min(dur), dur);
            }
            WaveformDrag::Move {
                anchor_s,
                orig_start_s,
                orig_end_s,
            } => {
                let t = frac_in(self.waveform_bounds.get()) * dur;
                let delta = t - anchor_s;
                let span = (orig_end_s - orig_start_s).max(min_span);
                let new_start = (orig_start_s + delta).clamp(0.0, (dur - span).max(0.0));
                self.file_sel_start_s = new_start;
                self.file_sel_end_s = (new_start + span).min(dur);
                self.file_playhead_s = new_start;
            }
            WaveformDrag::Scrub => {
                let t = frac_in(self.scrubber_bounds.get()) * dur;
                self.file_playhead_s = t;
                self.backend.send(BackendCmd::AudioSeek { secs: t });
            }
            WaveformDrag::Volume => {
                let v = frac_in(self.volume_bounds.get());
                self.file_volume = v;
                self.backend.send(BackendCmd::AudioSetVolume { volume: v });
            }
        }
        cx.notify();
    }

    fn format_segment_duration(secs: f32) -> String {
        if (secs - secs.round()).abs() < 0.05 {
            format!("{}s", secs.round() as u64)
        } else {
            format!("{secs:.1}s")
        }
    }

    /// Returns `(segment_index, byte_start, byte_end)` for every case-insensitive
    /// occurrence of `query` inside `self.file_transcript.segments`.
    fn file_search_matches(&self, query: &str) -> Vec<(usize, usize, usize)> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let Some(tr) = &self.file_transcript else {
            return Vec::new();
        };
        let q_lower = q.to_lowercase();
        let q_char_len = q_lower.chars().count();
        let mut out = Vec::new();
        for seg in &tr.segments {
            let text_lower = seg.text.to_lowercase();
            let mut search_from = 0usize;
            while let Some(pos) = text_lower[search_from..].find(&q_lower) {
                let abs_start = search_from + pos;
                // Map lowercased char index back to original string byte range cleanly
                let start_chars = text_lower[..abs_start].chars().count();
                let orig_start = seg
                    .text
                    .char_indices()
                    .nth(start_chars)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                let orig_end = seg
                    .text
                    .char_indices()
                    .nth(start_chars + q_char_len)
                    .map(|(i, _)| i)
                    .unwrap_or(seg.text.len());
                if orig_end > orig_start {
                    out.push((seg.index, orig_start, orig_end));
                }
                search_from = abs_start + q_lower.len().max(1);
                if search_from >= text_lower.len() {
                    break;
                }
            }
        }
        out
    }

    fn rebuild_file_seg_inputs(&mut self, cx: &mut Context<Self>) {
        self.file_seg_inputs.clear();
        self.file_seg_bounds.borrow_mut().clear();
        let Some(tr) = &self.file_transcript else {
            return;
        };
        let dark = self.settings.theme_mode == ThemeMode::Dark;
        let accent = self.settings.accent_rgb;
        let segs: Vec<(usize, String)> = tr
            .segments
            .iter()
            .map(|s| (s.index, s.text.clone()))
            .collect();
        for (seg_idx, seg_text) in segs {
            let w_app = cx.entity().downgrade();
            let input = cx.new(|cx| {
                let mut ti = TextInput::new("", true, cx);
                ti.set_appearance(dark, accent);
                ti.set_borderless(true);
                ti.set_text(seg_text, cx);
                ti.on_change = Some(Box::new(move |val, _win, cx| {
                    let updated = val.to_owned();
                    let _ = w_app.update(cx, |this, cx| {
                        if let Some(tr) = &mut this.file_transcript
                            && let Some(seg) = tr.segments.iter_mut().find(|s| s.index == seg_idx)
                        {
                            seg.text = updated;
                            tr.full_text = tr
                                .segments
                                .iter()
                                .map(|s| s.text.trim())
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ");
                            cx.notify();
                        }
                    });
                }));
                ti
            });
            self.file_seg_inputs.push((seg_idx, input));
        }
    }

    fn jump_file_search_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.file_search_input.read(cx).text().to_owned();
        self.jump_file_search_match_with_query(&query, delta, cx);
    }

    fn jump_file_search_match_with_query(
        &mut self,
        query: &str,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let matches = self.file_search_matches(query);
        if matches.is_empty() {
            self.file_search_active_match = 0;
            cx.notify();
            return;
        }
        let len = matches.len() as isize;
        let cur = (self.file_search_active_match as isize).rem_euclid(len);
        let next = (cur + delta).rem_euclid(len) as usize;
        self.file_search_active_match = next;
        let target_seg_idx = matches[next].0;
        if let Some(tr) = &self.file_transcript
            && let Some(seg) = tr.segments.iter().find(|s| s.index == target_seg_idx)
        {
            self.file_playhead_s = seg.start;
            self.backend.send(BackendCmd::AudioSeek { secs: seg.start });
        }
        // Scroll the main viewport using the TRUE fixed ScrollHandle bounds so the matched
        // segment row lands centered in view (up or down) without activating edit mode.
        if let Some(&seg_b) = self.file_seg_bounds.borrow().get(&target_seg_idx) {
            let vp = self.main_scroll.bounds();
            let vp_h: f32 = vp.size.height.into();
            if vp_h > 10.0 {
                let cur_offset = self.main_scroll.offset();
                let max_offset = self.main_scroll.max_offset();
                let seg_center_y = seg_b.origin.y + seg_b.size.height * 0.5;
                let vp_center_y = vp.origin.y + vp.size.height * 0.5;
                let desired_y = cur_offset.y - (seg_center_y - vp_center_y);
                let min_y = -max_offset.y.max(px(0.));
                let clamped_y = desired_y.clamp(min_y, px(0.));
                self.main_scroll.set_offset(point(px(0.), clamped_y));
            }
        }
        cx.notify();
    }

    fn chevron_btn(
        &self,
        id: &'static str,
        up: bool,
        on_click: impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let pal = self.palette();
        let stroke_color = if pal.dark { 0xf1f5f9 } else { 0x1e293b };
        let bg = pal.surface_alt;
        let hover_bg = if pal.dark { 0x334155 } else { pal.card_border };
        div()
            .id(id)
            .w(px(30.))
            .h(px(30.))
            .rounded_lg()
            .bg(rgb(bg))
            .border_1()
            .border_color(rgb(pal.surface_border))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(hover_bg)))
            .on_click(cx.listener(on_click))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let cx = bounds.origin.x + bounds.size.width * 0.5;
                        let cy = bounds.origin.y + bounds.size.height * 0.5;
                        let dx = px(4.5);
                        let dy = px(2.5);
                        let mut path = PathBuilder::stroke(px(1.8));
                        if up {
                            path.move_to(point(cx - dx, cy + dy));
                            path.line_to(point(cx, cy - dy));
                            path.line_to(point(cx + dx, cy + dy));
                        } else {
                            path.move_to(point(cx - dx, cy - dy));
                            path.line_to(point(cx, cy + dy));
                            path.line_to(point(cx + dx, cy - dy));
                        }
                        if let Ok(built) = path.build() {
                            window.paint_path(built, rgb(stroke_color));
                        }
                    },
                )
                .w(px(14.))
                .h(px(14.)),
            )
    }

    fn clear_audio_files(&mut self, cx: &mut Context<Self>) {
        self.backend.send(BackendCmd::AudioClear);
        self.file_loading_audio = false;
        self.file_busy = false;
        self.file_progress = 0.0;
        self.file_status.clear();
        self.file_name = None;
        self.file_duration_s = 0.0;
        self.file_peaks.clear();
        self.file_sel_start_s = 0.0;
        self.file_sel_end_s = 0.0;
        self.file_playhead_s = 0.0;
        self.file_playing = false;
        self.file_transcript = None;
        self.file_error = None;
        self.file_seg_inputs.clear();
        self.file_seg_bounds.borrow_mut().clear();
        self.file_search_active_match = 0;
        self.waveform_drag = None;
        self.file_search_input.update(cx, |i, cx| i.clear(cx));
        self.show_toast("Cleared audio and transcript", false, cx);
    }

    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let langs = self.installed_languages();
        let mut lang_pills = Vec::with_capacity(langs.len() + 1);
        lang_pills.push(self.pill_btn(
            "file-lang-auto",
            "Auto (Mixed)",
            self.settings.language_mode == "auto",
            |this, _, cx| {
                this.settings.language_mode = "auto".into();
                this.save_and_sync_settings(cx);
            },
            cx,
        ));
        for l in langs {
            let active = self.settings.language_mode.eq_ignore_ascii_case(&l);
            let lc = l.clone();
            lang_pills.push(self.pill_btn(
                format!("file-lang-{l}"),
                l.to_uppercase(),
                active,
                move |this, _, cx| {
                    this.settings.language_mode = lc.clone();
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        let transcript = self.file_transcript.clone();
        let file_stem = self
            .file_name
            .as_deref()
            .and_then(|n| std::path::Path::new(n).file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("transcript")
            .to_owned();

        let has_audio = self.file_duration_s > 0.0 && !self.file_peaks.is_empty();
        let dur = self.file_duration_s.max(0.1);
        let sel_start = self.file_sel_start_s.clamp(0.0, dur);
        let sel_end = self.file_sel_end_s.clamp(sel_start, dur);
        let sel_dur = (sel_end - sel_start).max(0.0);
        let start_frac = (sel_start / dur).clamp(0.0, 1.0);
        let end_frac = (sel_end / dur).clamp(start_frac, 1.0);
        let sel_width_frac = (end_frac - start_frac).max(0.005);
        let playhead_frac = (self.file_playhead_s / dur).clamp(0.0, 1.0);
        let sel_mid_frac = ((start_frac + end_frac) * 0.5).clamp(0.14, 0.86);

        let always_hours = true;
        let sel_range_label = format!(
            "{} – {}",
            format_ts_clock(sel_start, always_hours),
            format_ts_clock(sel_end, always_hours)
        );
        let sel_dur_short = Self::format_segment_duration(sel_dur);
        let sel_pct_start = (start_frac * 100.0).round() as u32;
        let sel_pct_end = (end_frac * 100.0).round() as u32;
        let clock_label = format!(
            "{} / {}",
            format_ts_clock(self.file_playhead_s, always_hours),
            format_ts_clock(dur, always_hours)
        );

        let wave_accent = if pal.dark { 0x2563eb } else { pal.accent };
        let wave_fill = rgba((wave_accent << 8) | 0x38);
        let wave_bar_active = rgb(if pal.dark { 0x3b82f6 } else { pal.accent });
        let wave_bar_idle = rgb(if pal.dark { 0x475569 } else { 0xcbd5e1 });
        let panel_bg = rgb(if pal.dark { 0x0f172a } else { pal.card_bg });
        let panel_border = rgb(if pal.dark { 0x1e293b } else { pal.card_border });
        let ruler_bg = rgb(if pal.dark { 0x0b1220 } else { pal.surface_alt });

        // Build ~6 evenly spaced ruler timestamp labels across the original file timeline
        let tick_count = 6usize;
        let ruler_labels: Vec<String> = (0..tick_count)
            .map(|i| {
                let t = dur * (i as f32 / (tick_count - 1) as f32);
                format_ts_clock(t, dur >= 3600.0)
            })
            .collect();

        // Build waveform bars
        let bar_count = self.file_peaks.len().max(1);
        let wave_bars: Vec<_> = self
            .file_peaks
            .iter()
            .enumerate()
            .map(|(i, &amp)| {
                let frac = (i as f32 + 0.5) / bar_count as f32;
                let inside = frac >= start_frac && frac <= end_frac;
                let h_px = (amp * 88.0).clamp(5.0, 88.0);
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(2.5))
                            .h(px(h_px))
                            .rounded_full()
                            .bg(if inside {
                                wave_bar_active
                            } else {
                                wave_bar_idle
                            }),
                    )
            })
            .collect();

        // Build Preset buttons
        let preset_btns: Vec<_> = TranscriptionPreset::all()
            .iter()
            .copied()
            .map(|preset| {
                let active = self.file_preset == preset;
                let is_smart = preset == TranscriptionPreset::SmartSentences;
                let id_str = format!("preset-{preset:?}");
                div()
                    .id(ElementId::Name(SharedString::from(id_str)))
                    .px_3p5()
                    .py_2()
                    .rounded_lg()
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(if active {
                        wave_accent
                    } else if is_smart {
                        if pal.dark { 0x334155 } else { pal.accent_border }
                    } else {
                        pal.surface_border
                    }))
                    .bg(rgb(if active {
                        wave_accent
                    } else {
                        if pal.dark { 0x1e293b } else { pal.surface_alt }
                    }))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if active {
                        0xffffff
                    } else {
                        pal.text_primary
                    }))
                    .hover(move |s| {
                        if active {
                            s
                        } else {
                            s.bg(rgb(if pal.dark { 0x334155 } else { pal.card_border }))
                        }
                    })
                    .child(preset.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.file_preset = preset;
                        if let Some(tr) = &mut this.file_transcript {
                            tr.regroup(preset);
                            this.rebuild_file_seg_inputs(cx);
                        }
                        cx.notify();
                    }))
            })
            .collect();

        let wf_bounds_capture = self.waveform_bounds.clone();
        let sc_bounds_capture = self.scrubber_bounds.clone();
        let vol_bounds_capture = self.volume_bounds.clone();
        let wf_bounds_click = self.waveform_bounds.clone();
        let sc_bounds_click = self.scrubber_bounds.clone();
        let vol_bounds_click = self.volume_bounds.clone();

        div()
            .id("files-page-root")
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .min_w_0()
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if this.waveform_drag.is_some() {
                    this.handle_timeline_drag(ev.position.x, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.waveform_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            // Compact upload + language bar
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded_xl()
                    .bg(rgb(pal.accent))
                    .p_4()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child("Audio Files & Timeline"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xe8e4ff))
                                    .child("Import WAV, MP3, AAC, M4A, FLAC, OGG, OPUS, WMA, WebM or MP4 · Drag waveform handles to transcribe any segment with original timestamps."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(self.btn(
                                "files-pick-btn",
                                if self.file_loading_audio {
                                    "Loading audio…"
                                } else if self.file_busy {
                                    "Transcribing…"
                                } else if has_audio {
                                    "Change audio file"
                                } else {
                                    "Choose audio file"
                                },
                                0xffffff,
                                mix_rgb(pal.accent, 0x000000, 0.25),
                                mix_rgb(0xffffff, pal.accent, 0.10),
                                |this, _, _| {
                                    if !this.file_busy && !this.file_loading_audio {
                                        this.backend.send(BackendCmd::PickWavAndTranscribe);
                                    }
                                },
                                cx,
                            ))
                            .when(
                                has_audio || transcript.is_some() || self.file_error.is_some(),
                                |el| {
                                    el.child(self.btn(
                                        "files-clear-btn",
                                        "Clear",
                                        mix_rgb(pal.accent, 0x000000, 0.16),
                                        0xffffff,
                                        mix_rgb(pal.accent, 0x000000, 0.30),
                                        |this, _, cx| {
                                            this.clear_audio_files(cx);
                                        },
                                        cx,
                                    ))
                                },
                            ),
                    ),
            )
            // Language selector & active filename row
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_4()
                    .py_3()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Language:"),
                            )
                            .children(lang_pills),
                    )
                    .when_some(self.file_name.clone(), |el, fname| {
                        el.child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(pal.text_secondary))
                                .child(format!("File: {fname}")),
                        )
                    }),
            )
            // Decoding spinner / notice
            .when(self.file_loading_audio, |el| {
                el.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.accent_bg))
                        .border_1()
                        .border_color(rgb(pal.accent_border))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(pal.accent_text))
                        .child(self.file_status.clone()),
                )
            })
            // Error card
            .when_some(self.file_error.clone(), |el, err| {
                el.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.err_bg))
                        .border_1()
                        .border_color(rgb(pal.err_border))
                        .text_sm()
                        .text_color(rgb(pal.err_text))
                        .child(err),
                )
            })
            // Interactive Waveform Timeline Card (shown once audio file is loaded)
            .when(has_audio, |el| {
                el.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .rounded_xl()
                        .bg(panel_bg)
                        .border_1()
                        .border_color(panel_border)
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        // Floating selection tooltip header
                        .child(
                            div()
                                .w_full()
                                .relative()
                                .h(px(36.))
                                .bg(ruler_bg)
                                .border_b_1()
                                .border_color(panel_border)
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .left(gpui::relative((sel_mid_frac - 0.14).clamp(0.01, 0.72)))
                                        .px_3()
                                        .py_1()
                                        .rounded_md()
                                        .bg(rgb(if pal.dark { 0x1e293b } else { 0x111827 }))
                                        .border_1()
                                        .border_color(rgb(if pal.dark { 0x334155 } else { 0x1f2937 }))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf8fafc))
                                        .child(format!(
                                            "Selected: {sel_range_label} ({sel_dur_short})"
                                        )),
                                ),
                        )
                        // Time ruler ticks
                        .child(
                            div()
                                .w_full()
                                .px_3()
                                .pt_2()
                                .pb_1()
                                .flex()
                                .items_center()
                                .justify_between()
                                .children(ruler_labels.into_iter().map(|lbl| {
                                    div()
                                        .text_xs()
                                        .text_color(rgb(pal.text_muted))
                                        .child(lbl)
                                })),
                        )
                        // Interactive Waveform Track
                        .child(
                            div()
                                .id("waveform-track")
                                .relative()
                                .w_full()
                                .h(px(112.))
                                .px_3()
                                .py_2()
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                        let b = wf_bounds_click.get();
                                        let w: f32 = b.size.width.into();
                                        if w <= 1.0 {
                                            return;
                                        }
                                        let dur = this.file_duration_s.max(0.1);
                                        let rel: f32 = (ev.position.x - b.origin.x).into();
                                        let frac = (rel / w).clamp(0.0, 1.0);
                                        let t = frac * dur;
                                        let handle_tol = (14.0 / w) * dur;

                                        if (t - this.file_sel_start_s).abs() <= handle_tol {
                                            this.waveform_drag = Some(WaveformDrag::Start);
                                        } else if (t - this.file_sel_end_s).abs() <= handle_tol {
                                            this.waveform_drag = Some(WaveformDrag::End);
                                        } else if t > this.file_sel_start_s
                                            && t < this.file_sel_end_s
                                        {
                                            this.waveform_drag = Some(WaveformDrag::Move {
                                                anchor_s: t,
                                                orig_start_s: this.file_sel_start_s,
                                                orig_end_s: this.file_sel_end_s,
                                            });
                                        } else if t < this.file_sel_start_s {
                                            this.file_sel_start_s = t;
                                            this.file_playhead_s = t;
                                            this.waveform_drag = Some(WaveformDrag::Start);
                                        } else {
                                            this.file_sel_end_s = t;
                                            this.waveform_drag = Some(WaveformDrag::End);
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .h_full()
                                        // Invisible canvas capturing exact pixel bounds of the inner waveform area
                                        .child(
                                            canvas(
                                                move |bounds, _, _| {
                                                    wf_bounds_capture.set(bounds);
                                                },
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                        // Waveform bars
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(1.5))
                                                .children(wave_bars),
                                        )
                                        // Translucent selection highlight region
                                        .child(
                                            div()
                                                .absolute()
                                                .top_0()
                                                .bottom_0()
                                                .left(gpui::relative(start_frac))
                                                .w(gpui::relative(sel_width_frac))
                                                .bg(wave_fill)
                                                .border_l_2()
                                                .border_r_2()
                                                .border_color(rgb(0xf8fafc)),
                                        )
                                        // Left draggable handle knob
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(-4.))
                                                .left(gpui::relative(start_frac))
                                                .ml(px(-6.))
                                                .w(px(12.))
                                                .h(px(12.))
                                                .rounded_full()
                                                .bg(rgb(0xffffff))
                                                .border_2()
                                                .border_color(rgb(wave_accent)),
                                        )
                                        // Right draggable handle knob
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(-4.))
                                                .left(gpui::relative(end_frac))
                                                .ml(px(-6.))
                                                .w(px(12.))
                                                .h(px(12.))
                                                .rounded_full()
                                                .bg(rgb(0xffffff))
                                                .border_2()
                                                .border_color(rgb(wave_accent)),
                                        )
                                        // Live playhead cursor
                                        .child(
                                            div()
                                                .absolute()
                                                .top_0()
                                                .bottom_0()
                                                .left(gpui::relative(playhead_frac))
                                                .w(px(2.))
                                                .bg(rgb(0x38bdf8)),
                                        ),
                                ),
                        )
                        // Transport Controls Bar (Play/Pause, clock, scrubber, volume, full-range)
                        .child(
                            div()
                                .w_full()
                                .px_4()
                                .py_3()
                                .border_t_1()
                                .border_color(panel_border)
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_3()
                                // Play / Pause circular button
                                .child(
                                    div()
                                        .id("audio-play-toggle")
                                        .w(px(36.))
                                        .h(px(36.))
                                        .rounded_full()
                                        .bg(rgb(wave_accent))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_sm()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(0xffffff))
                                        .child(if self.file_playing { "❚❚" } else { "▶" })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.file_playing {
                                                this.file_playing = false;
                                                this.backend.send(BackendCmd::AudioPause);
                                            } else {
                                                let start = if this.file_playhead_s
                                                    >= this.file_sel_start_s
                                                    && this.file_playhead_s
                                                        < this.file_sel_end_s - 0.1
                                                {
                                                    this.file_playhead_s
                                                } else {
                                                    this.file_sel_start_s
                                                };
                                                this.file_playing = true;
                                                this.file_playhead_s = start;
                                                this.backend.send(BackendCmd::AudioPlay {
                                                    start_s: start,
                                                    end_s: this.file_sel_end_s,
                                                    volume: this.file_volume,
                                                });
                                            }
                                            cx.notify();
                                        })),
                                )
                                // Clock readout
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(pal.text_secondary))
                                        .flex_shrink_0()
                                        .child(clock_label),
                                )
                                // Playback scrubber slider
                                .child(
                                    div()
                                        .id("audio-scrubber")
                                        .flex_1()
                                        .min_w(px(120.))
                                        .h(px(22.))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                                    let b = sc_bounds_click.get();
                                                    let w: f32 = b.size.width.into();
                                                    if w > 1.0 {
                                                        let rel: f32 =
                                                            (ev.position.x - b.origin.x).into();
                                                        let t = (rel / w).clamp(0.0, 1.0)
                                                            * this.file_duration_s.max(0.1);
                                                        this.file_playhead_s = t;
                                                        this.backend
                                                            .send(BackendCmd::AudioSeek { secs: t });
                                                        this.waveform_drag =
                                                            Some(WaveformDrag::Scrub);
                                                        cx.notify();
                                                    }
                                                },
                                            ),
                                        )
                                        .child(
                                            div()
                                                .relative()
                                                .w_full()
                                                .h(px(6.))
                                                .rounded_full()
                                                .bg(rgb(pal.track_bg))
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
                                                            sc_bounds_capture.set(bounds);
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(gpui::relative(playhead_frac))
                                                        .rounded_full()
                                                        .bg(rgb(wave_accent)),
                                                )
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .top(px(-4.))
                                                        .left(gpui::relative(playhead_frac))
                                                        .ml(px(-7.))
                                                        .w(px(14.))
                                                        .h(px(14.))
                                                        .rounded_full()
                                                        .bg(rgb(wave_accent))
                                                        .border_2()
                                                        .border_color(rgb(0xffffff)),
                                                ),
                                        ),
                                )
                                // Volume label & slider
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .flex_shrink_0()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(pal.text_muted))
                                                .child(format!(
                                                    "Vol {}%",
                                                    (self.file_volume * 100.0).round() as u32
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("audio-volume")
                                                .w(px(72.))
                                                .h(px(20.))
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(
                                                        move |this,
                                                              ev: &gpui::MouseDownEvent,
                                                              _,
                                                              cx| {
                                                            let b = vol_bounds_click.get();
                                                            let w: f32 = b.size.width.into();
                                                            if w > 1.0 {
                                                                let rel: f32 = (ev.position.x
                                                                    - b.origin.x)
                                                                    .into();
                                                                let v = (rel / w).clamp(0.0, 1.0);
                                                                this.file_volume = v;
                                                                this.backend.send(
                                                                    BackendCmd::AudioSetVolume {
                                                                        volume: v,
                                                                    },
                                                                );
                                                                this.waveform_drag =
                                                                    Some(WaveformDrag::Volume);
                                                                cx.notify();
                                                            }
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .relative()
                                                        .w_full()
                                                        .h(px(5.))
                                                        .rounded_full()
                                                        .bg(rgb(pal.track_bg))
                                                        .child(
                                                            canvas(
                                                                move |bounds, _, _| {
                                                                    vol_bounds_capture.set(bounds);
                                                                },
                                                                |_, _, _, _| {},
                                                            )
                                                            .absolute()
                                                            .inset_0(),
                                                        )
                                                        .child(
                                                            div()
                                                                .h_full()
                                                                .w(gpui::relative(
                                                                    self.file_volume.clamp(0.0, 1.0),
                                                                ))
                                                                .rounded_full()
                                                                .bg(rgb(wave_accent)),
                                                        ),
                                                ),
                                        ),
                                )
                                // Reset to full range
                                .child(self.secondary_btn(
                                    "audio-reset-range",
                                    "Full range",
                                    |this, _, cx| {
                                        this.file_sel_start_s = 0.0;
                                        this.file_sel_end_s = this.file_duration_s.max(0.1);
                                        this.file_playhead_s = 0.0;
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        ),
                )
                // Selected Segment + Presets Control Card
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p_4()
                        .rounded_xl()
                        .bg(panel_bg)
                        .border_1()
                        .border_color(panel_border)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        // Left: Selected Segment summary
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(pal.text_muted))
                                        .child("Selected Segment"),
                                )
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(pal.text_primary))
                                        .child(sel_range_label.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(pal.text_secondary))
                                        .child(format!(
                                            "Duration: {sel_dur_short} · Position: {sel_pct_start}% – {sel_pct_end}% of {}",
                                            format_ts_clock(dur, always_hours)
                                        )),
                                ),
                        )
                        // Right: Presets + Transcribe button
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(pal.text_muted))
                                        .child("Transcription Presets"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .children(preset_btns)
                                        .child(self.btn(
                                            "files-transcribe-range",
                                            if self.file_busy {
                                                "Transcribing…"
                                            } else {
                                                "Transcribe segment"
                                            },
                                            wave_accent,
                                            0xffffff,
                                            0x1d4ed8,
                                            move |this, _, _| {
                                                if !this.file_busy {
                                                    this.backend.send(
                                                        BackendCmd::TranscribeAudioRange {
                                                            start_s: this.file_sel_start_s,
                                                            end_s: this.file_sel_end_s,
                                                            preset: this.file_preset,
                                                        },
                                                    );
                                                }
                                            },
                                            cx,
                                        )),
                                ),
                        ),
                )
            })
            // Progress card
            .when(self.file_busy, |el| {
                let pct = (self.file_progress.clamp(0.0, 1.0) * 100.0) as u32;
                el.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.accent_bg))
                        .border_1()
                        .border_color(rgb(pal.accent_border))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(pal.accent_text))
                                        .child(self.file_status.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(pal.accent_text))
                                        .child(format!("{pct}%")),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(8.))
                                .rounded_full()
                                .bg(rgb(pal.track_bg))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(self.file_progress.clamp(0.0, 1.0)))
                                        .rounded_full()
                                        .bg(rgb(pal.accent)),
                                ),
                        ),
                )
            })
            // Empty state
            .when(
                !has_audio && !self.file_loading_audio && !self.file_busy && self.file_error.is_none(),
                |el| {
                    el.child(
                        div()
                            .w_full()
                            .p_8()
                            .rounded_xl()
                            .bg(rgb(pal.card_bg))
                            .border_1()
                            .border_color(rgb(pal.card_border))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_primary))
                                    .child("No audio file loaded yet"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(pal.text_muted))
                                    .child("Click Choose audio file to open the interactive waveform timeline, pick any segment, and transcribe with presets."),
                            ),
                    )
                },
            )
            // Completed timestamped transcript
            .when_some(transcript, |el, tr| {
                let tr_copy = tr.clone();
                let tr_edit = tr.clone();
                let tr_txt = tr.clone();
                let tr_srt = tr.clone();
                let tr_json = tr.clone();
                let tr_trans = tr.clone();
                let tr_trans_fname = self
                    .file_name
                    .clone()
                    .unwrap_or_else(|| "audio".to_owned());
                let cur_tr_code = self.settings.translate_target_lang.clone();
                let cur_tr_label = translate::TARGET_LANGUAGES
                    .iter()
                    .find(|(c, _)| c.eq_ignore_ascii_case(&cur_tr_code))
                    .map(|(c, n)| format!("{n} ({})", c.to_uppercase()))
                    .unwrap_or_else(|| cur_tr_code.to_uppercase());
                let tr_menu_open = self.file_translate_menu_open;
                let stem_txt = file_stem.clone();
                let stem_srt = file_stem.clone();
                let stem_json = file_stem.clone();
                let word_count = tr.full_text.split_whitespace().count();
                let range_badge = if tr.total_duration_s > 0.0 {
                    format!(
                        "{} – {}",
                        format_ts_clock(tr.source_start_s, true),
                        format_ts_clock(tr.source_end_s, true)
                    )
                } else {
                    format_ts_display(tr.duration_s)
                };

                let search_query = self.file_search_input.read(cx).text().to_owned();
                let has_query = !search_query.trim().is_empty();
                let matches = self.file_search_matches(&search_query);
                let match_count = matches.len();
                let active_match_idx = if match_count > 0 {
                    self.file_search_active_match.min(match_count - 1)
                } else {
                    0
                };
                let active_match_seg = matches.get(active_match_idx).map(|m| m.0);
                let match_label = if !has_query {
                    String::new()
                } else if match_count == 0 {
                    "0 matches".to_owned()
                } else {
                    format!("{} / {}", active_match_idx + 1, match_count)
                };
                let seg_bounds_map = self.file_seg_bounds.clone();
                let seg_inputs_ref = self.file_seg_inputs.clone();

                el.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.card_bg))
                        .border_1()
                        .border_color(rgb(pal.card_border))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .px_2p5()
                                        .py_1()
                                        .rounded_full()
                                        .bg(rgb(pal.accent_bg))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(pal.accent_text))
                                        .child(tr.language.to_uppercase()),
                                )
                                .child(
                                    div()
                                        .px_2p5()
                                        .py_1()
                                        .rounded_full()
                                        .bg(rgb(pal.surface_alt))
                                        .border_1()
                                        .border_color(rgb(pal.surface_border))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(pal.text_primary))
                                        .child(tr.preset.label()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(pal.text_muted))
                                        .child(format!(
                                            "{range_badge} · {} segment(s) · {word_count} words",
                                            tr.segments.len()
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(self.secondary_btn(
                                    "file-tr-lang-toggle",
                                    format!("{cur_tr_label} ▾"),
                                    |this, _, cx| {
                                        this.file_translate_menu_open =
                                            !this.file_translate_menu_open;
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(self.primary_btn(
                                    "file-tr-run",
                                    "Translate",
                                    move |this, _, cx| {
                                        this.file_translate_menu_open = false;
                                        this.backend.send(BackendCmd::TranslateFileTranscript {
                                            filename: tr_trans_fname.clone(),
                                            transcript: tr_trans.clone(),
                                            target_lang: this
                                                .settings
                                                .translate_target_lang
                                                .clone(),
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .child(self.secondary_btn(
                                    "file-copy-all",
                                    "Copy text",
                                    move |this, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            tr_copy.full_text.clone(),
                                        ));
                                        this.show_toast("Copied transcript", false, cx);
                                    },
                                    cx,
                                ))
                                .child(self.secondary_btn(
                                    "file-open-editor",
                                    "Open in editor",
                                    move |this, _, cx| {
                                        this.editor_input.update(cx, |i, cx| {
                                            i.set_text(tr_edit.full_text.clone(), cx);
                                        });
                                        this.set_page(Page::Editor, cx);
                                    },
                                    cx,
                                ))
                                .child(self.primary_btn(
                                    "file-exp-txt",
                                    "Export TXT",
                                    move |this, _, _| {
                                        this.backend.send(BackendCmd::SaveExportFile {
                                            default_name: format!("{stem_txt}.txt"),
                                            extension: "txt".into(),
                                            filter: "Text files (*.txt)|*.txt|All files (*.*)|*.*"
                                                .into(),
                                            content: tr_txt.to_txt(true),
                                        });
                                    },
                                    cx,
                                ))
                                .child(self.primary_btn(
                                    "file-exp-srt",
                                    "Export SRT",
                                    move |this, _, _| {
                                        this.backend.send(BackendCmd::SaveExportFile {
                                            default_name: format!("{stem_srt}.srt"),
                                            extension: "srt".into(),
                                            filter:
                                                "SRT subtitles (*.srt)|*.srt|All files (*.*)|*.*"
                                                    .into(),
                                            content: tr_srt.to_srt(),
                                        });
                                    },
                                    cx,
                                ))
                                .child(self.primary_btn(
                                    "file-exp-json",
                                    "Export JSON",
                                    move |this, _, cx| {
                                        if let Ok(json) = tr_json.to_json() {
                                            this.backend.send(BackendCmd::SaveExportFile {
                                                default_name: format!("{stem_json}.json"),
                                                extension: "json".into(),
                                                filter:
                                                    "JSON files (*.json)|*.json|All files (*.*)|*.*"
                                                        .into(),
                                                content: json,
                                            });
                                        } else {
                                            this.show_toast("Failed to serialize JSON", true, cx);
                                        }
                                    },
                                    cx,
                                )),
                        ),
                )
                // Expandable Translate target-language dropdown menu (all 39 supported languages)
                .when(tr_menu_open, |el| {
                    let lang_q = self
                        .translate_lang_search
                        .read(cx)
                        .text()
                        .trim()
                        .to_lowercase();
                    let mut opts = Vec::new();
                    for &(code, label) in translate::TARGET_LANGUAGES {
                        if !lang_q.is_empty()
                            && !label.to_lowercase().contains(&lang_q)
                            && !code.to_lowercase().contains(&lang_q)
                        {
                            continue;
                        }
                        let active = self
                            .settings
                            .translate_target_lang
                            .eq_ignore_ascii_case(code);
                        let cc = code.to_owned();
                        opts.push(self.pill_btn(
                            format!("file-tr-opt-{code}"),
                            format!("{label} ({})", code.to_uppercase()),
                            active,
                            move |this, _, cx| {
                                this.settings.translate_target_lang = cc.clone();
                                this.file_translate_menu_open = false;
                                this.save_and_sync_settings(cx);
                            },
                            cx,
                        ));
                    }
                    el.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p_4()
                            .rounded_xl()
                            .bg(rgb(pal.card_bg))
                            .border_1()
                            .border_color(rgb(pal.accent_border))
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(pal.text_primary))
                                            .child("Select target language, then click Translate (preserves every segment timestamp):"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(180.))
                                            .max_w(px(280.))
                                            .child(self.translate_lang_search.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .children(opts),
                            ),
                    )
                })
                // Find-in-transcript search bar with Previous / Next jump arrows
                .child({
                    let sbar_capture = self.file_search_bar_bounds.clone();
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .px_3()
                        .py_2p5()
                        .rounded_xl()
                        .bg(rgb(pal.card_bg))
                        .border_1()
                        .border_color(rgb(pal.card_border))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    sbar_capture.set(bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(180.))
                                .h(px(36.))
                                .child(self.file_search_input.clone()),
                        )
                        .when(has_query, |el| {
                            el.child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(if match_count > 0 {
                                        pal.accent_bg
                                    } else {
                                        pal.err_bg
                                    }))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if match_count > 0 {
                                        pal.accent_text
                                    } else {
                                        pal.err_text
                                    }))
                                    .child(match_label),
                            )
                        })
                        .child(self.chevron_btn(
                            "file-search-prev",
                            true,
                            |this, _, _, cx| {
                                this.jump_file_search_match(-1, cx);
                            },
                            cx,
                        ))
                        .child(self.chevron_btn(
                            "file-search-next",
                            false,
                            |this, _, _, cx| {
                                this.jump_file_search_match(1, cx);
                            },
                            cx,
                        ))
                        .when(has_query, |el| {
                            el.child(self.secondary_btn(
                                "file-search-clear",
                                "×",
                                |this, _, cx| {
                                    this.file_search_input.update(cx, |i, cx| i.clear(cx));
                                    this.file_search_active_match = 0;
                                    cx.notify();
                                },
                                cx,
                            ))
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(pal.text_muted))
                                .child("Click any text to edit inline · Auto-saves"),
                        )
                })
                .children(tr.segments.into_iter().map(|seg| {
                    let seg_copy = seg.text.clone();
                    let seg_idx = seg.index;
                    let seg_start = seg.start;
                    let seg_has_match = matches.iter().any(|m| m.0 == seg_idx);
                    let seg_is_active = active_match_seg == Some(seg_idx);
                    let seg_input = seg_inputs_ref
                        .iter()
                        .find(|(idx, _)| *idx == seg_idx)
                        .map(|(_, e)| e.clone());
                    let seg_bounds_capture = seg_bounds_map.clone();

                    let ts_label = format!(
                        "{} → {}",
                        format_ts_display(seg.start),
                        format_ts_display(seg.end)
                    );

                    let border_col = if seg_is_active {
                        pal.accent
                    } else if seg_has_match {
                        0xf59e0b
                    } else {
                        pal.card_border
                    };
                    let row_bg = if seg_is_active {
                        pal.accent_bg
                    } else {
                        pal.card_bg
                    };

                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(row_bg))
                        .when(seg_is_active, |el| el.border_2())
                        .when(!seg_is_active, |el| el.border_1())
                        .border_color(rgb(border_col))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        // Invisible bounds tracker so search jump scrolls accurately to this row
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    seg_bounds_capture.borrow_mut().insert(seg_idx, bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id(ElementId::Name(SharedString::from(format!(
                                                    "seg-jump-{seg_idx}"
                                                ))))
                                                .px_2()
                                                .py_0p5()
                                                .rounded_md()
                                                .bg(rgb(pal.surface_alt))
                                                .border_1()
                                                .border_color(rgb(pal.surface_border))
                                                .cursor_pointer()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(pal.accent_text))
                                                .child(ts_label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.file_playhead_s = seg_start;
                                                    this.backend.send(BackendCmd::AudioSeek {
                                                        secs: seg_start,
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(pal.text_muted))
                                                .child(seg.language.to_uppercase()),
                                        )
                                        .when(seg_has_match, |el| {
                                            el.child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(rgb(if seg_is_active {
                                                        0xf59e0b
                                                    } else {
                                                        0xfef08a
                                                    }))
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(0x111827))
                                                    .child(if seg_is_active {
                                                        "Current match"
                                                    } else {
                                                        "Match"
                                                    }),
                                            )
                                        }),
                                )
                                .child(self.secondary_btn(
                                    format!("seg-copy-{seg_idx}"),
                                    "Copy",
                                    move |this, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            seg_copy.clone(),
                                        ));
                                        this.show_toast("Copied segment", false, cx);
                                    },
                                    cx,
                                )),
                        )
                        .child(if let Some(inp) = seg_input {
                            div()
                                .w_full()
                                .min_w_0()
                                .child(inp)
                                .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .min_w_0()
                                .text_base()
                                .line_height(px(26.))
                                .text_color(rgb(pal.text_primary))
                                .child(seg.text)
                                .into_any_element()
                        })
                }))
            })
    }

    fn render_history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let items = self.history_items.clone();
        let mut lang_filters = vec!["all".to_owned()];
        for l in self.installed_languages() {
            if !lang_filters.contains(&l) {
                lang_filters.push(l);
            }
        }
        for item in &items {
            let base = item
                .language
                .split(['-', '_'])
                .next()
                .unwrap_or(&item.language)
                .to_ascii_lowercase();
            if !base.is_empty() && !lang_filters.contains(&base) {
                lang_filters.push(base);
            }
        }
        let mut filter_pills = Vec::with_capacity(lang_filters.len());
        for lf in lang_filters {
            let label = if lf == "all" {
                format!("All ({})", self.history_count)
            } else {
                lf.to_uppercase()
            };
            let active = self.history_lang_filter == lf;
            let lf_copy = lf.clone();
            filter_pills.push(self.pill_btn(
                format!("hist-f-{lf}"),
                label,
                active,
                move |this, _, cx| {
                    this.history_lang_filter = lf_copy.clone();
                    this.reload_history(cx);
                    cx.notify();
                },
                cx,
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .child(
                div()
                    .w_full()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(div().flex_1().min_w(px(180.)).child(self.history_search.clone()))
                            .when(!self.confirm_clear_history, |el| {
                                el.child(self.danger_btn(
                                    "hist-clear-btn",
                                    "Clear all",
                                    |this, _, cx| {
                                        if this.history_count == 0 {
                                            return;
                                        }
                                        this.confirm_clear_history = true;
                                        cx.notify();
                                    },
                                    cx,
                                ))
                            })
                            .when(self.confirm_clear_history, |el| {
                                el.child(self.danger_btn(
                                    "hist-clear-confirm",
                                    "Confirm delete all",
                                    |this, _, cx| {
                                        if let Some(db) = &this.db {
                                            let _ = db.clear_history();
                                            this.reload_history(cx);
                                        }
                                        this.confirm_clear_history = false;
                                        this.show_toast("History cleared", false, cx);
                                    },
                                    cx,
                                ))
                                .child(self.secondary_btn(
                                    "hist-clear-cancel",
                                    "Cancel",
                                    |this, _, cx| {
                                        this.confirm_clear_history = false;
                                        cx.notify();
                                    },
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .flex_wrap()
                            .children(filter_pills),
                    ),
            )
            .when(items.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .p_8()
                        .rounded_xl()
                        .bg(rgb(pal.card_bg))
                        .border_1()
                        .border_color(rgb(pal.card_border))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(rgb(pal.text_muted))
                        .child("No matching transcriptions found. Completed dictations are stored locally in SQLite."),
                )
            })
            .children(items.into_iter().map(|item| {
                let id = item.id;
                let copy_t = item.text.clone();
                let edit_t = item.text.clone();
                div()
                    .w_full()
                    .p_4()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(rgb(pal.accent_bg))
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(pal.accent_text))
                                            .child(item.language.to_uppercase()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "{:.1}s · {} · {} · {}",
                                                item.duration_s,
                                                item.source,
                                                item.delivery,
                                                format_relative_time(item.created_at)
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(self.secondary_btn(
                                        format!("h-copy-{id}"),
                                        "Copy",
                                        move |this, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_t.clone(),
                                            ));
                                            this.show_toast("Copied to clipboard", false, cx);
                                        },
                                        cx,
                                    ))
                                    .child(self.secondary_btn(
                                        format!("h-edit-{id}"),
                                        "Open in editor",
                                        move |this, _, cx| {
                                            this.editor_input.update(cx, |i, cx| {
                                                i.set_text(edit_t.clone(), cx);
                                            });
                                            this.set_page(Page::Editor, cx);
                                        },
                                        cx,
                                    ))
                                    .child(self.danger_btn(
                                        format!("h-del-{id}"),
                                        "Delete",
                                        move |this, _, cx| {
                                            if let Some(db) = &this.db {
                                                let _ = db.delete_history(id);
                                                this.reload_history(cx);
                                                this.show_toast("Deleted entry", false, cx);
                                            }
                                        },
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_base()
                            .line_height(px(24.))
                            .text_color(rgb(pal.text_primary))
                            .child(item.text),
                    )
            }))
    }

    fn render_download_card(
        &self,
        p: &DownloadProgress,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pal = self.palette();
        let ratio = if p.overall_total > 0 {
            (p.overall_downloaded as f32 / p.overall_total as f32).clamp(0.0, 1.0)
        } else if p.file_total > 0 {
            (p.file_downloaded as f32 / p.file_total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pct = (ratio * 100.0) as u32;
        div()
            .w_full()
            .p_5()
            .rounded_xl()
            .bg(rgb(pal.accent_bg))
            .border_1()
            .border_color(rgb(pal.accent_border))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.accent_text))
                                    .child(format!(
                                        "{} ({}/{})",
                                        p.status, p.file_index, p.file_count
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(pal.text_secondary))
                                    .child(format!(
                                        "{} / {} ({pct}%)",
                                        format_bytes(p.overall_downloaded),
                                        format_bytes(p.overall_total)
                                    )),
                            ),
                    )
                    .child(self.danger_btn(
                        "dl-cancel-btn",
                        "Cancel",
                        |this, _, cx| {
                            this.backend.send(BackendCmd::CancelDownload);
                            this.show_toast("Cancelling download…", false, cx);
                        },
                        cx,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .h(px(10.))
                    .rounded_full()
                    .bg(rgb(pal.track_bg))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(ratio))
                            .rounded_full()
                            .bg(rgb(pal.accent)),
                    ),
            )
    }

    fn render_models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let dir = data::effective_models_dir(&self.settings);
        let dir_display = dir.display().to_string();
        let query = self.model_search_input.read(cx).text().to_lowercase();

        let core_files: Vec<HubFile> = self
            .catalog
            .files
            .iter()
            .filter(|f| matches!(f.kind, ArtifactKind::Core | ArtifactKind::Paragraph))
            .cloned()
            .collect();

        let lang_files: Vec<HubFile> = self
            .catalog
            .files
            .iter()
            .filter(|f| f.kind == ArtifactKind::LanguagePack)
            .filter(|f| {
                query.is_empty()
                    || f.filename.to_lowercase().contains(&query)
                    || f.title.to_lowercase().contains(&query)
                    || f.subtitle.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let total_installed: u64 = self
            .catalog
            .files
            .iter()
            .filter_map(|f| f.installed_bytes)
            .sum();
        let installed_packs = self
            .catalog
            .files
            .iter()
            .filter(|f| f.kind == ArtifactKind::LanguagePack && f.is_installed())
            .count();
        let lang_files_count = lang_files.len();
        let mut core_rows = Vec::with_capacity(core_files.len());
        for f in core_files {
            core_rows.push(self.render_model_row(f, cx));
        }
        let mut lang_rows = Vec::with_capacity(lang_files.len());
        for f in lang_files {
            lang_rows.push(self.render_model_row(f, cx));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            // Engine status & directory summary
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Local model storage"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "{dir_display} · {installed_packs} pack(s) installed ({})",
                                                format_bytes(total_installed)
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(self.secondary_btn(
                                        "mod-open-dir",
                                        "Open folder",
                                        move |this, _, cx| {
                                            let _ = std::fs::create_dir_all(&dir);
                                            if let Err(e) = std::process::Command::new("explorer")
                                                .arg(&dir)
                                                .spawn()
                                            {
                                                this.show_toast(
                                                    format!("Cannot open folder: {e}"),
                                                    true,
                                                    cx,
                                                );
                                            }
                                        },
                                        cx,
                                    ))
                                    .child(self.primary_btn(
                                        "mod-reload-engine",
                                        "Reload engine",
                                        |this, _, cx| {
                                            let d = data::effective_models_dir(&this.settings);
                                            this.backend.send(BackendCmd::ReloadEngine {
                                                models_dir: d,
                                                use_para: this.settings.use_paragraph_model,
                                            });
                                            this.show_toast("Reloading TinyASR engine…", false, cx);
                                        },
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(self.models_dir_input.clone()))
                            .child(self.secondary_btn(
                                "mod-apply-dir",
                                "Use folder",
                                |this, _, cx| this.apply_models_dir(cx),
                                cx,
                            )),
                    )
                    .when(!self.engine_warnings.is_empty(), |el| {
                        el.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(pal.warn_bg))
                                .text_xs()
                                .text_color(rgb(pal.warn_text))
                                .child(self.engine_warnings.join(" | ")),
                        )
                    })
                    .when_some(
                        match &self.engine_status {
                            EngineStatus::Missing(msg) => Some(msg.clone()),
                            _ => None,
                        },
                        |el, msg| {
                            el.child(
                                div()
                                    .p_3()
                                    .rounded_lg()
                                    .bg(rgb(pal.err_bg))
                                    .text_xs()
                                    .text_color(rgb(pal.err_text))
                                    .child(msg),
                            )
                        },
                    ),
            )
            // HuggingFace Hub fetch bar
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("HuggingFace Hub"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "Repo: {} · Rev: {} · {}",
                                                self.catalog.repo,
                                                &self.catalog.revision[..self.catalog.revision.len().min(10)],
                                                if self.catalog.from_network {
                                                    "Live catalog synced"
                                                } else {
                                                    "Pinned offline catalog"
                                                }
                                            )),
                                    ),
                            )
                            .child(self.primary_btn(
                                "mod-dl-core",
                                "Download Core Pack (AR + EN)",
                                |this, _, cx| this.download_core_pack(cx),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(self.repo_input.clone()))
                            .child(self.secondary_btn(
                                "mod-fetch-hf",
                                if self.catalog_fetching {
                                    "Fetching…"
                                } else {
                                    "Fetch catalog"
                                },
                                |this, _, cx| {
                                    if this.catalog_fetching {
                                        return;
                                    }
                                    let repo = this.repo_input.read(cx).text().to_owned();
                                    this.fetch_catalog_for(repo, cx);
                                },
                                cx,
                            )),
                    )
                    .when_some(self.catalog_error.clone(), |el, err| {
                        el.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(pal.err_bg))
                                .text_xs()
                                .text_color(rgb(pal.err_text))
                                .child(err),
                        )
                    }),
            )
            // Download progress or error
            .when_some(self.download_progress.clone(), |el, p| {
                el.child(self.render_download_card(&p, cx))
            })
            .when_some(self.download_error.clone(), |el, err| {
                el.child(
                    div()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.err_bg))
                        .border_1()
                        .border_color(rgb(pal.err_border))
                        .text_sm()
                        .text_color(rgb(pal.err_text))
                        .child(format!("Download issue: {err}")),
                )
            })
            // Core runtime artifacts
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Core runtime components"),
                    )
                    .children(core_rows),
            )
            // Language packs catalog
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Language packs ({lang_files_count})")),
                            )
                            .child(div().w(px(300.)).child(self.model_search_input.clone())),
                    )
                    .children(lang_rows),
            )
    }

    fn render_model_row(&self, f: HubFile, cx: &mut Context<Self>) -> gpui::Div {
        let pal = self.palette();
        let installed = f.is_installed();
        let fname = f.filename.clone();
        let f_dl = f.clone();
        let f_del = f.filename.clone();
        let size_label = if let Some(b) = f.installed_bytes {
            format_bytes(b)
        } else {
            format_bytes(f.size_bytes)
        };
        let badge_text = if installed {
            if f.pinned { "Installed · Verified" } else { "Installed" }
        } else if f.pinned {
            "Pinned"
        } else {
            "Available"
        };
        div()
            .w_full()
            .min_w_0()
            .p_3()
            .rounded_lg()
            .bg(rgb(pal.surface_alt))
            .border_1()
            .border_color(if installed {
                rgb(pal.ok_border)
            } else {
                rgb(pal.surface_border)
            })
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_primary))
                                    .child(f.title.clone()),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(if installed {
                                        rgb(pal.ok_bg)
                                    } else {
                                        rgb(pal.accent_bg)
                                    })
                                    .text_xs()
                                    .text_color(if installed {
                                        rgb(pal.ok_text)
                                    } else {
                                        rgb(pal.accent_text)
                                    })
                                    .child(badge_text),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(pal.text_muted))
                            .child(format!("{} · {} · {size_label}", f.filename, f.subtitle)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(!installed, |el| {
                        el.child(self.primary_btn(
                            format!("dl-{fname}"),
                            "Download",
                            move |this, _, cx| this.download_single_pack(f_dl.clone(), cx),
                            cx,
                        ))
                    })
                    .when(installed, |el| {
                        el.child(self.danger_btn(
                            format!("rm-{fname}"),
                            "Remove",
                            move |this, _, _cx| {
                                let d = data::effective_models_dir(&this.settings);
                                this.backend.send(BackendCmd::DeleteModel {
                                    models_dir: d,
                                    filename: f_del.clone(),
                                });
                            },
                            cx,
                        ))
                    }),
            )
    }

    fn render_translate_models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let tdir = data::effective_translate_models_dir(&self.settings);
        let tdir_display = tdir.display().to_string();
        let total_installed: u64 = self
            .translate_catalog
            .iter()
            .map(|e| e.installed_bytes())
            .sum();
        let installed_count = self
            .translate_catalog
            .iter()
            .filter(|e| e.is_installed())
            .count();
        let is_auto = self.settings.translate_selection_mode == TranslateSelectionMode::Auto;

        let lang_q = self.translate_lang_search.read(cx).text().trim().to_lowercase();
        let mut lang_pills = Vec::new();
        for &(code, label) in translate::TARGET_LANGUAGES {
            if !lang_q.is_empty()
                && !label.to_lowercase().contains(&lang_q)
                && !code.to_lowercase().contains(&lang_q)
            {
                continue;
            }
            let active = self.settings.translate_target_lang.eq_ignore_ascii_case(code);
            let cc = code.to_owned();
            lang_pills.push(self.pill_btn(
                format!("tr-lang-{code}"),
                format!("{label} ({})", code.to_uppercase()),
                active,
                move |this, _, cx| {
                    this.settings.translate_target_lang = cc.clone();
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        let mut model_cards = Vec::with_capacity(self.translate_catalog.len());
        for entry in &self.translate_catalog {
            let entry_clone = entry.clone();
            let entry_fetch_id = entry.id.clone();
            let entry_del_id = entry.id.clone();
            let entry_use_id = entry.id.clone();
            let entry_is_installed = entry.is_installed();
            let entry_bytes = entry.installed_bytes();
            let fetching_this = self.translate_fetching.as_deref() == Some(entry.id.as_str());
            let active_prog = self
                .translate_progress
                .as_ref()
                .filter(|p| p.model_id == entry.id)
                .cloned();
            let is_selected_manual = !is_auto && self.settings.translate_manual_model == entry.id;
            let is_loaded_active = self
                .translate_status
                .as_ref()
                .is_some_and(|(id, _, _, _, _)| id == &entry.id);
            let tdir_open = tdir.clone();
            let tdir_fetch = tdir.clone();
            let tdir_dl = tdir.clone();
            let tdir_del = tdir.clone();
            let tdir_use = tdir.clone();

            let file_rows: Vec<_> = entry
                .files
                .iter()
                .take(8)
                .map(|f| {
                    let dl_entry = entry.clone();
                    let dl_file = f.clone();
                    let dl_dir = tdir.clone();
                    let size_lbl = if f.size_bytes > 0 {
                        format_bytes(f.size_bytes)
                    } else if let Some(b) = f.installed_bytes {
                        format_bytes(b)
                    } else {
                        "Click Browse HF".to_owned()
                    };
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(rgb(pal.surface_alt))
                        .border_1()
                        .border_color(rgb(pal.surface_border))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(180.))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(pal.text_primary))
                                        .child(f.filename.clone()),
                                )
                                .when(f.recommended, |el| {
                                    el.child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(rgb(pal.accent_bg))
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(pal.accent_text))
                                            .child("Recommended"),
                                    )
                                })
                                .when(f.is_installed(), |el| {
                                    el.child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(rgb(pal.ok_bg))
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(pal.ok_text))
                                            .child("Installed"),
                                    )
                                })
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(pal.text_muted))
                                        .child(size_lbl),
                                ),
                        )
                        .when(!f.is_installed() && active_prog.is_none(), |el| {
                            el.child(self.secondary_btn(
                                format!("tr-dl-file-{}-{}", entry.id, f.filename),
                                "Download",
                                move |this, _, cx| {
                                    if this.translate_progress.is_some() {
                                        this.show_toast("Another translation download is in progress", true, cx);
                                        return;
                                    }
                                    this.backend.send(BackendCmd::TranslateDownload {
                                        entry: dl_entry.clone(),
                                        files: vec![dl_file.clone()],
                                        models_dir: dl_dir.clone(),
                                    });
                                },
                                cx,
                            ))
                        })
                })
                .collect();

            model_cards.push(
                div()
                    .w_full()
                    .min_w_0()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .when(is_loaded_active || is_selected_manual, |el| {
                        el.border_2().border_color(rgb(pal.accent))
                    })
                    .when(!is_loaded_active && !is_selected_manual, |el| {
                        el.border_1().border_color(rgb(pal.card_border))
                    })
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_base()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(pal.text_primary))
                                                    .child(entry.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_full()
                                                    .bg(rgb(pal.accent_bg))
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(pal.accent_text))
                                                    .child(entry.badge.clone()),
                                            )
                                            .when_some(entry.recommended_quant.clone(), |el, q| {
                                                el.child(
                                                    div()
                                                        .px_2()
                                                        .py_0p5()
                                                        .rounded_full()
                                                        .bg(rgb(pal.surface_alt))
                                                        .border_1()
                                                        .border_color(rgb(pal.surface_border))
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(pal.text_secondary))
                                                        .child(format!("Rec: {q}")),
                                                )
                                            })
                                            .child({
                                                let rec_b = entry.recommended_download_bytes();
                                                let lbl = if entry_is_installed && entry_bytes > 0 {
                                                    format!("Installed: {}", format_bytes(entry_bytes))
                                                } else if rec_b > 0 {
                                                    format!("Size: {}", format_bytes(rec_b))
                                                } else {
                                                    "Size: check HF".to_owned()
                                                };
                                                div()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_full()
                                                    .bg(rgb(pal.surface_alt))
                                                    .border_1()
                                                    .border_color(rgb(pal.surface_border))
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(pal.text_primary))
                                                    .child(lbl)
                                            })
                                            .when(is_loaded_active, |el| {
                                                el.child(
                                                    div()
                                                        .px_2()
                                                        .py_0p5()
                                                        .rounded_full()
                                                        .bg(rgb(pal.ok_bg))
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(pal.ok_text))
                                                        .child("Active"),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_secondary))
                                            .child(entry.description.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "{} · ~{} MB RAM · Source: {} · HF: {}",
                                                entry.language_summary,
                                                entry.approx_ram_mb,
                                                entry.source_repo,
                                                entry.primary_repo
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(self.secondary_btn(
                                        format!("tr-browse-{}", entry.id),
                                        if fetching_this { "Loading…" } else { "Browse HF" },
                                        move |this, _, _| {
                                            if this.translate_fetching.is_none() {
                                                this.backend.send(
                                                    BackendCmd::TranslateFetchCatalog {
                                                        model_id: entry_fetch_id.clone(),
                                                        models_dir: tdir_fetch.clone(),
                                                    },
                                                );
                                            }
                                        },
                                        cx,
                                    ))
                                    .when(active_prog.is_none(), |el| {
                                        el.child(self.primary_btn(
                                            format!("tr-dl-rec-{}", entry.id),
                                            if entry_is_installed {
                                                "Update / Re-download"
                                            } else {
                                                "Download recommended"
                                            },
                                            move |this, _, cx| {
                                                if this.translate_progress.is_some() {
                                                    this.show_toast(
                                                        "Another translation download is in progress",
                                                        true,
                                                        cx,
                                                    );
                                                    return;
                                                }
                                                let rec = entry_clone.recommended_download_files();
                                                this.backend.send(BackendCmd::TranslateDownload {
                                                    entry: entry_clone.clone(),
                                                    files: rec,
                                                    models_dir: tdir_dl.clone(),
                                                });
                                            },
                                            cx,
                                        ))
                                    })
                                    .when(active_prog.is_some(), |el| {
                                        el.child(self.danger_btn(
                                            format!("tr-cancel-{}", entry.id),
                                            "Cancel",
                                            |this, _, _| {
                                                this.backend.send(BackendCmd::TranslateCancelDownload);
                                            },
                                            cx,
                                        ))
                                    })
                                    .when(entry_is_installed, |el| {
                                        el.child(self.secondary_btn(
                                            format!("tr-use-{}", entry.id),
                                            if is_selected_manual { "Selected" } else { "Use model" },
                                            move |this, _, cx| {
                                                this.settings.translate_selection_mode =
                                                    TranslateSelectionMode::Manual;
                                                this.settings.translate_manual_model =
                                                    entry_use_id.clone();
                                                this.save_and_sync_settings(cx);
                                                this.backend.send(
                                                    BackendCmd::TranslateReloadEngine {
                                                        models_dir: tdir_use.clone(),
                                                        mode: TranslateSelectionMode::Manual,
                                                        manual_id: entry_use_id.clone(),
                                                    },
                                                );
                                            },
                                            cx,
                                        ))
                                        .child(self.danger_btn(
                                            format!("tr-del-{}", entry.id),
                                            format!("Remove ({})", format_bytes(entry_bytes)),
                                            move |this, _, _| {
                                                this.backend.send(
                                                    BackendCmd::TranslateDeleteModel {
                                                        model_id: entry_del_id.clone(),
                                                        models_dir: tdir_del.clone(),
                                                    },
                                                );
                                            },
                                            cx,
                                        ))
                                    }),
                            ),
                    )
                    .when_some(active_prog, |el, prog| {
                        let frac = if prog.overall_total > 0 {
                            (prog.overall_downloaded as f32 / prog.overall_total as f32)
                                .clamp(0.0, 1.0)
                        } else if prog.file_total > 0 {
                            (prog.file_downloaded as f32 / prog.file_total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let pct = (frac * 100.0) as u32;
                        el.child(
                            div()
                                .w_full()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(pal.accent_bg))
                                .border_1()
                                .border_color(rgb(pal.accent_border))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(pal.accent_text))
                                                .child(format!(
                                                    "{} ({}/{})",
                                                    prog.status, prog.file_index, prog.file_count
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(pal.accent_text))
                                                .child(format!(
                                                    "{pct}% · {} / {}",
                                                    format_bytes(prog.file_downloaded),
                                                    format_bytes(prog.file_total)
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(8.))
                                        .rounded_full()
                                        .bg(rgb(pal.track_bg))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(frac))
                                                .rounded_full()
                                                .bg(rgb(pal.accent)),
                                        ),
                                ),
                        )
                    })
                    .child({
                        let is_expanded = self.expanded_translate_models.contains(&entry.id);
                        let toggle_id = entry.id.clone();
                        let file_count = file_rows.len();
                        let model_folder = translate::model_dir(&tdir_open, &entry.id);
                        let toggle_label = if is_expanded {
                            format!("Hide files ({file_count})")
                        } else {
                            format!("Show files ({file_count})")
                        };
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .pt_1()
                                    .child(self.secondary_btn(
                                        format!("tr-toggle-files-{}", entry.id),
                                        toggle_label,
                                        move |this, _, cx| {
                                            if !this.expanded_translate_models.remove(&toggle_id) {
                                                this.expanded_translate_models
                                                    .insert(toggle_id.clone());
                                            }
                                            cx.notify();
                                        },
                                        cx,
                                    ))
                                    .when(entry_is_installed, |el| {
                                        el.child(self.secondary_btn(
                                            format!("tr-open-{}", entry.id),
                                            "Open model folder",
                                            move |_, _, _| {
                                                let _ = std::fs::create_dir_all(&model_folder);
                                                let _ = std::process::Command::new("explorer")
                                                    .arg(&model_folder)
                                                    .spawn();
                                            },
                                            cx,
                                        ))
                                    }),
                            )
                            .when(is_expanded, |el| {
                                el.child(
                                    div()
                                        .w_full()
                                        .pt_1()
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .children(file_rows),
                                )
                            })
                    }),
            );
        }

        let tdir_top = tdir.clone();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .min_w_0()
            // Hero card
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(rgb(pal.accent))
                    .p_5()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child("Translate Models (Independent Engine)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xe8e4ff))
                                    .child("Download & manage Hugging Face translation models separately from Speech Models for real-time speech translation."),
                            ),
                    )
                    .child(self.btn(
                        "tr-reload-top",
                        "Reload translator",
                        0xffffff,
                        mix_rgb(pal.accent, 0x000000, 0.25),
                        mix_rgb(0xffffff, pal.accent, 0.10),
                        move |this, _, cx| {
                            this.backend.send(BackendCmd::TranslateReloadEngine {
                                models_dir: tdir_top.clone(),
                                mode: this.settings.translate_selection_mode,
                                manual_id: this.settings.translate_manual_model.clone(),
                            });
                            this.show_toast("Reloading translation engine…", false, cx);
                        },
                        cx,
                    )),
            )
            // Storage & Selection Mode card
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(pal.text_primary))
                                            .child("Translation storage & engine status"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "{tdir_display} · {installed_count}/{} model(s) installed ({})",
                                                self.translate_catalog.len(),
                                                format_bytes(total_installed)
                                            )),
                                    ),
                            )
                            .child(self.secondary_btn(
                                "tr-open-root",
                                "Open folder",
                                move |_, _, _| {
                                    let _ = std::fs::create_dir_all(&tdir);
                                    let _ = std::process::Command::new("explorer").arg(&tdir).spawn();
                                },
                                cx,
                            )),
                    )
                    .when_some(self.translate_status.clone(), |el, (_id, name, fmt, ready, note)| {
                        el.child(
                            div()
                                .w_full()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(if ready { pal.ok_bg } else { pal.warn_bg }))
                                .border_1()
                                .border_color(rgb(if ready { pal.ok_border } else { pal.warn_border }))
                                .text_xs()
                                .text_color(rgb(if ready { pal.ok_text } else { pal.warn_text }))
                                .child(format!("Loaded: {name} ({fmt}) — {note}")),
                        )
                    })
                    .when_some(self.translate_missing.clone(), |el, msg| {
                        el.child(
                            div()
                                .w_full()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(pal.surface_alt))
                                .border_1()
                                .border_color(rgb(pal.surface_border))
                                .text_xs()
                                .text_color(rgb(pal.text_muted))
                                .child(msg),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(self.toggle_chip(
                                "tr-enable-toggle",
                                "Enable real-time translation after transcription",
                                self.settings.translate_enabled,
                                |this, _, cx| {
                                    this.settings.translate_enabled =
                                        !this.settings.translate_enabled;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.pill_btn(
                                "tr-mode-auto",
                                "Auto selection",
                                is_auto,
                                |this, _, cx| {
                                    this.settings.translate_selection_mode =
                                        TranslateSelectionMode::Auto;
                                    this.save_and_sync_settings(cx);
                                    let d = data::effective_translate_models_dir(&this.settings);
                                    this.backend.send(BackendCmd::TranslateReloadEngine {
                                        models_dir: d,
                                        mode: TranslateSelectionMode::Auto,
                                        manual_id: this.settings.translate_manual_model.clone(),
                                    });
                                },
                                cx,
                            ))
                            .child(self.pill_btn(
                                "tr-mode-manual",
                                "Manual selection",
                                !is_auto,
                                |this, _, cx| {
                                    this.settings.translate_selection_mode =
                                        TranslateSelectionMode::Manual;
                                    this.save_and_sync_settings(cx);
                                    let d = data::effective_translate_models_dir(&this.settings);
                                    this.backend.send(BackendCmd::TranslateReloadEngine {
                                        models_dir: d,
                                        mode: TranslateSelectionMode::Manual,
                                        manual_id: this.settings.translate_manual_model.clone(),
                                    });
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(pal.text_muted))
                                            .child(format!(
                                                "Target language (selected: {}):",
                                                self.settings.translate_target_lang.to_uppercase()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(200.))
                                            .max_w(px(340.))
                                            .child(self.translate_lang_search.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .children(lang_pills),
                            ),
                    ),
            )
            .when_some(self.translate_error.clone(), |el, err| {
                el.child(
                    div()
                        .w_full()
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(pal.err_bg))
                        .border_1()
                        .border_color(rgb(pal.err_border))
                        .text_xs()
                        .text_color(rgb(pal.err_text))
                        .child(err),
                )
            })
            .when_some(self.last_translation.clone(), |el, (orig, trans, lang, model)| {
                el.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded_xl()
                        .bg(rgb(pal.ok_bg))
                        .border_1()
                        .border_color(rgb(pal.ok_border))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(pal.ok_text))
                                .child(format!("Last translation ({model} → {lang})")),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(pal.text_primary))
                                .child(trans),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(pal.text_muted))
                                .child(format!("Source: {orig}")),
                        ),
                )
            })
            .children(model_cards)
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let langs = self.installed_languages();
        let devices = self.devices.clone();
        let mut mic_pills = Vec::with_capacity(devices.len());
        for d in devices {
            let active = self.settings.microphone == d;
            let dc = d.clone();
            let short: String = d.chars().take(36).collect();
            mic_pills.push(self.pill_btn(
                format!("set-mic-{short}"),
                short,
                active,
                move |this, _, cx| {
                    this.settings.microphone = dc.clone();
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }
        let mut settings_lang_pills = Vec::with_capacity(langs.len());
        for l in langs {
            let active = self.settings.language_mode.eq_ignore_ascii_case(&l);
            let lc = l.clone();
            settings_lang_pills.push(self.pill_btn(
                format!("set-lang-{l}"),
                l.to_uppercase(),
                active,
                move |this, _, cx| {
                    this.settings.language_mode = lc.clone();
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }
        let mut dur_pills = Vec::with_capacity(5);
        for sec in [0u64, 15, 30, 60, 120] {
            let label = if sec == 0 {
                "Unlimited".to_owned()
            } else {
                format!("{sec}s")
            };
            dur_pills.push(self.pill_btn(
                format!("set-dur-{sec}"),
                label,
                self.settings.max_seconds == sec,
                move |this, _, cx| {
                    this.settings.max_seconds = sec;
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }
        let mut del_pills = Vec::with_capacity(3);
        for m in [
            DeliveryMode::ReviewOnly,
            DeliveryMode::NotepadOnly,
            DeliveryMode::EditableApps,
        ] {
            del_pills.push(self.pill_btn(
                format!("set-del-{:?}", m),
                m.label(),
                self.settings.delivery_mode == m,
                move |this, _, cx| {
                    this.settings.delivery_mode = m;
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            // Microphone picker
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Microphone input"),
                            )
                            .child(self.secondary_btn(
                                "set-refresh-mics",
                                "Refresh devices",
                                |this, _, cx| {
                                    this.backend.send(BackendCmd::RefreshDevices);
                                    this.show_toast("Refreshed audio devices", false, cx);
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .flex_wrap()
                            .child(self.pill_btn(
                                "set-mic-default",
                                "Windows default",
                                self.settings.microphone.is_empty(),
                                |this, _, cx| {
                                    this.settings.microphone.clear();
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .children(mic_pills),
                    ),
            )
            // Language & Recording options
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Recognition & recording"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Default language mode"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(self.pill_btn(
                                        "set-lang-auto",
                                        "Automatic (TinyLID)",
                                        self.settings.language_mode == "auto",
                                        |this, _, cx| {
                                            this.settings.language_mode = "auto".into();
                                            this.save_and_sync_settings(cx);
                                        },
                                        cx,
                                    ))
                                    .children(settings_lang_pills),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Maximum recording duration"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .children(dur_pills),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .flex_wrap()
                            .child(self.toggle_chip(
                                "set-toggle-para",
                                "Paragraph formatting (tinypar)",
                                self.settings.use_paragraph_model,
                                |this, _, cx| {
                                    this.settings.use_paragraph_model =
                                        !this.settings.use_paragraph_model;
                                    this.save_and_sync_settings(cx);
                                    let d = data::effective_models_dir(&this.settings);
                                    this.backend.send(BackendCmd::ReloadEngine {
                                        models_dir: d,
                                        use_para: this.settings.use_paragraph_model,
                                    });
                                },
                                cx,
                            ))
                            .child(self.toggle_chip(
                                "set-toggle-mixed",
                                "Adaptive mixed-language Auto (Arabic + English & all packs)",
                                self.settings.mixed_language,
                                |this, _, cx| {
                                    this.settings.mixed_language = !this.settings.mixed_language;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.toggle_chip(
                                "set-toggle-verify",
                                "Double-check audio after stop (auto-deletes temp file)",
                                self.settings.verify_transcript,
                                |this, _, cx| {
                                    this.settings.verify_transcript =
                                        !this.settings.verify_transcript;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.toggle_chip(
                                "set-toggle-history",
                                "Save transcriptions to local history",
                                self.settings.save_history,
                                |this, _, cx| {
                                    this.settings.save_history = !this.settings.save_history;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            )),
                    ),
            )
            // Hotkey, Overlay & Delivery
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Shortcuts, overlay & delivery"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .flex_wrap()
                            .child(self.toggle_chip(
                                "set-toggle-hk",
                                "Global shortcut active",
                                self.settings.hotkey_enabled,
                                |this, _, cx| {
                                    this.settings.hotkey_enabled = !this.settings.hotkey_enabled;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.toggle_chip(
                                "set-toggle-overlay",
                                "Floating recording overlay pill",
                                self.settings.overlay_enabled,
                                |this, _, cx| {
                                    this.settings.overlay_enabled = !this.settings.overlay_enabled;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.secondary_btn(
                                "set-open-shortcuts",
                                "Customize shortcuts →",
                                |this, _, cx| this.set_page(Page::Shortcuts, cx),
                                cx,
                            )),
                    )
                    .when_some(self.hotkey_error.clone(), |el, e| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(rgb(pal.err_text))
                                .child(format!("Hotkey error: {e}")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child(format!(
                                        "External app delivery (when using {} outside TypeFast)",
                                        self.settings.trigger_shortcut.display_name()
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .children(del_pills),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(pal.text_muted))
                                    .child(format!(
                                        "Password fields and elevated apps are always blocked. Press {} to paste the top pending result.",
                                        self.settings.pending_shortcut.display_name()
                                    )),
                            ),
                    ),
            )
            // Maintenance
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Local data"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(pal.text_muted))
                                    .child(format!("Config: {}", data::app_data_dir().display())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.secondary_btn(
                                "set-open-data",
                                "Open data folder",
                                |this, _, cx| {
                                    let dir = data::app_data_dir();
                                    let _ = std::fs::create_dir_all(&dir);
                                    if let Err(e) =
                                        std::process::Command::new("explorer").arg(&dir).spawn()
                                    {
                                        this.show_toast(
                                            format!("Could not open folder: {e}"),
                                            true,
                                            cx,
                                        );
                                    }
                                },
                                cx,
                            ))
                            .child(self.danger_btn(
                                "set-reset",
                                "Reset defaults",
                                |this, _, cx| {
                                    this.settings = Settings::default();
                                    this.save_and_sync_settings(cx);
                                    this.repo_input.update(cx, |i, cx| {
                                        i.set_text(this.settings.hf_repo.clone(), cx);
                                    });
                                    this.models_dir_input.update(cx, |i, cx| {
                                        i.clear(cx);
                                    });
                                    this.show_toast("Settings reset to defaults", false, cx);
                                },
                                cx,
                            )),
                    ),
            )
    }

    fn render_shortcuts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let capturing_trigger = self.capturing_shortcut == Some(CaptureTarget::Trigger);
        let capturing_pending = self.capturing_shortcut == Some(CaptureTarget::Pending);
        let capturing_translate = self.capturing_shortcut == Some(CaptureTarget::Translate);
        let trigger_name = self.settings.trigger_shortcut.display_name();
        let trigger_mode = self.settings.trigger_shortcut.mode_label();
        let pending_name = self.settings.pending_shortcut.display_name();
        let translate_name = self.settings.translate_shortcut.display_name();
        let translate_target = self.settings.translate_target_lang.to_uppercase();

        let presets: Vec<(&'static str, &'static str, ShortcutSetting)> = vec![
            (
                "preset-rctrl",
                "Right Ctrl (Hold)",
                ShortcutSetting::right_ctrl_hold(),
            ),
            (
                "preset-ctrl-space",
                "Ctrl + Space (Toggle)",
                ShortcutSetting::ctrl_space_toggle(),
            ),
            (
                "preset-alt-space",
                "Alt + Space (Toggle)",
                ShortcutSetting::alt_space_toggle(),
            ),
            (
                "preset-ctrl-shift-d",
                "Ctrl + Shift + D (Toggle)",
                ShortcutSetting::ctrl_shift_d_toggle(),
            ),
            ("preset-f9", "F9 (Toggle)", ShortcutSetting::f9_toggle()),
        ];

        let mut preset_pills = Vec::with_capacity(presets.len());
        for (id, label, spec) in presets {
            let active = self.settings.trigger_shortcut == spec;
            let spec_copy = spec.clone();
            preset_pills.push(self.pill_btn(
                id,
                label,
                active,
                move |this, _, cx| {
                    this.capturing_shortcut = None;
                    this.backend.send(BackendCmd::CancelCapture);
                    let name = spec_copy.display_name();
                    let mode = spec_copy.mode_label();
                    this.settings.trigger_shortcut = spec_copy.clone();
                    this.save_and_sync_settings(cx);
                    this.show_toast(format!("Shortcut set to {name} ({mode})"), false, cx);
                },
                cx,
            ));
        }

        let mut del_pills = Vec::with_capacity(3);
        for m in [
            DeliveryMode::EditableApps,
            DeliveryMode::NotepadOnly,
            DeliveryMode::ReviewOnly,
        ] {
            del_pills.push(self.pill_btn(
                format!("sc-del-{:?}", m),
                m.label(),
                self.settings.delivery_mode == m,
                move |this, _, cx| {
                    this.settings.delivery_mode = m;
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            // Hero overview
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded_xl()
                    .bg(rgb(pal.accent))
                    .p_5()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child("Dictate in any app with a floating pill"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xe8e4ff))
                                    .child(format!(
                                        "Active shortcut: {trigger_name} ({trigger_mode}) · Works globally while TypeFast runs in the background."
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .rounded_full()
                            .bg(if self.hotkey_active && self.settings.hotkey_enabled {
                                rgb(pal.ok_bg)
                            } else {
                                rgb(pal.err_bg)
                            })
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if self.hotkey_active && self.settings.hotkey_enabled {
                                rgb(pal.ok_text)
                            } else {
                                rgb(pal.err_text)
                            })
                            .child(if self.hotkey_active && self.settings.hotkey_enabled {
                                "Listening globally"
                            } else {
                                "Shortcut disabled"
                            }),
                    ),
            )
            // Primary trigger / pill shortcut card
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(if capturing_trigger {
                        rgb(pal.accent)
                    } else {
                        rgb(pal.card_border)
                    })
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Open pill & dictate shortcut"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(pal.text_muted))
                                            .child("Opens the floating pill over any app, transcribes in real time, then pastes directly into your focused input box."),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded_lg()
                                            .bg(rgb(pal.accent_bg))
                                            .border_1()
                                            .border_color(rgb(pal.accent_border))
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(pal.accent_text))
                                            .child(if capturing_trigger {
                                                "Press new keys… (Esc cancels)".to_owned()
                                            } else {
                                                trigger_name.clone()
                                            }),
                                    )
                                    .child(if capturing_trigger {
                                        self.danger_btn(
                                            "sc-cancel-trig",
                                            "Cancel",
                                            |this, _, cx| {
                                                this.capturing_shortcut = None;
                                                this.backend.send(BackendCmd::CancelCapture);
                                                cx.notify();
                                            },
                                            cx,
                                        )
                                    } else {
                                        self.primary_btn(
                                            "sc-record-trig",
                                            "Change shortcut",
                                            |this, _, cx| {
                                                this.capturing_shortcut =
                                                    Some(CaptureTarget::Trigger);
                                                this.backend.send(BackendCmd::BeginCaptureTrigger);
                                                this.show_toast(
                                                    "Press your desired shortcut (e.g. Ctrl+Space). Press Esc to cancel.",
                                                    false,
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    }),
                            ),
                    )
                    // Behavior toggle (Hold vs Toggle pill)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Activation mode:"),
                            )
                            .child(self.pill_btn(
                                "sc-mode-toggle",
                                "Toggle pill (press to start, press again to stop & paste)",
                                self.settings.trigger_shortcut.toggle,
                                |this, _, cx| {
                                    this.settings.trigger_shortcut.toggle = true;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.pill_btn(
                                "sc-mode-hold",
                                "Hold to talk (hold key, release to stop & paste)",
                                !self.settings.trigger_shortcut.toggle,
                                |this, _, cx| {
                                    this.settings.trigger_shortcut.toggle = false;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            )),
                    )
                    // Quick presets
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Quick presets:"),
                            )
                            .child(div().flex().gap_2().flex_wrap().children(preset_pills)),
                    ),
            )
            // Pending paste shortcut card
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(if capturing_pending {
                        rgb(pal.accent)
                    } else {
                        rgb(pal.card_border)
                    })
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Paste pending item shortcut"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(pal.text_muted))
                                    .child("Pastes the top queued transcription (or current editor text) into the focused input box."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(rgb(pal.surface_alt))
                                    .border_1()
                                    .border_color(rgb(pal.surface_border))
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_primary))
                                    .child(if capturing_pending {
                                        "Press new keys…".to_owned()
                                    } else {
                                        pending_name
                                    }),
                            )
                            .child(if capturing_pending {
                                self.danger_btn(
                                    "sc-cancel-pend",
                                    "Cancel",
                                    |this, _, cx| {
                                        this.capturing_shortcut = None;
                                        this.backend.send(BackendCmd::CancelCapture);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            } else {
                                self.secondary_btn(
                                    "sc-record-pend",
                                    "Change",
                                    |this, _, cx| {
                                        this.capturing_shortcut = Some(CaptureTarget::Pending);
                                        this.backend.send(BackendCmd::BeginCapturePending);
                                        this.show_toast(
                                            "Press a chord shortcut (e.g. Ctrl+Shift+Space). Press Esc to cancel.",
                                            false,
                                            cx,
                                        );
                                    },
                                    cx,
                                )
                            }),
                    ),
            )
            // Transcribe + Translate shortcut card (default Shift + Space)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Transcribe + Translate shortcut"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(pal.text_muted))
                                    .child(format!(
                                        "Press to record in the floating pill, press again to transcribe, translate to {translate_target}, and paste automatically. Keeps {trigger_name} untouched."
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(rgb(pal.surface_alt))
                                    .border_1()
                                    .border_color(rgb(pal.surface_border))
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_primary))
                                    .child(if capturing_translate {
                                        "Press new keys…".to_owned()
                                    } else {
                                        translate_name
                                    }),
                            )
                            .child(if capturing_translate {
                                self.danger_btn(
                                    "sc-cancel-trans",
                                    "Cancel",
                                    |this, _, cx| {
                                        this.capturing_shortcut = None;
                                        this.backend.send(BackendCmd::CancelCapture);
                                        cx.notify();
                                    },
                                    cx,
                                )
                            } else {
                                self.secondary_btn(
                                    "sc-record-trans",
                                    "Change",
                                    |this, _, cx| {
                                        this.capturing_shortcut = Some(CaptureTarget::Translate);
                                        this.backend.send(BackendCmd::BeginCaptureTranslate);
                                        this.show_toast(
                                            "Press a chord shortcut (e.g. Shift+Space). Press Esc to cancel.",
                                            false,
                                            cx,
                                        );
                                    },
                                    cx,
                                )
                            }),
                    ),
            )
            // Behavior & Delivery card
            .child(
                div()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(pal.card_bg))
                    .border_1()
                    .border_color(rgb(pal.card_border))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Background pill & direct typing"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_3()
                            .flex_wrap()
                            .child(self.toggle_chip(
                                "sc-toggle-hk",
                                "Enable global shortcuts",
                                self.settings.hotkey_enabled,
                                |this, _, cx| {
                                    this.settings.hotkey_enabled = !this.settings.hotkey_enabled;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            ))
                            .child(self.toggle_chip(
                                "sc-toggle-overlay",
                                "Show floating pill overlay",
                                self.settings.overlay_enabled,
                                |this, _, cx| {
                                    this.settings.overlay_enabled = !this.settings.overlay_enabled;
                                    this.save_and_sync_settings(cx);
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(pal.text_muted))
                                    .child("Where to insert text after speaking:"),
                            )
                            .child(div().flex().gap_2().flex_wrap().children(del_pills)),
                    )
                    .when_some(self.hotkey_error.clone(), |el, e| {
                        el.child(
                            div()
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(pal.err_bg))
                                .text_xs()
                                .text_color(rgb(pal.err_text))
                                .child(format!("Hotkey error: {e}")),
                        )
                    })
                    .child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(pal.surface_alt))
                            .border_1()
                            .border_color(rgb(pal.surface_border))
                            .text_xs()
                            .text_color(rgb(pal.text_secondary))
                            .child(format!(
                                "How it works: 1) Keep TypeFast open or minimized in the background. 2) Click any text box (Notepad, browser, VS Code, chat) and press {trigger_name}. 3) Speak naturally while the pill listens — press again (or release in Hold mode) to double-check and type straight into that app. Press Esc anytime to cancel."
                            )),
                    ),
            )
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let dark = pal.dark;
        let card_bg = pal.card_bg;
        let card_border = pal.card_border;
        let sub_text = pal.text_muted;
        let pill_base = pill_theme_by_id(&self.settings.pill_theme);
        let accent = pal.accent;

        let mut pill_cards = Vec::with_capacity(PILL_THEMES.len());
        for preset in PILL_THEMES {
            let selected = self.settings.pill_theme == preset.id;
            let pid = preset.id;
            let p_accent = preset.accent;
            let p_name = preset.name;
            pill_cards.push(
                div()
                    .id(ElementId::Name(format!("pill-theme-{pid}").into()))
                    .w(px(178.))
                    .p_3()
                    .rounded_xl()
                    .cursor_pointer()
                    .bg(rgb(card_bg))
                    .border_2()
                    .border_color(rgb(if selected { accent } else { card_border }))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .h(px(36.))
                            .rounded_full()
                            .bg(rgb(preset.bg_dark))
                            .border_1()
                            .border_color(rgb(p_accent))
                            .px_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(10.))
                                            .h(px(10.))
                                            .rounded_full()
                                            .bg(rgb(p_accent)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(preset.text_on_bg))
                                            .child("Listening…"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(preset.muted_on_bg))
                                    .child("00:05"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(p_name),
                            )
                            .when(selected, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(accent))
                                        .child("Active"),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.pill_theme = pid.into();
                        this.settings.accent_rgb = p_accent;
                        this.save_and_sync_settings(cx);
                        this.show_toast(format!("Floating pill theme: {p_name}"), false, cx);
                    })),
            );
        }

        let mut accent_swatches = Vec::with_capacity(PILL_THEMES.len());
        for preset in PILL_THEMES {
            let selected = self.settings.accent_rgb == preset.accent;
            let color = preset.accent;
            let name = preset.name;
            accent_swatches.push(
                div()
                    .id(ElementId::Name(format!("accent-swatch-{}", preset.id).into()))
                    .w(px(34.))
                    .h(px(34.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgb(color))
                    .border_2()
                    .border_color(rgb(if selected {
                        if dark { 0xffffff } else { 0x111827 }
                    } else {
                        card_border
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.accent_rgb = color;
                        this.save_and_sync_settings(cx);
                        this.show_toast(format!("Accent color: {name}"), false, cx);
                    })),
            );
        }

        let mut width_pills = Vec::with_capacity(4);
        for (id, label, w) in [
            ("pill-w-compact", "Compact (220px)", 220i32),
            ("pill-w-medium", "Medium (340px)", 340),
            ("pill-w-wide", "Wide (420px)", 420),
            ("pill-w-xwide", "Extra Wide (520px)", 520),
        ] {
            width_pills.push(self.pill_btn(
                id,
                label,
                self.settings.pill_width == w,
                move |this, _, cx| {
                    this.settings.pill_width = w;
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        let mut height_pills = Vec::with_capacity(3);
        for (id, label, h) in [
            ("pill-h-slim", "Slim (44px)", 44i32),
            ("pill-h-reg", "Regular (52px)", 52),
            ("pill-h-tall", "Tall (62px)", 62),
        ] {
            height_pills.push(self.pill_btn(
                id,
                label,
                self.settings.pill_height == h,
                move |this, _, cx| {
                    this.settings.pill_height = h;
                    this.save_and_sync_settings(cx);
                },
                cx,
            ));
        }

        let is_waveform = self.settings.pill_display_mode == PillDisplayMode::Waveform;
        let preview_w = self.settings.pill_width.clamp(160, 560) as f32;
        let preview_h = self.settings.pill_height.clamp(38, 72) as f32;
        let wave_preview_heights: [f32; 14] = [8., 14., 22., 16., 28., 20., 30., 18., 26., 14., 22., 12., 16., 8.];

        div()
            .flex()
            .flex_col()
            .gap_4()
            .w_full()
            .min_w_0()
            // Light / Dark Mode
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(card_bg))
                    .border_1()
                    .border_color(rgb(card_border))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Application theme"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(sub_text))
                                    .child("Switch between Light mode (white) and Dark mode for the TypeFast window."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                div()
                                    .id("theme-light-card")
                                    .w(px(210.))
                                    .p_4()
                                    .rounded_xl()
                                    .cursor_pointer()
                                    .bg(rgb(0xffffff))
                                    .border_2()
                                    .border_color(rgb(if !dark { accent } else { card_border }))
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0x252438))
                                            .child("☀  Light mode"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x667085))
                                            .child("Clean white surfaces & crisp contrast"),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.theme_mode = ThemeMode::Light;
                                        this.save_and_sync_settings(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("theme-dark-card")
                                    .w(px(210.))
                                    .p_4()
                                    .rounded_xl()
                                    .cursor_pointer()
                                    .bg(rgb(0x161722))
                                    .border_2()
                                    .border_color(rgb(if dark { accent } else { card_border }))
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xffffff))
                                            .child("🌙  Dark mode"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(0x9aa0b8))
                                            .child("Easy on the eyes for late-night typing"),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings.theme_mode = ThemeMode::Dark;
                                        this.save_and_sync_settings(cx);
                                    })),
                            ),
                    ),
            )
            // Floating Pill Theme & Live Preview
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(card_bg))
                    .border_1()
                    .border_color(rgb(card_border))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(200.))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Floating pill theme & colors"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(sub_text))
                                            .child("Pick a style for the floating recording pill window, then customize its accent color."),
                                    ),
                            )
                            .child(self.primary_btn(
                                "app-preview-pill",
                                "Preview floating pill",
                                |this, _, cx| {
                                    this.backend.send(BackendCmd::PreviewOverlay);
                                    this.show_toast("Showing floating pill preview…", false, cx);
                                },
                                cx,
                            )),
                    )
                    // Live inline pill preview
                    .child(
                        div()
                            .w_full()
                            .py_5()
                            .rounded_xl()
                            .bg(rgb(if dark { 0x13141e } else { 0xf4f5f9 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(preview_w))
                                    .h(px(preview_h))
                                    .rounded_full()
                                    .bg(rgb(pill_base.bg_dark))
                                    .border_2()
                                    .border_color(rgb(accent))
                                    .px_5()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .when(!is_waveform, |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_3()
                                                .child(
                                                    div()
                                                        .w(px(12.))
                                                        .h(px(12.))
                                                        .rounded_full()
                                                        .bg(rgb(accent)),
                                                )
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(pill_base.text_on_bg))
                                                        .child("Listening… مرحبا"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(pill_base.muted_on_bg))
                                                .child("00:12"),
                                        )
                                    })
                                    .when(is_waveform, |el| {
                                        el.justify_center().gap_1p5().children(
                                            wave_preview_heights.into_iter().map(|bh| {
                                                let scaled = (bh * (preview_h / 52.0)).clamp(6.0, preview_h - 14.0);
                                                div()
                                                    .w(px(3.5))
                                                    .h(px(scaled))
                                                    .rounded_full()
                                                    .bg(rgb(accent))
                                            }),
                                        )
                                    }),
                            ),
                    )
                    // Display mode: Text vs Waveform only
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(sub_text))
                                    .child("Pill display mode:"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(self.pill_btn(
                                        "pill-mode-text",
                                        "Text & timer",
                                        !is_waveform,
                                        |this, _, cx| {
                                            this.settings.pill_display_mode =
                                                PillDisplayMode::Text;
                                            this.save_and_sync_settings(cx);
                                        },
                                        cx,
                                    ))
                                    .child(self.pill_btn(
                                        "pill-mode-wave",
                                        "Waveform only",
                                        is_waveform,
                                        |this, _, cx| {
                                            this.settings.pill_display_mode =
                                                PillDisplayMode::Waveform;
                                            this.save_and_sync_settings(cx);
                                        },
                                        cx,
                                    )),
                            ),
                    )
                    // Pill width & height controls
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(sub_text))
                                    .child("Floating pill width:"),
                            )
                            .child(div().flex().flex_wrap().gap_2().children(width_pills))
                            .child(
                                div()
                                    .pt_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(sub_text))
                                    .child("Floating pill height:"),
                            )
                            .child(div().flex().flex_wrap().gap_2().children(height_pills)),
                    )
                    .child(div().flex().flex_wrap().gap_3().children(pill_cards))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(sub_text))
                                    .child("Custom accent color:"),
                            )
                            .child(div().flex().flex_wrap().gap_2().children(accent_swatches)),
                    ),
            )
            // Mixed-language Auto mode card
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p_5()
                    .rounded_xl()
                    .bg(rgb(card_bg))
                    .border_1()
                    .border_color(rgb(card_border))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Adaptive mixed-language Auto mode"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(sub_text))
                            .child("When Language is set to Auto, TypeFast splits your speech at natural pauses and runs TinyLID on each segment so Arabic, English, and any other installed pack can be mixed inside one recording."),
                    )
                    .child(self.toggle_chip(
                        "app-toggle-mixed",
                        "Enable mixed-language Auto (Arabic + English & all installed packs)",
                        self.settings.mixed_language,
                        |this, _, cx| {
                            this.settings.mixed_language = !this.settings.mixed_language;
                            this.save_and_sync_settings(cx);
                        },
                        cx,
                    )),
            )
    }

    fn toggle_chip(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        on: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let dark = self.is_dark();
        let track_bg = if on {
            self.settings.accent_rgb
        } else if dark {
            0x393b4d
        } else {
            0xd1d5db
        };
        let label_fg = if dark { 0xe5e7f2 } else { 0x1e2433 };
        let card_bg = if dark { 0x1c1e2d } else { 0xf8f9fc };
        let card_border = if dark { 0x2c2f44 } else { 0xe2e6ee };
        div()
            .id(ElementId::Name(id.into()))
            .px_3()
            .py_2()
            .rounded_xl()
            .cursor_pointer()
            .border_1()
            .border_color(rgb(card_border))
            .bg(rgb(card_bg))
            .flex()
            .items_center()
            .gap_2p5()
            .child(
                // Apple-style pill toggle switch
                div()
                    .relative()
                    .w(px(38.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(rgb(track_bg))
                    .flex_shrink_0()
                    .child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .left(if on { px(18.) } else { px(2.) })
                            .w(px(18.))
                            .h(px(18.))
                            .rounded_full()
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgba(0x00000018)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(label_fg))
                    .child(label),
            )
            .on_click(cx.listener(move |this, _, w, cx| on_click(this, w, cx)))
    }
}

impl Render for TypeFast {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let app_bg = pal.app_bg;
        let sidebar_bg = pal.sidebar_bg;
        let sidebar_border = pal.sidebar_border;
        let text_primary = pal.text_primary;
        let text_muted = pal.text_muted;
        let private_bg = pal.surface_alt;
        let private_border = pal.surface_border;

        let (page_title, page_sub) = match self.page {
            Page::Dashboard => ("Dashboard", "Local voice typing powered by TinyASR & HuggingFace."),
            Page::Editor => ("Dictation editor", "Speak naturally. Edit before you copy or paste."),
            Page::Files => (
                "Audio files",
                "Import WAV, MP3, AAC, M4A, FLAC, OGG & more with timestamps and TXT/SRT/JSON export.",
            ),
            Page::History => ("History", "Searchable local transcriptions stored on this device."),
            Page::Models => (
                "Speech models",
                "Discover, download, verify, and load TinyASR packs from HuggingFace.",
            ),
            Page::TranslateModels => (
                "Translate models",
                "Manage HY-MT1.5-1.8B (GGUF), M2M100-418M (ONNX) & NLLB-200-distilled-600M (ONNX) independently.",
            ),
            Page::Shortcuts => (
                "Shortcuts",
                "Customize global hotkeys to open the floating pill and type in any app.",
            ),
            Page::Appearance => (
                "Appearance",
                "Light & dark themes, floating pill colors, and mixed-language Auto mode.",
            ),
            Page::Settings => ("Settings", "Microphone, language, recording, and privacy."),
        };
        let pending_badge = (!self.pending_items.is_empty()).then(|| self.pending_items.len().to_string());
        let history_badge = (self.history_count > 0).then(|| self.history_count.to_string());

        div()
            .size_full()
            .bg(rgb(app_bg))
            .flex()
            .text_color(rgb(text_primary))
            // Sidebar
            .child(
                div()
                    .w(px(236.))
                    .flex_shrink_0()
                    .h_full()
                    .bg(rgb(sidebar_bg))
                    .border_r_1()
                    .border_color(rgb(sidebar_border))
                    .px_4()
                    .py_6()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .px_3()
                            .pb_5()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(text_primary))
                                    .child("TYPEFAST"),
                            )
                            .child(
                                div()
                                    .pt_1()
                                    .text_xs()
                                    .text_color(rgb(text_muted))
                                    .child("LOCAL VOICE TYPING"),
                            ),
                    )
                    .child(self.nav_item("nav-dash", "Dashboard", Page::Dashboard, pending_badge, cx))
                    .child(self.nav_item("nav-editor", "Dictation editor", Page::Editor, None, cx))
                    .child(self.nav_item("nav-files", "Audio files", Page::Files, None, cx))
                    .child(self.nav_item("nav-history", "History", Page::History, history_badge, cx))
                    .child(self.nav_item("nav-models", "Speech models", Page::Models, None, cx))
                    .child(self.nav_item("nav-translate-models", "Translate models", Page::TranslateModels, None, cx))
                    .child(self.nav_item("nav-shortcuts", "Shortcuts", Page::Shortcuts, None, cx))
                    .child(self.nav_item("nav-appearance", "Appearance", Page::Appearance, None, cx))
                    .child(self.nav_item("nav-settings", "Settings", Page::Settings, None, cx))
                    .child(
                        div()
                            .mt_auto()
                            .p_3()
                            .rounded_lg()
                            .bg(rgb(private_bg))
                            .border_1()
                            .border_color(rgb(private_border))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Private by default"),
                            )
                            .child(
                                div()
                                    .pt_1()
                                    .text_xs()
                                    .text_color(rgb(text_muted))
                                    .child("Audio stays on this device. Models download only when you ask."),
                            ),
                    ),
            )
            // Main scrollable content column
            .child(
                div()
                    .id("main-scroll")
                    .track_scroll(&self.main_scroll)
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .px_8()
                    .py_7()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child({
                        let vp_capture = self.main_scroll_bounds.clone();
                        canvas(
                            move |bounds, _, _| {
                                vp_capture.set(bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                    })
                    // Header
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(200.))
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_weight(FontWeight::BOLD)
                                            .child(page_title),
                                    )
                                    .child(
                                        div()
                                            .pt_1()
                                            .text_sm()
                                            .text_color(rgb(text_muted))
                                            .child(page_sub),
                                    ),
                            )
                            .child(div().flex_shrink_0().child(self.status_badge())),
                    )
                    // Toast feedback banner
                    .when_some(self.toast.as_ref(), |el, t| {
                        el.child(
                            div()
                                .w_full()
                                .px_4()
                                .py_2p5()
                                .rounded_lg()
                                .border_1()
                                .border_color(if t.is_error {
                                    rgb(pal.err_border)
                                } else {
                                    rgb(pal.ok_border)
                                })
                                .bg(if t.is_error {
                                    rgb(pal.err_bg)
                                } else {
                                    rgb(pal.ok_bg)
                                })
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if t.is_error {
                                    rgb(pal.err_text)
                                } else {
                                    rgb(pal.ok_text)
                                })
                                .child(t.message.clone()),
                        )
                    })
                    // Active page
                    .when(self.page == Page::Dashboard, |el| {
                        el.child(self.render_dashboard(cx))
                    })
                    .when(self.page == Page::Editor, |el| {
                        el.child(self.render_editor(cx))
                    })
                    .when(self.page == Page::Files, |el| {
                        el.child(self.render_files(cx))
                    })
                    .when(self.page == Page::History, |el| {
                        el.child(self.render_history(cx))
                    })
                    .when(self.page == Page::Models, |el| {
                        el.child(self.render_models(cx))
                    })
                    .when(self.page == Page::TranslateModels, |el| {
                        el.child(self.render_translate_models(cx))
                    })
                    .when(self.page == Page::Shortcuts, |el| {
                        el.child(self.render_shortcuts(cx))
                    })
                    .when(self.page == Page::Appearance, |el| {
                        el.child(self.render_appearance(cx))
                    })
                    .when(self.page == Page::Settings, |el| {
                        el.child(self.render_settings(cx))
                    }),
            )
            // Floating Find-in-transcript pill when scrolled past the inline search bar
            .when(self.page == Page::Files && self.file_transcript.is_some(), |el| {
                let sbar = self.file_search_bar_bounds.get();
                let vp = self.main_scroll.bounds();
                let vp_top: f32 = vp.origin.y.into();
                let bar_bottom: f32 = (sbar.origin.y + sbar.size.height).into();
                let scrolled_past =
                    bar_bottom > 1.0 && vp_top > 0.0 && bar_bottom < vp_top + 10.0;
                let scroll_y: f32 = self.main_scroll.offset().y.into();
                let query = self.file_search_input.read(cx).text().to_owned();
                let show_float = scrolled_past || (scroll_y < -280.0 && !query.trim().is_empty());
                if !show_float {
                    return el;
                }
                let matches = self.file_search_matches(&query);
                let count = matches.len();
                let active = if count > 0 {
                    self.file_search_active_match.min(count - 1) + 1
                } else {
                    0
                };
                let label = if query.trim().is_empty() {
                    "Find".to_owned()
                } else if count == 0 {
                    format!("“{}” · 0", query.trim())
                } else {
                    format!("“{}” · {active}/{count}", query.trim())
                };
                el.child(
                    div()
                        .absolute()
                        .top(px(18.))
                        .right(px(30.))
                        .px_3()
                        .py_2()
                        .rounded_full()
                        .bg(rgba(if pal.dark {
                            (0x181a24u32 << 8) | 0xf2
                        } else {
                            (0xffffffu32 << 8) | 0xf5
                        }))
                        .border_1()
                        .border_color(rgb(if count > 0 {
                            pal.accent
                        } else {
                            pal.card_border
                        }))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(pal.text_primary))
                                .child(label),
                        )
                        .child(self.chevron_btn(
                            "float-search-prev",
                            true,
                            |this, _, _, cx| {
                                this.jump_file_search_match(-1, cx);
                            },
                            cx,
                        ))
                        .child(self.chevron_btn(
                            "float-search-next",
                            false,
                            |this, _, _, cx| {
                                this.jump_file_search_match(1, cx);
                            },
                            cx,
                        ))
                        .child(self.secondary_btn(
                            "float-search-top",
                            "Top",
                            |this, _, cx| {
                                this.main_scroll.set_offset(point(px(0.), px(0.)));
                                cx.notify();
                            },
                            cx,
                        )),
                )
            })
    }
}

fn stat_card(title: &'static str, value: &str, pal: Palette) -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(160.))
        .p_4()
        .rounded_xl()
        .bg(rgb(pal.card_bg))
        .border_1()
        .border_color(rgb(pal.card_border))
        .child(div().text_xs().text_color(rgb(pal.text_muted)).child(title))
        .child(
            div()
                .pt_2()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(pal.text_primary))
                .child(value.to_owned()),
        )
}

fn main() {
    application().run(|cx: &mut App| {
        text_input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1180.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("TaypFast".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                // Closing the main window hides it to the system tray instead of exiting,
                // keeping the global shortcut and floating pill working in the background.
                window.on_window_should_close(cx, |_win, _cx| {
                    typefast_windows::tray::hide_main_window();
                    false
                });
                cx.new(TypeFast::new)
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
