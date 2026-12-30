//! Independent Translation Models management & Hugging Face integration.
//! Keeps transcription (`engine.rs`) and speech model downloads (`hub.rs`) completely untouched.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Maximum single translation model file size allowed (6 GiB safety cap).
pub const MAX_TRANSLATE_FILE_BYTES: u64 = 6 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TranslateFormat {
    Gguf,
    Onnx,
}

impl TranslateFormat {
    pub fn label(self) -> &'static str {
        match self {
            TranslateFormat::Gguf => "GGUF",
            TranslateFormat::Onnx => "ONNX",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TranslateSelectionMode {
    #[default]
    Auto,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslateFile {
    pub filename: String,
    pub repo_path: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
    pub recommended: bool,
    pub installed_bytes: Option<u64>,
}

impl TranslateFile {
    pub fn is_installed(&self) -> bool {
        self.installed_bytes.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct TranslateModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub badge: &'static str,
    pub format: TranslateFormat,
    pub primary_repo: &'static str,
    pub source_repo: &'static str,
    pub recommended_quant: Option<&'static str>,
    pub approx_ram_mb: u64,
    pub priority: u8,
    pub language_summary: &'static str,
    pub description: &'static str,
    pub default_files: &'static [(&'static str, &'static str, bool, u64)],
}

/// Curated Hugging Face translation model families supported by TaypFast.
pub const TRANSLATE_MODELS: &[TranslateModelSpec] = &[
    TranslateModelSpec {
        id: "hy-mt1.5-1.8b-gguf",
        name: "HY-MT1.5-1.8B",
        badge: "GGUF – Primary",
        format: TranslateFormat::Gguf,
        primary_repo: "tencent/HY-MT1.5-1.8B-GGUF",
        source_repo: "tencent/HY-MT1.5-1.8B",
        recommended_quant: Some("Q4_K_M"),
        approx_ram_mb: 1600,
        priority: 0,
        language_summary: "33+ languages incl. AR, EN, ZH, ES, FR, DE, RU, JA, KO",
        description: "Tencent's compact high-accuracy translation LLM. Recommended quantization: Q4_K_M.",
        default_files: &[
            ("HY-MT1.5-1.8B-Q4_K_M.gguf", "HY-MT1.5-1.8B-Q4_K_M.gguf", true, 1_133_080_512),
            ("HY-MT1.5-1.8B-Q8_0.gguf", "HY-MT1.5-1.8B-Q8_0.gguf", false, 1_908_528_288),
        ],
    },
    TranslateModelSpec {
        id: "m2m100-418m-onnx",
        name: "M2M100-418M",
        badge: "ONNX",
        format: TranslateFormat::Onnx,
        primary_repo: "Xenova/m2m100_418M",
        source_repo: "facebook/m2m100_418M",
        recommended_quant: None,
        approx_ram_mb: 950,
        priority: 2,
        language_summary: "100 languages (many-to-many direct translation)",
        description: "Meta's lightweight multilingual encoder-decoder exported to ONNX by Xenova.",
        default_files: &[
            ("config.json", "config.json", false, 908),
            ("tokenizer.json", "tokenizer.json", false, 7_988_527),
            ("onnx/encoder_model_quantized.onnx", "onnx/encoder_model_quantized.onnx", true, 287_856_370),
            ("onnx/decoder_model_merged_quantized.onnx", "onnx/decoder_model_merged_quantized.onnx", true, 344_128_178),
        ],
    },
    TranslateModelSpec {
        id: "nllb-200-distilled-600m-onnx",
        name: "NLLB-200-distilled-600M",
        badge: "ONNX",
        format: TranslateFormat::Onnx,
        primary_repo: "Xenova/nllb-200-distilled-600M",
        source_repo: "facebook/nllb-200-distilled-600M",
        recommended_quant: None,
        approx_ram_mb: 1200,
        priority: 1,
        language_summary: "200 languages incl. Arabic, English, French, Spanish, Urdu, Persian",
        description: "Meta's No Language Left Behind distilled 600M model exported to ONNX by Xenova.",
        default_files: &[
            ("config.json", "config.json", false, 873),
            ("tokenizer.json", "tokenizer.json", false, 17_331_224),
            ("onnx/encoder_model_quantized.onnx", "onnx/encoder_model_quantized.onnx", true, 419_120_483),
            ("onnx/decoder_model_merged_quantized.onnx", "onnx/decoder_model_merged_quantized.onnx", true, 475_505_771),
        ],
    },
];

pub fn find_spec(model_id: &str) -> Option<&'static TranslateModelSpec> {
    TRANSLATE_MODELS.iter().find(|m| m.id == model_id)
}

#[derive(Debug, Clone)]
pub struct TranslateCatalogEntry {
    pub id: String,
    pub name: String,
    pub badge: String,
    pub format: TranslateFormat,
    pub primary_repo: String,
    pub source_repo: String,
    pub recommended_quant: Option<String>,
    pub approx_ram_mb: u64,
    pub language_summary: String,
    pub description: String,
    pub revision: String,
    pub from_network: bool,
    pub files: Vec<TranslateFile>,
}

impl TranslateCatalogEntry {
    pub fn installed_bytes(&self) -> u64 {
        self.files.iter().filter_map(|f| f.installed_bytes).sum()
    }

    pub fn is_installed(&self) -> bool {
        match self.format {
            TranslateFormat::Gguf => self
                .files
                .iter()
                .any(|f| f.is_installed() && f.filename.to_ascii_lowercase().ends_with(".gguf")),
            TranslateFormat::Onnx => {
                let has_enc = self.files.iter().any(|f| {
                    f.is_installed() && f.repo_path.to_ascii_lowercase().contains("encoder")
                });
                let has_dec = self.files.iter().any(|f| {
                    f.is_installed() && f.repo_path.to_ascii_lowercase().contains("decoder")
                });
                has_enc && has_dec
                    || self
                        .files
                        .iter()
                        .any(|f| f.is_installed() && f.filename.to_ascii_lowercase().ends_with(".onnx"))
            }
        }
    }

    pub fn recommended_download_files(&self) -> Vec<TranslateFile> {
        let rec: Vec<TranslateFile> = self.files.iter().filter(|f| f.recommended).cloned().collect();
        if !rec.is_empty() {
            return rec;
        }
        self.files.iter().take(4).cloned().collect()
    }

    pub fn recommended_download_bytes(&self) -> u64 {
        self.recommended_download_files()
            .into_iter()
            .map(|f| f.size_bytes)
            .sum()
    }
}

#[derive(Debug, Clone)]
pub struct TranslateDownloadProgress {
    pub model_id: String,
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

fn http_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("TaypFast/0.1 (Windows)")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(1200))
        .build()
        .context("Failed to initialize HTTPS client for translation models")
}

pub fn model_dir(base_dir: &Path, model_id: &str) -> PathBuf {
    base_dir.join(model_id)
}

fn is_safe_rel_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.starts_with('\\')
        && !p.contains("..")
        && !p.contains(':')
        && p.split(['/', '\\'])
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn scan_local_files(dir: &Path) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return map;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".part") || name.ends_with(".bak") {
            continue;
        }
        if path.is_file() {
            if let Ok(meta) = path.metadata() {
                map.insert(name, meta.len());
            }
        } else if path.is_dir()
            && let Ok(sub_rd) = fs::read_dir(&path)
        {
            for sub in sub_rd.flatten() {
                let sp = sub.path();
                let sname = sub.file_name().to_string_lossy().into_owned();
                if sp.is_file() && !sname.ends_with(".part") && !sname.ends_with(".bak")
                    && let Ok(meta) = sp.metadata()
                {
                    map.insert(format!("{name}/{sname}"), meta.len());
                }
            }
        }
    }
    map
}

/// Offline-safe initial catalog populated with local installation state.
pub fn default_catalog(base_dir: &Path) -> Vec<TranslateCatalogEntry> {
    TRANSLATE_MODELS
        .iter()
        .map(|spec| {
            let dir = model_dir(base_dir, spec.id);
            let local = scan_local_files(&dir);
            let mut files: Vec<TranslateFile> = spec
                .default_files
                .iter()
                .map(|(fname, rpath, rec, sz)| TranslateFile {
                    filename: (*fname).to_owned(),
                    repo_path: (*rpath).to_owned(),
                    size_bytes: *sz,
                    sha256: None,
                    recommended: *rec,
                    installed_bytes: local.get(*rpath).or_else(|| local.get(*fname)).copied(),
                })
                .collect();
            // Include any already-downloaded files on disk that weren't in default_files
            for (rel, sz) in local {
                if !files.iter().any(|f| f.repo_path == rel || f.filename == rel) {
                    files.push(TranslateFile {
                        filename: rel.clone(),
                        repo_path: rel,
                        size_bytes: sz,
                        sha256: None,
                        recommended: false,
                        installed_bytes: Some(sz),
                    });
                }
            }
            TranslateCatalogEntry {
                id: spec.id.to_owned(),
                name: spec.name.to_owned(),
                badge: spec.badge.to_owned(),
                format: spec.format,
                primary_repo: spec.primary_repo.to_owned(),
                source_repo: spec.source_repo.to_owned(),
                recommended_quant: spec.recommended_quant.map(str::to_owned),
                approx_ram_mb: spec.approx_ram_mb,
                language_summary: spec.language_summary.to_owned(),
                description: spec.description.to_owned(),
                revision: "main".to_owned(),
                from_network: false,
                files,
            }
        })
        .collect()
}

pub fn refresh_installed_flags(entries: &mut [TranslateCatalogEntry], base_dir: &Path) {
    for entry in entries {
        let local = scan_local_files(&model_dir(base_dir, &entry.id));
        for f in &mut entry.files {
            f.installed_bytes = local
                .get(&f.repo_path)
                .or_else(|| local.get(&f.filename))
                .copied();
        }
    }
}

/// Fetches the live Hugging Face file list, sizes, and LFS SHA-256 digests for `model_id`.
pub fn fetch_model_catalog(model_id: &str, base_dir: &Path) -> Result<TranslateCatalogEntry> {
    let spec = find_spec(model_id).ok_or_else(|| anyhow::anyhow!("Unknown translation model: {model_id}"))?;
    let url = format!(
        "https://huggingface.co/api/models/{}?blobs=true",
        spec.primary_repo
    );
    let client = http_client()?;
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(25))
        .send()
        .with_context(|| format!("Could not reach HuggingFace for {}", spec.primary_repo))?;
    ensure!(
        resp.status().is_success(),
        "HuggingFace API returned HTTP {} for {}",
        resp.status(),
        spec.primary_repo
    );
    let body = resp.text().context("Failed to read HuggingFace API response")?;
    let api: ApiModel =
        serde_json::from_str(&body).context("Unexpected HuggingFace API JSON format")?;

    let local = scan_local_files(&model_dir(base_dir, spec.id));
    let mut files = Vec::new();
    for s in api.siblings {
        let rpath = s.rfilename;
        if !is_safe_rel_path(&rpath) {
            continue;
        }
        let lower = rpath.to_ascii_lowercase();
        let include = match spec.format {
            TranslateFormat::Gguf => lower.ends_with(".gguf"),
            TranslateFormat::Onnx => {
                lower.ends_with(".onnx")
                    || lower.ends_with(".onnx_data")
                    || matches!(
                        lower.as_str(),
                        "config.json" | "generation_config.json" | "tokenizer.json" | "tokenizer_config.json" | "special_tokens_map.json"
                    )
            }
        };
        if !include {
            continue;
        }
        let size_bytes = s
            .lfs
            .as_ref()
            .and_then(|l| l.size)
            .or(s.size)
            .unwrap_or(0);
        let sha256 = s.lfs.as_ref().and_then(|l| l.sha256.clone());
        let recommended = match spec.format {
            TranslateFormat::Gguf => spec
                .recommended_quant
                .is_some_and(|q| rpath.to_ascii_uppercase().contains(&q.to_ascii_uppercase())),
            TranslateFormat::Onnx => {
                lower == "onnx/encoder_model_quantized.onnx"
                    || lower == "onnx/decoder_model_merged_quantized.onnx"
                    || lower == "config.json"
                    || lower == "tokenizer.json"
            }
        };
        let installed_bytes = local.get(&rpath).copied();
        files.push(TranslateFile {
            filename: rpath.clone(),
            repo_path: rpath,
            size_bytes,
            sha256,
            recommended,
            installed_bytes,
        });
    }

    ensure!(
        !files.is_empty(),
        "No compatible {:?} files found in {}",
        spec.format,
        spec.primary_repo
    );

    files.sort_by(|a, b| {
        b.recommended
            .cmp(&a.recommended)
            .then_with(|| a.filename.cmp(&b.filename))
    });

    Ok(TranslateCatalogEntry {
        id: spec.id.to_owned(),
        name: spec.name.to_owned(),
        badge: spec.badge.to_owned(),
        format: spec.format,
        primary_repo: spec.primary_repo.to_owned(),
        source_repo: spec.source_repo.to_owned(),
        recommended_quant: spec.recommended_quant.map(str::to_owned),
        approx_ram_mb: spec.approx_ram_mb,
        language_summary: spec.language_summary.to_owned(),
        description: spec.description.to_owned(),
        revision: api.sha,
        from_network: true,
        files,
    })
}

fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut got = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut got, "{b:02x}");
    }
    ensure!(
        got.eq_ignore_ascii_case(expected_hex.trim()),
        "SHA-256 mismatch (expected {expected_hex}, got {got})"
    );
    Ok(())
}

/// Resumable, SHA-256 verified Hugging Face downloader for translation model files.
pub fn download_model_files(
    entry: &TranslateCatalogEntry,
    files: &[TranslateFile],
    base_dir: &Path,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(TranslateDownloadProgress),
) -> Result<Vec<String>> {
    ensure!(!files.is_empty(), "No files selected to download");
    let target_dir = model_dir(base_dir, &entry.id);
    fs::create_dir_all(&target_dir)
        .with_context(|| format!("Cannot create translate model dir {}", target_dir.display()))?;

    let client = http_client()?;
    let overall_total: u64 = files.iter().map(|f| f.size_bytes).sum();
    let mut overall_done_before = 0u64;
    let mut installed = Vec::new();

    for (idx, file) in files.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            bail!("Download cancelled");
        }
        ensure!(
            is_safe_rel_path(&file.repo_path),
            "Unsafe model path: {}",
            file.repo_path
        );
        let final_path = target_dir.join(&file.repo_path);
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let part_path = PathBuf::from(format!("{}.part", final_path.display()));

        let url = format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            entry.primary_repo, entry.revision, file.repo_path
        );

        let existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let use_resume = existing > 0 && (file.size_bytes == 0 || existing < file.size_bytes);

        on_progress(TranslateDownloadProgress {
            model_id: entry.id.clone(),
            current_file: file.filename.clone(),
            file_index: idx + 1,
            file_count: files.len(),
            file_downloaded: if use_resume { existing } else { 0 },
            file_total: file.size_bytes,
            overall_downloaded: overall_done_before + if use_resume { existing } else { 0 },
            overall_total,
            status: format!("Connecting to HuggingFace ({})…", file.filename),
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
            if file_downloaded > MAX_TRANSLATE_FILE_BYTES {
                drop(out);
                let _ = fs::remove_file(&part_path);
                bail!("{} exceeds maximum allowed file size", file.filename);
            }
            if last_emit.elapsed() >= Duration::from_millis(80) {
                on_progress(TranslateDownloadProgress {
                    model_id: entry.id.clone(),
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

        if let Some(expected_sha) = &file.sha256 {
            on_progress(TranslateDownloadProgress {
                model_id: entry.id.clone(),
                current_file: file.filename.clone(),
                file_index: idx + 1,
                file_count: files.len(),
                file_downloaded,
                file_total,
                overall_downloaded: overall_done_before + file_downloaded,
                overall_total: overall_total.max(overall_done_before + file_total),
                status: format!("Verifying SHA-256 of {}…", file.filename),
            });
            if let Err(e) = verify_sha256(&part_path, expected_sha) {
                let _ = fs::remove_file(&part_path);
                return Err(e).with_context(|| format!("Verification failed for {}", file.filename));
            }
        }

        if final_path.exists() {
            let backup = PathBuf::from(format!("{}.bak", final_path.display()));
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

pub fn delete_model_dir(base_dir: &Path, model_id: &str) -> Result<()> {
    ensure!(find_spec(model_id).is_some(), "Unknown translation model");
    let dir = model_dir(base_dir, model_id);
    if dir.exists() {
        fs::remove_dir_all(&dir)
            .with_context(|| format!("Could not remove {}", dir.display()))?;
    }
    Ok(())
}

/// Picks the best installed translation model using Auto priority or Manual selection.
pub fn select_active_model(
    base_dir: &Path,
    mode: TranslateSelectionMode,
    manual_id: &str,
) -> Option<(TranslateCatalogEntry, PathBuf)> {
    let catalog = default_catalog(base_dir);
    let mut installed: Vec<TranslateCatalogEntry> =
        catalog.into_iter().filter(|e| e.is_installed()).collect();
    if installed.is_empty() {
        return None;
    }
    if mode == TranslateSelectionMode::Manual
        && !manual_id.trim().is_empty()
        && let Some(pos) = installed.iter().position(|e| e.id == manual_id)
    {
        let chosen = installed.remove(pos);
        let dir = model_dir(base_dir, &chosen.id);
        return Some((chosen, dir));
    }
    // Auto mode: pick highest-priority installed model (HY-MT1.5-1.8B-GGUF primary -> NLLB -> M2M100)
    installed.sort_by_key(|e| find_spec(&e.id).map(|s| s.priority).unwrap_or(99));
    let chosen = installed.into_iter().next()?;
    let dir = model_dir(base_dir, &chosen.id);
    Some((chosen, dir))
}

fn find_local_gguf_file(dir: &Path) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    let mut best: Option<PathBuf> = None;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
        {
            if p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_uppercase().contains("Q4_K_M"))
            {
                return Some(p);
            }
            best = Some(p);
        }
    }
    best
}

fn find_llama_cli() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    // 1. Check beside the running executable
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("llama-cli.exe"));
        candidates.push(dir.join("runtime").join("llama").join("llama-cli.exe"));
    }
    // 2. Check TaypFast's managed runtime folder (%LOCALAPPDATA%\TypeFast\runtime\llama)
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("TypeFast")
                .join("runtime")
                .join("llama")
                .join("llama-cli.exe"),
        );
    }
    // 3. Check system PATH
    for name in ["llama-cli.exe", "llama-cli"] {
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                candidates.push(dir.join(name));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn target_lang_name(code: &str) -> &str {
    TARGET_LANGUAGES
        .iter()
        .find(|(c, _)| c.eq_ignore_ascii_case(code.trim()))
        .map(|(_, name)| *name)
        .unwrap_or(code)
}

/// Strips llama.cpp's interactive banner, echoed prompt, source text, timing footer, and
/// `Exiting...` lines so **strictly only the pure translated text** is returned and pasted.
fn clean_llama_output(raw: &str, source_text: &str) -> String {
    let mut cleaned = raw.replace("\r\n", "\n").replace('\r', "");
    // Strip ANSI escape codes if any
    if cleaned.contains('\x1b') {
        let mut out = String::with_capacity(cleaned.len());
        let mut chars = cleaned.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            } else {
                out.push(ch);
            }
        }
        cleaned = out;
    }

    let lines: Vec<&str> = cleaned.lines().collect();
    let src_compact: String = source_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    // If llama-cli echoed `> Translate ...`, skip the ENTIRE echoed prompt & source block
    // including any `... (truncated)` marker that llama.cpp b13810 inserts for long prompts.
    let mut start_idx = 0usize;
    if let Some(pos) = lines
        .iter()
        .position(|l| l.trim_start().starts_with("> Translate "))
    {
        start_idx = pos + 1;
        // If llama.cpp inserted `... (truncated)` anywhere in the echoed prompt block,
        // everything up to and including that line is guaranteed to be echoed source text.
        if let Some(trunc_rel) = lines[start_idx..]
            .iter()
            .take(24)
            .rposition(|l| l.contains("(truncated)"))
        {
            start_idx += trunc_rel + 1;
        }
        // Build a fast set of normalized source words for overlap detection
        let src_words: std::collections::HashSet<&str> = source_text
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|w| !w.is_empty())
            .collect();
        let mut consumed = String::new();
        while start_idx < lines.len() {
            let t = lines[start_idx].trim();
            if t.is_empty() {
                start_idx += 1;
                if !src_compact.is_empty() && consumed.len() >= src_compact.len() {
                    break;
                }
                continue;
            }
            // Any line containing llama.cpp's prompt truncation marker is part of the echoed prompt
            if t.contains("(truncated)") {
                start_idx += 1;
                continue;
            }
            let line_words: Vec<&str> = t
                .split_whitespace()
                .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
                .filter(|w| !w.is_empty())
                .collect();
            let overlap = if line_words.is_empty() {
                0
            } else {
                line_words.iter().filter(|w| src_words.contains(*w)).count()
            };
            let is_source_echo = !src_compact.is_empty()
                && (t == src_compact
                    || src_compact.contains(t)
                    || (!line_words.is_empty() && overlap * 100 >= line_words.len() * 65));
            if is_source_echo {
                if !consumed.is_empty() {
                    consumed.push(' ');
                }
                consumed.push_str(t);
                start_idx += 1;
                continue;
            }
            break;
        }
    }

    let mut out_lines = Vec::new();
    for line in &lines[start_idx..] {
        let t = line.trim();
        if t.starts_with("[ Prompt:")
            || t == "Exiting..."
            || t == "Loading model..."
            || t.starts_with("build      :")
            || t.starts_with("model      :")
            || t.starts_with("ftype      :")
            || t.starts_with("modalities :")
            || t.starts_with("available commands:")
            || t.starts_with("/exit")
            || t.starts_with("/regen")
            || t.starts_with("/clear")
            || t.starts_with("/read")
            || t.starts_with("/glob")
            || t.contains('█')
            || t.contains('▄')
            || t.contains('▀')
        {
            if t.starts_with("[ Prompt:") || t == "Exiting..." {
                break;
            }
            continue;
        }
        // Final safety check: drop any residual echoed source line or truncation marker
        if t.contains("(truncated)") || (!src_compact.is_empty() && t == src_compact) {
            continue;
        }
        out_lines.push(*line);
    }

    out_lines.join("\n").trim().to_owned()
}

/// Splits very long text on natural sentence/clause boundaries so long voice recordings
/// translate smoothly from start to finish without ever truncating or dropping words.
fn split_text_for_translation(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return vec![trimmed.to_owned()];
    }
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for sentence in trimmed.split_inclusive(['.', '?', '!', '؟', '。', '！', '？', '\n']) {
        let s = sentence.trim();
        if s.is_empty() {
            continue;
        }
        if !cur.is_empty() && cur.chars().count() + s.chars().count() + 1 > max_chars {
            chunks.push(cur.trim().to_owned());
            cur.clear();
        }
        if s.chars().count() > max_chars {
            // Fall back to word-level splitting for unpunctuated long runs
            for word in s.split_whitespace() {
                if !cur.is_empty() && cur.chars().count() + word.chars().count() + 1 > max_chars {
                    chunks.push(cur.trim().to_owned());
                    cur.clear();
                }
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(word);
            }
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(s);
        }
    }
    if !cur.trim().is_empty() {
        chunks.push(cur.trim().to_owned());
    }
    if chunks.is_empty() {
        vec![trimmed.to_owned()]
    } else {
        chunks
    }
}

fn find_llama_server(llama_cli: &Path) -> Option<PathBuf> {
    if let Some(dir) = llama_cli.parent() {
        let sibling = dir.join("llama-server.exe");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local)
            .join("TypeFast")
            .join("runtime")
            .join("llama")
            .join("llama-server.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

struct LlamaServerGuard {
    child: std::process::Child,
    base_url: String,
}

impl Drop for LlamaServerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_warm_llama_server(server_exe: &Path, gguf: &Path) -> Result<LlamaServerGuard> {
    // Bind briefly to port 0 to pick a guaranteed-free localhost port.
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    // Leave CPU headroom so the user's device stays responsive during long file translations.
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get().saturating_sub(1)).clamp(2, 6))
        .unwrap_or(4);

    let mut cmd = std::process::Command::new(server_exe);
    cmd.args(["-m"])
        .arg(gguf)
        .args([
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "-c",
            "4096",
            "-t",
            &threads.to_string(),
            "-np",
            "1",
            "--no-webui",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(parent) = server_exe.parent() {
        cmd.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().context("Failed to start llama-server.exe")?;
    let base_url = format!("http://127.0.0.1:{port}");
    let mut guard = LlamaServerGuard { child, base_url };

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    let health_url = format!("{}/health", guard.base_url);
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if let Ok(Some(status)) = guard.child.try_wait() {
            bail!("llama-server exited early with status {status}");
        }
        if let Ok(resp) = client.get(&health_url).send()
            && resp.status().is_success()
        {
            break;
        }
        if Instant::now() >= deadline {
            bail!("Timed out waiting for llama-server to load model");
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    Ok(guard)
}

fn server_chat_translate(
    client: &reqwest::blocking::Client,
    base_url: &str,
    user_prompt: &str,
    max_tokens: u32,
) -> Result<String> {
    let url = format!("{base_url}/v1/chat/completions");
    let body = serde_json::json!({
        "messages": [
            { "role": "user", "content": user_prompt }
        ],
        "temperature": 0.1,
        "max_tokens": max_tokens,
        "stream": false
    });
    let payload = serde_json::to_string(&body)?;
    let resp = client
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(payload)
        .send()
        .context("Failed to call local llama-server")?;
    ensure!(
        resp.status().is_success(),
        "llama-server returned HTTP {}",
        resp.status()
    );
    let val: serde_json::Value = serde_json::from_str(&resp.text()?)?;
    let content = val
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    ensure!(!content.is_empty(), "Translator returned empty output");
    Ok(content)
}

fn strip_line_number_prefix(line: &str) -> String {
    let l = line.trim();
    let bytes = l.as_bytes();
    let mut k = 0usize;
    while k < bytes.len() && bytes[k].is_ascii_digit() {
        k += 1;
    }
    if k > 0 && k < bytes.len() && matches!(bytes[k], b'.' | b')' | b':') {
        l[k + 1..].trim().to_owned()
    } else {
        l.to_owned()
    }
}

fn find_onnx_runtime() -> Option<(PathBuf, PathBuf)> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("runtime").join("onnx"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(
            PathBuf::from(local)
                .join("TypeFast")
                .join("runtime")
                .join("onnx"),
        );
    }
    for root in roots {
        let py = root.join("python.exe");
        let script = root.join("seq2seq_translate.py");
        if py.is_file() && script.is_file() {
            return Some((py, script));
        }
    }
    None
}

fn spawn_warm_onnx_server(
    py_exe: &Path,
    script: &Path,
    model_dir: &Path,
) -> Result<LlamaServerGuard> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get().saturating_sub(1)).clamp(2, 6))
        .unwrap_or(4);

    let mut cmd = std::process::Command::new(py_exe);
    cmd.arg(script)
        .args(["--model-dir"])
        .arg(model_dir)
        .args([
            "--threads",
            &threads.to_string(),
            "--serve",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(parent) = py_exe.parent() {
        cmd.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().context("Failed to start local ONNX translator server")?;
    let base_url = format!("http://127.0.0.1:{port}");
    let mut guard = LlamaServerGuard { child, base_url };

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    let health_url = format!("{}/health", guard.base_url);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(Some(status)) = guard.child.try_wait() {
            bail!("ONNX translator server exited early with status {status}");
        }
        if let Ok(resp) = client.get(&health_url).send()
            && resp.status().is_success()
        {
            break;
        }
        if Instant::now() >= deadline {
            bail!("Timed out waiting for ONNX model to load");
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    Ok(guard)
}

fn onnx_server_translate(
    client: &reqwest::blocking::Client,
    base_url: &str,
    text: &str,
    target_lang: &str,
    max_tokens: u32,
) -> Result<String> {
    let url = format!("{base_url}/translate");
    let body = serde_json::json!({
        "text": text,
        "target_lang": target_lang,
        "max_tokens": max_tokens,
    });
    let payload = serde_json::to_string(&body)?;
    let resp = client
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(payload)
        .send()
        .context("Failed to call local ONNX translator server")?;
    ensure!(
        resp.status().is_success(),
        "ONNX translator returned HTTP {}: {}",
        resp.status(),
        resp.text().unwrap_or_default()
    );
    let val: serde_json::Value = serde_json::from_str(&resp.text()?)?;
    let content = val
        .get("translation")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    ensure!(!content.is_empty(), "ONNX translator returned empty output");
    Ok(content)
}

/// Independent lifecycle handle for the loaded translation model.
pub struct TranslationEngine {
    pub model_id: String,
    pub model_name: String,
    pub format: TranslateFormat,
    pub model_dir: PathBuf,
    pub gguf_path: Option<PathBuf>,
    pub llama_cli: Option<PathBuf>,
    pub onnx_runtime: Option<(PathBuf, PathBuf)>,
}

impl TranslationEngine {
    pub fn load(
        base_dir: &Path,
        mode: TranslateSelectionMode,
        manual_id: &str,
    ) -> Result<Self> {
        let (entry, dir) = select_active_model(base_dir, mode, manual_id).ok_or_else(|| {
            anyhow::anyhow!(
                "No translation model downloaded yet. Open Translate Models to download one from Hugging Face."
            )
        })?;
        let gguf_path = if entry.format == TranslateFormat::Gguf {
            find_local_gguf_file(&dir)
        } else {
            None
        };
        let llama_cli = if entry.format == TranslateFormat::Gguf {
            find_llama_cli()
        } else {
            None
        };
        let onnx_runtime = if entry.format == TranslateFormat::Onnx {
            find_onnx_runtime()
        } else {
            None
        };
        Ok(Self {
            model_id: entry.id,
            model_name: entry.name,
            format: entry.format,
            model_dir: dir,
            gguf_path,
            llama_cli,
            onnx_runtime,
        })
    }

    pub fn runtime_ready(&self) -> bool {
        match self.format {
            TranslateFormat::Gguf => self.gguf_path.is_some() && self.llama_cli.is_some(),
            TranslateFormat::Onnx => self.onnx_runtime.is_some(),
        }
    }

    pub fn runtime_note(&self) -> String {
        match self.format {
            TranslateFormat::Gguf if self.llama_cli.is_some() => {
                "Local llama.cpp runtime detected — ready for fast translation".to_owned()
            }
            TranslateFormat::Gguf => {
                "GGUF model downloaded & verified. Place llama-cli.exe in runtime\\llama\\ or PATH.".to_owned()
            }
            TranslateFormat::Onnx if self.onnx_runtime.is_some() => {
                "Local ONNX seq2seq runtime detected — ready for fast translation".to_owned()
            }
            TranslateFormat::Onnx => {
                "ONNX model downloaded & verified. Missing runtime\\onnx\\seq2seq_translate.py.".to_owned()
            }
        }
    }

    /// Translates `text` into `target_lang` using the loaded local model runtime.
    /// Never returns fake/mocked output: if the local inference binary is unavailable,
    /// returns an explicit actionable error.
    pub fn translate(&self, text: &str, target_lang: &str) -> Result<String> {
        let clean = text.trim();
        ensure!(!clean.is_empty(), "Nothing to translate");
        match self.format {
            TranslateFormat::Gguf => {
                let gguf = self
                    .gguf_path
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("GGUF weight file missing in {}", self.model_dir.display()))?;
                let cli = self.llama_cli.as_ref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "{} is downloaded & verified, but llama-cli.exe was not found on PATH.",
                        self.model_name
                    )
                })?;
                let lang_name = target_lang_name(target_lang);
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get().clamp(2, 8))
                    .unwrap_or(4);
                let threads_str = threads.to_string();
                let chunks = split_text_for_translation(clean, 800);
                let mut translated_parts = Vec::with_capacity(chunks.len());

                for chunk in chunks {
                    let est_tokens = (chunk.chars().count() / 2).max(16);
                    let max_new = (est_tokens * 2 + 128).clamp(256, 2048);
                    let ctx = (est_tokens + max_new + 256).clamp(2048, 8192);
                    let max_new_str = max_new.to_string();
                    let ctx_str = ctx.to_string();

                    let prompt = format!(
                        "Translate the following segment into {lang_name}, without additional explanation.\n\n{chunk}"
                    );
                    let mut cmd = std::process::Command::new(cli);
                    cmd.args(["-m"])
                        .arg(gguf)
                        .args([
                            "-p",
                            &prompt,
                            "-n",
                            &max_new_str,
                            "-c",
                            &ctx_str,
                            "-t",
                            &threads_str,
                            "--temp",
                            "0.1",
                            "--single-turn",
                            "--no-display-prompt",
                        ]);
                    if let Some(parent) = cli.parent() {
                        cmd.current_dir(parent);
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    let out = cmd.output().context("Failed to launch llama-cli.exe")?;
                    ensure!(
                        out.status.success(),
                        "llama-cli exited with {}: {}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                    let raw_stdout = String::from_utf8_lossy(&out.stdout);
                    let translated = clean_llama_output(&raw_stdout, &chunk);
                    ensure!(!translated.is_empty(), "Translator returned empty output");
                    translated_parts.push(translated);
                }
                Ok(translated_parts.join(" "))
            }
            TranslateFormat::Onnx => {
                let (py_exe, script) = self.onnx_runtime.as_ref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "{} (ONNX) is downloaded & verified, but the local ONNX runtime was not found in runtime\\onnx\\.",
                        self.model_name
                    )
                })?;
                let threads = std::thread::available_parallelism()
                    .map(|n| (n.get().saturating_sub(1)).clamp(2, 6))
                    .unwrap_or(4);
                let chunks = split_text_for_translation(clean, 500);
                let tmp_dir = std::env::temp_dir();
                let mut parts = Vec::with_capacity(chunks.len());

                for (idx, chunk) in chunks.into_iter().enumerate() {
                    let tmp_file =
                        tmp_dir.join(format!("taypfast-onnx-{}-{idx}.txt", std::process::id()));
                    fs::write(&tmp_file, chunk.as_bytes())?;
                    let max_tok = ((chunk.chars().count()) + 128).clamp(128, 512).to_string();
                    let mut cmd = std::process::Command::new(py_exe);
                    cmd.arg(script)
                        .args(["--model-dir"])
                        .arg(&self.model_dir)
                        .args([
                            "--threads",
                            &threads.to_string(),
                            "--target",
                            target_lang,
                            "--max-tokens",
                            &max_tok,
                            "--text-file",
                        ])
                        .arg(&tmp_file);
                    if let Some(parent) = py_exe.parent() {
                        cmd.current_dir(parent);
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    let out = cmd.output();
                    let _ = fs::remove_file(&tmp_file);
                    let out = out.context("Failed to launch local ONNX translator")?;
                    ensure!(
                        out.status.success(),
                        "ONNX translator failed ({}): {}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                    let translated = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    ensure!(!translated.is_empty(), "ONNX translator returned empty output");
                    parts.push(translated);
                }
                Ok(parts.join(" "))
            }
        }
    }

    /// High-speed batch translation for Audio Files segments.
    /// Keeps a single ephemeral server warm in memory (llama-server.exe for GGUF, or
    /// seq2seq_translate.py HTTP server for ONNX) so the model loads ONCE instead of per batch,
    /// preserves 1:1 segment count for exact timestamp alignment, and terminates the server
    /// immediately on return so zero RAM/CPU is retained while idle.
    pub fn translate_segments_fast(
        &self,
        texts: &[String],
        target_lang: &str,
        mut on_progress: impl FnMut(usize, usize),
    ) -> Result<Vec<String>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let lang_name = target_lang_name(target_lang);
        let total = texts.len();

        // Warm ONNX seq2seq server for M2M100-418M and NLLB-200-distilled-600M
        if self.format == TranslateFormat::Onnx
            && let Some((py_exe, script)) = &self.onnx_runtime
            && let Ok(server) = spawn_warm_onnx_server(py_exe, script, &self.model_dir)
        {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()?;
            let mut results = Vec::with_capacity(total);
            for (i, s) in texts.iter().enumerate() {
                let t = s.trim();
                if t.is_empty() {
                    results.push(String::new());
                } else {
                    let max_tok = ((t.chars().count()) + 128).clamp(96, 512) as u32;
                    results.push(onnx_server_translate(
                        &client,
                        &server.base_url,
                        t,
                        target_lang,
                        max_tok,
                    )?);
                }
                on_progress(i + 1, total);
            }
            return Ok(results);
        }

        // Prefer warm llama-server.exe for ~10x faster multi-minute file translation.
        if self.format == TranslateFormat::Gguf
            && let (Some(gguf), Some(cli)) = (&self.gguf_path, &self.llama_cli)
            && let Some(server_exe) = find_llama_server(cli)
            && let Ok(server) = spawn_warm_llama_server(&server_exe, gguf)
        {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()?;
            let mut results = Vec::with_capacity(total);
            let mut pos = 0usize;

            while pos < total {
                let mut batch_end = pos;
                let mut batch_chars = 0usize;
                while batch_end < total && batch_end - pos < 28 {
                    let len = texts[batch_end].chars().count();
                    if batch_end > pos && batch_chars + len > 1400 {
                        break;
                    }
                    batch_chars += len + 6;
                    batch_end += 1;
                }
                let batch = &texts[pos..batch_end];
                let max_tok = ((batch_chars / 2) * 2 + 128).clamp(256, 2048) as u32;

                if batch.len() == 1 {
                    let prompt = format!(
                        "Translate the following segment into {lang_name}, without additional explanation.\n\n{}",
                        batch[0].trim()
                    );
                    results.push(server_chat_translate(
                        &client,
                        &server.base_url,
                        &prompt,
                        max_tok,
                    )?);
                } else {
                    let numbered: String = batch
                        .iter()
                        .enumerate()
                        .map(|(i, s)| format!("{}. {}", i + 1, s.trim()))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let prompt = format!(
                        "Translate each numbered line below into {lang_name}. Keep the exact same line numbering (1., 2., ...). Output only the translated lines without explanation.\n\n{numbered}"
                    );
                    let raw =
                        server_chat_translate(&client, &server.base_url, &prompt, max_tok)?;
                    let lines: Vec<String> = raw
                        .lines()
                        .map(|l| l.trim())
                        .filter(|l| !l.is_empty())
                        .map(strip_line_number_prefix)
                        .collect();
                    if lines.len() == batch.len() {
                        results.extend(lines);
                    } else {
                        // Fast 1-to-1 fallback over the SAME warm server (no reload overhead)
                        for s in batch {
                            let p = format!(
                                "Translate the following segment into {lang_name}, without additional explanation.\n\n{}",
                                s.trim()
                            );
                            let t_max = ((s.chars().count()) + 128).clamp(128, 1024) as u32;
                            results.push(server_chat_translate(
                                &client,
                                &server.base_url,
                                &p,
                                t_max,
                            )?);
                        }
                    }
                }
                pos = batch_end;
                on_progress(pos, total);
            }
            // `server` drops here, immediately killing llama-server.exe and freeing all RAM.
            return Ok(results);
        }

        // Fallback: single-shot CLI path
        let mut results = Vec::with_capacity(total);
        for (i, s) in texts.iter().enumerate() {
            results.push(self.translate(s, target_lang)?);
            on_progress(i + 1, total);
        }
        Ok(results)
    }
}

pub const TARGET_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ar", "Arabic"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("ru", "Russian"),
    ("tr", "Turkish"),
    ("pt", "Portuguese"),
    ("it", "Italian"),
    ("hi", "Hindi"),
    ("uk", "Ukrainian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("sv", "Swedish"),
    ("no", "Norwegian"),
    ("da", "Danish"),
    ("fi", "Finnish"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("fa", "Persian"),
    ("ur", "Urdu"),
    ("id", "Indonesian"),
    ("ms", "Malay"),
    ("th", "Thai"),
    ("vi", "Vietnamese"),
    ("bn", "Bengali"),
    ("ta", "Tamil"),
    ("ro", "Romanian"),
    ("cs", "Czech"),
    ("hu", "Hungarian"),
    ("bg", "Bulgarian"),
    ("hr", "Croatian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sr", "Serbian"),
    ("sw", "Swahili"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_catalog_contains_all_three_models() {
        let cat = default_catalog(Path::new("__nonexistent_taypfast_translate_test__"));
        assert_eq!(cat.len(), 3);
        let ids: Vec<&str> = cat.iter().map(|e| e.id.as_str()).collect();
        assert!(ids.contains(&"hy-mt1.5-1.8b-gguf"));
        assert!(ids.contains(&"m2m100-418m-onnx"));
        assert!(ids.contains(&"nllb-200-distilled-600m-onnx"));
    }

    #[test]
    fn safe_path_validation() {
        assert!(is_safe_rel_path("HY-MT1.5-1.8B-Q4_K_M.gguf"));
        assert!(is_safe_rel_path("onnx/encoder_model_quantized.onnx"));
        assert!(!is_safe_rel_path("../evil.gguf"));
        assert!(!is_safe_rel_path("/abs.gguf"));
        assert!(!is_safe_rel_path("C:\\evil.gguf"));
    }

    #[test]
    fn cleans_llama_cli_output() {
        let sample = "\nLoading model...\n\n▄▄ ▄▄\nbuild      : b13810\n\n> Translate the following segment into English, without additional explanation.\n\nمرحبا كيف حالك اليوم\nHello, how are you doing today?\n\n[ Prompt: 377.2 t/s | Generation: 50.0 t/s ]\n\nExiting...\n";
        assert_eq!(
            clean_llama_output(sample, "مرحبا كيف حالك اليوم"),
            "Hello, how are you doing today?"
        );
    }

    #[test]
    fn cleans_truncated_echoed_source_lines() {
        let src = "أخير وهو خاص بتنظيم قسم المودلز فبدل ما تخليها ترانزيت موديلز وسبيتش موديلز في كل واحد فيه قسم يخلي التطبيق شغال بشكل صحيح";
        let sample = "> Translate the following segment into English, without additional explanation.\n\nأخير، وهو خاص بتنظيم قسم المودلز، فبدل ما تخليها ترانزيت موديلز\nصحيح، والتطبيق شغال بشكل صحيح، والإصلاحات الأخيرة كانت موفقة.\n... (truncated) ... طيب، ممتاز جدا، كل شي شغال بشكل\nWell, everything is working fine.\nThe application is also functioning properly.\n\n[ Prompt: 350.0 t/s | Generation: 48.0 t/s ]\nExiting...\n";
        assert_eq!(
            clean_llama_output(sample, src),
            "Well, everything is working fine.\nThe application is also functioning properly."
        );
    }
}
