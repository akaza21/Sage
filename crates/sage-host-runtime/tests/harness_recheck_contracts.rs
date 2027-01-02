use std::path::PathBuf;

use sage_host_runtime::{HostRunMode, LocalHostEngine};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn recheck_harness_binaries_refreshes_cached_models_when_installed_programs_change() {
    let scratch = TempDir::new("harness-recheck");
    let bin_dir = scratch.0.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("bin dir");
    let src = bin_dir.join("fake_agy.rs");
    let fake_agy = bin_dir.join(format!("fake_agy{}", std::env::consts::EXE_SUFFIX));
    let sibling = bin_dir.join(format!("fake_opencode{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(
        &src,
        r#"
use std::{env, fs};
fn main() {
    let dir = env::current_exe().unwrap().parent().unwrap().to_path_buf();
    match env::args().nth(1).as_deref() {
        Some("--version") => println!("agy 1.99.0"),
        Some("models") => print!("{}", fs::read_to_string(dir.join("models.tsv")).unwrap_or_default()),
        _ => {}
    }
}
"#,
    )
    .expect("write fake_agy.rs");
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&fake_agy)
            .status()
            .expect("invoke rustc")
            .success(),
        "fake_agy must compile"
    );
    std::fs::copy(&fake_agy, &sibling).expect("copy sibling binary");
    let models_file = bin_dir.join("models.tsv");
    std::fs::write(&models_file, "model-v1\tModel V1\n").expect("seed models v1");

    let engine =
        LocalHostEngine::open_in(scratch.0.join("profile"), HostRunMode::InProcess).unwrap();
    engine
        .save_harness_override("antigravity", Some(&fake_agy.to_string_lossy()), None)
        .expect("override antigravity");
    engine
        .save_harness_override("opencode", Some(&sibling.to_string_lossy()), None)
        .expect("override sibling");

    let model_ids = |e: &LocalHostEngine| -> Vec<String> {
        e.models_for_harness("antigravity")
            .into_iter()
            .map(|m| m.id)
            .collect()
    };
    engine.rediscover_harnesses_blocking();
    assert_eq!(model_ids(&engine), vec!["model-v1"]);

    std::fs::write(&models_file, "model-v2\tModel V2\n").expect("update models v2");
    assert_eq!(
        model_ids(&engine),
        vec!["model-v1"],
        "models must remain cached until installed binaries change"
    );

    let mut bytes = std::fs::read(&sibling).expect("read sibling");
    bytes.extend_from_slice(b"updated-binary-padding");
    std::fs::write(&sibling, bytes).expect("modify sibling binary on disk");
    let _ = engine.recheck_harness_binaries();

    assert_eq!(
        model_ids(&engine),
        vec!["model-v2"],
        "recheck_harness_binaries must invalidate probe caches and offer updated models"
    );
    engine.shutdown_blocking();
}
