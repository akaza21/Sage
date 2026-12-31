mod capture;
mod decoder;
mod download;
mod download_gate;
mod download_http;
mod download_resume;
mod engine;
mod error;
mod manifest;
mod models;
mod nano;
mod onnx;
mod permission;
mod pipeline;
mod protocol;
mod resample;
mod ring_buffer;
mod segmenter;
mod shared_folder;
mod stabilizer;
mod worker;
mod worker_loader;
mod worker_session;

pub use capture::{
    CaptureFeed, OpenSoundSource, SoundSource, capture_stream_error, list_input_devices,
};
#[cfg(any(test, feature = "test-support"))]
pub use download::download_model_with_policy;
pub use download::{VoiceDownloadProgress, delete_model, delete_unused_engine, download_model};
#[cfg(any(test, feature = "test-support"))]
pub use download_gate::{active_download_count, active_download_count_for_root};
pub use download_http::DownloadPolicy;
pub use engine::VoiceTranscriber;
pub use error::VoiceError;
pub use manifest::{
    OrtRuntimeSpec, VoicePaths, current_ort_runtime_spec, file_matches_size, hex_lower,
    is_allowed_download_host, verify_file_digest,
};
pub use models::{
    COHERE_NANO, ModelFileSpec, PARAKEET_V3, RECOMMENDED_VOICE_MODEL, VOICE_MODELS, VoiceModel,
};
pub use permission::{
    MicrophonePermissionStatus, ensure_microphone_permission_for_capture,
    preflight_microphone_permission, query_microphone_permission, request_microphone_permission,
};
pub use pipeline::{
    PRE_LOAD_MAX_SAMPLES, PRE_LOAD_MAX_SECONDS, PreLoadBuffer, WAVEFORM_NOISE_FLOOR,
    scale_rms_to_waveform_level,
};
pub use protocol::{
    MAX_WORKER_FRAME_BYTES, VOICE_WORKER_ARG, VoiceInputDevice, WorkerCommand, WorkerEvent,
    read_frame, write_frame,
};
pub use resample::{StreamResampler, TARGET_SAMPLE_RATE};
pub use segmenter::{
    FORCED_SPLIT_SAMPLES, HANGOVER_FRAMES, MAX_SESSION_SAMPLES, MAX_UTTERANCE_SAMPLES,
    MIN_SPEECH_SAMPLES, PARTIAL_CADENCE_SAMPLES, PRE_ROLL_SAMPLES, SAMPLE_RATE, SegmentAction,
    SpeechSegmenter, VAD_FRAME_SAMPLES,
};
pub use shared_folder::check_shared_folder;
pub use stabilizer::{LocalAgreementStabilizer, StabilizedPartial};
pub use worker::{
    run_stdio_worker_if_requested, run_stdio_worker_with_harness_if_requested,
    run_stdio_worker_with_source_if_requested,
};
pub use worker_loader::OpenModelLoader;
