use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use typefast_windows::{
    hotkey::ShortcutSpec,
    overlay::{OverlayDisplayMode, OverlayTheme},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PillDisplayMode {
    #[default]
    Text,
    Waveform,
}

impl PillDisplayMode {
    pub fn to_overlay(self) -> OverlayDisplayMode {
        match self {
            PillDisplayMode::Text => OverlayDisplayMode::Text,
            PillDisplayMode::Waveform => OverlayDisplayMode::Waveform,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorOption {
    pub id: &'static str,
    pub name: &'static str,
    pub accent: u32,
    pub accent_hover: u32,
    pub bg_dark: u32,
    pub text_on_bg: u32,
    pub muted_on_bg: u32,
}

pub const PILL_THEMES: [ColorOption; 8] = [
    ColorOption {
        id: "violet",
        name: "Royal Violet",
        accent: 0x6655d9,
        accent_hover: 0x5544c7,
        bg_dark: 0x1f1e2e,
        text_on_bg: 0xffffff,
        muted_on_bg: 0xc4c8d0,
    },
    ColorOption {
        id: "ocean",
        name: "Ocean Blue",
        accent: 0x2563eb,
        accent_hover: 0x1d4ed8,
        bg_dark: 0x0f172a,
        text_on_bg: 0xffffff,
        muted_on_bg: 0x94a3b8,
    },
    ColorOption {
        id: "emerald",
        name: "Emerald",
        accent: 0x10b981,
        accent_hover: 0x059669,
        bg_dark: 0x0f201a,
        text_on_bg: 0xffffff,
        muted_on_bg: 0x9fc5b6,
    },
    ColorOption {
        id: "rose",
        name: "Crimson Rose",
        accent: 0xe11d48,
        accent_hover: 0xbe123c,
        bg_dark: 0x241319,
        text_on_bg: 0xffffff,
        muted_on_bg: 0xd4aab5,
    },
    ColorOption {
        id: "amber",
        name: "Warm Amber",
        accent: 0xd97706,
        accent_hover: 0xb45309,
        bg_dark: 0x241b0f,
        text_on_bg: 0xffffff,
        muted_on_bg: 0xd6c3a5,
    },
    ColorOption {
        id: "cyan",
        name: "Electric Cyan",
        accent: 0x06b6d4,
        accent_hover: 0x0891b2,
        bg_dark: 0x0e1d24,
        text_on_bg: 0xffffff,
        muted_on_bg: 0x9cc4d1,
    },
    ColorOption {
        id: "midnight",
        name: "Obsidian Mono",
        accent: 0xe5e7eb,
        accent_hover: 0xd1d5db,
        bg_dark: 0x09090b,
        text_on_bg: 0xffffff,
        muted_on_bg: 0xa1a1aa,
    },
    ColorOption {
        id: "frost",
        name: "Clean Light",
        accent: 0x6655d9,
        accent_hover: 0x5544c7,
        bg_dark: 0xffffff,
        text_on_bg: 0x1e2030,
        muted_on_bg: 0x667085,
    },
];

pub fn pill_theme_by_id(id: &str) -> ColorOption {
    PILL_THEMES
        .iter()
        .copied()
        .find(|p| p.id == id)
        .unwrap_or(PILL_THEMES[0])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DeliveryMode {
    #[default]
    ReviewOnly,
    NotepadOnly,
    EditableApps,
}

impl DeliveryMode {
    pub fn label(self) -> &'static str {
        match self {
            DeliveryMode::ReviewOnly => "Review in app only",
            DeliveryMode::NotepadOnly => "Notepad only (strict)",
            DeliveryMode::EditableApps => "Allow editable apps",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutSetting {
    pub vk: u32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub toggle: bool,
}

impl ShortcutSetting {
    pub fn right_ctrl_hold() -> Self {
        Self::from_spec(&ShortcutSpec::right_ctrl_hold())
    }

    pub fn ctrl_space_toggle() -> Self {
        Self::from_spec(&ShortcutSpec::ctrl_space_toggle())
    }

    pub fn alt_space_toggle() -> Self {
        Self {
            vk: 0x20, // VK_SPACE
            ctrl: false,
            alt: true,
            shift: false,
            win: false,
            toggle: true,
        }
    }

    pub fn ctrl_shift_d_toggle() -> Self {
        Self {
            vk: 0x44, // 'D'
            ctrl: true,
            alt: false,
            shift: true,
            win: false,
            toggle: true,
        }
    }

    pub fn f9_toggle() -> Self {
        Self {
            vk: 0x78, // VK_F9
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            toggle: true,
        }
    }

    pub fn pending_default() -> Self {
        Self::from_spec(&ShortcutSpec::pending_default())
    }

    pub fn translate_default() -> Self {
        Self::from_spec(&ShortcutSpec::translate_default())
    }

    pub fn from_spec(spec: &ShortcutSpec) -> Self {
        Self {
            vk: spec.vk,
            ctrl: spec.ctrl,
            alt: spec.alt,
            shift: spec.shift,
            win: spec.win,
            toggle: spec.toggle,
        }
    }

    pub fn to_spec(&self) -> ShortcutSpec {
        ShortcutSpec {
            vk: self.vk,
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            win: self.win,
            toggle: self.toggle,
        }
    }

    pub fn display_name(&self) -> String {
        self.to_spec().display_name()
    }

    pub fn mode_label(&self) -> &'static str {
        if self.toggle {
            "Toggle pill"
        } else {
            "Hold to talk"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language_mode: String, // "auto" or language code e.g. "ar", "en"
    pub microphone: String,    // empty = Windows default
    pub models_dir: String,    // empty = %LOCALAPPDATA%\TypeFast\models
    pub hf_repo: String,
    pub hotkey_enabled: bool,
    pub overlay_enabled: bool,
    pub use_paragraph_model: bool,
    pub save_history: bool,
    pub verify_transcript: bool, // double-check audio via temp WAV, then auto-delete
    pub mixed_language: bool,    // adaptive Auto mode for Arabic + English speech
    pub delivery_mode: DeliveryMode,
    pub max_seconds: u64, // 0 = Unlimited
    pub trigger_shortcut: ShortcutSetting,
    pub pending_shortcut: ShortcutSetting,
    pub translate_shortcut: ShortcutSetting,
    pub theme_mode: ThemeMode,
    pub pill_theme: String,
    pub accent_rgb: u32,
    pub pill_display_mode: PillDisplayMode,
    pub pill_width: i32,
    pub pill_height: i32,
    // Independent translation model preferences
    pub translate_enabled: bool,
    pub translate_selection_mode: typefast_speech::translate::TranslateSelectionMode,
    pub translate_manual_model: String,
    pub translate_target_lang: String,
    pub translate_models_dir: String,
}

impl Settings {
    pub fn overlay_theme(&self) -> OverlayTheme {
        let base = pill_theme_by_id(&self.pill_theme);
        OverlayTheme {
            bg_rgb: base.bg_dark,
            accent_rgb: self.accent_rgb,
            text_rgb: base.text_on_bg,
            muted_rgb: base.muted_on_bg,
            alpha: 245,
            width: self.pill_width.clamp(160, 640),
            height: self.pill_height.clamp(38, 84),
            display_mode: self.pill_display_mode.to_overlay(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language_mode: "auto".into(),
            microphone: String::new(),
            models_dir: String::new(),
            hf_repo: typefast_speech::hub::DEFAULT_REPO.into(),
            hotkey_enabled: true,
            overlay_enabled: true,
            use_paragraph_model: true,
            save_history: true,
            verify_transcript: true,
            mixed_language: true,
            delivery_mode: DeliveryMode::EditableApps,
            max_seconds: 0, // Unlimited by default
            trigger_shortcut: ShortcutSetting::right_ctrl_hold(),
            pending_shortcut: ShortcutSetting::pending_default(),
            translate_shortcut: ShortcutSetting::translate_default(),
            theme_mode: ThemeMode::Light,
            pill_theme: "violet".into(),
            accent_rgb: 0x6655d9,
            pill_display_mode: PillDisplayMode::Text,
            pill_width: 340,
            pill_height: 52,
            translate_enabled: false,
            translate_selection_mode: typefast_speech::translate::TranslateSelectionMode::Auto,
            translate_manual_model: String::new(),
            translate_target_lang: "en".into(),
            translate_models_dir: String::new(),
        }
    }
}

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData/Local")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("TypeFast")
}

pub fn default_models_dir() -> PathBuf {
    app_data_dir().join("models")
}

pub fn default_translate_models_dir() -> PathBuf {
    app_data_dir().join("translate_models")
}

pub fn effective_translate_models_dir(settings: &Settings) -> PathBuf {
    let custom = settings.translate_models_dir.trim();
    if custom.is_empty() {
        default_translate_models_dir()
    } else {
        PathBuf::from(custom)
    }
}

pub fn temp_audio_dir() -> PathBuf {
    app_data_dir().join("tmp")
}

pub fn effective_models_dir(settings: &Settings) -> PathBuf {
    let custom = settings.models_dir.trim();
    if custom.is_empty() {
        default_models_dir()
    } else {
        PathBuf::from(custom)
    }
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn db_path() -> PathBuf {
    app_data_dir().join("typefast.db")
}

pub fn load_settings() -> Settings {
    let path = settings_path();
    let Ok(raw) = fs::read_to_string(path) else {
        return Settings::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_settings(settings: &Settings) -> Result<()> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir)?;
    let path = settings_path();
    let tmp = dir.join("settings.json.tmp");
    let json = serde_json::to_string_pretty(settings)?;
    fs::write(&tmp, json)?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp, &path)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct HistoryItem {
    pub id: i64,
    pub created_at: i64,
    pub language: String,
    pub duration_s: f32,
    pub source: String,
    pub text: String,
    pub delivery: String,
}

#[derive(Debug, Clone)]
pub struct PendingItem {
    pub id: i64,
    pub created_at: i64,
    pub language: String,
    pub text: String,
}

pub struct Database {
    conn: Connection,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Cannot open database {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS history (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 created_at INTEGER NOT NULL,
                 language TEXT NOT NULL,
                 duration_s REAL NOT NULL,
                 source TEXT NOT NULL,
                 text TEXT NOT NULL,
                 delivery TEXT NOT NULL
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(
                 text,
                 content='history',
                 content_rowid='id'
             );
             CREATE TRIGGER IF NOT EXISTS history_ai AFTER INSERT ON history BEGIN
                 INSERT INTO history_fts(rowid, text) VALUES (new.id, new.text);
             END;
             CREATE TRIGGER IF NOT EXISTS history_ad AFTER DELETE ON history BEGIN
                 INSERT INTO history_fts(history_fts, rowid, text) VALUES('delete', old.id, old.text);
             END;
             CREATE TABLE IF NOT EXISTS pending_items (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 created_at INTEGER NOT NULL,
                 language TEXT NOT NULL,
                 text TEXT NOT NULL
             );",
        )?;
        Ok(Self { conn })
    }

    pub fn add_history(
        &self,
        language: &str,
        duration_s: f32,
        source: &str,
        text: &str,
        delivery: &str,
    ) -> Result<i64> {
        let now = unix_now();
        self.conn.execute(
            "INSERT INTO history (created_at, language, duration_s, source, text, delivery)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![now, language, duration_s, source, text, delivery],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_history(
        &self,
        query: &str,
        lang_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<HistoryItem>> {
        let q = query.trim();
        let lang = lang_filter.filter(|s| !s.is_empty() && *s != "all");
        let mut items = Vec::new();
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<HistoryItem> {
            Ok(HistoryItem {
                id: r.get(0)?,
                created_at: r.get(1)?,
                language: r.get(2)?,
                duration_s: r.get(3)?,
                source: r.get(4)?,
                text: r.get(5)?,
                delivery: r.get(6)?,
            })
        };

        if q.is_empty() {
            if let Some(l) = lang {
                let mut stmt = self.conn.prepare(
                    "SELECT id, created_at, language, duration_s, source, text, delivery
                     FROM history WHERE lower(language) = lower(?1) OR lower(language) LIKE lower(?2)
                     ORDER BY id DESC LIMIT ?3",
                )?;
                let rows = stmt.query_map(params![l, format!("{l}-%"), limit as i64], map_row)?;
                for row in rows {
                    items.push(row?);
                }
            } else {
                let mut stmt = self.conn.prepare(
                    "SELECT id, created_at, language, duration_s, source, text, delivery
                     FROM history ORDER BY id DESC LIMIT ?1",
                )?;
                let rows = stmt.query_map(params![limit as i64], map_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
        } else {
            let safe_terms: Vec<String> = q
                .split_whitespace()
                .map(|w| {
                    let clean: String = w
                        .chars()
                        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                        .collect();
                    format!("\"{clean}\"*")
                })
                .filter(|t| t != "\"\"*")
                .collect();
            let used_fts = if !safe_terms.is_empty() {
                let fts = safe_terms.join(" AND ");
                let sql = if lang.is_some() {
                    "SELECT h.id, h.created_at, h.language, h.duration_s, h.source, h.text, h.delivery
                     FROM history h JOIN history_fts f ON f.rowid = h.id
                     WHERE history_fts MATCH ?1 AND (lower(h.language) = lower(?2) OR lower(h.language) LIKE lower(?3))
                     ORDER BY h.id DESC LIMIT ?4"
                } else {
                    "SELECT h.id, h.created_at, h.language, h.duration_s, h.source, h.text, h.delivery
                     FROM history h JOIN history_fts f ON f.rowid = h.id
                     WHERE history_fts MATCH ?1
                     ORDER BY h.id DESC LIMIT ?2"
                };
                if let Ok(mut stmt) = self.conn.prepare(sql) {
                    let res = if let Some(l) = lang {
                        stmt.query_map(params![fts, l, format!("{l}-%"), limit as i64], map_row)
                    } else {
                        stmt.query_map(params![fts, limit as i64], map_row)
                    };
                    if let Ok(rows) = res {
                        for row in rows.flatten() {
                            items.push(row);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if !used_fts {
                let like = format!("%{q}%");
                let mut stmt = self.conn.prepare(
                    "SELECT id, created_at, language, duration_s, source, text, delivery
                     FROM history WHERE text LIKE ?1 ORDER BY id DESC LIMIT ?2",
                )?;
                let rows = stmt.query_map(params![like, limit as i64], map_row)?;
                for row in rows {
                    items.push(row?);
                }
            }
        }
        Ok(items)
    }

    pub fn delete_history(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    pub fn count_history(&self) -> i64 {
        self.conn
            .query_row("SELECT count(*) FROM history", [], |r| r.get(0))
            .unwrap_or(0)
    }

    pub fn add_pending(&self, language: &str, text: &str) -> Result<i64> {
        let now = unix_now();
        self.conn.execute(
            "INSERT INTO pending_items (created_at, language, text) VALUES (?1, ?2, ?3)",
            params![now, language, text],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_pending(&self) -> Result<Vec<PendingItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, created_at, language, text FROM pending_items ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PendingItem {
                id: r.get(0)?,
                created_at: r.get(1)?,
                language: r.get(2)?,
                text: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_pending(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM pending_items WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_pending(&self) -> Result<()> {
        self.conn.execute("DELETE FROM pending_items", [])?;
        Ok(())
    }
}

pub fn format_relative_time(ts: i64) -> String {
    let now = unix_now();
    let diff = (now - ts).max(0);
    if diff < 10 {
        "Just now".into()
    } else if diff < 60 {
        format!("{diff}s ago")
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86400)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_and_pending_roundtrip() {
        let db = Database::open(Path::new(":memory:")).unwrap();
        let id = db
            .add_history("ar", 3.2, "mic", "صباح الخير Hello world", "editor")
            .unwrap();
        assert_eq!(db.count_history(), 1);
        let all = db.list_history("", None, 50).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, id);

        let search = db.list_history("Hello", None, 50).unwrap();
        assert_eq!(search.len(), 1);
        let search_ar = db.list_history("صباح", Some("ar"), 50).unwrap();
        assert_eq!(search_ar.len(), 1);

        db.delete_history(id).unwrap();
        assert_eq!(db.count_history(), 0);

        let pid = db.add_pending("en", "Queued note").unwrap();
        assert_eq!(db.list_pending().unwrap().len(), 1);
        db.delete_pending(pid).unwrap();
        assert!(db.list_pending().unwrap().is_empty());
    }
}
