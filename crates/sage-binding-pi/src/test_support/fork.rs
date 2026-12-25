use super::*;

pub struct Chat {
    pub runtime: PiRuntime,
    _dir: sage_test_support::temp_dir::TestTempDir,
}

pub fn saved_chat() -> Chat {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-pi-fork");
    let home = dir.join("2026-11-11T10-00-00-000Z_019a2b3c-4d5e-7f00-8a9b-0c1d2e3f4a5b.jsonl");
    let mut runtime = fixture_runtime(1);
    initialize_with(
        &mut runtime,
        json!({"model":{"provider":"openai","id":"gpt","name":"GPT"},"thinkingLevel":"high",
            "sessionFile":home}),
    );
    let session = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: None,
        })
        .unwrap();
    let value = deliver(&mut runtime, session);
    runtime
        .ingest(&response(&value, json!({"sessionFile":home})), &Mapper)
        .unwrap();
    std::fs::write(&home, "{}\n").unwrap();
    Chat { runtime, _dir: dir }
}

pub fn answer(chat: &mut Chat, request: &Value, data: Value) -> Option<Value> {
    let batch = chat
        .runtime
        .ingest(&response(request, data), &Mapper)
        .unwrap();
    let mut egress = batch.into_parts().1;
    assert!(egress.len() <= 1);
    egress.pop().map(|next| deliver(&mut chat.runtime, next))
}
