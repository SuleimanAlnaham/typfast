use crate::data::{self, DeliveryMode, Settings, ShortcutSetting};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
use typefast_speech::{
    audio,
    engine::{self, Engine},
    hub::{self, DownloadProgress, HubCatalog, HubFile},
    translate::{
        self, TranslateCatalogEntry, TranslateDownloadProgress, TranslateFile,
        TranslateSelectionMode, TranslationEngine,
    },
};
use typefast_windows::{hotkey, overlay, target, tray};

#[derive(Debug, Clone)]
pub enum BackendCmd {
    ReloadEngine {
        models_dir: PathBuf,
        use_para: bool,
    },
    RefreshDevices,
    StartRecording {
        from_hotkey: bool,
    },
    ToggleRecordingFromHotkey,
    ToggleTranslateRecordingFromHotkey,
    StopRecording,
    CancelRecording,
    #[allow(dead_code)]
    TranscribeFileDetailed {
        path: PathBuf,
    },
    LoadAudioFile {
        path: PathBuf,
    },
    TranscribeAudioRange {
        start_s: f32,
        end_s: f32,
        preset: engine::TranscriptionPreset,
    },
    AudioPlay {
        start_s: f32,
        end_s: f32,
        volume: f32,
    },
    AudioPause,
    AudioClear,
    AudioSeek {
        secs: f32,
    },
    AudioSetVolume {
        volume: f32,
    },
    SaveExportFile {
        default_name: String,
        extension: String,
        filter: String,
        content: String,
    },
    FetchCatalog {
        repo: String,
        models_dir: PathBuf,
    },
    DownloadFiles {
        repo: String,
        revision: String,
        files: Vec<HubFile>,
        models_dir: PathBuf,
    },
    CancelDownload,
    DeleteModel {
        models_dir: PathBuf,
        filename: String,
    },
    // Independent Translate Models lifecycle & Hugging Face integration
    TranslateFetchCatalog {
        model_id: String,
        models_dir: PathBuf,
    },
    TranslateDownload {
        entry: TranslateCatalogEntry,
        files: Vec<TranslateFile>,
        models_dir: PathBuf,
    },
    TranslateCancelDownload,
    TranslateDeleteModel {
        model_id: String,
        models_dir: PathBuf,
    },
    TranslateReloadEngine {
        models_dir: PathBuf,
        mode: TranslateSelectionMode,
        manual_id: String,
    },
    TranslateText {
        text: String,
        target_lang: String,
    },
    TranslateFileTranscript {
        filename: String,
        transcript: engine::FileTranscript,
        target_lang: String,
    },
    UpdateSettings(Settings),
    DeliverText {
        text: String,
    },
    PickWavAndTranscribe,
    BeginCaptureTrigger,
    BeginCapturePending,
    BeginCaptureTranslate,
    CancelCapture,
    PreviewOverlay,
}

#[derive(Debug, Clone)]
pub enum BackendEvent {
    DevicesUpdated(Vec<String>),
    EngineLoading,
    EngineReady {
        packs: Vec<String>,
        languages: Vec<String>,
        has_para: bool,
        skipped: Vec<(String, String)>,
        load_ms: u64,
    },
    EngineMissing {
        message: String,
    },
    RecordingStarted,
    RecordingTick {
        elapsed_secs: f32,
        level: f32,
        language: Option<String>,
        partial: String,
        finalizing: bool,
        verifying: bool,
    },
    TranscriptReady {
        text: String,
        language: String,
        score: Option<f32>,
        duration_s: f32,
        source: String,
        from_hotkey: bool,
        delivered: String,
        queued_pending: bool,
        verified: bool,
    },
    RecordingStopped {
        reason: Option<String>,
    },
    CatalogFetching,
    CatalogLoaded(HubCatalog),
    CatalogError(String),
    DownloadProgress(DownloadProgress),
    DownloadFinished {
        installed: Vec<String>,
    },
    DownloadError(String),
    ModelDeleted(String),
    HotkeyStatus {
        active: bool,
        error: Option<String>,
    },
    CapturedTrigger(ShortcutSetting),
    CapturedPending(ShortcutSetting),
    CapturedTranslate(ShortcutSetting),
    Toast {
        message: String,
        is_error: bool,
    },
    PendingPasteRequested,
    TrayOpenRequested,
    TrayQuitRequested,
    FileTranscribeStarted {
        filename: String,
    },
    FileTranscribeProgress {
        fraction: f32,
        status: String,
    },
    FileTranscribeDone {
        filename: String,
        transcript: engine::FileTranscript,
    },
    FileTranscribeError(String),
    AudioFileLoading {
        filename: String,
    },
    AudioFileLoaded {
        filename: String,
        duration_s: f32,
        peaks: Vec<f32>,
    },
    AudioPlaybackTick {
        playing: bool,
        position_s: f32,
    },
    // Independent Translate Models events
    TranslateCatalogFetching {
        model_id: String,
    },
    TranslateCatalogLoaded(TranslateCatalogEntry),
    TranslateCatalogError {
        model_id: String,
        error: String,
    },
    TranslateDownloadProgress(TranslateDownloadProgress),
    TranslateDownloadFinished {
        model_id: String,
        installed: Vec<String>,
    },
    TranslateDownloadError {
        model_id: String,
        error: String,
    },
    TranslateModelDeleted(String),
    TranslateEngineReady {
        model_id: String,
        model_name: String,
        format: String,
        runtime_ready: bool,
        note: String,
    },
    TranslateEngineMissing {
        message: String,
    },
    TranslationReady {
        original: String,
        translated: String,
        target_lang: String,
        model_name: String,
    },
    TranslationError {
        error: String,
    },
}

pub struct Backend {
    cmd_tx: mpsc::Sender<BackendCmd>,
    pub event_rx: gpui_channel::Receiver<BackendEvent>,
}

pub mod gpui_channel {
    use std::sync::mpsc;

    pub struct Receiver<T>(pub mpsc::Receiver<T>);

    impl<T> Receiver<T> {
        pub fn drain(&self) -> Vec<T> {
            let mut out = Vec::new();
            while let Ok(item) = self.0.try_recv() {
                out.push(item);
            }
            out
        }
    }
}

fn push_hotkey_config(settings: &Settings) {
    hotkey::set_config(hotkey::HookConfig {
        trigger: settings.trigger_shortcut.to_spec(),
        pending: settings.pending_shortcut.to_spec(),
        translate: settings.translate_shortcut.to_spec(),
    });
}

pub fn spawn(initial_settings: Settings) -> Backend {
    let (cmd_tx, cmd_rx) = mpsc::channel::<BackendCmd>();
    let (evt_tx, evt_rx) = mpsc::channel::<BackendEvent>();

    let cmd_tx_hotkey = cmd_tx.clone();
    let evt_tx_worker = evt_tx.clone();

    thread::Builder::new()
        .name("typefast-coordinator".into())
        .spawn(move || {
            let emit = |e: BackendEvent| {
                let _ = evt_tx_worker.send(e);
            };

            // Clean up any leftover temp verification audio from prior crashes
            engine::cleanup_temp_audio(&data::temp_audio_dir());

            let mut settings = initial_settings;
            push_hotkey_config(&settings);
            overlay::set_theme(settings.overlay_theme());

            let engine: Arc<Mutex<Option<Arc<Engine>>>> = Arc::new(Mutex::new(None));
            let translate_engine: Arc<Mutex<Option<Arc<TranslationEngine>>>> =
                Arc::new(Mutex::new(None));
            let translate_download_cancel = Arc::new(AtomicBool::new(false));
            let loaded_audio: Arc<Mutex<Option<(String, Arc<Vec<f32>>)>>> =
                Arc::new(Mutex::new(None));
            let audio_player: Arc<Mutex<Option<audio::AudioPlayer>>> =
                Arc::new(Mutex::new(None));
            let recording_active = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::new(AtomicBool::new(false));
            let cancel_flag = Arc::new(AtomicBool::new(false));
            let download_cancel = Arc::new(AtomicBool::new(false));
            let mut _hook: Option<hotkey::Hook> = None;

            // Background playhead poller for the interactive Audio Files timeline.
            // Sleeps gently and only emits events while playing or on stop edge.
            {
                let ap = audio_player.clone();
                let tx_ap = evt_tx_worker.clone();
                thread::Builder::new()
                    .name("typefast-audio-playhead".into())
                    .spawn(move || {
                        let mut was_playing = false;
                        loop {
                            let state = ap
                                .lock()
                                .unwrap()
                                .as_ref()
                                .map(|p| (p.is_playing(), p.position_s()));
                            if let Some((playing, pos)) = state {
                                if playing || was_playing {
                                    let _ = tx_ap.send(BackendEvent::AudioPlaybackTick {
                                        playing,
                                        position_s: pos,
                                    });
                                    was_playing = playing;
                                }
                                thread::sleep(std::time::Duration::from_millis(if playing {
                                    40
                                } else {
                                    180
                                }));
                            } else {
                                was_playing = false;
                                thread::sleep(std::time::Duration::from_millis(250));
                            }
                        }
                    })
                    .ok();
            }

            let (hk_tx, hk_rx) = mpsc::channel::<hotkey::Event>();
            let rec_flag_hk = recording_active.clone();
            let sync_hotkey = |enabled: bool, hook_slot: &mut Option<hotkey::Hook>| {
                if enabled && hook_slot.is_none() {
                    match hotkey::start_with_recording_flag(hk_tx.clone(), rec_flag_hk.clone()) {
                        Ok(h) => {
                            *hook_slot = Some(h);
                            emit(BackendEvent::HotkeyStatus {
                                active: true,
                                error: None,
                            });
                        }
                        Err(e) => {
                            emit(BackendEvent::HotkeyStatus {
                                active: false,
                                error: Some(e.to_string()),
                            });
                        }
                    }
                } else if !enabled && hook_slot.is_some() {
                    *hook_slot = None;
                    emit(BackendEvent::HotkeyStatus {
                        active: false,
                        error: None,
                    });
                }
            };

            let tx_hk_fwd = cmd_tx_hotkey.clone();
            let evt_hk = evt_tx_worker.clone();
            thread::Builder::new()
                .name("typefast-hotkey-router".into())
                .spawn(move || {
                    for ev in hk_rx {
                        match ev {
                            hotkey::Event::RightCtrl(_, true) => {
                                let _ = tx_hk_fwd.send(BackendCmd::StartRecording {
                                    from_hotkey: true,
                                });
                            }
                            hotkey::Event::RightCtrl(_, false) => {
                                let _ = tx_hk_fwd.send(BackendCmd::StopRecording);
                            }
                            hotkey::Event::TriggerToggle => {
                                let _ = tx_hk_fwd.send(BackendCmd::ToggleRecordingFromHotkey);
                            }
                            hotkey::Event::TranslateToggle => {
                                let _ =
                                    tx_hk_fwd.send(BackendCmd::ToggleTranslateRecordingFromHotkey);
                            }
                            hotkey::Event::Cancel => {
                                let _ = tx_hk_fwd.send(BackendCmd::CancelRecording);
                            }
                            hotkey::Event::Pending => {
                                let _ = evt_hk.send(BackendEvent::PendingPasteRequested);
                            }
                            hotkey::Event::CapturedTrigger(spec) => {
                                let _ = evt_hk.send(BackendEvent::CapturedTrigger(
                                    ShortcutSetting::from_spec(&spec),
                                ));
                            }
                            hotkey::Event::CapturedPending(spec) => {
                                let _ = evt_hk.send(BackendEvent::CapturedPending(
                                    ShortcutSetting::from_spec(&spec),
                                ));
                            }
                            hotkey::Event::CapturedTranslate(spec) => {
                                let _ = evt_hk.send(BackendEvent::CapturedTranslate(
                                    ShortcutSetting::from_spec(&spec),
                                ));
                            }
                        }
                    }
                })
                .ok();

            sync_hotkey(settings.hotkey_enabled, &mut _hook);

            // Start native Windows system tray icon so closing the main window keeps TypeFast
            // running cleanly in the background.
            let (tray_tx, tray_rx) = mpsc::channel::<tray::TrayEvent>();
            tray::start(tray_tx);
            let tx_tray_cmd = cmd_tx_hotkey.clone();
            let evt_tray = evt_tx_worker.clone();
            thread::Builder::new()
                .name("typefast-tray-router".into())
                .spawn(move || {
                    for ev in tray_rx {
                        match ev {
                            tray::TrayEvent::Open => {
                                let _ = evt_tray.send(BackendEvent::TrayOpenRequested);
                            }
                            tray::TrayEvent::ToggleRecord => {
                                let _ = tx_tray_cmd.send(BackendCmd::ToggleRecordingFromHotkey);
                            }
                            tray::TrayEvent::Quit => {
                                let _ = evt_tray.send(BackendEvent::TrayQuitRequested);
                            }
                        }
                    }
                })
                .ok();

            let spawn_load_engine = |dir: PathBuf,
                                     use_para: bool,
                                     slot: Arc<Mutex<Option<Arc<Engine>>>>,
                                     tx: mpsc::Sender<BackendEvent>| {
                let _ = tx.send(BackendEvent::EngineLoading);
                thread::spawn(move || {
                    let t0 = Instant::now();
                    match Engine::load_dynamic(&dir, use_para) {
                        Ok(eng) => {
                            // Warm up thread pools, VAD & TinyLID so the very first dictation works instantly
                            eng.warmup();
                            let packs = eng.loaded_pack_names();
                            let languages = eng.available_languages();
                            let has_para = eng.has_paragraph_model();
                            let skipped = eng.skipped.clone();
                            *slot.lock().unwrap() = Some(Arc::new(eng));
                            let _ = tx.send(BackendEvent::EngineReady {
                                packs,
                                languages,
                                has_para,
                                skipped,
                                load_ms: t0.elapsed().as_millis() as u64,
                            });
                        }
                        Err(e) => {
                            *slot.lock().unwrap() = None;
                            let _ = tx.send(BackendEvent::EngineMissing {
                                message: e.to_string(),
                            });
                        }
                    }
                });
            };

            emit(BackendEvent::DevicesUpdated(audio::list_input_devices()));
            let initial_dir = data::effective_models_dir(&settings);
            spawn_load_engine(
                initial_dir,
                settings.use_paragraph_model,
                engine.clone(),
                evt_tx_worker.clone(),
            );

            let start_recording = |from_hotkey: bool,
                                   translate_after: bool,
                                   settings: &Settings,
                                   engine: &Arc<Mutex<Option<Arc<Engine>>>>,
                                   translate_engine: &Arc<Mutex<Option<Arc<TranslationEngine>>>>,
                                   recording_active: &Arc<AtomicBool>,
                                   stop_flag: &Arc<AtomicBool>,
                                   cancel_flag: &Arc<AtomicBool>| {
                if recording_active.load(Ordering::Acquire) {
                    return;
                }
                let Some(eng) = engine.lock().unwrap().clone() else {
                    emit(BackendEvent::Toast {
                        message: "No speech model loaded yet. Download a pack in Speech Models first.".into(),
                        is_error: true,
                    });
                    if settings.overlay_enabled && from_hotkey {
                        overlay::flash_status("No speech model loaded", true);
                    }
                    return;
                };
                recording_active.store(true, Ordering::Release);
                stop_flag.store(false, Ordering::Release);
                cancel_flag.store(false, Ordering::Release);

                let manual = (settings.language_mode != "auto"
                    && !settings.language_mode.trim().is_empty())
                .then(|| settings.language_mode.clone());
                let device = (!settings.microphone.trim().is_empty())
                    .then(|| settings.microphone.clone());
                let max_seconds = settings.max_seconds;
                let show_overlay = settings.overlay_enabled;
                let delivery_mode = settings.delivery_mode;
                let verify_dir = settings.verify_transcript.then(data::temp_audio_dir);
                let mixed_language = settings.mixed_language;

                let external_origin = from_hotkey && !target::foreground_is_self();
                let captured_target = if external_origin {
                    match delivery_mode {
                        DeliveryMode::ReviewOnly => None,
                        DeliveryMode::NotepadOnly => target::snapshot(),
                        DeliveryMode::EditableApps => target::snapshot_editable(),
                    }
                } else {
                    None
                };

                if show_overlay {
                    overlay::start();
                }
                emit(BackendEvent::RecordingStarted);

                let rec_active = recording_active.clone();
                let st = stop_flag.clone();
                let cn = cancel_flag.clone();
                let tx = evt_tx_worker.clone();
                let tr_eng_slot = translate_engine.clone();
                let tr_target_lang = settings.translate_target_lang.clone();

                thread::Builder::new()
                    .name("typefast-recorder".into())
                    .spawn(move || {
                        let res = (|| -> anyhow::Result<_> {
                            let rec = eng.recording_with_limit(manual.as_deref(), max_seconds)?;
                            audio::live_capture(
                                rec,
                                device.as_deref(),
                                &st,
                                &cn,
                                max_seconds,
                                false,
                                verify_dir.as_deref(),
                                mixed_language,
                                |u| {
                                    if show_overlay {
                                        let msg = if u.verifying {
                                            "Double-checking…"
                                        } else if u.finalizing {
                                            "Processing…"
                                        } else if !u.partial.is_empty() {
                                            &u.partial
                                        } else if let Some(l) = u.language.as_deref() {
                                            l
                                        } else {
                                            "Listening…"
                                        };
                                        overlay::update_with_level(
                                            u.elapsed_secs as u64,
                                            u.level,
                                            msg,
                                            u.finalizing || u.verifying,
                                        );
                                    }
                                    let _ = tx.send(BackendEvent::RecordingTick {
                                        elapsed_secs: u.elapsed_secs,
                                        level: u.level,
                                        language: u.language,
                                        partial: u.partial,
                                        finalizing: u.finalizing,
                                        verifying: u.verifying,
                                    });
                                },
                            )
                        })();

                        rec_active.store(false, Ordering::Release);

                        match res {
                            Ok(report) => {
                                let source_text = report.best_text().trim().to_owned();
                                if source_text.is_empty() {
                                    if show_overlay {
                                        overlay::close();
                                    }
                                    let _ = tx.send(BackendEvent::RecordingStopped {
                                        reason: Some(
                                            "No words recognized. Try speaking closer to the microphone."
                                                .into(),
                                        ),
                                    });
                                    return;
                                }
                                // When triggered with the Transcribe + Translate shortcut (default Shift+Space),
                                // immediately translate using the independent TranslationEngine and paste the result.
                                let mut did_translate = false;
                                let final_text = if translate_after {
                                    if show_overlay {
                                        overlay::update_with_level(
                                            report.seconds as u64,
                                            0.0,
                                            "Translating…",
                                            true,
                                        );
                                    }
                                    let maybe_te = tr_eng_slot.lock().unwrap().clone();
                                    if let Some(te) = maybe_te {
                                        match te.translate(&source_text, &tr_target_lang) {
                                            Ok(translated) => {
                                                did_translate = true;
                                                let _ = tx.send(BackendEvent::TranslationReady {
                                                    original: source_text.clone(),
                                                    translated: translated.clone(),
                                                    target_lang: tr_target_lang.clone(),
                                                    model_name: te.model_name.clone(),
                                                });
                                                translated
                                            }
                                            Err(e) => {
                                                if show_overlay {
                                                    overlay::flash_status("Translation failed", true);
                                                }
                                                let _ = tx.send(BackendEvent::TranslationError {
                                                    error: e.to_string(),
                                                });
                                                let _ = tx.send(BackendEvent::RecordingStopped {
                                                    reason: None,
                                                });
                                                return;
                                            }
                                        }
                                    } else {
                                        if show_overlay {
                                            overlay::flash_status("No translator loaded", true);
                                        }
                                        let _ = tx.send(BackendEvent::TranslationError {
                                            error: "No translation model loaded. Download one in Translate Models.".into(),
                                        });
                                        let _ = tx.send(BackendEvent::RecordingStopped {
                                            reason: None,
                                        });
                                        return;
                                    }
                                } else {
                                    source_text
                                };
                                let mut delivered = "editor".to_owned();
                                let mut queued_pending = false;
                                if external_origin {
                                    let active_tgt = captured_target.or_else(|| match delivery_mode {
                                        DeliveryMode::ReviewOnly => None,
                                        DeliveryMode::NotepadOnly => target::snapshot(),
                                        DeliveryMode::EditableApps => target::snapshot_editable(),
                                    });
                                    if let Some(tgt) = active_tgt {
                                        match target::deliver(tgt, &final_text) {
                                            target::Outcome::Sent => {
                                                delivered = if did_translate {
                                                    "translated".into()
                                                } else {
                                                    "inserted".into()
                                                };
                                                if show_overlay {
                                                    overlay::flash_status(
                                                        if did_translate {
                                                            "Translated ✓"
                                                        } else {
                                                            "Inserted ✓"
                                                        },
                                                        false,
                                                    );
                                                }
                                            }
                                            target::Outcome::Partial => {
                                                delivered = "partial (queued)".into();
                                                queued_pending = true;
                                                if show_overlay {
                                                    overlay::flash_status("Partial — queued", true);
                                                }
                                            }
                                            target::Outcome::Blocked => {
                                                delivered = "pending queue".into();
                                                queued_pending = true;
                                                if show_overlay {
                                                    overlay::flash_status("Saved to queue", false);
                                                }
                                            }
                                        }
                                    } else {
                                        delivered = "pending queue".into();
                                        queued_pending = true;
                                        if show_overlay {
                                            overlay::flash_status("Saved to queue", false);
                                        }
                                    }
                                } else if show_overlay {
                                    overlay::close();
                                }
                                let _ = tx.send(BackendEvent::TranscriptReady {
                                    text: final_text,
                                    language: report.lang,
                                    score: report.score,
                                    duration_s: report.seconds,
                                    source: if from_hotkey { "hotkey" } else { "mic" }.into(),
                                    from_hotkey,
                                    delivered,
                                    queued_pending,
                                    verified: report.verified,
                                });
                            }
                            Err(e) => {
                                if show_overlay {
                                    overlay::close();
                                }
                                let msg = e.to_string();
                                let reason = if msg == "Cancelled" {
                                    Some("Recording cancelled".into())
                                } else {
                                    Some(msg)
                                };
                                let _ = tx.send(BackendEvent::RecordingStopped { reason });
                            }
                        }
                    })
                    .ok();
            };

            for cmd in cmd_rx {
                match cmd {
                    BackendCmd::ReloadEngine {
                        models_dir,
                        use_para,
                    } => {
                        spawn_load_engine(
                            models_dir,
                            use_para,
                            engine.clone(),
                            evt_tx_worker.clone(),
                        );
                    }
                    BackendCmd::RefreshDevices => {
                        emit(BackendEvent::DevicesUpdated(audio::list_input_devices()));
                    }
                    BackendCmd::UpdateSettings(new_settings) => {
                        let hotkey_changed = new_settings.hotkey_enabled != settings.hotkey_enabled;
                        settings = new_settings;
                        push_hotkey_config(&settings);
                        overlay::set_theme(settings.overlay_theme());
                        if hotkey_changed {
                            sync_hotkey(settings.hotkey_enabled, &mut _hook);

            // Start native Windows system tray icon so closing the main window keeps TypeFast
            // running cleanly in the background.
            let (tray_tx, tray_rx) = mpsc::channel::<tray::TrayEvent>();
            tray::start(tray_tx);
            let tx_tray_cmd = cmd_tx_hotkey.clone();
            let evt_tray = evt_tx_worker.clone();
            thread::Builder::new()
                .name("typefast-tray-router".into())
                .spawn(move || {
                    for ev in tray_rx {
                        match ev {
                            tray::TrayEvent::Open => {
                                let _ = evt_tray.send(BackendEvent::TrayOpenRequested);
                            }
                            tray::TrayEvent::ToggleRecord => {
                                let _ = tx_tray_cmd.send(BackendCmd::ToggleRecordingFromHotkey);
                            }
                            tray::TrayEvent::Quit => {
                                let _ = evt_tray.send(BackendEvent::TrayQuitRequested);
                            }
                        }
                    }
                })
                .ok();
                        }
                    }
                    BackendCmd::PreviewOverlay => {
                        let theme = settings.overlay_theme();
                        overlay::set_theme(theme);
                        if matches!(
                            theme.display_mode,
                            typefast_windows::overlay::OverlayDisplayMode::Waveform
                        ) {
                            overlay::start();
                            std::thread::spawn(|| {
                                for i in 0..70u32 {
                                    let t = i as f32 * 0.25;
                                    let lvl = ((t.sin() * 0.5 + 0.5) * 0.72 + 0.08).min(0.95);
                                    overlay::update_with_level(
                                        (i / 20) as u64,
                                        lvl,
                                        "Listening…",
                                        false,
                                    );
                                    std::thread::sleep(std::time::Duration::from_millis(45));
                                }
                                overlay::close();
                            });
                        } else {
                            overlay::flash_status("TypeFast floating pill preview", false);
                        }
                    }
                    BackendCmd::BeginCaptureTrigger => {
                        hotkey::begin_capture_trigger();
                    }
                    BackendCmd::BeginCapturePending => {
                        hotkey::begin_capture_pending();
                    }
                    BackendCmd::BeginCaptureTranslate => {
                        hotkey::begin_capture_translate();
                    }
                    BackendCmd::CancelCapture => {
                        hotkey::cancel_capture();
                    }
                    BackendCmd::StartRecording { from_hotkey } => {
                        start_recording(
                            from_hotkey,
                            false,
                            &settings,
                            &engine,
                            &translate_engine,
                            &recording_active,
                            &stop_flag,
                            &cancel_flag,
                        );
                    }
                    BackendCmd::ToggleRecordingFromHotkey => {
                        if recording_active.load(Ordering::Acquire) {
                            stop_flag.store(true, Ordering::Release);
                        } else {
                            start_recording(
                                true,
                                false,
                                &settings,
                                &engine,
                                &translate_engine,
                                &recording_active,
                                &stop_flag,
                                &cancel_flag,
                            );
                        }
                    }
                    BackendCmd::ToggleTranslateRecordingFromHotkey => {
                        if recording_active.load(Ordering::Acquire) {
                            stop_flag.store(true, Ordering::Release);
                        } else {
                            start_recording(
                                true,
                                true,
                                &settings,
                                &engine,
                                &translate_engine,
                                &recording_active,
                                &stop_flag,
                                &cancel_flag,
                            );
                        }
                    }
                    BackendCmd::StopRecording => {
                        stop_flag.store(true, Ordering::Release);
                    }
                    BackendCmd::CancelRecording => {
                        cancel_flag.store(true, Ordering::Release);
                        stop_flag.store(true, Ordering::Release);
                    }
                    BackendCmd::LoadAudioFile { path } => {
                        let filename = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        let tmp_dir = data::temp_audio_dir();
                        let tx = evt_tx_worker.clone();
                        let loaded_slot = loaded_audio.clone();
                        let player_slot = audio_player.clone();
                        // Pause any previous playback cleanly
                        if let Some(p) = player_slot.lock().unwrap().as_ref() {
                            p.pause();
                        }
                        let _ = tx.send(BackendEvent::AudioFileLoading {
                            filename: filename.clone(),
                        });
                        thread::Builder::new()
                            .name("typefast-audio-loader".into())
                            .spawn(move || match audio::load_audio_file(&path, &tmp_dir) {
                                Ok(raw_samples) => {
                                    let duration_s = raw_samples.len() as f32 / 16_000.0;
                                    let peaks = engine::compute_waveform_peaks(&raw_samples, 140);
                                    let arc_samples = Arc::new(raw_samples);
                                    let player = audio::AudioPlayer::new(arc_samples.clone()).ok();
                                    *loaded_slot.lock().unwrap() =
                                        Some((filename.clone(), arc_samples));
                                    *player_slot.lock().unwrap() = player;
                                    let _ = tx.send(BackendEvent::AudioFileLoaded {
                                        filename,
                                        duration_s,
                                        peaks,
                                    });
                                }
                                Err(e) => {
                                    let msg = format!("Audio file error: {e}");
                                    let _ = tx.send(BackendEvent::FileTranscribeError(msg.clone()));
                                    let _ = tx.send(BackendEvent::Toast {
                                        message: msg,
                                        is_error: true,
                                    });
                                }
                            })
                            .ok();
                    }
                    BackendCmd::TranscribeAudioRange {
                        start_s,
                        end_s,
                        preset,
                    } => {
                        let Some(eng) = engine.lock().unwrap().clone() else {
                            let msg = "No speech model loaded yet. Download a pack first.".to_owned();
                            emit(BackendEvent::FileTranscribeError(msg.clone()));
                            emit(BackendEvent::Toast {
                                message: msg,
                                is_error: true,
                            });
                            continue;
                        };
                        let Some((filename, samples)) = loaded_audio.lock().unwrap().clone() else {
                            let msg = "Load an audio file first.".to_owned();
                            emit(BackendEvent::FileTranscribeError(msg.clone()));
                            emit(BackendEvent::Toast {
                                message: msg,
                                is_error: true,
                            });
                            continue;
                        };
                        let manual = (settings.language_mode != "auto"
                            && !settings.language_mode.trim().is_empty())
                        .then(|| settings.language_mode.clone());
                        let mixed_language = settings.mixed_language;
                        let tx = evt_tx_worker.clone();
                        let _ = tx.send(BackendEvent::FileTranscribeStarted {
                            filename: filename.clone(),
                        });
                        thread::Builder::new()
                            .name("typefast-range-transcribe".into())
                            .spawn(move || {
                                let tx_prog = tx.clone();
                                match eng.transcribe_range_detailed(
                                    &samples,
                                    start_s,
                                    end_s,
                                    manual.as_deref(),
                                    mixed_language,
                                    preset,
                                    |fraction, status| {
                                        let _ = tx_prog.send(BackendEvent::FileTranscribeProgress {
                                            fraction,
                                            status: status.to_owned(),
                                        });
                                    },
                                ) {
                                    Ok(transcript) => {
                                        let _ = tx.send(BackendEvent::FileTranscribeDone {
                                            filename,
                                            transcript,
                                        });
                                    }
                                    Err(e) => {
                                        let msg = format!("Transcription error: {e}");
                                        let _ =
                                            tx.send(BackendEvent::FileTranscribeError(msg.clone()));
                                        let _ = tx.send(BackendEvent::Toast {
                                            message: msg,
                                            is_error: true,
                                        });
                                    }
                                }
                            })
                            .ok();
                    }
                    BackendCmd::AudioPlay {
                        start_s,
                        end_s,
                        volume,
                    } => {
                        if let Some(p) = audio_player.lock().unwrap().as_ref() {
                            p.set_volume(volume);
                            p.play_range(start_s, end_s);
                        }
                    }
                    BackendCmd::AudioPause => {
                        if let Some(p) = audio_player.lock().unwrap().as_ref() {
                            p.pause();
                        }
                    }
                    BackendCmd::AudioClear => {
                        if let Some(p) = audio_player.lock().unwrap().as_ref() {
                            p.pause();
                        }
                        *audio_player.lock().unwrap() = None;
                        *loaded_audio.lock().unwrap() = None;
                    }
                    BackendCmd::AudioSeek { secs } => {
                        if let Some(p) = audio_player.lock().unwrap().as_ref() {
                            p.seek(secs);
                        }
                    }
                    BackendCmd::AudioSetVolume { volume } => {
                        if let Some(p) = audio_player.lock().unwrap().as_ref() {
                            p.set_volume(volume);
                        }
                    }
                    BackendCmd::TranscribeFileDetailed { path } => {
                        let Some(eng) = engine.lock().unwrap().clone() else {
                            let msg = "No speech model loaded yet. Download a pack first.".to_owned();
                            emit(BackendEvent::FileTranscribeError(msg.clone()));
                            emit(BackendEvent::Toast {
                                message: msg,
                                is_error: true,
                            });
                            continue;
                        };
                        let manual = (settings.language_mode != "auto"
                            && !settings.language_mode.trim().is_empty())
                        .then(|| settings.language_mode.clone());
                        let mixed_language = settings.mixed_language;
                        let filename = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        let tmp_dir = data::temp_audio_dir();
                        let tx = evt_tx_worker.clone();
                        let _ = tx.send(BackendEvent::FileTranscribeStarted {
                            filename: filename.clone(),
                        });
                        let _ = tx.send(BackendEvent::FileTranscribeProgress {
                            fraction: 0.02,
                            status: format!("Decoding {filename}…"),
                        });
                        thread::Builder::new()
                            .name("typefast-file-transcribe".into())
                            .spawn(move || {
                                let res = (|| -> anyhow::Result<_> {
                                    let samples = audio::load_audio_file(&path, &tmp_dir)?;
                                    let tx_prog = tx.clone();
                                    eng.transcribe_file_detailed(
                                        &samples,
                                        manual.as_deref(),
                                        mixed_language,
                                        |fraction, status| {
                                            let _ = tx_prog.send(
                                                BackendEvent::FileTranscribeProgress {
                                                    fraction,
                                                    status: status.to_owned(),
                                                },
                                            );
                                        },
                                    )
                                })();
                                match res {
                                    Ok(transcript) => {
                                        let _ = tx.send(BackendEvent::FileTranscribeDone {
                                            filename,
                                            transcript,
                                        });
                                    }
                                    Err(e) => {
                                        let msg = format!("Audio file error: {e}");
                                        let _ = tx.send(BackendEvent::FileTranscribeError(
                                            msg.clone(),
                                        ));
                                        let _ = tx.send(BackendEvent::Toast {
                                            message: msg,
                                            is_error: true,
                                        });
                                    }
                                }
                            })
                            .ok();
                    }
                    BackendCmd::PickWavAndTranscribe => {
                        let tx_cmd = cmd_tx_hotkey.clone();
                        let tx = evt_tx_worker.clone();
                        thread::spawn(move || {
                            let tmp_dir = data::temp_audio_dir();
                            let _ = std::fs::create_dir_all(&tmp_dir);
                            let out_file =
                                tmp_dir.join(format!("picked-{}.txt", std::process::id()));
                            let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.OpenFileDialog
$d.Filter = 'Audio files (*.wav;*.mp3;*.m4a;*.aac;*.ogg;*.opus;*.flac;*.wma;*.webm;*.mp4)|*.wav;*.mp3;*.m4a;*.aac;*.ogg;*.opus;*.flac;*.wma;*.webm;*.mp4|All files (*.*)|*.*'
$d.Title = 'Choose an audio file to transcribe'
if ($d.ShowDialog() -eq 'OK') {
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($env:TYPEFAST_PICK_OUT, $d.FileName, $utf8NoBom)
}
"#;
                            let mut cmd = std::process::Command::new("powershell");
                            cmd.args(["-NoProfile", "-STA", "-Command", script])
                                .env("TYPEFAST_PICK_OUT", out_file.to_string_lossy().as_ref());
                            #[cfg(windows)]
                            {
                                use std::os::windows::process::CommandExt;
                                cmd.creation_flags(0x0800_0000);
                            }
                            let res = cmd.output();
                            match res {
                                Ok(_) => {
                                    if let Ok(raw) = std::fs::read_to_string(&out_file) {
                                        let path = raw.trim().to_owned();
                                        let _ = std::fs::remove_file(&out_file);
                                        if !path.is_empty() {
                                            let _ = tx_cmd.send(BackendCmd::LoadAudioFile {
                                                path: PathBuf::from(path),
                                            });
                                        }
                                    }
                                }
                                Err(e) => {
                                    let _ = std::fs::remove_file(&out_file);
                                    let _ = tx.send(BackendEvent::Toast {
                                        message: format!("Could not open file dialog: {e}"),
                                        is_error: true,
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::SaveExportFile {
                        default_name,
                        extension,
                        filter,
                        content,
                    } => {
                        let tx = evt_tx_worker.clone();
                        thread::spawn(move || {
                            let tmp_dir = data::temp_audio_dir();
                            let _ = std::fs::create_dir_all(&tmp_dir);
                            let out_file =
                                tmp_dir.join(format!("save-{}.txt", std::process::id()));
                            let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.SaveFileDialog
$d.FileName = $env:TYPEFAST_SAVE_NAME
$d.DefaultExt = $env:TYPEFAST_SAVE_EXT
$d.Filter = $env:TYPEFAST_SAVE_FILTER
$d.Title = 'Export transcript'
if ($d.ShowDialog() -eq 'OK') {
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($env:TYPEFAST_SAVE_OUT, $d.FileName, $utf8NoBom)
}
"#;
                            let mut cmd = std::process::Command::new("powershell");
                            cmd.args(["-NoProfile", "-STA", "-Command", script])
                                .env("TYPEFAST_SAVE_OUT", out_file.to_string_lossy().as_ref())
                                .env("TYPEFAST_SAVE_NAME", &default_name)
                                .env("TYPEFAST_SAVE_EXT", &extension)
                                .env("TYPEFAST_SAVE_FILTER", &filter);
                            #[cfg(windows)]
                            {
                                use std::os::windows::process::CommandExt;
                                cmd.creation_flags(0x0800_0000);
                            }
                            let res = cmd.output();
                            match res {
                                Ok(_) => {
                                    if let Ok(raw) = std::fs::read_to_string(&out_file) {
                                        let save_path = raw.trim().to_owned();
                                        let _ = std::fs::remove_file(&out_file);
                                        if !save_path.is_empty() {
                                            match std::fs::write(&save_path, content.as_bytes()) {
                                                Ok(()) => {
                                                    let _ = tx.send(BackendEvent::Toast {
                                                        message: format!("Saved to {save_path}"),
                                                        is_error: false,
                                                    });
                                                }
                                                Err(e) => {
                                                    let _ = tx.send(BackendEvent::Toast {
                                                        message: format!(
                                                            "Could not write file: {e}"
                                                        ),
                                                        is_error: true,
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    let _ = std::fs::remove_file(&out_file);
                                    let _ = tx.send(BackendEvent::Toast {
                                        message: format!("Could not open save dialog: {e}"),
                                        is_error: true,
                                    });
                                }
                            }
                        });
                    }
                    BackendCmd::FetchCatalog { repo, models_dir } => {
                        emit(BackendEvent::CatalogFetching);
                        let tx = evt_tx_worker.clone();
                        thread::spawn(move || match hub::fetch_catalog(&repo, &models_dir) {
                            Ok(cat) => {
                                let _ = tx.send(BackendEvent::CatalogLoaded(cat));
                            }
                            Err(e) => {
                                let _ = tx.send(BackendEvent::CatalogError(e.to_string()));
                            }
                        });
                    }
                    BackendCmd::DownloadFiles {
                        repo,
                        revision,
                        files,
                        models_dir,
                    } => {
                        download_cancel.store(false, Ordering::Release);
                        let cancel = download_cancel.clone();
                        let tx = evt_tx_worker.clone();
                        let tx_cmd = cmd_tx_hotkey.clone();
                        let use_para = settings.use_paragraph_model;
                        thread::Builder::new()
                            .name("typefast-downloader".into())
                            .spawn(move || {
                                let res = hub::download_files(
                                    &repo,
                                    &revision,
                                    &files,
                                    &models_dir,
                                    &cancel,
                                    |progress| {
                                        let _ = tx.send(BackendEvent::DownloadProgress(progress));
                                    },
                                );
                                match res {
                                    Ok(installed) => {
                                        let _ = tx.send(BackendEvent::DownloadFinished { installed });
                                        let _ = tx_cmd.send(BackendCmd::ReloadEngine {
                                            models_dir,
                                            use_para,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(BackendEvent::DownloadError(e.to_string()));
                                    }
                                }
                            })
                            .ok();
                    }
                    BackendCmd::CancelDownload => {
                        download_cancel.store(true, Ordering::Release);
                    }
                    BackendCmd::DeleteModel {
                        models_dir,
                        filename,
                    } => match hub::delete_model_file(&models_dir, &filename) {
                        Ok(()) => {
                            emit(BackendEvent::ModelDeleted(filename));
                            spawn_load_engine(
                                models_dir,
                                settings.use_paragraph_model,
                                engine.clone(),
                                evt_tx_worker.clone(),
                            );
                        }
                        Err(e) => {
                            emit(BackendEvent::Toast {
                                message: format!("Could not remove model: {e}"),
                                is_error: true,
                            });
                        }
                    },
                    BackendCmd::TranslateFetchCatalog {
                        model_id,
                        models_dir,
                    } => {
                        emit(BackendEvent::TranslateCatalogFetching {
                            model_id: model_id.clone(),
                        });
                        let tx = evt_tx_worker.clone();
                        thread::Builder::new()
                            .name("taypfast-translate-fetch".into())
                            .spawn(move || match translate::fetch_model_catalog(&model_id, &models_dir) {
                                Ok(entry) => {
                                    let _ = tx.send(BackendEvent::TranslateCatalogLoaded(entry));
                                }
                                Err(e) => {
                                    let _ = tx.send(BackendEvent::TranslateCatalogError {
                                        model_id,
                                        error: e.to_string(),
                                    });
                                }
                            })
                            .ok();
                    }
                    BackendCmd::TranslateDownload {
                        entry,
                        files,
                        models_dir,
                    } => {
                        translate_download_cancel.store(false, Ordering::Release);
                        let cancel = translate_download_cancel.clone();
                        let tx = evt_tx_worker.clone();
                        let tx_cmd = cmd_tx_hotkey.clone();
                        let sel_mode = settings.translate_selection_mode;
                        let manual_id = settings.translate_manual_model.clone();
                        let model_id = entry.id.clone();
                        thread::Builder::new()
                            .name("taypfast-translate-download".into())
                            .spawn(move || {
                                let res = translate::download_model_files(
                                    &entry,
                                    &files,
                                    &models_dir,
                                    &cancel,
                                    |progress| {
                                        let _ = tx.send(BackendEvent::TranslateDownloadProgress(
                                            progress,
                                        ));
                                    },
                                );
                                match res {
                                    Ok(installed) => {
                                        let _ = tx.send(BackendEvent::TranslateDownloadFinished {
                                            model_id,
                                            installed,
                                        });
                                        let _ = tx_cmd.send(BackendCmd::TranslateReloadEngine {
                                            models_dir,
                                            mode: sel_mode,
                                            manual_id,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(BackendEvent::TranslateDownloadError {
                                            model_id,
                                            error: e.to_string(),
                                        });
                                    }
                                }
                            })
                            .ok();
                    }
                    BackendCmd::TranslateCancelDownload => {
                        translate_download_cancel.store(true, Ordering::Release);
                    }
                    BackendCmd::TranslateDeleteModel {
                        model_id,
                        models_dir,
                    } => match translate::delete_model_dir(&models_dir, &model_id) {
                        Ok(()) => {
                            emit(BackendEvent::TranslateModelDeleted(model_id));
                            let _ = cmd_tx_hotkey.send(BackendCmd::TranslateReloadEngine {
                                models_dir,
                                mode: settings.translate_selection_mode,
                                manual_id: settings.translate_manual_model.clone(),
                            });
                        }
                        Err(e) => {
                            emit(BackendEvent::Toast {
                                message: format!("Could not remove translation model: {e}"),
                                is_error: true,
                            });
                        }
                    },
                    BackendCmd::TranslateReloadEngine {
                        models_dir,
                        mode,
                        manual_id,
                    } => {
                        let slot = translate_engine.clone();
                        let tx = evt_tx_worker.clone();
                        thread::Builder::new()
                            .name("taypfast-translate-loader".into())
                            .spawn(move || match TranslationEngine::load(&models_dir, mode, &manual_id) {
                                Ok(te) => {
                                    let ev = BackendEvent::TranslateEngineReady {
                                        model_id: te.model_id.clone(),
                                        model_name: te.model_name.clone(),
                                        format: te.format.label().to_owned(),
                                        runtime_ready: te.runtime_ready(),
                                        note: te.runtime_note(),
                                    };
                                    *slot.lock().unwrap() = Some(Arc::new(te));
                                    let _ = tx.send(ev);
                                }
                                Err(e) => {
                                    *slot.lock().unwrap() = None;
                                    let _ = tx.send(BackendEvent::TranslateEngineMissing {
                                        message: e.to_string(),
                                    });
                                }
                            })
                            .ok();
                    }
                    BackendCmd::TranslateText { text, target_lang } => {
                        let Some(te) = translate_engine.lock().unwrap().clone() else {
                            emit(BackendEvent::TranslationError {
                                error: "No translation model loaded. Download one in Translate Models.".into(),
                            });
                            continue;
                        };
                        let tx = evt_tx_worker.clone();
                        thread::Builder::new()
                            .name("taypfast-translate-run".into())
                            .spawn(move || match te.translate(&text, &target_lang) {
                                Ok(translated) => {
                                    let _ = tx.send(BackendEvent::TranslationReady {
                                        original: text,
                                        translated,
                                        target_lang,
                                        model_name: te.model_name.clone(),
                                    });
                                }
                                Err(e) => {
                                    let _ = tx.send(BackendEvent::TranslationError {
                                        error: e.to_string(),
                                    });
                                }
                            })
                            .ok();
                    }
                    BackendCmd::TranslateFileTranscript {
                        filename,
                        mut transcript,
                        target_lang,
                    } => {
                        let Some(te) = translate_engine.lock().unwrap().clone() else {
                            let msg = "No translation model loaded. Download one in Translate Models.".to_owned();
                            emit(BackendEvent::FileTranscribeError(msg.clone()));
                            emit(BackendEvent::Toast {
                                message: msg,
                                is_error: true,
                            });
                            continue;
                        };
                        let tx = evt_tx_worker.clone();
                        let _ = tx.send(BackendEvent::FileTranscribeStarted {
                            filename: filename.clone(),
                        });
                        let _ = tx.send(BackendEvent::FileTranscribeProgress {
                            fraction: 0.04,
                            status: format!(
                                "Translating {} segment(s) → {}…",
                                transcript.segments.len(),
                                target_lang.to_uppercase()
                            ),
                        });
                        thread::Builder::new()
                            .name("taypfast-file-translate".into())
                            .spawn(move || {
                                let texts: Vec<String> = transcript
                                    .segments
                                    .iter()
                                    .map(|s| s.text.clone())
                                    .collect();
                                let total = texts.len().max(1);
                                let tx_prog = tx.clone();
                                let target_upper = target_lang.to_uppercase();
                                match te.translate_segments_fast(
                                    &texts,
                                    &target_lang,
                                    |done, tot| {
                                        let _ = tx_prog.send(BackendEvent::FileTranscribeProgress {
                                            fraction: 0.06 + 0.92 * (done as f32 / tot.max(1) as f32),
                                            status: format!(
                                                "Translated {done} / {total} segment(s) → {target_upper}…"
                                            ),
                                        });
                                    },
                                ) {
                                    Ok(translated_lines) => {
                                        for (seg, tr_line) in
                                            transcript.segments.iter_mut().zip(translated_lines)
                                        {
                                            seg.text = tr_line;
                                            seg.language = target_lang.clone();
                                        }
                                        transcript.language = target_lang.clone();
                                        transcript.full_text = transcript
                                            .segments
                                            .iter()
                                            .map(|s| s.text.trim())
                                            .filter(|s| !s.is_empty())
                                            .collect::<Vec<_>>()
                                            .join(" ");
                                        let _ = tx.send(BackendEvent::FileTranscribeDone {
                                            filename,
                                            transcript,
                                        });
                                    }
                                    Err(e) => {
                                        let msg = format!("Translation error: {e}");
                                        let _ =
                                            tx.send(BackendEvent::FileTranscribeError(msg.clone()));
                                        let _ = tx.send(BackendEvent::Toast {
                                            message: msg,
                                            is_error: true,
                                        });
                                    }
                                }
                            })
                            .ok();
                    }
                    BackendCmd::DeliverText { text } => {
                        let allow_any = matches!(settings.delivery_mode, DeliveryMode::EditableApps);
                        target::arm_text(text);
                        match target::paste_armed_mode(allow_any) {
                            target::Outcome::Sent => {
                                emit(BackendEvent::Toast {
                                    message: "Inserted text into target window.".into(),
                                    is_error: false,
                                });
                            }
                            target::Outcome::Partial => {
                                emit(BackendEvent::Toast {
                                    message: "Partial insertion — please check target window.".into(),
                                    is_error: true,
                                });
                            }
                            target::Outcome::Blocked => {
                                emit(BackendEvent::Toast {
                                    message: format!(
                                        "Focus your destination window and press {} to paste.",
                                        settings.pending_shortcut.display_name()
                                    ),
                                    is_error: false,
                                });
                            }
                        }
                    }
                }
            }
        })
        .ok();

    Backend {
        cmd_tx,
        event_rx: gpui_channel::Receiver(evt_rx),
    }
}

impl Backend {
    pub fn send(&self, cmd: BackendCmd) {
        let _ = self.cmd_tx.send(cmd);
    }
}
