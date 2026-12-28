use std::path::Path;

use ndarray::Array2;
use ort::environment::Environment;
use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Tensor};
use serde::Deserialize;

use crate::error::VoiceError;
use crate::onnx::{
    MelFeatures, argmax, build_session, inference_err, inference_threads, open_onnx_runtime,
};

const END_OF_TEXT: usize = 3;
const PROMPT: [&str; 6] = [
    "\u{2581}",
    "<|startofcontext|>",
    "<|startoftranscript|>",
    "<|pnc|>",
    "<|clean|>",
    "<|unklang|>",
];
const DECODER_CACHE_SHAPE: [usize; 4] = [1, 4, 0, 128];
const MEL_FRAMES_PER_TOKEN: usize = 7;
const SPARE_TOKENS: usize = 16;

pub(crate) struct NanoEngine {
    _env: Environment,
    mel: MelFeatures,
    encoder: Session,
    decoder: Session,
    prompt: Vec<i64>,
    pieces: Vec<String>,
}

#[derive(Deserialize)]
struct TokenizerFile {
    model: TokenizerModel,
}

#[derive(Deserialize)]
struct TokenizerModel {
    vocab: std::collections::HashMap<String, usize>,
}

impl NanoEngine {
    pub(crate) fn load(model_dir: &Path, ort_lib_path: &Path) -> Result<Self, VoiceError> {
        let env = open_onnx_runtime(ort_lib_path)?;
        let mel = MelFeatures::load(&env, ort_lib_path)?;
        let threads = inference_threads();
        let encoder = build_session(&env, &model_dir.join("encoder.int8.onnx"), threads)?;
        let decoder = build_session(&env, &model_dir.join("decoder.int8.onnx"), threads)?;
        let tokenizer = std::fs::read(model_dir.join("tokenizer.json"));
        let (prompt, pieces) = read_vocabulary(&tokenizer.map_err(VoiceError::ReadVocab)?)?;
        Ok(Self {
            _env: env,
            mel,
            encoder,
            decoder,
            prompt,
            pieces,
        })
    }

    pub(crate) fn transcribe(&mut self, samples: &[f32]) -> Result<String, VoiceError> {
        let (features, frames) = self.mel.of(samples)?;
        if frames == 0 {
            return Ok(String::new());
        }
        let features = features
            .slice_axis(ndarray::Axis(2), (0..frames as usize).into())
            .permuted_axes(vec![0, 2, 1])
            .as_standard_layout()
            .into_owned();
        let features =
            Tensor::from_array(features).map_err(|err| inference_err("features", err))?;
        let encoded: Vec<(String, DynValue)> = self
            .encoder
            .run(ort::inputs!["input_features" => features])
            .map_err(|err| inference_err("encoder inference", err))?
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let tokens = self.decode(
            &encoded,
            frames as usize / MEL_FRAMES_PER_TOKEN + SPARE_TOKENS,
        )?;
        Ok(detokenize(&tokens, &self.pieces))
    }

    fn decode(
        &mut self,
        encoded: &[(String, DynValue)],
        max_tokens: usize,
    ) -> Result<Vec<usize>, VoiceError> {
        let mut cache = Vec::new();
        for input in self.decoder.inputs() {
            if input.name().starts_with("past.") {
                let empty = ndarray::Array4::<f32>::zeros(DECODER_CACHE_SHAPE);
                let empty =
                    Tensor::from_array(empty).map_err(|err| inference_err("empty cache", err))?;
                cache.push((input.name().to_owned(), empty.into_dyn()));
            }
        }
        let mut next = self.prompt.clone();
        let mut tokens = Vec::new();
        while tokens.len() < max_tokens {
            let ids = Array2::from_shape_vec((1, next.len()), next)
                .map_err(|err| inference_err("token shape", err))?;
            let ids = Tensor::from_array(ids).map_err(|err| inference_err("token tensor", err))?;
            let mut inputs = vec![("input_ids", SessionInputValue::from(ids))];
            let kept = encoded.iter().chain(&cache);
            inputs.extend(kept.map(|(name, value)| (name.as_str(), value.into())));
            let mut outputs = self
                .decoder
                .run(inputs)
                .map_err(|err| inference_err("decoder inference", err))?;
            let (_, logits) = outputs["logits"]
                .try_extract_tensor::<f32>()
                .map_err(|err| inference_err("extract decoder logits", err))?;
            let token = argmax(logits);
            if token == END_OF_TEXT {
                break;
            }
            tokens.push(token);
            next = vec![token as i64];
            let updated: Vec<_> = cache
                .iter()
                .filter_map(|(name, _)| {
                    let present = outputs.remove(name.replacen("past", "present", 1))?;
                    Some((name.clone(), present))
                })
                .collect();
            drop(outputs);
            cache = updated;
        }
        Ok(tokens)
    }
}

fn read_vocabulary(tokenizer: &[u8]) -> Result<(Vec<i64>, Vec<String>), VoiceError> {
    let TokenizerFile { model } = serde_json::from_slice(tokenizer)
        .map_err(|err| VoiceError::ReadVocab(std::io::Error::other(err)))?;
    let id_of = |piece: &&str| {
        let id = model.vocab.get(*piece).map(|id| *id as i64);
        id.ok_or_else(|| VoiceError::InvalidVocabTokenId((*piece).to_owned()))
    };
    let prompt = PROMPT.iter().map(id_of).collect::<Result<_, _>>()?;
    let mut pieces = vec![String::new(); model.vocab.len()];
    for (piece, id) in model.vocab {
        if let Some(slot) = pieces.get_mut(id) {
            *slot = piece;
        }
    }
    Ok((prompt, pieces))
}

/// Characters outside the vocabulary arrive as one `<0xNN>` piece for each UTF-8 byte.
fn detokenize(tokens: &[usize], pieces: &[String]) -> String {
    let mut text = Vec::new();
    for piece in tokens.iter().filter_map(|&token| pieces.get(token)) {
        let byte = piece
            .strip_prefix("<0x")
            .and_then(|hex| u8::from_str_radix(hex.strip_suffix('>')?, 16).ok());
        if let Some(byte) = byte {
            text.push(byte);
        } else if piece != "<unk>" && !(piece.starts_with("<|") && piece.ends_with("|>")) {
            text.extend_from_slice(piece.as_bytes());
        }
    }
    let text = String::from_utf8_lossy(&text);
    text.replace('\u{2581}', " ").trim().to_owned()
}
