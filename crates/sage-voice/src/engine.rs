use std::path::Path;

use crate::decoder::ParakeetEngine;
use crate::error::VoiceError;
use crate::models::{COHERE_NANO, PARAKEET_V3};
use crate::nano::NanoEngine;

pub(crate) enum VoiceEngine {
    Nano(NanoEngine),
    Parakeet(ParakeetEngine),
}

impl VoiceEngine {
    pub(crate) fn load(
        model_id: &str,
        model_dir: &Path,
        ort_lib_path: &Path,
    ) -> Result<Self, VoiceError> {
        if model_id == COHERE_NANO.id {
            NanoEngine::load(model_dir, ort_lib_path).map(Self::Nano)
        } else if model_id == PARAKEET_V3.id {
            ParakeetEngine::load(model_dir, ort_lib_path).map(Self::Parakeet)
        } else {
            Err(VoiceError::UnknownModel(model_id.to_owned()))
        }
    }

    pub(crate) fn model_id(&self) -> &'static str {
        match self {
            Self::Nano(_) => COHERE_NANO.id,
            Self::Parakeet(_) => PARAKEET_V3.id,
        }
    }

    pub(crate) fn transcribe(&mut self, samples: &[f32]) -> Result<String, VoiceError> {
        match self {
            Self::Nano(engine) => engine.transcribe(samples),
            Self::Parakeet(engine) => engine.transcribe(samples),
        }
    }
}
