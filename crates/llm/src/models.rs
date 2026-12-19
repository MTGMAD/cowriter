//! The built-in models, and downloading one on first run.
//!
//! Models are base (not chat) models: they continue text the way the writer
//! would, which is exactly what autocomplete needs. Both are Apache-2.0.

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct ModelInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const STANDARD: ModelInfo = ModelInfo {
    name: "standard",
    description: "Qwen3 1.7B Base, Q4_K_M (best quality)",
    file: "Qwen3-1.7B-Base.Q4_K_M.gguf",
    url: "https://huggingface.co/mradermacher/Qwen3-1.7B-Base-GGUF/resolve/main/Qwen3-1.7B-Base.Q4_K_M.gguf",
    size: 1_107_409_024,
    sha256: "8b5d946a169e62dd49444be8858c8a7f06067573de990b2bc19380d3a260b5fa",
};

pub const LIGHT: ModelInfo = ModelInfo {
    name: "light",
    description: "Qwen3 0.6B Base, Q8_0 (faster, uses less memory and battery)",
    file: "Qwen3-0.6B-Base.Q8_0.gguf",
    url: "https://huggingface.co/mradermacher/Qwen3-0.6B-Base-GGUF/resolve/main/Qwen3-0.6B-Base.Q8_0.gguf",
    size: 639_447_232,
    sha256: "4b088f1793f6cba9f0c2f77ab835ef6734f205c2159168698c6e1a51b7df168a",
};

pub const ALL: &[&ModelInfo] = &[&STANDARD, &LIGHT];

pub fn models_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("cowriter")
        .join("models")
}

fn catalog(name: &str) -> Option<&'static ModelInfo> {
    ALL.iter()
        .copied()
        .find(|m| m.name.eq_ignore_ascii_case(name))
}

/// Where the model named in the config lives. Does not download.
pub fn resolve(name_or_path: &str) -> Result<PathBuf, String> {
    let path = match catalog(name_or_path) {
        Some(m) => models_dir().join(m.file),
        None => PathBuf::from(name_or_path),
    };
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("model file not found: {}", path.display()))
    }
}

/// Makes sure the model named in the config is on disk, downloading a built-in
/// model if needed. `progress` gets (bytes so far, total bytes).
pub fn ensure(name_or_path: &str, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let Some(info) = catalog(name_or_path) else {
        // A user-supplied .gguf path.
        return resolve(name_or_path);
    };
    let dir = models_dir();
    let dest = dir.join(info.file);
    if dest.is_file() {
        return Ok(dest);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    download(info, &dest, &mut progress)?;
    Ok(dest)
}

fn download(
    info: &ModelInfo,
    dest: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    let part = dest.with_extension("gguf.part");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let resp = agent
        .get(info.url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    let mut last_report = Instant::now() - Duration::from_secs(1);
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| format!("could not save the model: {e}"))?;
        done += n as u64;
        if last_report.elapsed() >= Duration::from_millis(250) {
            progress(done, info.size);
            last_report = Instant::now();
        }
    }
    progress(done, info.size);
    file.flush().map_err(|e| e.to_string())?;
    drop(file);

    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if done != info.size || digest != info.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "the downloaded model did not match (got {done} bytes, sha256 {digest}); it was deleted, please try again"
        ));
    }
    std::fs::rename(&part, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_lookup() {
        assert_eq!(catalog("Standard").unwrap().file, STANDARD.file);
        assert_eq!(catalog("light").unwrap().size, LIGHT.size);
        assert!(catalog("/tmp/x.gguf").is_none());
        for m in ALL {
            assert_eq!(m.sha256.len(), 64);
            assert!(m.url.ends_with(m.file));
        }
    }
}
