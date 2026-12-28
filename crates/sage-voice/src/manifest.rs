use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::VoiceError;
use crate::models::{MEL_FEATURES, ModelFileSpec, PARAKEET_V3, VOICE_MODELS, VoiceModel};

pub(crate) const ORT_VERSION: &str = "1.23.2";

const NUGET_ORT_URL: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg";

pub(crate) const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "huggingface.co",
    "cdn-lfs-us-1.hf.co",
    "cdn-lfs.hf.co",
    "cas-bridge.xethub.hf.co",
    "api.nuget.org",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrtRuntimeSpec {
    pub platform_id: &'static str,
    pub library_filename: &'static str,
    pub archive_url: &'static str,
    pub deflate_offset: u64,
    pub compressed_bytes: u64,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

pub fn current_ort_runtime_spec() -> Option<OrtRuntimeSpec> {
    ort_runtime_spec_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub(crate) fn ort_runtime_spec_for(os: &str, arch: &str) -> Option<OrtRuntimeSpec> {
    match (os, arch) {
        ("windows", "x86_64") => Some(OrtRuntimeSpec {
            platform_id: "win-x64",
            library_filename: "onnxruntime.dll",
            archive_url: NUGET_ORT_URL,
            deflate_offset: 117_650_311,
            compressed_bytes: 5_378_414,
            expected_bytes: 14_186_016,
            sha256: "dec964ab1ee36cc9b0ae247d13b376627992fc57dec0454354017ab8fd84f1ea",
        }),
        ("windows", "aarch64") => Some(OrtRuntimeSpec {
            platform_id: "win-arm64",
            library_filename: "onnxruntime.dll",
            archive_url: NUGET_ORT_URL,
            deflate_offset: 112_250_309,
            compressed_bytes: 5_387_260,
            expected_bytes: 14_868_512,
            sha256: "99a11bb077f723a81d100fd98099f332e4178bbb7025ac10fd40699a0b82c2f0",
        }),
        ("macos", "aarch64") => Some(OrtRuntimeSpec {
            platform_id: "osx-arm64",
            library_filename: "libonnxruntime.dylib",
            archive_url: NUGET_ORT_URL,
            deflate_offset: 90_931_007,
            compressed_bytes: 9_821_051,
            expected_bytes: 35_138_784,
            sha256: "d306d2bc768540766c7ed8a1e0ff05d2870c77a934ebeee4a7bafa1b732ef299",
        }),
        ("macos", "x86_64") => Some(OrtRuntimeSpec {
            platform_id: "osx-x64",
            library_filename: "libonnxruntime.dylib",
            archive_url: NUGET_ORT_URL,
            deflate_offset: 100_752_132,
            compressed_bytes: 11_498_106,
            expected_bytes: 39_742_608,
            sha256: "8c9c78de65ea3786f987c0d980e9c1b13a3a5fbc6b3e2965ba05b450e6e4c054",
        }),
        ("linux", "x86_64") => Some(OrtRuntimeSpec {
            platform_id: "linux-x64",
            library_filename: "libonnxruntime.so",
            archive_url: NUGET_ORT_URL,
            deflate_offset: 82_801_673,
            compressed_bytes: 8_127_488,
            expected_bytes: 22_326_072,
            sha256: "13ab8084954fa4a47c777880180b90810d6020f021441395712b48a75b74c68b",
        }),
        ("linux", "aarch64") => Some(OrtRuntimeSpec {
            platform_id: "linux-arm64",
            library_filename: "libonnxruntime.so",
            archive_url: NUGET_ORT_URL,
            deflate_offset: 75_727_728,
            compressed_bytes: 7_071_758,
            expected_bytes: 18_693_384,
            sha256: "648ffa64fbe027ae27139109410900cf776a030dec2dbbac51053318cc44c286",
        }),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct VoicePaths {
    root: PathBuf,
    shared: Option<PathBuf>,
}

impl VoicePaths {
    pub fn new(root: PathBuf, shared: Option<PathBuf>) -> Self {
        Self { root, shared }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn model_dir(&self, model: &VoiceModel) -> PathBuf {
        self.root.join("models").join(model.id)
    }

    pub(crate) fn places_in(folder: &Path, model: &VoiceModel) -> [PathBuf; 2] {
        [folder.to_owned(), folder.join(model.id)]
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime").join(format!("ort-{ORT_VERSION}"))
    }

    pub fn ort_library_path(&self, spec: OrtRuntimeSpec) -> PathBuf {
        self.runtime_dir().join(spec.library_filename)
    }

    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub(crate) fn has_shared_folder(&self) -> bool {
        self.shared.is_some()
    }

    pub fn reuse_features_beside_parakeet(&self) {
        let file = MEL_FEATURES;
        let wanted = self.runtime_dir().join(file.filename);
        let beside = self.model_dir(&PARAKEET_V3).join(file.filename);
        if self.runtime_dir().is_dir()
            && !file_matches_size(&wanted, file.expected_bytes)
            && verify_file_digest(&beside, file.expected_bytes, file.sha256).is_ok()
            && let Err(error) = std::fs::copy(&beside, &wanted)
        {
            tracing::warn!(%error, "the speech features could not be moved to the voice engine");
        }
    }

    pub fn is_engine_ready(&self, ort: OrtRuntimeSpec) -> bool {
        file_matches_size(&self.ort_library_path(ort), ort.expected_bytes)
            && holds_files(&self.runtime_dir(), &[MEL_FEATURES])
    }

    pub fn installed_dir(&self, model: &VoiceModel) -> Option<PathBuf> {
        let shared = self.shared.iter();
        std::iter::once(self.model_dir(model))
            .chain(shared.flat_map(|folder| Self::places_in(folder, model)))
            .find(|place| holds_files(place, model.files))
    }

    pub fn models_in_shared_folder(&self) -> Vec<VoiceModel> {
        let Some(folder) = &self.shared else {
            return Vec::new();
        };
        let is_there = |model: &&VoiceModel| {
            let places = Self::places_in(folder, model);
            places.iter().any(|place| holds_files(place, model.files))
        };
        VOICE_MODELS.iter().filter(is_there).copied().collect()
    }

    pub fn is_ready_fast(&self, ort: OrtRuntimeSpec, model: &VoiceModel) -> bool {
        self.is_engine_ready(ort) && self.installed_dir(model).is_some()
    }

    pub fn has_own_files(&self, model: &VoiceModel) -> bool {
        self.has_model_files(model)
            || self.has_engine_files() && !VOICE_MODELS.iter().any(|it| self.has_model_files(it))
    }

    pub(crate) fn has_model_files(&self, model: &VoiceModel) -> bool {
        let mut files = model.files.iter();
        self.model_dir(model).exists() || files.any(|file| self.part_path(file).exists())
    }

    fn has_engine_files(&self) -> bool {
        current_ort_runtime_spec().is_some_and(|ort| {
            self.ort_part_path(ort).exists()
                || !self.has_shared_folder() && self.ort_library_path(ort).exists()
        })
    }

    pub(crate) fn part_path(&self, file: &ModelFileSpec) -> PathBuf {
        let version = &file.sha256[..12];
        self.temp_dir()
            .join(format!("{}.{version}.part", file.filename))
    }

    pub(crate) fn ort_part_path(&self, ort: OrtRuntimeSpec) -> PathBuf {
        self.temp_dir()
            .join(format!("{}.deflate.part", ort.library_filename))
    }

    pub fn missing_download_bytes(&self, ort: OrtRuntimeSpec, model: &VoiceModel) -> u64 {
        let missing = self.missing_parts(ort, model).into_iter();
        missing.map(|(_, bytes)| bytes).sum()
    }

    pub fn remaining_download_bytes(&self, ort: OrtRuntimeSpec, model: &VoiceModel) -> u64 {
        let missing = self.missing_parts(ort, model).into_iter();
        missing
            .map(|(part, bytes)| bytes.saturating_sub(file_len(&part)))
            .sum()
    }

    fn missing_parts(&self, ort: OrtRuntimeSpec, model: &VoiceModel) -> Vec<(PathBuf, u64)> {
        let mut missing = Vec::new();
        if !file_matches_size(&self.ort_library_path(ort), ort.expected_bytes) {
            missing.push((self.ort_part_path(ort), ort.compressed_bytes));
        }
        let mut wanted = vec![(self.runtime_dir(), MEL_FEATURES)];
        if self.installed_dir(model).is_none() {
            let own = self.model_dir(model);
            wanted.extend(model.files.iter().map(|file| (own.clone(), *file)));
        }
        let files = wanted
            .iter()
            .filter(|(folder, file)| !holds_files(folder, &[*file]))
            .map(|(_, file)| (self.part_path(file), file.expected_bytes));
        missing.extend(files);
        missing
    }
}

pub(crate) fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}

fn holds_files(folder: &Path, files: &[ModelFileSpec]) -> bool {
    files
        .iter()
        .all(|file| file_matches_size(&folder.join(file.filename), file.expected_bytes))
}

pub fn file_matches_size(path: &Path, expected_bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == expected_bytes)
}

pub(crate) fn sha256_file(path: &Path) -> io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total += read as u64;
    }
    let digest = hasher.finalize();
    Ok((total, hex_lower(&digest)))
}

pub fn verify_file_digest(
    path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
) -> Result<(), VoiceError> {
    let (actual_bytes, actual_sha256) =
        sha256_file(path).map_err(|source| VoiceError::ReadArtifact {
            path: path.display().to_string(),
            source,
        })?;
    if actual_bytes != expected_bytes {
        return Err(VoiceError::ArtifactSizeMismatch {
            expected: expected_bytes,
            actual: actual_bytes,
        });
    }
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        return Err(VoiceError::ArtifactDigestMismatch {
            expected: expected_sha256.to_owned(),
            actual: actual_sha256,
        });
    }
    Ok(())
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn is_allowed_download_host(host: &str) -> bool {
    let normalized = host.to_ascii_lowercase();
    if ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed| normalized == *allowed)
    {
        return true;
    }
    normalized.ends_with(".hf.co")
        && normalized.len() > ".hf.co".len()
        && !normalized.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_covers_all_six_desktop_targets() {
        for (os, arch) in [
            ("windows", "x86_64"),
            ("windows", "aarch64"),
            ("macos", "aarch64"),
            ("macos", "x86_64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
        ] {
            let spec = ort_runtime_spec_for(os, arch).expect("target supported");
            assert_eq!(spec.sha256.len(), 64);
            assert!(spec.compressed_bytes < spec.expected_bytes);
            assert!(spec.archive_url.starts_with("https://api.nuget.org/"));
        }
    }

    #[test]
    fn download_host_allowlist_rejects_unknown_hosts() {
        assert!(is_allowed_download_host("huggingface.co"));
        assert!(is_allowed_download_host("api.nuget.org"));
        assert!(!is_allowed_download_host("evil.example.com"));
        assert!(!is_allowed_download_host("huggingface.co.evil.com"));
    }
}
