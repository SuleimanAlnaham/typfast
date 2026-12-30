use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const DEFAULT_REPO: &str = "TelegramMessenger/TinyASR";
pub const DEFAULT_REVISION: &str = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Core,
    Paragraph,
    LanguagePack,
}

#[derive(Debug, Clone)]
pub struct HubFile {
    pub filename: String,
    pub repo_path: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
    pub kind: ArtifactKind,
    pub title: String,
    pub subtitle: String,
    pub languages: Vec<String>,
    pub pinned: bool,
    pub installed_bytes: Option<u64>,
}

impl HubFile {
    pub fn is_installed(&self) -> bool {
        self.installed_bytes.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct HubCatalog {
    pub repo: String,
    pub revision: String,
    pub from_network: bool,
    pub files: Vec<HubFile>,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub current_file: String,
    pub file_index: usize,
    pub file_count: usize,
    pub file_downloaded: u64,
    pub file_total: u64,
    pub overall_downloaded: u64,
    pub overall_total: u64,
    pub status: String,
}

#[derive(Deserialize)]
struct ApiModel {
    id: String,
    sha: String,
    #[serde(default)]
    siblings: Vec<ApiSibling>,
}

#[derive(Deserialize)]
struct ApiSibling {
    rfilename: String,
    size: Option<u64>,
    lfs: Option<ApiLfs>,
}

#[derive(Deserialize)]
struct ApiLfs {
    sha256: Option<String>,
    size: Option<u64>,
}

pub fn validate_repo(repo: &str) -> Result<String> {
    let trimmed = repo.trim().trim_end_matches('/');
    let trimmed = trimmed
        .strip_prefix("https://huggingface.co/")
        .or_else(|| trimmed.strip_prefix("http://huggingface.co/"))
        .unwrap_or(trimmed);
    let mut parts = trimmed.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        bail!("Enter a HuggingFace repo as owner/model (e.g. TelegramMessenger/TinyASR)");
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    ensure!(
        valid_part(owner) && valid_part(name),
        "Invalid HuggingFace repository identifier"
    );
    Ok(format!("{owner}/{name}"))
}

fn validate_revision(rev: &str) -> Result<()> {
    ensure!(
        !rev.is_empty()
            && rev
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "Invalid repository revision"
    );
    Ok(())
}

pub fn describe_file(filename: &str) -> (ArtifactKind, String, String, Vec<String>) {
    match filename {
        "tinylid.bin.gz" => (
            ArtifactKind::Core,
            "TinyLID Language Detector".into(),
            "Required • Detects 78+ spoken languages locally".into(),
            vec!["auto".into()],
        ),
        "silero_vad.onnx.gz" => (
            ArtifactKind::Core,
            "Silero VAD".into(),
            "Required • Voice activity detection (v5/v6)".into(),
            vec!["vad".into()],
        ),
        "tinypar.tpar.gz" => (
            ArtifactKind::Paragraph,
            "TinyPar Formatter".into(),
            "Optional • Automatic paragraphs and line breaks".into(),
            vec!["fmt".into()],
        ),
        _ => {
            let stem = filename.strip_suffix(".tzf.gz").unwrap_or(filename);
            let codes: Vec<String> = stem.split('-').map(|s| s.to_owned()).collect();
            let title = pack_display_name(stem);
            let subtitle = format!("Pack codes: {}", codes.join(", "));
            (ArtifactKind::LanguagePack, title, subtitle, codes)
        }
    }
}

fn lang_name(code: &str) -> &'static str {
    match code {
        "am" => "Amharic",
        "ar" => "Arabic",
        "af" => "Afrikaans",
        "as" => "Assamese",
        "az" => "Azerbaijani",
        "ba" => "Bashkir",
        "be" => "Belarusian",
        "bg" => "Bulgarian",
        "bn" => "Bengali",
        "bs" => "Bosnian",
        "cs" => "Czech",
        "da" => "Danish",
        "de" => "German",
        "el" => "Greek",
        "en" => "English",
        "es" => "Spanish",
        "et" => "Estonian",
        "fa" => "Persian",
        "fi" => "Finnish",
        "fr" => "French",
        "gu" => "Gujarati",
        "he" => "Hebrew",
        "hi" => "Hindi",
        "hr" => "Croatian",
        "hu" => "Hungarian",
        "hy" => "Armenian",
        "id" => "Indonesian",
        "is" => "Icelandic",
        "it" => "Italian",
        "ja" => "Japanese",
        "ka" => "Georgian",
        "kk" => "Kazakh",
        "km" => "Khmer",
        "kn" => "Kannada",
        "ko" => "Korean",
        "ku" => "Kurdish",
        "ky" => "Kyrgyz",
        "lo" => "Lao",
        "lt" => "Lithuanian",
        "lv" => "Latvian",
        "mk" => "Macedonian",
        "ml" => "Malayalam",
        "mn" => "Mongolian",
        "mr" => "Marathi",
        "ms" => "Malay",
        "my" => "Burmese",
        "nl" => "Dutch",
        "no" => "Norwegian",
        "or" => "Odia",
        "pa" => "Punjabi",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ro" => "Romanian",
        "ru" => "Russian",
        "si" => "Sinhala",
        "sk" => "Slovak",
        "sl" => "Slovenian",
        "sq" => "Albanian",
        "sr" => "Serbian",
        "sv" => "Swedish",
        "ta" => "Tamil",
        "te" => "Telugu",
        "tg" => "Tajik",
        "th" => "Thai",
        "tk" => "Turkmen",
        "tr" => "Turkish",
        "tt" => "Tatar",
        "uk" => "Ukrainian",
        "ur" => "Urdu",
        "uz" => "Uzbek",
        "vi" => "Vietnamese",
        "yue" => "Cantonese",
        "zh" => "Chinese (Mandarin)",
        _ => "",
    }
}

fn pack_display_name(stem: &str) -> String {
    let names: Vec<String> = stem
        .split('-')
        .map(|code| {
            let n = lang_name(code);
            if n.is_empty() {
                code.to_uppercase()
            } else {
                n.to_owned()
            }
        })
        .collect();
    names.join(" · ")
}

fn local_map(models_dir: &Path) -> HashMap<String, u64> {
    typefast_artifacts::list_local_files(models_dir)
        .into_iter()
        .collect()
}

/// Offline default catalog backed by the pinned manifest (`models/tinyasr.json`).
pub fn pinned_catalog(models_dir: &Path) -> HubCatalog {
    let local = local_map(models_dir);
    let mut files = Vec::new();
    if let Ok(manifest) = typefast_artifacts::pinned_manifest() {
        for a in manifest.artifacts {
            let Some(name) = a.file_name().map(str::to_owned) else {
                continue;
            };
            let (kind, title, subtitle, languages) = describe_file(&name);
            files.push(HubFile {
                installed_bytes: local.get(&name).copied(),
                filename: name,
                repo_path: a.path,
                size_bytes: a.bytes,
                sha256: Some(a.sha256),
                kind,
                title,
                subtitle,
                languages,
                pinned: true,
            });
        }
        files.push(HubFile {
            installed_bytes: local.get("tinypar.tpar.gz").copied(),
            filename: "tinypar.tpar.gz".into(),
            repo_path: "models/tinypar.tpar.gz".into(),
            size_bytes: 714_826,
            sha256: Some(
                "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50".into(),
            ),
            kind: ArtifactKind::Paragraph,
            title: "TinyPar Formatter".into(),
            subtitle: "Optional • Automatic paragraphs and line breaks".into(),
            languages: vec!["fmt".into()],
            pinned: false,
        });
        return HubCatalog {
            repo: manifest.repository,
            revision: manifest.revision,
            from_network: false,
            files,
        };
    }
    HubCatalog {
        repo: DEFAULT_REPO.into(),
        revision: DEFAULT_REVISION.into(),
        from_network: false,
        files,
    }
}

/// Refreshes installed file sizes on an existing catalog without making a network request.
pub fn refresh_installed_flags(catalog: &mut HubCatalog, models_dir: &Path) {
    let local = local_map(models_dir);
    for f in &mut catalog.files {
        f.installed_bytes = local.get(&f.filename).copied();
    }
}

fn http_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("TypeFast/0.1 (Windows)")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .context("Failed to initialize HTTPS client")
}

/// Queries the HuggingFace Hub API for all compatible TinyASR runtime files.
pub fn fetch_catalog(repo_input: &str, models_dir: &Path) -> Result<HubCatalog> {
    let repo = validate_repo(repo_input)?;
    let url = format!("https://huggingface.co/api/models/{repo}?blobs=true");
    let client = http_client()?;
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(25))
        .send()
        .with_context(|| format!("Could not reach HuggingFace for {repo}"))?;
    ensure!(
        resp.status().is_success(),
        "HuggingFace API returned HTTP {} for {repo}",
        resp.status()
    );
    let body = resp.text().context("Failed to read HuggingFace API response")?;
    let api: ApiModel =
        serde_json::from_str(&body).context("Unexpected HuggingFace API JSON format")?;

    let pinned_map: HashMap<String, typefast_artifacts::Artifact> =
        typefast_artifacts::pinned_manifest()
            .ok()
            .filter(|m| m.repository.eq_ignore_ascii_case(&repo))
            .map(|m| {
                m.artifacts
                    .into_iter()
                    .filter_map(|a| Some((a.file_name()?.to_owned(), a)))
                    .collect()
            })
            .unwrap_or_default();

    let local = local_map(models_dir);
    let mut files = Vec::new();
    for s in api.siblings {
        let path = s.rfilename;
        let filename = path.strip_prefix("models/").unwrap_or(&path);
        if !typefast_artifacts::is_safe_model_name(filename) {
            continue;
        }
        let supported = filename.ends_with(".tzf.gz")
            || filename == "tinylid.bin.gz"
            || filename == "silero_vad.onnx.gz"
            || filename == "tinypar.tpar.gz";
        if !supported {
            continue;
        }
        let (kind, title, subtitle, languages) = describe_file(filename);
        let pinned_art = pinned_map.get(filename);
        let size_bytes = s
            .lfs
            .as_ref()
            .and_then(|l| l.size)
            .or(s.size)
            .or_else(|| pinned_art.map(|a| a.bytes))
            .unwrap_or(0);
        let sha256 = s
            .lfs
            .as_ref()
            .and_then(|l| l.sha256.clone())
            .or_else(|| pinned_art.map(|a| a.sha256.clone()));
        let is_pinned = pinned_art.is_some()
            && sha256.as_deref() == pinned_art.map(|a| a.sha256.as_str());

        files.push(HubFile {
            installed_bytes: local.get(filename).copied(),
            filename: filename.to_owned(),
            repo_path: path,
            size_bytes,
            sha256,
            kind,
            title,
            subtitle,
            languages,
            pinned: is_pinned,
        });
    }

    ensure!(
        !files.is_empty(),
        "No TinyASR runtime files (.tzf.gz / tinylid / silero_vad) found in {repo}"
    );

    files.sort_by(|a, b| {
        let rank = |k: ArtifactKind, name: &str| match (k, name) {
            (ArtifactKind::Core, "tinylid.bin.gz") => (0, name.to_owned()),
            (ArtifactKind::Core, _) => (1, name.to_owned()),
            (ArtifactKind::Paragraph, _) => (2, name.to_owned()),
            (ArtifactKind::LanguagePack, "ar.tzf.gz") => (3, name.to_owned()),
            (ArtifactKind::LanguagePack, "en-ru-uk.tzf.gz") => (4, name.to_owned()),
            (ArtifactKind::LanguagePack, "en-es-it-pt.tzf.gz") => (5, name.to_owned()),
            (ArtifactKind::LanguagePack, _) => (6, name.to_owned()),
        };
        rank(a.kind, &a.filename).cmp(&rank(b.kind, &b.filename))
    });

    Ok(HubCatalog {
        repo: api.id,
        revision: api.sha,
        from_network: true,
        files,
    })
}

/// Downloads, resumes (via HTTP Range when possible), verifies SHA-256 & gzip integrity,
/// and atomically installs one or more model files from HuggingFace into `models_dir`.
pub fn download_files(
    repo_input: &str,
    revision: &str,
    files: &[HubFile],
    models_dir: &Path,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<Vec<String>> {
    let repo = validate_repo(repo_input)?;
    validate_revision(revision)?;
    ensure!(!files.is_empty(), "No files selected to download");
    fs::create_dir_all(models_dir)
        .with_context(|| format!("Cannot create models directory {}", models_dir.display()))?;

    let client = http_client()?;
    let overall_total: u64 = files.iter().map(|f| f.size_bytes).sum();
    let mut overall_done_before = 0u64;
    let mut installed = Vec::new();

    for (idx, file) in files.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            bail!("Download cancelled");
        }
        ensure!(
            typefast_artifacts::is_safe_model_name(&file.filename),
            "Unsafe filename: {}",
            file.filename
        );
        let final_path = models_dir.join(&file.filename);
        let part_path = models_dir.join(format!("{}.part", file.filename));

        let url = format!(
            "https://huggingface.co/{repo}/resolve/{revision}/{}",
            file.repo_path
        );

        let existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let use_resume = existing > 0 && (file.size_bytes == 0 || existing < file.size_bytes);

        on_progress(DownloadProgress {
            current_file: file.filename.clone(),
            file_index: idx + 1,
            file_count: files.len(),
            file_downloaded: if use_resume { existing } else { 0 },
            file_total: file.size_bytes,
            overall_downloaded: overall_done_before + if use_resume { existing } else { 0 },
            overall_total,
            status: format!("Connecting to HuggingFace ({})", file.filename),
        });

        let mut req = client.get(&url);
        if use_resume {
            req = req.header(reqwest::header::RANGE, format!("bytes={existing}-"));
        }
        let mut resp = req
            .send()
            .with_context(|| format!("Failed to download {}", file.filename))?;

        let status = resp.status();
        let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT && use_resume;
        if !status.is_success() {
            // If Range was unsatisfiable, restart fresh
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                let _ = fs::remove_file(&part_path);
                resp = client
                    .get(&url)
                    .send()
                    .with_context(|| format!("Failed to restart {}", file.filename))?;
                ensure!(
                    resp.status().is_success(),
                    "HTTP {} downloading {}",
                    resp.status(),
                    file.filename
                );
            } else {
                bail!("HTTP {} downloading {}", status, file.filename);
            }
        }

        let mut file_downloaded = if resumed { existing } else { 0 };
        let file_total = if file.size_bytes > 0 {
            file.size_bytes
        } else {
            resp.content_length().unwrap_or(0) + file_downloaded
        };

        let mut out = if resumed {
            OpenOptions::new().append(true).open(&part_path)?
        } else {
            File::create(&part_path)?
        };

        let mut buf = [0u8; 64 * 1024];
        let mut last_emit = Instant::now();
        loop {
            if cancel.load(Ordering::Acquire) {
                drop(out);
                bail!("Download cancelled (partial file kept for resume)");
            }
            let n = resp
                .read(&mut buf)
                .with_context(|| format!("Connection interrupted reading {}", file.filename))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            file_downloaded += n as u64;
            if file_downloaded > typefast_artifacts::MAX_COMPRESSED_PACK_BYTES {
                drop(out);
                let _ = fs::remove_file(&part_path);
                bail!("{} exceeds maximum allowed download size", file.filename);
            }
            if last_emit.elapsed() >= Duration::from_millis(60) {
                on_progress(DownloadProgress {
                    current_file: file.filename.clone(),
                    file_index: idx + 1,
                    file_count: files.len(),
                    file_downloaded,
                    file_total,
                    overall_downloaded: overall_done_before + file_downloaded,
                    overall_total: overall_total.max(overall_done_before + file_total),
                    status: format!("Downloading {}", file.filename),
                });
                last_emit = Instant::now();
            }
        }
        out.flush()?;
        drop(out);

        on_progress(DownloadProgress {
            current_file: file.filename.clone(),
            file_index: idx + 1,
            file_count: files.len(),
            file_downloaded,
            file_total,
            overall_downloaded: overall_done_before + file_downloaded,
            overall_total: overall_total.max(overall_done_before + file_total),
            status: format!("Verifying integrity of {}", file.filename),
        });

        let expected_size = (file.size_bytes > 0).then_some(file.size_bytes);
        if let Err(e) = typefast_artifacts::verify_gz_file(
            &part_path,
            expected_size,
            file.sha256.as_deref(),
        ) {
            let _ = fs::remove_file(&part_path);
            return Err(e).with_context(|| format!("Verification failed for {}", file.filename));
        }

        // Also check pinned expanded SHA-256 if this is a pinned manifest file
        if file.pinned
            && let Some(art) = typefast_artifacts::pinned_artifact(&file.filename)
        {
            let compressed = fs::read(&part_path)?;
            let expanded = typefast_artifacts::decompress_bounded(&compressed, art.expanded_bytes)?;
            typefast_artifacts::verify(&expanded[..], art.expanded_bytes, &art.expanded_sha256)
                .with_context(|| {
                    let _ = fs::remove_file(&part_path);
                    format!("Expanded hash mismatch for {}", file.filename)
                })?;
        }

        // On Windows rename fails if destination already exists; remove old target first
        if final_path.exists() {
            let backup = models_dir.join(format!("{}.bak", file.filename));
            let _ = fs::remove_file(&backup);
            fs::rename(&final_path, &backup)?;
            if let Err(e) = fs::rename(&part_path, &final_path) {
                let _ = fs::rename(&backup, &final_path);
                return Err(e.into());
            }
            let _ = fs::remove_file(&backup);
        } else {
            fs::rename(&part_path, &final_path)?;
        }

        overall_done_before += file_downloaded.max(file.size_bytes);
        installed.push(file.filename.clone());
    }

    Ok(installed)
}

pub fn delete_model_file(models_dir: &Path, filename: &str) -> Result<()> {
    ensure!(
        typefast_artifacts::is_safe_model_name(filename),
        "Invalid model filename"
    );
    let path = models_dir.join(filename);
    if path.exists() {
        fs::remove_file(&path)
            .with_context(|| format!("Could not remove {}", path.display()))?;
    }
    let part = models_dir.join(format!("{filename}.part"));
    if part.exists() {
        let _ = fs::remove_file(&part);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_repo_names() {
        assert_eq!(
            validate_repo("TelegramMessenger/TinyASR").unwrap(),
            "TelegramMessenger/TinyASR"
        );
        assert_eq!(
            validate_repo("https://huggingface.co/TelegramMessenger/TinyASR/").unwrap(),
            "TelegramMessenger/TinyASR"
        );
        assert!(validate_repo("bad").is_err());
        assert!(validate_repo("../evil").is_err());
        assert!(validate_repo("a/b/c").is_err());
    }

    #[test]
    fn pinned_catalog_contains_core_and_ar_en() {
        let cat = pinned_catalog(Path::new("__nonexistent_typefast_test_dir__"));
        assert_eq!(cat.repo, DEFAULT_REPO);
        for name in [
            "tinylid.bin.gz",
            "silero_vad.onnx.gz",
            "tinypar.tpar.gz",
            "ar.tzf.gz",
            "en-ru-uk.tzf.gz",
        ] {
            assert!(
                cat.files.iter().any(|f| f.filename == name),
                "missing {name}"
            );
        }
    }

    #[test]
    #[ignore = "hits live huggingface.co API"]
    fn live_huggingface_catalog_fetch() {
        let cat = fetch_catalog(
            DEFAULT_REPO,
            Path::new("__nonexistent_typefast_test_dir__"),
        )
        .unwrap();
        assert!(cat.from_network);
        assert!(cat.files.len() >= 40, "expected >=40 files, got {}", cat.files.len());
    }
}
