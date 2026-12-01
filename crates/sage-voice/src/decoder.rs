//! NVIDIA Parakeet TDT 0.6B v3 INT8 ONNX inference & pure-Rust TDT greedy decoder.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use ndarray::{Array1, Array2, Array3, ArrayD, IxDyn};
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;

use crate::manifest::PARAKEET_TDT_V3_MODEL_ID;

const TDT_DURATIONS: [usize; 5] = [0, 1, 2, 3, 4];
const MAX_SYMBOLS_PER_STEP: usize = 10;
const PRED_LSTM_LAYERS: usize = 2;
const PRED_LSTM_HIDDEN: usize = 640;
const MAX_WAV_BYTES: usize = 64 * 1024 * 1024;

pub struct ParakeetEngine {
    _env: Environment,
    preprocessor: Session,
    encoder: Session,
    decoder_joint: Session,
    vocab: Vec<String>,
    blank_id: usize,
}

impl ParakeetEngine {
    pub fn load(model_dir: &Path, ort_lib_path: &Path) -> Result<Self, String> {
        let env = ort::init_from(ort_lib_path)
            .map_err(|err| format!("Failed to load ONNX Runtime library: {err}"))?
            .with_name("sage-voice")
            .with_telemetry(false)
            .build()
            .map_err(|err| format!("Failed to initialize ONNX Runtime environment: {err}"))?;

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

        let vocab_text = std::fs::read_to_string(model_dir.join("vocab.txt"))
            .map_err(|err| format!("Failed to read vocab.txt: {err}"))?;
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

    pub fn model_id(&self) -> &'static str {
        PARAKEET_TDT_V3_MODEL_ID
    }

    /// Transcribes 16 kHz mono f32 PCM audio in `[-1.0, 1.0]`.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, String> {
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

    fn run_preprocessor(&mut self, samples: &[f32]) -> Result<(ArrayD<f32>, i64), String> {
        let n = samples.len();
        let waveforms = Array2::from_shape_vec((1, n), samples.to_vec())
            .map_err(|err| format!("waveform shape error: {err}"))?;
        let lengths = Array1::from_vec(vec![n as i64]);
        let w_tensor =
            Tensor::from_array(waveforms).map_err(|err| format!("waveform tensor error: {err}"))?;
        let l_tensor =
            Tensor::from_array(lengths).map_err(|err| format!("length tensor error: {err}"))?;

        let outputs = self
            .preprocessor
            .run(ort::inputs![w_tensor, l_tensor])
            .map_err(|err| format!("preprocessor inference error: {err}"))?;

        let features = outputs[0]
            .try_extract_array::<f32>()
            .map_err(|err| format!("extract features error: {err}"))?
            .to_owned();
        let feat_len = extract_scalar_i64(&outputs[1])?;
        Ok((features, feat_len))
    }

    fn run_encoder(
        &mut self,
        features: ArrayD<f32>,
        feature_len: i64,
    ) -> Result<(Array3<f32>, usize), String> {
        let f_tensor = Tensor::from_array(features)
            .map_err(|err| format!("encoder features tensor error: {err}"))?;
        let l_tensor = Tensor::from_array(Array1::from_vec(vec![feature_len]))
            .map_err(|err| format!("encoder length tensor error: {err}"))?;

        let outputs = self
            .encoder
            .run(ort::inputs![
                "audio_signal" => f_tensor,
                "length" => l_tensor,
            ])
            .map_err(|err| format!("encoder inference error: {err}"))?;

        let enc_dyn = outputs["outputs"]
            .try_extract_array::<f32>()
            .map_err(|err| format!("extract encoder outputs error: {err}"))?;
        let shape = enc_dyn.shape();
        if shape.len() != 3 {
            return Err(format!("unexpected encoder output rank: {}", shape.len()));
        }
        let encoded = enc_dyn
            .to_owned()
            .into_dimensionality::<ndarray::Ix3>()
            .map_err(|err| format!("encoder 3D view error: {err}"))?;
        let enc_len = extract_scalar_i64(&outputs["encoded_lengths"])?.max(0) as usize;
        Ok((encoded, enc_len.min(shape[2])))
    }

    fn decode_tdt(
        &mut self,
        encoded: &Array3<f32>,
        encoded_len: usize,
    ) -> Result<Vec<usize>, String> {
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
                .map_err(|err| format!("encoder frame shape error: {err}"))?;

            let mut emitted_at_step = 0usize;
            loop {
                let enc_tensor = Tensor::from_array(frame_arr.clone())
                    .map_err(|err| format!("frame tensor error: {err}"))?;
                let tgt_tensor = Tensor::from_array(
                    Array2::from_shape_vec((1, 1), vec![last_token])
                        .map_err(|err| format!("targets shape error: {err}"))?,
                )
                .map_err(|err| format!("targets tensor error: {err}"))?;
                let len_tensor = Tensor::from_array(Array1::from_vec(vec![1i32]))
                    .map_err(|err| format!("target_length tensor error: {err}"))?;
                let s1_tensor = Tensor::from_array(state_1.clone())
                    .map_err(|err| format!("state_1 tensor error: {err}"))?;
                let s2_tensor = Tensor::from_array(state_2.clone())
                    .map_err(|err| format!("state_2 tensor error: {err}"))?;

                let outputs = self
                    .decoder_joint
                    .run(ort::inputs![
                        "encoder_outputs" => enc_tensor,
                        "targets" => tgt_tensor,
                        "target_length" => len_tensor,
                        "input_states_1" => s1_tensor,
                        "input_states_2" => s2_tensor,
                    ])
                    .map_err(|err| format!("decoder_joint inference error: {err}"))?;

                let (_, logits) = outputs["outputs"]
                    .try_extract_tensor::<f32>()
                    .map_err(|err| format!("extract decoder logits error: {err}"))?;

                let vocab_size = self.blank_id + 1;
                if logits.len() < vocab_size + TDT_DURATIONS.len() {
                    return Err(format!(
                        "unexpected decoder logit length {} (need >= {})",
                        logits.len(),
                        vocab_size + TDT_DURATIONS.len()
                    ));
                }
                let token_id = argmax(&logits[..vocab_size]);
                let dur_idx = argmax(&logits[vocab_size..vocab_size + TDT_DURATIONS.len()]);
                let step = TDT_DURATIONS[dur_idx];

                if token_id != self.blank_id {
                    tokens.push(token_id);
                    last_token = token_id as i32;
                    state_1 = outputs["output_states_1"]
                        .try_extract_array::<f32>()
                        .map_err(|err| format!("extract output_states_1 error: {err}"))?
                        .to_owned();
                    state_2 = outputs["output_states_2"]
                        .try_extract_array::<f32>()
                        .map_err(|err| format!("extract output_states_2 error: {err}"))?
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

fn build_session(
    env: &Environment,
    model_path: &Path,
    intra_threads: usize,
) -> Result<Session, String> {
    let mut builder = Session::builder(env)
        .map_err(|err| format!("Failed to create ORT session builder: {err}"))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|err| format!("Failed to set ORT opt level: {err}"))?
        .with_intra_threads(intra_threads)
        .map_err(|err| format!("Failed to set ORT intra threads: {err}"))?
        .with_inter_threads(1)
        .map_err(|err| format!("Failed to set ORT inter threads: {err}"))?;
    builder
        .commit_from_file(model_path)
        .map_err(|err| format!("Failed to load {}: {err}", model_path.display()))
}

fn extract_scalar_i64(value: &ort::value::Value) -> Result<i64, String> {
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
    Err("could not extract scalar length tensor as i64 or i32".to_owned())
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

pub fn parse_vocab(vocab_text: &str) -> Result<(Vec<String>, usize), String> {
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
            .map_err(|_| format!("invalid vocab token id: {id_str}"))?;
        if piece == "<blk>" {
            blank_id = Some(id);
        }
        entries.push((id, piece.to_owned()));
    }
    let max_id = entries
        .iter()
        .map(|(id, _)| *id)
        .max()
        .ok_or_else(|| "vocab.txt is empty".to_owned())?;
    let mut vocab = vec![String::new(); max_id + 1];
    for (id, piece) in entries {
        vocab[id] = piece;
    }
    let blank_id = blank_id.unwrap_or(max_id);
    Ok((vocab, blank_id))
}

pub fn detokenize(token_ids: &[usize], vocab: &[String], blank_id: usize) -> String {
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

/// Reads a 16-bit PCM WAV file and resamples to 16 kHz mono f32 for testing.
pub fn load_wav_pcm16_mono_16k(path: &Path) -> Result<Vec<f32>, String> {
    let mut file = File::open(path).map_err(|err| format!("open WAV failed: {err}"))?;
    let meta = file.metadata().map_err(|err| err.to_string())?;
    if meta.len() as usize > MAX_WAV_BYTES {
        return Err("WAV file exceeds 64 MiB bound".to_owned());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".to_owned());
    }
    let mut offset = 12usize;
    let mut sample_rate = 16_000u32;
    let mut channels = 1u16;
    let mut bits_per_sample = 16u16;
    let mut audio_format = 1u16;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let body_start = offset + 8;
        let body_end = body_start.saturating_add(size).min(bytes.len());
        if id == b"fmt " && body_end - body_start >= 16 {
            audio_format = u16::from_le_bytes([bytes[body_start], bytes[body_start + 1]]);
            channels = u16::from_le_bytes([bytes[body_start + 2], bytes[body_start + 3]]);
            sample_rate =
                u32::from_le_bytes(bytes[body_start + 4..body_start + 8].try_into().unwrap());
            bits_per_sample = u16::from_le_bytes([bytes[body_start + 14], bytes[body_start + 15]]);
        } else if id == b"data" {
            data_slice = Some(&bytes[body_start..body_end]);
            break;
        }
        offset = body_end + (size & 1);
    }
    let pcm = data_slice.ok_or_else(|| "WAV missing data chunk".to_owned())?;
    let mut interleaved = Vec::new();
    match (audio_format, bits_per_sample) {
        (1, 16) => {
            for chunk in pcm.chunks_exact(2) {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]);
                interleaved.push(f32::from(s) / 32768.0);
            }
        }
        (3, 32) => {
            for chunk in pcm.chunks_exact(4) {
                interleaved.push(f32::from_le_bytes(chunk.try_into().unwrap()));
            }
        }
        _ => {
            return Err(format!(
                "unsupported WAV format={audio_format}, bits={bits_per_sample}"
            ));
        }
    }
    let mut resampler = crate::resample::StreamResampler::new(sample_rate, channels);
    let mut out = Vec::new();
    let _ = resampler.process_f32(&interleaved, &mut out);
    Ok(out)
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
