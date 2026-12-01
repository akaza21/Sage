//! Offline local voice dictation powered by NVIDIA Parakeet TDT 0.6B v3 INT8.

pub mod capture;
pub mod decoder;
pub mod manifest;
pub mod protocol;
pub mod resample;
pub mod ring_buffer;
pub mod segmenter;
pub mod worker;

pub use capture::list_input_devices;
pub use decoder::{ParakeetEngine, load_wav_pcm16_mono_16k};
pub use manifest::{
    ALLOWED_DOWNLOAD_HOSTS, ModelFileSpec, ORT_VERSION, OrtRuntimeSpec,
    PARAKEET_TDT_V3_DISPLAY_NAME, PARAKEET_TDT_V3_MODEL_ID, PARAKEET_V3_FILES, VoicePaths,
    current_ort_runtime_spec, is_allowed_download_host, ort_runtime_spec_for, total_disk_bytes,
    total_download_bytes, verify_file_digest,
};
pub use protocol::{
    MAX_WORKER_FRAME_BYTES, VOICE_WORKER_ARG, VoiceInputDevice, WorkerCommand, WorkerEvent,
    read_frame, write_frame,
};
pub use worker::run_stdio_worker_if_requested;
