use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::VoiceError;

pub const PARAKEET_TDT_V3_MODEL_ID: &str = "parakeet-tdt-0.6b-v3";
pub(crate) const ORT_VERSION: &str = "1.23.2";

const HF_COMMIT_BASE: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce";

pub(crate) const NUGET_ORT_URL: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg";

pub(crate) const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "huggingface.co",
    "cdn-lfs-us-1.hf.co",
    "cdn-lfs.hf.co",
    "cas-bridge.xethub.hf.co",
    "api.nuget.org",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFileSpec {
    pub filename: &'static str,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

impl ModelFileSpec {
    pub(crate) fn url(&self) -> String {
        format!("{HF_COMMIT_BASE}/{}", self.filename)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrtRuntimeSpec {
    pub library_filename: &'static str,
    pub deflate_offset: u64,
    pub compressed_bytes: u64,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

pub const PARAKEET_V3_FILES: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "encoder-model.int8.onnx",
        expected_bytes: 652_183_999,
        sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
    },
    ModelFileSpec {
        filename: "decoder_joint-model.int8.onnx",
        expected_bytes: 18_202_004,
        sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
    },
    ModelFileSpec {
        filename: "nemo128.onnx",
        expected_bytes: 139_764,
        sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
    },
    ModelFileSpec {
        filename: "vocab.txt",
        expected_bytes: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
    ModelFileSpec {
        filename: "config.json",
        expected_bytes: 97,
        sha256: "666903c76b9798caf2c210afd4f6cd60b08a8dbf9800ec8d7a3bc0d2148ac466",
    },
];

pub fn current_ort_runtime_spec() -> Option<OrtRuntimeSpec> {
    ort_runtime_spec_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub(crate) fn ort_runtime_spec_for(os: &str, arch: &str) -> Option<OrtRuntimeSpec> {
    let (library_filename, deflate_offset, compressed_bytes, expected_bytes, sha256) =
        match (os, arch) {
            ("windows", "x86_64") => (
                "onnxruntime.dll",
                117_650_311,
                5_378_414,
                14_186_016,
                "dec964ab1ee36cc9b0ae247d13b376627992fc57dec0454354017ab8fd84f1ea",
            ),
            ("windows", "aarch64") => (
                "onnxruntime.dll",
                112_250_309,
                5_387_260,
                14_868_512,
                "99a11bb077f723a81d100fd98099f332e4178bbb7025ac10fd40699a0b82c2f0",
            ),
            ("macos", "aarch64") => (
                "libonnxruntime.dylib",
                90_931_007,
                9_821_051,
                35_138_784,
                "d306d2bc768540766c7ed8a1e0ff05d2870c77a934ebeee4a7bafa1b732ef299",
            ),
            ("macos", "x86_64") => (
                "libonnxruntime.dylib",
                100_752_132,
                11_498_106,
                39_742_608,
                "8c9c78de65ea3786f987c0d980e9c1b13a3a5fbc6b3e2965ba05b450e6e4c054",
            ),
            ("linux", "x86_64") => (
                "libonnxruntime.so",
                82_801_673,
                8_127_488,
                22_326_072,
                "13ab8084954fa4a47c777880180b90810d6020f021441395712b48a75b74c68b",
            ),
            ("linux", "aarch64") => (
                "libonnxruntime.so",
                75_727_728,
                7_071_758,
                18_693_384,
                "648ffa64fbe027ae27139109410900cf776a030dec2dbbac51053318cc44c286",
            ),
            _ => return None,
        };
    Some(OrtRuntimeSpec {
        library_filename,
        deflate_offset,
        compressed_bytes,
        expected_bytes,
        sha256,
    })
}

pub(crate) fn model_bytes() -> u64 {
    PARAKEET_V3_FILES.iter().map(|f| f.expected_bytes).sum()
}

pub fn total_disk_bytes(ort: Option<OrtRuntimeSpec>) -> u64 {
    model_bytes() + ort.map_or(0, |spec| spec.expected_bytes)
}

#[derive(Debug, Clone)]
pub struct VoicePaths {
    root: PathBuf,
}

impl VoicePaths {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn model_dir(&self) -> PathBuf {
        self.root.join("models").join(PARAKEET_TDT_V3_MODEL_ID)
    }

    pub fn model_file(&self, filename: &str) -> PathBuf {
        self.model_dir().join(filename)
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

    pub fn is_ready_fast(&self, ort: OrtRuntimeSpec) -> bool {
        file_matches_size(&self.ort_library_path(ort), ort.expected_bytes)
            && PARAKEET_V3_FILES
                .iter()
                .all(|spec| file_matches_size(&self.model_file(spec.filename), spec.expected_bytes))
    }

    pub fn installed_bytes(&self, ort: OrtRuntimeSpec) -> u64 {
        PARAKEET_V3_FILES
            .iter()
            .map(|spec| self.model_file(spec.filename))
            .chain([self.ort_library_path(ort)])
            .map(|path| file_bytes(&path))
            .sum()
    }
}

pub(crate) fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| meta.len())
}

pub(crate) fn file_matches_size(path: &Path, expected_bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == expected_bytes)
}

fn sha256_file(path: &Path) -> io::Result<(u64, String)> {
    let mut file = BufReader::with_capacity(64 * 1024, File::open(path)?);
    let mut hasher = Sha256::new();
    let bytes = io::copy(&mut file, &mut hasher)?;
    Ok((bytes, format!("{:x}", hasher.finalize())))
}

pub(crate) fn verify_file_digest(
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

pub(crate) fn is_allowed_download_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str())
        || (host.ends_with(".hf.co") && !host.starts_with('.'))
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
        }
    }

    #[test]
    fn parakeet_manifest_urls_are_pinned_to_commit() {
        for spec in PARAKEET_V3_FILES {
            assert!(spec.url().starts_with("https://huggingface.co/"));
            assert_eq!(spec.sha256.len(), 64);
            assert!(spec.expected_bytes > 0);
        }
    }

    #[test]
    fn download_host_allowlist_rejects_unknown_hosts() {
        assert!(is_allowed_download_host("huggingface.co"));
        assert!(is_allowed_download_host("api.nuget.org"));
        assert!(!is_allowed_download_host("evil.example.com"));
        assert!(!is_allowed_download_host("huggingface.co.evil.com"));
        assert!(is_allowed_download_host("cdn-lfs-eu-1.HF.co"));
        assert!(!is_allowed_download_host(".hf.co"));
        assert!(!is_allowed_download_host("evilhf.co"));
    }
}
