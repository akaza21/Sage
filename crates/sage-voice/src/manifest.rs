//! Pinned offline voice model and ONNX Runtime artifact manifests.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub const PARAKEET_TDT_V3_MODEL_ID: &str = "parakeet-tdt-0.6b-v3";
pub const PARAKEET_TDT_V3_DISPLAY_NAME: &str = "Parakeet TDT 0.6B v3 (Multilingual, INT8)";
pub const ORT_VERSION: &str = "1.23.2";

#[cfg(test)]
const HF_COMMIT_BASE: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce";

const NUGET_ORT_URL: &str = "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg";

pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "huggingface.co",
    "cdn-lfs-us-1.hf.co",
    "cdn-lfs.hf.co",
    "cas-bridge.xethub.hf.co",
    "api.nuget.org",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFileSpec {
    pub filename: &'static str,
    pub url: &'static str,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrtRuntimeSpec {
    pub platform_id: &'static str,
    pub library_filename: &'static str,
    pub archive_url: &'static str,
    /// Raw DEFLATE stream byte offset inside the immutable official NuGet `.nupkg`.
    pub deflate_offset: u64,
    pub compressed_bytes: u64,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

pub const PARAKEET_V3_FILES: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "encoder-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/encoder-model.int8.onnx",
        expected_bytes: 652_183_999,
        sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
    },
    ModelFileSpec {
        filename: "decoder_joint-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/decoder_joint-model.int8.onnx",
        expected_bytes: 18_202_004,
        sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
    },
    ModelFileSpec {
        filename: "nemo128.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/nemo128.onnx",
        expected_bytes: 139_764,
        sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
    },
    ModelFileSpec {
        filename: "vocab.txt",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/vocab.txt",
        expected_bytes: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
    ModelFileSpec {
        filename: "config.json",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/config.json",
        expected_bytes: 97,
        sha256: "666903c76b9798caf2c210afd4f6cd60b08a8dbf9800ec8d7a3bc0d2148ac466",
    },
];

pub fn current_ort_runtime_spec() -> Option<OrtRuntimeSpec> {
    ort_runtime_spec_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub fn ort_runtime_spec_for(os: &str, arch: &str) -> Option<OrtRuntimeSpec> {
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

pub fn total_download_bytes(ort: Option<OrtRuntimeSpec>) -> u64 {
    let model_bytes: u64 = PARAKEET_V3_FILES.iter().map(|f| f.expected_bytes).sum();
    model_bytes + ort.map_or(0, |spec| spec.compressed_bytes)
}

pub fn total_disk_bytes(ort: Option<OrtRuntimeSpec>) -> u64 {
    let model_bytes: u64 = PARAKEET_V3_FILES.iter().map(|f| f.expected_bytes).sum();
    model_bytes + ort.map_or(0, |spec| spec.expected_bytes)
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

    /// Fast startup check (metadata only: exists + exact expected byte length).
    pub fn is_ready_fast(&self, ort: OrtRuntimeSpec) -> bool {
        let ort_ok = file_matches_size(&self.ort_library_path(ort), ort.expected_bytes);
        if !ort_ok {
            return false;
        }
        PARAKEET_V3_FILES
            .iter()
            .all(|spec| file_matches_size(&self.model_file(spec.filename), spec.expected_bytes))
    }

    /// Computes actual disk bytes currently occupied by verified model + runtime files.
    pub fn installed_bytes(&self, ort: OrtRuntimeSpec) -> u64 {
        let mut total = 0u64;
        if let Ok(meta) = std::fs::metadata(self.ort_library_path(ort)) {
            total += meta.len();
        }
        for spec in PARAKEET_V3_FILES {
            if let Ok(meta) = std::fs::metadata(self.model_file(spec.filename)) {
                total += meta.len();
            }
        }
        total
    }

    /// Full cryptographic verification of every model and runtime artifact on disk.
    pub fn verify_all_digests(&self, ort: OrtRuntimeSpec) -> Result<(), String> {
        let ort_path = self.ort_library_path(ort);
        verify_file_digest(&ort_path, ort.expected_bytes, ort.sha256)
            .map_err(|err| format!("ONNX Runtime verification failed: {err}"))?;
        for spec in PARAKEET_V3_FILES {
            let path = self.model_file(spec.filename);
            verify_file_digest(&path, spec.expected_bytes, spec.sha256)
                .map_err(|err| format!("{} verification failed: {err}", spec.filename))?;
        }
        Ok(())
    }
}

pub fn file_matches_size(path: &Path, expected_bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == expected_bytes)
}

pub fn sha256_file(path: &Path) -> io::Result<(u64, String)> {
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
) -> Result<(), String> {
    let (actual_bytes, actual_sha256) =
        sha256_file(path).map_err(|err| format!("could not read {}: {err}", path.display()))?;
    if actual_bytes != expected_bytes {
        return Err(format!(
            "expected {expected_bytes} bytes, found {actual_bytes}"
        ));
    }
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        return Err(format!(
            "SHA-256 mismatch (expected {expected_sha256}, got {actual_sha256})"
        ));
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
    fn parakeet_manifest_urls_are_pinned_to_commit() {
        for spec in PARAKEET_V3_FILES {
            assert!(spec.url.starts_with(HF_COMMIT_BASE));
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
    }
}
