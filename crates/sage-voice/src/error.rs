use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum VoiceError {
    #[error("Could not enumerate microphones: {0}")]
    EnumerateMicrophones(String),
    #[error("No microphone found. Connect a microphone and try again.")]
    NoMicrophone,
    #[error("Could not query microphone format: {0}")]
    QueryMicrophoneFormat(String),
    #[error("Could not start microphone capture: {0}")]
    StartCapture(String),
    #[error("Unsupported microphone sample format ({0}). Choose another input device.")]
    UnsupportedSampleFormat(String),
    #[error("Could not open microphone stream: {0}")]
    OpenStream(String),
    #[error("{}", crate::permission::MicrophonePermissionStatus::Denied.actionable_message().unwrap_or_default())]
    MicrophonePermissionDenied,
    #[error("{}", crate::permission::MicrophonePermissionStatus::Restricted.actionable_message().unwrap_or_default())]
    MicrophonePermissionRestricted,
    #[error("{}", crate::permission::MicrophonePermissionStatus::Prompting.actionable_message().unwrap_or_default())]
    MicrophonePermissionPrompting,
    #[error("This Sage build is missing NSMicrophoneUsageDescription in Info.plist.")]
    MissingMicrophoneUsageDescription,
    #[error("Microphone is in use by another app. Close it or choose another input device.")]
    MicrophoneBusy,
    #[error("Microphone disconnected or audio stream interrupted.")]
    MicrophoneDisconnected,
    #[error("Microphone audio stream failed: {0}")]
    CaptureStream(String),
    #[error("Failed to load ONNX Runtime library: {0}")]
    LoadOrtLibrary(String),
    #[error("Failed to initialize ONNX Runtime environment: {0}")]
    InitOrtEnvironment(String),
    #[error("Failed to read vocab.txt: {0}")]
    ReadVocab(#[source] io::Error),
    #[error("Failed to create ORT session builder: {0}")]
    CreateSessionBuilder(String),
    #[error("Failed to set ORT opt level: {0}")]
    SetOrtOptLevel(String),
    #[error("Failed to set ORT intra threads: {0}")]
    SetOrtIntraThreads(String),
    #[error("Failed to set ORT inter threads: {0}")]
    SetOrtInterThreads(String),
    #[error("Failed to load {path}: {detail}")]
    LoadModel { path: String, detail: String },
    #[error("{stage} error: {detail}")]
    Inference { stage: &'static str, detail: String },
    #[error("unexpected encoder output rank: {0}")]
    UnexpectedEncoderRank(usize),
    #[error("unexpected decoder logit length {actual} (need >= {required})")]
    UnexpectedDecoderLogitLength { actual: usize, required: usize },
    #[error("could not extract scalar length tensor as i64 or i32")]
    InvalidScalarLengthTensor,
    #[error("invalid vocab token id: {0}")]
    InvalidVocabTokenId(String),
    #[error("vocab.txt is empty")]
    EmptyVocab,
    #[error("could not read {path}: {source}")]
    ReadArtifact {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("expected {expected} bytes, found {actual}")]
    ArtifactSizeMismatch { expected: u64, actual: u64 },
    #[error("SHA-256 mismatch (expected {expected}, got {actual})")]
    ArtifactDigestMismatch { expected: String, actual: String },
    #[error("failed to start voice stdin thread: {0}")]
    StartStdinThread(#[source] io::Error),
    #[error("voice worker stdout write failed: {0}")]
    WriteStdoutFrame(#[source] io::Error),
    #[error("Unknown voice model: {0}")]
    UnknownModel(String),
    #[error("This folder has {model}, but {file} is missing.")]
    FolderMissesFile {
        model: &'static str,
        file: &'static str,
    },
    #[error(
        "This folder has {0} in another version. Sage only uses the version it was tested with."
    )]
    FolderHasOtherVersion(&'static str),
    #[error("This folder has GGUF files, which Sage can't use. It needs the ONNX files.")]
    FolderHoldsGguf,
    #[error("This is Sage's own voice folder. Choose a folder outside it.")]
    FolderIsSages,
    #[error("This folder has no voice model that Sage can use.")]
    FolderHasNoModel,
    #[error("Download cancelled.")]
    DownloadCancelled,
    #[error("{0}")]
    DownloadFailed(String),
}
