#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFileSpec {
    pub filename: &'static str,
    pub url: &'static str,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceModel {
    pub id: &'static str,
    pub name: &'static str,
    pub full_name: &'static str,
    pub maker: &'static str,
    pub languages: &'static [&'static str],
    pub measured: &'static str,
    pub files: &'static [ModelFileSpec],
}

pub const COHERE_NANO: VoiceModel = VoiceModel {
    id: "cohere-transcribe-2.0-nano",
    name: "Cohere Nano",
    full_name: "Cohere Transcribe 2.0 Nano",
    maker: "Cohere",
    languages: &[
        "Arabic",
        "Chinese",
        "Dutch",
        "English",
        "French",
        "German",
        "Greek",
        "Italian",
        "Japanese",
        "Korean",
        "Polish",
        "Portuguese",
        "Spanish",
        "Vietnamese",
    ],
    measured: "Gets about 96 of 100 English words right, needs 0.4 s for 10 s of speech, and uses 0.6 GB of memory.",
    files: COHERE_NANO_FILES,
};

pub const PARAKEET_V3: VoiceModel = VoiceModel {
    id: "parakeet-tdt-0.6b-v3",
    name: "Parakeet",
    full_name: "Parakeet TDT 0.6B v3",
    maker: "NVIDIA",
    languages: &[
        "Bulgarian",
        "Croatian",
        "Czech",
        "Danish",
        "Dutch",
        "English",
        "Estonian",
        "Finnish",
        "French",
        "German",
        "Greek",
        "Hungarian",
        "Italian",
        "Latvian",
        "Lithuanian",
        "Maltese",
        "Polish",
        "Portuguese",
        "Romanian",
        "Russian",
        "Slovak",
        "Slovenian",
        "Spanish",
        "Swedish",
        "Ukrainian",
    ],
    measured: "Gets about 96 of 100 English words right, needs 0.2 s for 10 s of speech, and uses 1.0 GB of memory.",
    files: PARAKEET_V3_FILES,
};

pub const VOICE_MODELS: &[VoiceModel] = &[COHERE_NANO, PARAKEET_V3];
pub const RECOMMENDED_VOICE_MODEL: VoiceModel = COHERE_NANO;

impl VoiceModel {
    pub fn by_id(id: &str) -> Option<Self> {
        VOICE_MODELS.iter().find(|model| model.id == id).copied()
    }

    pub fn to_use(chosen: &str, is_ready: impl Fn(&Self) -> bool) -> Option<Self> {
        Self::by_id(chosen)
            .into_iter()
            .chain(VOICE_MODELS.iter().copied())
            .find(is_ready)
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.expected_bytes).sum()
    }
}

pub(crate) const MEL_FEATURES: ModelFileSpec = ModelFileSpec {
    filename: "nemo128.onnx",
    url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/nemo128.onnx",
    expected_bytes: 138_778,
    sha256: "52a876971ab68a567d3654ae5790234601146ca2808381204e00fdc5b99a3c07",
};

const PARAKEET_V3_FILES: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "encoder-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/encoder-model.int8.onnx",
        expected_bytes: 636_386_400,
        sha256: "9aae7296cc0207f48dab8f983a8a359ec21cf7bdc224d0e70af1a817681cc441",
    },
    ModelFileSpec {
        filename: "decoder_joint-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/decoder_joint-model.int8.onnx",
        expected_bytes: 23_543_873,
        sha256: "4a4a463225c6fb65618ce2d26b4a38e825a372a170b7dcbc1cd23a3e6d6dc5b0",
    },
    ModelFileSpec {
        filename: "vocab.txt",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/vocab.txt",
        expected_bytes: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
];

const COHERE_NANO_FILES: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "encoder.int8.onnx",
        url: "https://huggingface.co/investguy/cohere-transcribe-2.0-nano-int8-onnx/resolve/4f0c2cb4675c62e3d7b23bd0e306baef62fdff20/encoder.int8.onnx",
        expected_bytes: 2_576_543,
        sha256: "561163230063736a96bce6e7827e13052ffaf69afc560ac72a5924dcf4710049",
    },
    ModelFileSpec {
        filename: "encoder.int8.onnx.data",
        url: "https://huggingface.co/investguy/cohere-transcribe-2.0-nano-int8-onnx/resolve/4f0c2cb4675c62e3d7b23bd0e306baef62fdff20/encoder.int8.onnx.data",
        expected_bytes: 371_791_872,
        sha256: "3598ea22525ec29c7a4f59b13833fd98c68efb9df9cb84702de1c848307ddece",
    },
    ModelFileSpec {
        filename: "decoder.int8.onnx",
        url: "https://huggingface.co/investguy/cohere-transcribe-2.0-nano-int8-onnx/resolve/4f0c2cb4675c62e3d7b23bd0e306baef62fdff20/decoder.int8.onnx",
        expected_bytes: 416_093,
        sha256: "2ba4d9b743175d84fa19548a23033619c98b56ff3147c0640d545d26da031811",
    },
    ModelFileSpec {
        filename: "decoder.int8.onnx.data",
        url: "https://huggingface.co/investguy/cohere-transcribe-2.0-nano-int8-onnx/resolve/4f0c2cb4675c62e3d7b23bd0e306baef62fdff20/decoder.int8.onnx.data",
        expected_bytes: 143_052_800,
        sha256: "edcf36a57a2e885e1c1b0af3748481a068bc768226ec23b06d9307e14482a866",
    },
    ModelFileSpec {
        filename: "tokenizer.json",
        url: "https://huggingface.co/investguy/cohere-transcribe-2.0-nano-int8-onnx/resolve/4f0c2cb4675c62e3d7b23bd0e306baef62fdff20/tokenizer.json",
        expected_bytes: 1_816_684,
        sha256: "e1d0e811976d86979b8d4320d26b52c626b45588b1d9bb39846613bdb054fee5",
    },
];
