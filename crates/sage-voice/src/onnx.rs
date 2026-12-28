use std::path::Path;

use ndarray::{Array1, Array2, ArrayD, IxDyn};
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;

use crate::error::VoiceError;
use crate::models::MEL_FEATURES;

const MIN_SAMPLES: usize = 400;

pub(crate) fn open_onnx_runtime(library: &Path) -> Result<Environment, VoiceError> {
    ort::init_from(library)
        .map_err(|err| VoiceError::LoadOrtLibrary(err.to_string()))?
        .with_name("sage-voice")
        .with_telemetry(false)
        .build()
        .map_err(|err| VoiceError::InitOrtEnvironment(err.to_string()))
}

pub(crate) fn inference_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4))
}

pub(crate) struct MelFeatures(Session);

impl MelFeatures {
    pub(crate) fn load(env: &Environment, ort_lib_path: &Path) -> Result<Self, VoiceError> {
        build_session(env, &ort_lib_path.with_file_name(MEL_FEATURES.filename), 1).map(Self)
    }

    pub(crate) fn of(&mut self, samples: &[f32]) -> Result<(ArrayD<f32>, i64), VoiceError> {
        let n = samples.len();
        if n < MIN_SAMPLES {
            return Ok((ArrayD::zeros(IxDyn(&[1, 0, 0])), 0));
        }
        let waveforms = Array2::from_shape_vec((1, n), samples.to_vec())
            .map_err(|err| inference_err("waveform shape", err))?;
        let lengths = Array1::from_vec(vec![n as i64]);
        let w_tensor =
            Tensor::from_array(waveforms).map_err(|err| inference_err("waveform tensor", err))?;
        let l_tensor =
            Tensor::from_array(lengths).map_err(|err| inference_err("length tensor", err))?;

        let outputs = self
            .0
            .run(ort::inputs![w_tensor, l_tensor])
            .map_err(|err| inference_err("preprocessor inference", err))?;

        let features = outputs[0]
            .try_extract_array::<f32>()
            .map_err(|err| inference_err("extract features", err))?
            .to_owned();
        let feat_len = extract_scalar_i64(&outputs[1])?;
        Ok((features, feat_len))
    }
}

pub(crate) fn inference_err(stage: &'static str, err: impl std::fmt::Display) -> VoiceError {
    VoiceError::Inference {
        stage,
        detail: err.to_string(),
    }
}

pub(crate) fn build_session(
    env: &Environment,
    model_path: &Path,
    intra_threads: usize,
) -> Result<Session, VoiceError> {
    let mut builder = Session::builder(env)
        .map_err(|err| VoiceError::CreateSessionBuilder(err.to_string()))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|err| VoiceError::SetOrtOptLevel(err.to_string()))?
        .with_intra_threads(intra_threads)
        .map_err(|err| VoiceError::SetOrtIntraThreads(err.to_string()))?
        .with_inter_threads(1)
        .map_err(|err| VoiceError::SetOrtInterThreads(err.to_string()))?;
    builder
        .commit_from_file(model_path)
        .map_err(|err| VoiceError::LoadModel {
            path: model_path.display().to_string(),
            detail: err.to_string(),
        })
}

pub(crate) fn extract_scalar_i64(value: &ort::value::Value) -> Result<i64, VoiceError> {
    if let Ok((_, slice)) = value.try_extract_tensor::<i64>()
        && let Some(&first) = slice.first()
    {
        return Ok(first);
    }
    if let Ok((_, slice)) = value.try_extract_tensor::<i32>()
        && let Some(&first) = slice.first()
    {
        return Ok(i64::from(first));
    }
    Err(VoiceError::InvalidScalarLengthTensor)
}

pub(crate) fn argmax(slice: &[f32]) -> usize {
    let mut best_idx = 0usize;
    let mut best_val = f32::NEG_INFINITY;
    for (idx, &val) in slice.iter().enumerate() {
        if val > best_val {
            best_val = val;
            best_idx = idx;
        }
    }
    best_idx
}
