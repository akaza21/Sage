use super::*;
use sage_test_support::TestTempDir;

#[derive(Debug)]
#[expect(dead_code, reason = "held so that the folder is removed on drop")]
pub(super) struct TestCleanup(Vec<TestTempDir>);

pub(super) fn admitted_binding_fixture() -> AdmittedCodexBinding {
    let parent = TestTempDir::new("sage-codex-admission");
    let package = parent.join("node_modules/@openai/codex");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("package.json"), br#"{"name":"@openai/codex"}"#).unwrap();
    let executable = parent.join("codex.cmd");
    std::fs::write(&executable, b"@echo off\r\n").unwrap();
    std::fs::write(parent.join("node.exe"), b"node").unwrap();
    let mut binding = AdmittedCodexBinding::admit_observed_with_node_for_test(
        executable,
        crate::test_identity::version_line("codex"),
        parent.path().to_path_buf(),
    )
    .expect("observed admission fixture");
    binding._cleanup = Some(TestCleanup(vec![parent]));
    binding
}
