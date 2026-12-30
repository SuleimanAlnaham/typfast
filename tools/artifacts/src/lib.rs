use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

pub const MAX_EXPANDED_PACK_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_COMPRESSED_PACK_BYTES: u64 = 160 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub repository: String,
    pub revision: String,
    pub hub_license: String,
    pub engine_api: u32,
    pub artifacts: Vec<Artifact>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Artifact {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub expanded_bytes: u64,
    pub expanded_sha256: String,
}

impl Artifact {
    pub fn file_name(&self) -> Option<&str> {
        self.path.strip_prefix("models/")
    }
}

pub fn pinned_manifest() -> io::Result<Manifest> {
    serde_json::from_str(include_str!("../../../models/tinyasr.json")).map_err(io::Error::from)
}

pub fn pinned_artifact(name: &str) -> Option<Artifact> {
    let manifest = pinned_manifest().ok()?;
    manifest
        .artifacts
        .into_iter()
        .find(|a| a.file_name() == Some(name))
}

pub fn is_safe_model_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.starts_with('.')
}

pub fn sha256_hex(reader: impl Read, max_bytes: u64) -> io::Result<(u64, String)> {
    let mut digest = Sha256::new();
    let mut input = reader.take(max_bytes);
    let mut buffer = [0; 32 * 1024];
    let mut count = 0u64;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
        count += n as u64;
    }
    let actual: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((count, actual))
}

pub fn verify(reader: impl Read, size: u64, hash: &str) -> io::Result<()> {
    let (count, actual) = sha256_hex(reader, size + 1)?;
    if count != size || actual != hash {
        return Err(io::Error::other("artifact size or SHA-256 mismatch"));
    }
    Ok(())
}

pub fn decompress_bounded(compressed: &[u8], max_expanded: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(compressed)
        .take(max_expanded + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_expanded {
        return Err(io::Error::other(format!(
            "decompressed artifact exceeds {max_expanded} byte limit"
        )));
    }
    Ok(bytes)
}

pub fn verify_gz_file(path: &Path, expected_size: Option<u64>, expected_sha256: Option<&str>) -> io::Result<()> {
    let meta = fs::metadata(path)?;
    if let Some(size) = expected_size
        && meta.len() != size
    {
        return Err(io::Error::other(format!(
            "size mismatch: expected {size}, got {}",
            meta.len()
        )));
    }
    if meta.len() > MAX_COMPRESSED_PACK_BYTES {
        return Err(io::Error::other("compressed file exceeds safety limit"));
    }
    let file = File::open(path)?;
    let (_, actual_hash) = sha256_hex(file, MAX_COMPRESSED_PACK_BYTES + 1)?;
    if let Some(expected) = expected_sha256
        && !actual_hash.eq_ignore_ascii_case(expected)
    {
        return Err(io::Error::other(format!(
            "SHA-256 mismatch: expected {expected}, got {actual_hash}"
        )));
    }
    // Verify gzip stream is valid and bounded without holding extra copies beyond one file
    let gz = File::open(path)?;
    let mut decoder = flate2::read::GzDecoder::new(gz).take(MAX_EXPANDED_PACK_BYTES + 1);
    let mut total = 0u64;
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = decoder.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_EXPANDED_PACK_BYTES {
            return Err(io::Error::other("decompressed file exceeds safety limit"));
        }
    }
    if total == 0 {
        return Err(io::Error::other("decompressed artifact is empty"));
    }
    Ok(())
}

pub fn read_model_file(dir: &Path, name: &str, pinned: Option<&Artifact>) -> io::Result<Vec<u8>> {
    if !is_safe_model_name(name) {
        return Err(io::Error::other("unsafe model filename"));
    }
    let file = File::open(dir.join(name))
        .map_err(|e| io::Error::new(e.kind(), format!("Cannot open {name}: {e}")))?;
    if let Some(a) = pinned {
        let mut compressed = Vec::new();
        file.take(a.bytes + 1).read_to_end(&mut compressed)?;
        verify(&compressed[..], a.bytes, &a.sha256)?;
        let bytes = decompress_bounded(&compressed, a.expanded_bytes)?;
        verify(&bytes[..], a.expanded_bytes, &a.expanded_sha256)?;
        Ok(bytes)
    } else {
        let mut compressed = Vec::new();
        file.take(MAX_COMPRESSED_PACK_BYTES + 1)
            .read_to_end(&mut compressed)?;
        if compressed.len() as u64 > MAX_COMPRESSED_PACK_BYTES {
            return Err(io::Error::other(format!("{name} exceeds compressed size limit")));
        }
        decompress_bounded(&compressed, MAX_EXPANDED_PACK_BYTES)
    }
}

/// Strictly loads and verifies the 4 pinned manifest artifacts.
pub fn load(dir: &Path, api: u32) -> io::Result<HashMap<String, Vec<u8>>> {
    let manifest = pinned_manifest()?;
    if api != manifest.engine_api {
        return Err(io::Error::other("TinyASR API mismatch"));
    }
    let mut models = HashMap::new();
    for a in &manifest.artifacts {
        let name = a
            .file_name()
            .ok_or_else(|| io::Error::other("invalid manifest"))?;
        let bytes = read_model_file(dir, name, Some(a))?;
        models.insert(name.to_owned(), bytes);
    }
    Ok(models)
}

pub struct InstalledArtifacts {
    pub vad: Vec<u8>,
    pub lid: Vec<u8>,
    pub para: Option<Vec<u8>>,
    pub packs: Vec<(String, Vec<u8>)>,
    pub skipped: Vec<(String, String)>,
}

/// Loads `silero_vad.onnx.gz`, `tinylid.bin.gz`, optional `tinypar.tpar.gz`,
/// and every valid `*.tzf.gz` pack present in `dir`.
/// Pinned manifest files are strictly verified against their SHA-256 hashes.
pub fn load_installed(dir: &Path, api: u32) -> io::Result<InstalledArtifacts> {
    let manifest = pinned_manifest()?;
    if api != manifest.engine_api {
        return Err(io::Error::other("TinyASR API mismatch"));
    }
    let pinned_map: HashMap<String, Artifact> = manifest
        .artifacts
        .into_iter()
        .filter_map(|a| Some((a.file_name()?.to_owned(), a)))
        .collect();

    let vad = read_model_file(dir, "silero_vad.onnx.gz", pinned_map.get("silero_vad.onnx.gz"))?;
    let lid = read_model_file(dir, "tinylid.bin.gz", pinned_map.get("tinylid.bin.gz"))?;

    let para_path = dir.join("tinypar.tpar.gz");
    let para = if para_path.is_file() {
        read_model_file(dir, "tinypar.tpar.gz", None).ok()
    } else {
        None
    };

    let mut entries: Vec<String> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.ends_with(".tzf.gz") && is_safe_model_name(name))
        .collect();
    entries.sort();

    let mut packs = Vec::new();
    let mut skipped = Vec::new();
    for name in entries {
        match read_model_file(dir, &name, pinned_map.get(&name)) {
            Ok(bytes) => packs.push((name, bytes)),
            Err(e) => skipped.push((name, e.to_string())),
        }
    }

    Ok(InstalledArtifacts {
        vad,
        lid,
        para,
        packs,
        skipped,
    })
}

/// Lists `.gz` model files currently installed in `dir` with their file sizes.
pub fn list_local_files(dir: &Path) -> Vec<(String, u64)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(String, u64)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = e.file_name().into_string().ok()?;
            if name.ends_with(".gz") && is_safe_model_name(&name) {
                Some((name, meta.len()))
            } else {
                None
            }
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_corruption_and_excess_output() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify(&b"abc"[..], 3, digest).is_ok());
        for bad in [b"abd".as_slice(), b"ab", b"abcd"] {
            assert!(verify(bad, 3, digest).is_err());
        }
    }

    #[test]
    fn rejects_unsafe_names() {
        assert!(is_safe_model_name("ar.tzf.gz"));
        assert!(!is_safe_model_name("../evil.tzf.gz"));
        assert!(!is_safe_model_name("models/ar.tzf.gz"));
        assert!(!is_safe_model_name(".hidden.gz"));
        assert!(!is_safe_model_name(""));
    }
}
