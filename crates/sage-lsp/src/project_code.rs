use serde_json::{Value, json};

use crate::catalog::ServerId;

pub(crate) fn limited_options(id: ServerId) -> Option<Value> {
    (id == ServerId::RustAnalyzer).then(|| {
        json!({
            "cargo": {
                "buildScripts": { "enable": false },
                "extraEnv": {
                    "RUSTC": "rustc",
                    "RUSTC_WRAPPER": "",
                    "RUSTC_WORKSPACE_WRAPPER": "",
                },
            },
            "procMacro": { "enable": false },
            "checkOnSave": false,
        })
    })
}
