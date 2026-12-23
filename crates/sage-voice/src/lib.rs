mod capture;
mod decoder;
mod download;
mod download_http;
mod error;
mod manifest;
mod permission;
mod pipeline;
mod protocol;
mod resample;
mod ring_buffer;
mod segmenter;
mod stabilizer;
mod worker;
mod worker_loader;

pub use capture::{
    CaptureFeed, OpenSoundSource, SoundSource, capture_stream_error, list_input_devices,
};
pub use download::{VoiceDownloadProgress, delete_all_artifacts, download_all_artifacts};
pub use error::VoiceError;
pub use manifest::{
    ModelFileSpec, OrtRuntimeSpec, PARAKEET_TDT_V3_DISPLAY_NAME, PARAKEET_TDT_V3_MODEL_ID,
    PARAKEET_V3_FILES, VoicePaths, current_ort_runtime_spec, file_matches_size, hex_lower,
    is_allowed_download_host, total_disk_bytes, total_download_bytes, verify_file_digest,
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
pub use stabilizer::{LocalAgreementStabilizer, StabilizedPartial};
pub use worker::{run_stdio_worker_if_requested, run_stdio_worker_with_source_if_requested};
