use std::fmt::Display;
use std::path::Path;

use ndarray::{Array2, Array3, ArrayD, Axis, IxDyn, array, s};
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::{Tensor, Value};

use crate::error::VoiceError;

/// The decoder scores steps of 0 to 4 frames.
const TDT_DURATIONS: usize = 5;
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

    pub(crate) fn transcribe(&mut self, samples: &[f32]) -> Result<String, VoiceError> {
        if samples.len() < 400 {
            return Ok(String::new());
        }

        let (features, feature_len) = self.run_preprocessor(samples)?;
        if feature_len == 0 {
            return Ok(String::new());
        }
        let (encoded, encoded_len) = self.run_encoder(features, feature_len)?;
        let token_ids = self.decode_tdt(&encoded, encoded_len)?;
        Ok(detokenize(&token_ids, &self.vocab, self.blank_id))
    }

    fn run_preprocessor(&mut self, samples: &[f32]) -> Result<(ArrayD<f32>, i64), VoiceError> {
        let waveforms = Array2::from_shape_vec((1, samples.len()), samples.to_vec())
            .map_err(at("waveform shape"))?;
        let w_tensor = Tensor::from_array(waveforms).map_err(at("waveform tensor"))?;
        let l_tensor =
            Tensor::from_array(array![samples.len() as i64]).map_err(at("length tensor"))?;
        let outputs = self
            .preprocessor
            .run(ort::inputs![w_tensor, l_tensor])
            .map_err(at("preprocessor inference"))?;
        Ok((
            extract(&outputs[0], "extract features")?,
            extract_scalar_i64(&outputs[1])?,
        ))
    }

    fn run_encoder(
        &mut self,
        features: ArrayD<f32>,
        feature_len: i64,
    ) -> Result<(Array3<f32>, usize), VoiceError> {
        let f_tensor = Tensor::from_array(features).map_err(at("encoder features tensor"))?;
        let l_tensor =
            Tensor::from_array(array![feature_len]).map_err(at("encoder length tensor"))?;

        let outputs = self
            .encoder
            .run(ort::inputs![
                "audio_signal" => f_tensor,
                "length" => l_tensor,
            ])
            .map_err(at("encoder inference"))?;

        let encoded = extract(&outputs["outputs"], "extract encoder outputs")?;
        let rank = encoded.ndim();
        let encoded = encoded
            .into_dimensionality::<ndarray::Ix3>()
            .map_err(|_| VoiceError::UnexpectedEncoderRank(rank))?;
        let enc_len = extract_scalar_i64(&outputs["encoded_lengths"])?.max(0) as usize;
        let enc_len = enc_len.min(encoded.len_of(Axis(2)));
        Ok((encoded, enc_len))
    }

    fn decode_tdt(
        &mut self,
        encoded: &Array3<f32>,
        encoded_len: usize,
    ) -> Result<Vec<usize>, VoiceError> {
        let mut state_1 = ArrayD::<f32>::zeros(IxDyn(&[PRED_LSTM_LAYERS, 1, PRED_LSTM_HIDDEN]));
        let mut state_2 = state_1.clone();
        let mut last_token: i32 = self.blank_id as i32;
        let mut tokens = Vec::new();
        let mut t = 0usize;

        while t < encoded_len {
            let frame = encoded.slice(s![.., .., t..t + 1]).to_owned();
            let mut emitted_at_step = 0usize;
            loop {
                let enc_tensor = Tensor::from_array(frame.clone()).map_err(at("frame tensor"))?;
                let tgt_tensor =
                    Tensor::from_array(array![[last_token]]).map_err(at("targets tensor"))?;
                let len_tensor =
                    Tensor::from_array(array![1i32]).map_err(at("target_length tensor"))?;
                let s1_tensor =
                    Tensor::from_array(state_1.clone()).map_err(at("state_1 tensor"))?;
                let s2_tensor =
                    Tensor::from_array(state_2.clone()).map_err(at("state_2 tensor"))?;

                let outputs = self
                    .decoder_joint
                    .run(ort::inputs![
                        "encoder_outputs" => enc_tensor,
                        "targets" => tgt_tensor,
                        "target_length" => len_tensor,
                        "input_states_1" => s1_tensor,
                        "input_states_2" => s2_tensor,
                    ])
                    .map_err(at("decoder_joint inference"))?;

                let (_, logits) = outputs["outputs"]
                    .try_extract_tensor::<f32>()
                    .map_err(at("extract decoder logits"))?;

                let vocab_size = self.blank_id + 1;
                let required = vocab_size + TDT_DURATIONS;
                if logits.len() < required {
                    return Err(VoiceError::UnexpectedDecoderLogitLength {
                        actual: logits.len(),
                        required,
                    });
                }
                let token_id = argmax(&logits[..vocab_size]);
                let step = argmax(&logits[vocab_size..required]);

                if token_id != self.blank_id {
                    tokens.push(token_id);
                    last_token = token_id as i32;
                    state_1 = extract(&outputs["output_states_1"], "extract output_states_1")?;
                    state_2 = extract(&outputs["output_states_2"], "extract output_states_2")?;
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

fn at<E: Display>(stage: &'static str) -> impl FnOnce(E) -> VoiceError {
    move |err| VoiceError::Inference {
        stage,
        detail: err.to_string(),
    }
}

fn extract(value: &Value, stage: &'static str) -> Result<ArrayD<f32>, VoiceError> {
    Ok(value
        .try_extract_array::<f32>()
        .map_err(at(stage))?
        .to_owned())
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

fn extract_scalar_i64(value: &Value) -> Result<i64, VoiceError> {
    let long = value.try_extract_tensor::<i64>().ok();
    let short = value.try_extract_tensor::<i32>().ok();
    long.and_then(|(_, lengths)| lengths.first().copied())
        .or_else(|| short.and_then(|(_, lengths)| lengths.first().copied().map(i64::from)))
        .ok_or(VoiceError::InvalidScalarLengthTensor)
}

fn argmax(slice: &[f32]) -> usize {
    let mut best = (0, f32::NEG_INFINITY);
    for (idx, &val) in slice.iter().enumerate() {
        if val > best.1 {
            best = (idx, val);
        }
    }
    best.0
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
    let raw: String = token_ids
        .iter()
        .filter(|&&id| id != blank_id)
        .filter_map(|&id| vocab.get(id))
        .filter(|piece| !(piece.starts_with('<') && piece.ends_with('>')))
        .map(String::as_str)
        .collect();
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
