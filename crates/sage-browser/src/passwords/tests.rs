use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    Cancellation, VaultError, VaultResult,
    cipher::{Binding, VaultKey},
    key_store::KeyProtector,
    secret::Secret,
    state::{IDLE_AFTER, PasswordsOverview, PasswordsState},
    store::{CredentialPage, MAX_LISTED, MAX_STORED, MergeCounts, NewCredential, Source, Store},
};

struct TestProtector(u8);

impl KeyProtector for TestProtector {
    fn protect(&self, key: &[u8]) -> io::Result<Vec<u8>> {
        Ok([&[self.0], key].concat())
    }

    fn unprotect(&self, wrapped: &[u8]) -> VaultResult<Zeroizing<Vec<u8>>> {
        match wrapped.split_first() {
            Some((account, key)) if *account == self.0 => Ok(Zeroizing::new(key.to_vec())),
            _ => Err(VaultError::KeyLost),
        }
    }
}

struct Scratch(sage_test_support::temp_dir::TestTempDir);

impl Scratch {
    fn new() -> Self {
        Self(sage_test_support::temp_dir::TestTempDir::new(
            "sage-passwords",
        ))
    }

    fn csv(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        path
    }
}

fn state(directory: &Path, account: u8) -> PasswordsState {
    PasswordsState::for_test(directory, Arc::new(TestProtector(account)))
}

fn credential(origin: &str, username: &str, password: &str) -> NewCredential {
    NewCredential {
        origin: origin.into(),
        username: username.into(),
        password: Secret::new(password.into()),
    }
}

fn import(state: &PasswordsState, path: PathBuf) -> MergeCounts {
    state.begin_import().unwrap().import(path).unwrap().0
}

fn merge(store: &mut Store, key: &VaultKey, credentials: &[NewCredential]) -> MergeCounts {
    store
        .merge(key, Source::Csv, credentials, &AtomicBool::new(false))
        .unwrap()
}

fn page(state: &PasswordsState) -> CredentialPage {
    match state.overview("").unwrap() {
        PasswordsOverview::Ready(page) => page,
        PasswordsOverview::Unsupported => panic!("vault unsupported"),
    }
}

fn saved(store: &Store, key: &VaultKey, username: &str) -> String {
    let entries = store.page("").unwrap().entries;
    let entry = entries.iter().find(|entry| entry.username == username);
    let password = store.password(key, &entry.unwrap().id).unwrap();
    password.expose().to_owned()
}

fn example_vault() -> (Store, VaultKey) {
    let mut store = Store::in_memory().unwrap();
    let key = VaultKey::generate().unwrap();
    let credentials = [
        credential("https://example.com", "ada", "one"),
        credential("https://example.com", "grace", "two"),
    ];
    let counts = merge(&mut store, &key, &credentials);
    assert_eq!(counts, ADDED_BOTH);
    (store, key)
}

const ADDED_BOTH: MergeCounts = MergeCounts {
    added: 2,
    updated: 0,
    unchanged: 0,
};

const CHROME_CSV: &str = "name,url,username,password,note\n\
    example.com,https://example.com/login,ada,first-secret,\n\
    shop,https://shop.example:8443/,grace,second-secret,\n";

const NEWER_CSV: &str = "name,url,username,password,note\n\
    example.com,https://example.com/login,ada,a-much-newer-secret,\n";

#[test]
fn a_sealed_password_opens_only_under_its_own_row_site_and_username() {
    let key = VaultKey::generate().unwrap();
    let binding = Binding {
        id: "row-1",
        origin: "https://example.com",
        username: "ada",
    };
    let sealed = key.seal(&binding, &Secret::new("hunter2".into())).unwrap();
    assert_eq!(key.open(&binding, &sealed).unwrap().expose(), "hunter2");
    assert!(!sealed.windows(7).any(|window| window == b"hunter2"));
    for moved in [
        Binding {
            id: "row-2",
            ..binding
        },
        Binding {
            origin: "https://evil.example",
            ..binding
        },
        Binding {
            username: "grace",
            ..binding
        },
    ] {
        assert!(matches!(
            key.open(&moved, &sealed),
            Err(VaultError::Corrupt)
        ));
    }
    let mut tampered = sealed.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(matches!(
        key.open(&binding, &tampered),
        Err(VaultError::Corrupt)
    ));
    let other = VaultKey::generate().unwrap();
    assert!(matches!(
        other.open(&binding, &sealed),
        Err(VaultError::Corrupt)
    ));
}

#[test]
fn merging_adds_new_rows_and_lets_the_newer_password_win() {
    let (mut store, key) = example_vault();
    let newer = [
        credential("https://example.com", "ada", "one"),
        credential("https://example.com", "grace", "three"),
    ];
    assert_eq!(
        merge(&mut store, &key, &newer),
        MergeCounts {
            added: 0,
            updated: 1,
            unchanged: 1
        }
    );
    assert_eq!(store.page("").unwrap().total, 2);
    assert_eq!(saved(&store, &key, "grace"), "three");
}

#[test]
fn search_matches_site_or_username_and_the_list_stays_capped() {
    let mut store = Store::in_memory().unwrap();
    let key = VaultKey::generate().unwrap();
    let many: Vec<_> = (0..MAX_LISTED)
        .map(|index| credential(&format!("https://site{index}.example"), "user", "pw"))
        .chain([credential("https://mail.example", "Ada.Lovelace", "pw")])
        .collect();
    merge(&mut store, &key, &many);
    let all = store.page("").unwrap();
    assert_eq!(all.total, MAX_LISTED + 1);
    assert_eq!(all.entries.len(), MAX_LISTED as usize);
    for (search, matching) in [("  ada.LOVE ", 1), ("site12.", 1), ("nothing", 0)] {
        assert_eq!(store.page(search).unwrap().matching, matching, "{search}");
    }
}

#[test]
fn editing_a_username_reseals_and_refuses_a_taken_one() {
    let (mut store, key) = example_vault();
    let entries = store.page("").unwrap().entries;
    let ada = &entries.iter().find(|it| it.username == "ada").unwrap().id;
    let renamed = "ada@example.com";
    store.update(&key, ada, renamed, None).unwrap();
    assert_eq!(saved(&store, &key, renamed), "one");
    let new_password = Secret::new("new".into());
    store
        .update(&key, ada, renamed, Some(&new_password))
        .unwrap();
    assert!(matches!(
        store.update(&key, ada, "grace", None),
        Err(VaultError::Duplicate)
    ));
    assert_eq!(saved(&store, &key, renamed), "new");
    store.delete(ada).unwrap();
    assert!(matches!(store.delete(ada), Err(VaultError::NotFound)));
    assert!(matches!(
        store.password(&key, ada),
        Err(VaultError::NotFound)
    ));
}

#[cfg(not(windows))]
#[test]
fn the_vault_is_unsupported_without_an_os_key_store() {
    let scratch = Scratch::new();
    let state = PasswordsState::new(&scratch.0);
    assert_eq!(state.overview("").unwrap(), PasswordsOverview::Unsupported);
    assert!(matches!(state.delete_all(), Err(VaultError::Unsupported)));
    assert!(fs::read_dir(&scratch.0).unwrap().next().is_none());
}

#[test]
fn importing_a_csv_stores_only_sealed_passwords_and_a_wrapped_key() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let counts = import(&state, scratch.csv("passwords.csv", CHROME_CSV));
    assert_eq!(counts, ADDED_BOTH);
    let page = page(&state);
    let origins: Vec<_> = page
        .entries
        .iter()
        .map(|entry| entry.origin.as_str())
        .collect();
    assert_eq!(
        origins,
        ["https://example.com", "https://shop.example:8443"]
    );
    for file in ["passwords.db", "passwords.key"] {
        let bytes = fs::read(scratch.0.join("profile").join(file)).unwrap();
        for secret in [&b"first-secret"[..], b"second-secret"] {
            assert!(
                !bytes.windows(secret.len()).any(|window| window == secret),
                "{file}"
            );
        }
    }
    assert_eq!(
        state.password(&page.entries[0].id).unwrap().expose(),
        "first-secret"
    );
}

#[test]
fn a_lost_or_foreign_key_is_reported_and_delete_all_starts_again() {
    let scratch = Scratch::new();
    let directory = scratch.0.join("profile");
    let id = {
        let state = state(&directory, 1);
        import(&state, scratch.csv("a.csv", CHROME_CSV));
        page(&state).entries[0].id.clone()
    };
    let foreign = state(&directory, 2);
    assert!(matches!(foreign.password(&id), Err(VaultError::KeyLost)));
    fs::remove_file(directory.join("passwords.key")).unwrap();
    let lost = state(&directory, 1);
    assert!(matches!(lost.password(&id), Err(VaultError::KeyLost)));
    assert!(matches!(
        lost.begin_import()
            .and_then(|run| run.import(scratch.csv("b.csv", CHROME_CSV))),
        Err(VaultError::KeyLost)
    ));
    lost.delete_all().unwrap();
    assert_eq!(page(&lost).total, 0);
    let counts = import(&lost, scratch.csv("c.csv", CHROME_CSV));
    assert_eq!(counts, ADDED_BOTH);
}

#[test]
fn a_csv_that_changed_after_its_import_is_not_deleted() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let csv = scratch.csv("passwords.csv", CHROME_CSV);
    let refuse_newer = || {
        assert!(matches!(
            state.delete_imported_file(),
            Err(VaultError::ImportedFileChanged)
        ));
        assert_eq!(fs::read_to_string(&csv).unwrap(), NEWER_CSV);
    };
    import(&state, csv.clone());
    let moved = scratch.0.join("held.csv");
    fs::rename(&csv, &moved).unwrap();
    fs::rename(scratch.csv("newer.csv", NEWER_CSV), &csv).unwrap();
    refuse_newer();

    fs::rename(&moved, &csv).unwrap();
    fs::write(&csv, NEWER_CSV).unwrap();
    refuse_newer();
}

#[test]
fn only_the_last_imported_csv_can_be_deleted() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let first = scratch.csv("first.csv", CHROME_CSV);
    let second = scratch.csv("second.csv", CHROME_CSV);
    import(&state, first.clone());
    import(&state, second.clone());
    state.delete_imported_file().unwrap();
    assert!(first.exists());
    assert!(!second.exists());
    assert!(matches!(
        state.delete_imported_file(),
        Err(VaultError::Invalid(_))
    ));
}

#[test]
fn edits_are_bounded_before_the_vault_opens() {
    let scratch = Scratch::new();
    let state = state(&scratch.0, 1);
    let id = Uuid::new_v4().to_string();
    let long_username = "u".repeat(super::MAX_USERNAME_BYTES + 1);
    let long_password = "p".repeat(super::MAX_PASSWORD_BYTES + 1);
    for (username, password) in [
        (long_username.as_str(), "pw"),
        ("ada", ""),
        ("ada", long_password.as_str()),
    ] {
        let password = Secret::new(password.into());
        assert!(matches!(
            state.update(&id, username, Some(&password)),
            Err(VaultError::Invalid(_))
        ));
    }
    assert!(matches!(
        state.overview(&"q".repeat(257)),
        Err(VaultError::Invalid(_))
    ));
    assert!(!scratch.0.join("passwords.db").exists());
}

#[test]
fn reading_from_an_empty_vault_creates_no_key() {
    let scratch = Scratch::new();
    let state = state(&scratch.0, 1);
    let id = Uuid::new_v4().to_string();
    assert!(matches!(state.password(&id), Err(VaultError::NotFound)));
    assert!(matches!(
        state.check_readable(&id),
        Err(VaultError::NotFound)
    ));
    assert!(matches!(
        state.update(&id, "ada", None),
        Err(VaultError::NotFound)
    ));
    assert!(!scratch.0.join("passwords.key").exists());
}

struct CancelAfter(AtomicUsize);

impl Cancellation for CancelAfter {
    fn cancelled(&self) -> bool {
        self.0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_err()
    }
}

#[test]
fn a_cancelled_merge_rolls_back_every_row_it_wrote() {
    let rows = [
        credential("https://example.com", "ada", "changed"),
        credential("https://b.example", "alan", "new"),
        credential("https://c.example", "mary", "new"),
    ];
    for written in 0..=rows.len() {
        let (mut store, key) = example_vault();
        let cancel = CancelAfter(AtomicUsize::new(written));
        assert!(
            matches!(
                store.merge(&key, Source::Csv, &rows, &cancel),
                Err(VaultError::Cancelled)
            ),
            "{written}"
        );
        assert_eq!(store.page("").unwrap().total, 2, "{written}");
        assert_eq!(saved(&store, &key, "ada"), "one", "{written}");
    }
}

#[test]
fn a_cancel_sent_while_the_file_is_being_chosen_stops_that_import() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let csv = scratch.csv("passwords.csv", CHROME_CSV);
    let run = state.begin_import().unwrap();
    assert!(state.cancel_import());
    assert!(run.cancelled());
    assert!(matches!(
        run.import(csv.clone()),
        Err(VaultError::Cancelled)
    ));
    drop(run);
    assert_eq!(page(&state).total, 0);
    assert_eq!(import(&state, csv).added, 2);
}

#[test]
fn a_queued_cancellation_cannot_reach_a_later_import() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let first = state.begin_import().unwrap();
    let cancel = state.cancel_import_request();
    drop(first);
    let later = state.begin_import().unwrap();
    assert!(cancel());
    later
        .import(scratch.csv("passwords.csv", CHROME_CSV))
        .unwrap();
    assert_eq!(page(&state).total, 2);
}

#[test]
fn concurrent_import_requests_admit_exactly_one() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let start = Barrier::new(8);
    let runs: Vec<_> = thread::scope(|scope| {
        let requests: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    state.begin_import()
                })
            })
            .collect();
        requests
            .into_iter()
            .map(|request| request.join().unwrap())
            .collect()
    });
    let admitted = runs.iter().filter(|run| run.is_ok()).count();
    assert_eq!(admitted, 1);
    assert!(
        runs.iter()
            .all(|run| run.is_ok() || matches!(run, Err(VaultError::Invalid(_))))
    );
    drop(runs);
    state.cancel_import();
    assert!(!state.begin_import().unwrap().cancelled());
}

struct PausedCommit<'a> {
    run: &'a super::state::ImportRun,
    entered: &'a Barrier,
    release: &'a Barrier,
}

impl Cancellation for PausedCommit<'_> {
    fn cancelled(&self) -> bool {
        self.run.cancelled()
    }

    fn commit(&self, write: impl FnOnce() -> VaultResult<()>) -> VaultResult<()> {
        self.run.commit(|| {
            self.entered.wait();
            self.release.wait();
            write()
        })
    }
}

#[test]
fn cancellation_during_commit_reports_too_late_and_keeps_the_saved_password() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    let run = state.begin_import().unwrap();
    let entered = Barrier::new(2);
    let release = Barrier::new(2);
    thread::scope(|scope| {
        let importing = scope.spawn(|| {
            let mut store = Store::in_memory().unwrap();
            let key = VaultKey::generate().unwrap();
            let counts = store
                .merge(
                    &key,
                    Source::Csv,
                    &[credential("https://example.com", "ada", "saved")],
                    &PausedCommit {
                        run: &run,
                        entered: &entered,
                        release: &release,
                    },
                )
                .unwrap();
            (store, key, counts)
        });
        entered.wait();
        let accepted = state.cancel_import();
        release.wait();
        let (store, key, counts) = importing.join().unwrap();
        assert_eq!(counts.added, 1);
        assert_eq!(saved(&store, &key, "ada"), "saved");
        assert!(!accepted, "a durable commit cannot acknowledge rollback");
        assert!(!state.cancel_import());
    });
}

#[test]
fn an_import_past_the_vault_cap_is_refused_whole() {
    let mut store = Store::in_memory().unwrap();
    let key = VaultKey::generate().unwrap();
    let full: Vec<_> = (0..MAX_STORED)
        .map(|index| credential("https://a.example", &format!("user{index}"), "pw"))
        .collect();
    merge(&mut store, &key, &full);
    assert!(matches!(
        store.merge(
            &key,
            Source::Csv,
            &[
                credential("https://a.example", "user0", "changed"),
                credential("https://b.example", "one-more", "pw"),
            ],
            &AtomicBool::new(false)
        ),
        Err(VaultError::Import(_))
    ));
    let page = store.page("").unwrap();
    assert_eq!(page.total, MAX_STORED);
    let first = store.page("user0").unwrap().entries;
    let user0 = first
        .iter()
        .find(|entry| entry.username == "user0")
        .unwrap();
    assert_eq!(store.password(&key, &user0.id).unwrap().expose(), "pw");
}

#[test]
fn an_idle_vault_closes_and_reopens_on_its_next_use() {
    let scratch = Scratch::new();
    let state = state(&scratch.0.join("profile"), 1);
    import(&state, scratch.csv("passwords.csv", CHROME_CSV));
    let ada = page(&state).entries.remove(0);
    assert!(!state.close_if_idle_after(Duration::from_secs(1)));
    assert!(state.is_open());
    assert!(state.close_if_idle_after(IDLE_AFTER));
    assert!(!state.is_open());
    assert_eq!(state.password(&ada.id).unwrap().expose(), "first-secret");
    assert!(state.is_open());
}

#[test]
fn an_import_after_another_process_re_keys_the_vault_uses_the_new_key() {
    let scratch = Scratch::new();
    let directory = scratch.0.join("profile");
    let first = state(&directory, 1);
    import(&first, scratch.csv("a.csv", CHROME_CSV));
    let second = state(&directory, 1);
    second.delete_all().unwrap();
    import(&second, scratch.csv("b.csv", NEWER_CSV));
    import(&first, scratch.csv("c.csv", CHROME_CSV));

    let reopened = state(&directory, 1);
    let page = page(&reopened);
    assert_eq!(page.total, 2);
    for entry in page.entries {
        reopened.password(&entry.id).unwrap();
    }
}

#[test]
fn key_file_enforces_unix_0600_and_refuses_symlinks_and_reparse_points() {
    use super::key_store::KeyFile;
    fn denied<T>(r: VaultResult<T>) -> bool {
        matches!(r, Err(VaultError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied)
    }
    let (s, prot) = (Scratch::new(), Arc::new(TestProtector(1)));
    let kp = s.0.join("passwords.key");
    let kf = KeyFile::new(kp.clone(), prot.clone());
    let (created, loaded) = (kf.create().unwrap(), kf.load().unwrap().unwrap());
    assert!(kf.still_holds(&created).unwrap() && kf.still_holds(&loaded).unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let mode = fs::symlink_metadata(&kp).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let decoy = s.0.join("decoy.txt");
        fs::write(&decoy, b"keep").unwrap();
        for (l, t) in [("a.key", "a.key"), ("b.key-new", "b.key")] {
            symlink(&decoy, s.0.join(l)).unwrap();
            let bad = KeyFile::new(s.0.join(t), prot.clone());
            assert!(denied(bad.create()) && (l != t || denied(bad.load())));
            assert_eq!(fs::read(&decoy).unwrap(), b"keep");
        }
    }
    #[cfg(windows)]
    {
        let (real, junc) = (s.0.join("real"), s.0.join("junc"));
        fs::create_dir_all(&real).unwrap();
        let mut cmd = std::process::Command::new("cmd");
        let ok = cmd
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&real)
            .status();
        assert!(ok.unwrap().success());
        let bad = KeyFile::new(junc.join("passwords.key"), prot);
        assert!(denied(bad.create()) && denied(bad.load()) && !real.join("passwords.key").exists());
    }
}
