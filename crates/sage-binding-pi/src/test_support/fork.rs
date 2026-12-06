use super::*;

pub const HOME: &str = "2026-11-11T10-00-00-000Z_019a2b3c-4d5e-7f00-8a9b-0c1d2e3f4a5b";
pub const COPY: &str = "2026-11-11T10-05-00-000Z_019a2b3c-0000-7f00-8a9b-0c1d2e3f4a5c";

pub struct Chat<R: HarnessAdapter = PiRuntime> {
    pub runtime: R,
    pub dir: std::path::PathBuf,
}

impl<R: HarnessAdapter> Drop for Chat<R> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl<R: HarnessAdapter> Chat<R> {
    pub fn file(&self, key: &str) -> std::path::PathBuf {
        self.dir.join(format!("{key}.jsonl"))
    }
}

pub fn saved_chat() -> Chat {
    saved_chat_on(fixture_runtime(1))
}

pub fn saved_chat_on<R: HarnessAdapter>(mut runtime: R) -> Chat<R> {
    let dir = std::env::temp_dir().join(format!("sage-pi-fork-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let home = dir.join(format!("{HOME}.jsonl"));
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
    Chat { runtime, dir }
}

pub fn answer(chat: &mut Chat<impl HarnessAdapter>, request: &Value, data: Value) -> Option<Value> {
    let batch = chat
        .runtime
        .ingest(&response(request, data), &Mapper)
        .unwrap();
    let (_, mut egress) = batch.into_parts();
    assert!(egress.len() <= 1);
    egress.pop().map(|next| deliver(&mut chat.runtime, next))
}

pub fn cloned(chat: &mut Chat<impl HarnessAdapter>) -> Value {
    let fork = chat.runtime.fork_session().unwrap();
    let clone = deliver(&mut chat.runtime, fork);
    assert_eq!(clone, json!({"type":"clone","id":clone["id"]}));
    let state = answer(chat, &clone, json!({"cancelled":false})).unwrap();
    assert_eq!(state, json!({"type":"get_state","id":state["id"]}));
    state
}

pub fn read_copy(chat: &mut Chat<impl HarnessAdapter>, state: &Value) -> Value {
    read_copy_named(chat, state, COPY)
}

pub fn read_copy_named(chat: &mut Chat<impl HarnessAdapter>, state: &Value, key: &str) -> Value {
    let copy = chat.file(key);
    std::fs::write(&copy, "{}\n").unwrap();
    let back = answer(chat, state, json!({"sessionFile":copy})).unwrap();
    assert_eq!(
        back,
        json!({"type":"switch_session","id":back["id"],
            "sessionPath":chat.file(HOME).to_str().unwrap()})
    );
    back
}
