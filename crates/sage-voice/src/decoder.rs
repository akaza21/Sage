use std::path::Path;

use ndarray::{Array1, Array2, Array3, ArrayD, IxDyn};
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;

use crate::error::VoiceError;
use crate::manifest::PARAKEET_TDT_V3_MODEL_ID;

const TDT_DURATIONS: [usize; 5] = [0, 1, 2, 3, 4];
const MAX_SYMBOLS_PER_STEP: usize = 10;
const PRED_LSTM_LAYERS: usize = 2;
const PRED_LSTM_HIDDEN: usize = 640;

pub(crate) struct ParakeetEngine {
    _env: Environment,
    preprocessor: Session,
    encoder: Session,
    decoder_joint: Session,
    vocab: Vec<String>,
    blank_id: usize,
}

impl ParakeetEngine {
    pub(crate) fn load(model_dir: &Path, ort_lib_path: &Path) -> Result<Self, VoiceError> {
        let env = ort::init_from(ort_lib_path)
            .map_err(|err| VoiceError::LoadOrtLibrary(err.to_string()))?
            .with_name("sage-voice")
            .with_telemetry(false)
            .build()
            .map_err(|err| VoiceError::InitOrtEnvironment(err.to_string()))?;

        let intra_threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 4))
            .unwrap_or(2);

        let preprocessor = build_session(&env, &model_dir.join("nemo128.onnx"), 1)?;
        let encoder = build_session(
            &env,
            &model_dir.join("encoder-model.int8.onnx"),
            intra_threads,
        )?;
        let decoder_joint =
            build_session(&env, &model_dir.join("decoder_joint-model.int8.onnx"), 1)?;

        let vocab_text =
            std::fs::read_to_string(model_dir.join("vocab.txt")).map_err(VoiceError::ReadVocab)?;
        let (vocab, blank_id) = parse_vocab(&vocab_text)?;

        Ok(Self {
            _env: env,
            preprocessor,
            encoder,
            decoder_joint,
            vocab,
            blank_id,
        })
    }

    pub(crate) fn model_id(&self) -> &'static str {
        PARAKEET_TDT_V3_MODEL_ID
    }

    pub(crate) fn transcribe(&mut self, samples: &[f32]) -> Result<String, VoiceError> {
        if samples.len() < 400 {
            return Ok(String::new());
        }

        let (features, feature_len) = self.run_preprocessor(samples)?;
        if feature_len == 0 {
            return Ok(String::new());
        }
        let (encoded, encoded_len) = self.run_encoder(features, feature_len)?;
        if encoded_len == 0 {
            return Ok(String::new());
        }
        let token_ids = self.decode_tdt(&encoded, encoded_len)?;
        Ok(detokenize(&token_ids, &self.vocab, self.blank_id))
    }

    fn run_preprocessor(&mut self, samples: &[f32]) -> Result<(ArrayD<f32>, i64), VoiceError> {
        let n = samples.len();
        let waveforms = Array2::from_shape_vec((1, n), samples.to_vec())
            .map_err(|err| inference_err("waveform shape", err))?;
        let lengths = Array1::from_vec(vec![n as i64]);
        let w_tensor =
            Tensor::from_array(waveforms).map_err(|err| inference_err("waveform tensor", err))?;
        let l_tensor =
            Tensor::from_array(lengths).map_err(|err| inference_err("length tensor", err))?;

        let outputs = self
            .preprocessor
            .run(ort::inputs![w_tensor, l_tensor])
            .map_err(|err| inference_err("preprocessor inference", err))?;

        let features = outputs[0]
            .try_extract_array::<f32>()
            .map_err(|err| inference_err("extract features", err))?
            .to_owned();
        let feat_len = extract_scalar_i64(&outputs[1])?;
        Ok((features, feat_len))
    }

    fn run_encoder(
        &mut self,
        features: ArrayD<f32>,
        feature_len: i64,
    ) -> Result<(Array3<f32>, usize), VoiceError> {
        let f_tensor = Tensor::from_array(features)
            .map_err(|err| inference_err("encoder features tensor", err))?;
        let l_tensor = Tensor::from_array(Array1::from_vec(vec![feature_len]))
            .map_err(|err| inference_err("encoder length tensor", err))?;

        let outputs = self
            .encoder
            .run(ort::inputs![
                "audio_signal" => f_tensor,
                "length" => l_tensor,
            ])
            .map_err(|err| inference_err("encoder inference", err))?;

        let enc_dyn = outputs["outputs"]
            .try_extract_array::<f32>()
            .map_err(|err| inference_err("extract encoder outputs", err))?;
        let shape = enc_dyn.shape();
        if shape.len() != 3 {
            return Err(VoiceError::UnexpectedEncoderRank(shape.len()));
        }
        let encoded = enc_dyn
            .to_owned()
            .into_dimensionality::<ndarray::Ix3>()
            .map_err(|err| inference_err("encoder 3D view", err))?;
        let enc_len = extract_scalar_i64(&outputs["encoded_lengths"])?.max(0) as usize;
        Ok((encoded, enc_len.min(shape[2])))
    }

    fn decode_tdt(
        &mut self,
        encoded: &Array3<f32>,
        encoded_len: usize,
    ) -> Result<Vec<usize>, VoiceError> {
        let enc_dim = encoded.shape()[1];
        let mut state_1 = ArrayD::<f32>::zeros(IxDyn(&[PRED_LSTM_LAYERS, 1, PRED_LSTM_HIDDEN]));
        let mut state_2 = ArrayD::<f32>::zeros(IxDyn(&[PRED_LSTM_LAYERS, 1, PRED_LSTM_HIDDEN]));
        let mut last_token: i32 = self.blank_id as i32;
        let mut tokens = Vec::new();
        let mut t = 0usize;

        while t < encoded_len {
            let mut frame = vec![0.0f32; enc_dim];
            for d in 0..enc_dim {
                frame[d] = encoded[[0, d, t]];
            }
            let frame_arr = Array3::from_shape_vec((1, enc_dim, 1), frame)
                .map_err(|err| inference_err("encoder frame shape", err))?;

            let mut emitted_at_step = 0usize;
            loop {
                let enc_tensor = Tensor::from_array(frame_arr.clone())
                    .map_err(|err| inference_err("frame tensor", err))?;
                let tgt_tensor = Tensor::from_array(
                    Array2::from_shape_vec((1, 1), vec![last_token])
                        .map_err(|err| inference_err("targets shape", err))?,
                )
                .map_err(|err| inference_err("targets tensor", err))?;
                let len_tensor = Tensor::from_array(Array1::from_vec(vec![1i32]))
                    .map_err(|err| inference_err("target_length tensor", err))?;
                let s1_tensor = Tensor::from_array(state_1.clone())
                    .map_err(|err| inference_err("state_1 tensor", err))?;
                let s2_tensor = Tensor::from_array(state_2.clone())
                    .map_err(|err| inference_err("state_2 tensor", err))?;

                let outputs = self
                    .decoder_joint
                    .run(ort::inputs![
                        "encoder_outputs" => enc_tensor,
                        "targets" => tgt_tensor,
                        "target_length" => len_tensor,
                        "input_states_1" => s1_tensor,
                        "input_states_2" => s2_tensor,
                    ])
                    .map_err(|err| inference_err("decoder_joint inference", err))?;

                let (_, logits) = outputs["outputs"]
                    .try_extract_tensor::<f32>()
                    .map_err(|err| inference_err("extract decoder logits", err))?;

                let vocab_size = self.blank_id + 1;
                if logits.len() < vocab_size + TDT_DURATIONS.len() {
                    return Err(VoiceError::UnexpectedDecoderLogitLength {
                        actual: logits.len(),
                        required: vocab_size + TDT_DURATIONS.len(),
                    });
                }
                let token_id = argmax(&logits[..vocab_size]);
                let dur_idx = argmax(&logits[vocab_size..vocab_size + TDT_DURATIONS.len()]);
                let step = TDT_DURATIONS[dur_idx];

                if token_id != self.blank_id {
                    tokens.push(token_id);
                    last_token = token_id as i32;
                    state_1 = outputs["output_states_1"]
                        .try_extract_array::<f32>()
                        .map_err(|err| inference_err("extract output_states_1", err))?
                        .to_owned();
                    state_2 = outputs["output_states_2"]
                        .try_extract_array::<f32>()
                        .map_err(|err| inference_err("extract output_states_2", err))?
                        .to_owned();
                    emitted_at_step += 1;
                }

                if step > 0 {
                    t += step;
                    break;
                }
                if token_id == self.blank_id || emitted_at_step >= MAX_SYMBOLS_PER_STEP {
                    t += 1;
                    break;
                }
            }
        }
        Ok(tokens)
    }
}

fn inference_err(stage: &'static str, err: impl std::fmt::Display) -> VoiceError {
    VoiceError::Inference {
        stage,
        detail: err.to_string(),
    }
}

fn build_session(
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

fn extract_scalar_i64(value: &ort::value::Value) -> Result<i64, VoiceError> {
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

fn argmax(slice: &[f32]) -> usize {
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

pub(crate) fn parse_vocab(vocab_text: &str) -> Result<(Vec<String>, usize), VoiceError> {
    let mut entries: Vec<(usize, String)> = Vec::new();
    let mut blank_id = None;
    for line in vocab_text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let Some((piece, id_str)) = trimmed.rsplit_once(' ') else {
            continue;
        };
        let id: usize = id_str
            .parse()
            .map_err(|_| VoiceError::InvalidVocabTokenId(id_str.to_owned()))?;
        if piece == "<blk>" {
            blank_id = Some(id);
        }
        entries.push((id, piece.to_owned()));
    }
    let max_id = entries
        .iter()
        .map(|(id, _)| *id)
        .max()
        .ok_or(VoiceError::EmptyVocab)?;
    let mut vocab = vec![String::new(); max_id + 1];
    for (id, piece) in entries {
        vocab[id] = piece;
    }
    let blank_id = blank_id.unwrap_or(max_id);
    Ok((vocab, blank_id))
}

pub(crate) fn detokenize(token_ids: &[usize], vocab: &[String], blank_id: usize) -> String {
    let mut raw = String::new();
    for &id in token_ids {
        if id == blank_id || id >= vocab.len() {
            continue;
        }
        let piece = vocab[id].as_str();
        if piece.is_empty()
            || (piece.starts_with('<') && piece.ends_with('>'))
            || (piece.starts_with("<|") && piece.ends_with("|>"))
        {
            continue;
        }
        raw.push_str(piece);
    }
    raw.replace('\u{2581}', " ").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocab_parse_and_sentencepiece_detokenize() {
        let sample = "<unk> 0\n<|startoftranscript|> 1\n▁Hello 2\n, 3\n▁world 4\n! 5\n<blk> 6\n";
        let (vocab, blank_id) = parse_vocab(sample).expect("parse");
        assert_eq!(blank_id, 6);
        let text = detokenize(&[1, 2, 3, 6, 4, 5], &vocab, blank_id);
        assert_eq!(text, "Hello, world!");
    }
}
