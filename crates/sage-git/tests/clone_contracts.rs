use std::{
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use sage_git::clone::{clone_repository, repository_name};
use sage_test_support::{
    factories::{fixture_git_stdout as git_stdout, init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};

#[test]
fn an_address_names_its_folder_or_is_refused_with_its_password() {
    for (address, name) in [
        ("https://example.com/team/app.git", "app"),
        ("https://name@example.com/team/app/", "app"),
        ("ssh://git@example.com:22/app", "app"),
        ("git@example.com:team/my.app.git", "my.app"),
        ("git@example.com:app", "app"),
    ] {
        assert_eq!(repository_name(address).unwrap(), name, "{address}");
    }
    for address in [
        "",
        "app",
        "--upload-pack=touch x",
        "ext::sh -c x",
        "https://example.com",
        "https://example.com/",
        "https://example.com/..",
        "https://name:secret@example.com/app",
        "git@example.com:",
    ] {
        assert!(repository_name(address).is_err(), "{address}");
    }
}

#[tokio::test]
async fn a_clone_is_whole_or_leaves_nothing_and_never_touches_an_existing_folder() {
    let [source, outer] = ["sage-clone-source", "sage-clone-outer"].map(TestTempDir::new);
    let (source, outer) = (source.path(), outer.path());
    for repository in [source, outer] {
        init_fixture_git_repo(repository);
    }
    fs::write(source.join("readme.txt"), "first\n").unwrap();
    fs::write(source.join(".gitattributes"), "* -text\n").unwrap();
    git(source, &["add", "."]);
    git(source, &["commit", "-q", "-m", "first"]);
    let url = |path: &std::path::Path| {
        let path = path.to_string_lossy().replace('\\', "/");
        format!("file:///{}", path.trim_start_matches('/'))
    };
    let address = url(source);
    let name = repository_name(&address).unwrap();
    let running = || Arc::new(AtomicBool::new(false));

    let seen = Arc::new(Mutex::new(Vec::new()));
    let lines = Arc::clone(&seen);
    let progress = move |line: &str| lines.lock().unwrap().push(line.to_owned());
    let cloned = clone_repository(&address, outer, running(), progress)
        .await
        .unwrap();
    assert_eq!(cloned, outer.canonicalize().unwrap().join(name));
    assert_eq!(git_stdout(&cloned, &["status", "--porcelain"]), "");
    assert_eq!(git_stdout(&cloned, &["log", "--format=%s"]), "first\n");
    assert_eq!(
        git_stdout(&cloned, &["remote", "get-url", "origin"]).trim(),
        address
    );
    assert!(seen.lock().unwrap().iter().any(|line| line.contains('%')));

    fs::write(cloned.join("mine"), "").unwrap();
    let again = clone_repository(&address, outer, running(), |_| {}).await;
    assert!(again.unwrap_err().to_string().contains("already exists"));
    assert!(cloned.join("mine").exists());
    fs::remove_dir_all(&cloned).unwrap();

    let stop = running();
    let flag = Arc::clone(&stop);
    let cancel = move |_: &str| flag.store(true, Ordering::Release);
    let cancelled = clone_repository(&address, outer, stop, cancel).await;
    assert!(cancelled.unwrap_err().to_string().contains("cancelled"));
    assert!(!cloned.exists());
    let missing = clone_repository(&format!("{address}-gone"), outer, running(), |_| {}).await;
    assert!(missing.unwrap_err().to_string().contains("not"));
    let refused = clone_repository("ssh://git@127.0.0.1:1/app", outer, running(), |_| {}).await;
    let reason = refused.unwrap_err().to_string();
    assert!(
        reason.contains("port 1") || reason.contains("cannot run ssh"),
        "{reason}"
    );
    assert!(git_stdout(outer, &["status", "--porcelain"]).is_empty());

    let empty = outer.join("empty.git");
    git(outer, &["init", "-q", "--bare", "empty.git"]);
    let into = outer.join("into");
    fs::create_dir(&into).unwrap();
    let cloned = clone_repository(&url(&empty), &into, running(), |_| {}).await;
    assert!(cloned.unwrap().join(".git").is_dir());
}
