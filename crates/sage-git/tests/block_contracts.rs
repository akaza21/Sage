//! One block of a file is staged, unstaged or undone exactly, and refused
//! once the file is no longer what was shown.

use std::{fs, path::Path};

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_git::{
    blocks::{BlockAction, FileBlocks, change_block, file_blocks},
    diff::{GitDiffScope, MAX_DIFF_LINES, whole_file_diff},
};
use sage_test_support::{
    factories::{fixture_git_stdout as git_stdout, init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

struct Repository {
    dir: TestTempDir,
    workspace: Workspace,
    runtime: tokio::runtime::Runtime,
}

impl Repository {
    fn with(files: &[(&str, &[u8])]) -> Self {
        let dir = TestTempDir::new("sage-git-blocks");
        init_fixture_git_repo(dir.path());
        git(dir.path(), &["config", "core.autocrlf", "false"]);
        for (name, content) in files {
            fs::write(dir.path().join(name), content).unwrap();
        }
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "seed"]);
        Self {
            workspace: Workspace::open("project", "root", dir.path()).unwrap(),
            runtime: tokio::runtime::Runtime::new().unwrap(),
            dir,
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.root().join(name), content).unwrap();
    }

    fn on_disk(&self, name: &str) -> Vec<u8> {
        fs::read(self.root().join(name)).unwrap()
    }

    fn staged(&self, name: &str) -> String {
        git_stdout(self.root(), &["cat-file", "blob", &format!(":{name}")])
    }

    fn blocks(&self, name: &str, scope: GitDiffScope) -> FileBlocks {
        self.runtime
            .block_on(file_blocks(&self.workspace, &resource(name), scope))
            .unwrap()
    }

    fn change(
        &self,
        name: &str,
        shown: &FileBlocks,
        block: usize,
        action: BlockAction,
    ) -> AppResult<()> {
        self.runtime.block_on(change_block(
            &self.workspace,
            &resource(name),
            &shown.version,
            block,
            action,
        ))
    }

    fn change_now(&self, name: &str, block: usize, action: BlockAction) -> AppResult<()> {
        let scope = match action {
            BlockAction::Unstage => GitDiffScope::Staged,
            _ => GitDiffScope::Unstaged,
        };
        self.change(name, &self.blocks(name, scope), block, action)
    }
}

fn resource(name: &str) -> ResourceRef {
    ResourceRef {
        root_id: "root".into(),
        relative_path: name.into(),
    }
}

fn refusal(result: AppResult<()>) -> String {
    match result {
        Err(AppError::InvalidRequest(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

const SEED: &str = "same\nsame\nsame\nfour\nfive\nsix\nsame\nsame\nsame\n";
const EDITED: &str = "same\nadded\nsame\nsame\nfour\nFIVE\nsix\nsame\nsame\n";

#[test]
fn each_block_moves_alone_among_lines_that_look_the_same() {
    let repository = Repository::with(&[("a.txt", SEED.as_bytes())]);
    repository.write("a.txt", EDITED);
    let shown = repository.blocks("a.txt", GitDiffScope::Unstaged);
    assert_eq!(shown.diff.hunks.len(), 3);

    for (block, staged) in [
        (
            0,
            "same\nadded\nsame\nsame\nfour\nfive\nsix\nsame\nsame\nsame\n",
        ),
        (1, "same\nsame\nsame\nfour\nFIVE\nsix\nsame\nsame\nsame\n"),
        (2, "same\nsame\nsame\nfour\nfive\nsix\nsame\nsame\n"),
    ] {
        repository
            .change("a.txt", &shown, block, BlockAction::Stage)
            .unwrap();
        assert_eq!(repository.staged("a.txt"), staged);
        assert_eq!(repository.on_disk("a.txt"), EDITED.as_bytes());
        repository
            .change_now("a.txt", 0, BlockAction::Unstage)
            .unwrap();
        assert_eq!(repository.staged("a.txt"), SEED);
    }
    for (block, left) in [
        (0, "same\nsame\nsame\nfour\nFIVE\nsix\nsame\nsame\n"),
        (1, "same\nadded\nsame\nsame\nfour\nfive\nsix\nsame\nsame\n"),
        (
            2,
            "same\nadded\nsame\nsame\nfour\nFIVE\nsix\nsame\nsame\nsame\n",
        ),
    ] {
        repository.write("a.txt", EDITED);
        repository
            .change("a.txt", &shown, block, BlockAction::Undo)
            .unwrap();
        assert_eq!(repository.on_disk("a.txt"), left.as_bytes());
        assert_eq!(repository.staged("a.txt"), SEED);
    }
}

#[test]
fn a_change_anywhere_since_the_block_was_shown_is_refused() {
    let repository = Repository::with(&[("a.txt", SEED.as_bytes())]);
    repository.write("a.txt", EDITED);
    let shown = repository.blocks("a.txt", GitDiffScope::Unstaged);
    let newer = format!("{EDITED}typed later\n");
    repository.write("a.txt", &newer);
    for action in [BlockAction::Undo, BlockAction::Stage] {
        let message = refusal(repository.change("a.txt", &shown, 0, action));
        assert!(message.contains("changed since"), "{message}");
    }
    assert_eq!(repository.on_disk("a.txt"), newer.as_bytes());
    assert_eq!(repository.staged("a.txt"), SEED);

    repository.write("a.txt", EDITED.replace('\n', "\r\n"));
    refusal(repository.change("a.txt", &shown, 0, BlockAction::Undo));

    repository.write("a.txt", EDITED);
    git(repository.root(), &["add", "a.txt"]);
    refusal(repository.change("a.txt", &shown, 0, BlockAction::Undo));
    assert_eq!(repository.on_disk("a.txt"), EDITED.as_bytes());

    let staged = repository.blocks("a.txt", GitDiffScope::Staged);
    refusal(repository.change("a.txt", &staged, 9, BlockAction::Unstage));
}

#[test]
fn the_last_line_keeps_its_missing_newline() {
    let repository = Repository::with(&[
        ("open.txt", b"one\nmid\ntwo"),
        ("closed.txt", b"one\nmid\ntwo\n"),
    ]);
    repository.write("open.txt", "ONE\nmid\ntwo\nthree\n");
    repository.write("closed.txt", "ONE\nmid\ntwo");
    for (name, seed, staged_last) in [
        ("open.txt", "one\nmid\ntwo", "one\nmid\ntwo\nthree\n"),
        ("closed.txt", "one\nmid\ntwo\n", "one\nmid\ntwo"),
    ] {
        repository.change_now(name, 1, BlockAction::Stage).unwrap();
        assert_eq!(repository.staged(name), staged_last);
        repository
            .change_now(name, 0, BlockAction::Unstage)
            .unwrap();
        assert_eq!(repository.staged(name), seed);
        repository.change_now(name, 1, BlockAction::Undo).unwrap();
        repository.change_now(name, 0, BlockAction::Undo).unwrap();
        assert_eq!(repository.on_disk(name), seed.as_bytes());
    }
}

#[test]
fn windows_line_endings_survive_with_and_without_conversion() {
    let crlf = SEED.replace('\n', "\r\n");
    let edited = EDITED.replace('\n', "\r\n");
    let repository = Repository::with(&[("plain.txt", crlf.as_bytes())]);
    repository.write("plain.txt", &edited);
    repository
        .change_now("plain.txt", 1, BlockAction::Undo)
        .unwrap();
    let left = edited.replace("FIVE", "five");
    assert_eq!(repository.on_disk("plain.txt"), left.as_bytes());

    let repository = Repository::with(&[
        (".gitattributes", b"*.txt text eol=crlf\n"),
        ("converted.txt", crlf.as_bytes()),
    ]);
    assert_eq!(repository.staged("converted.txt"), SEED);
    let mixed = edited.replacen("four\r\n", "four\n", 1);
    repository.write("converted.txt", &mixed);
    repository
        .change_now("converted.txt", 1, BlockAction::Stage)
        .unwrap();
    assert_eq!(
        repository.staged("converted.txt"),
        SEED.replace("five", "FIVE")
    );
    repository
        .change_now("converted.txt", 0, BlockAction::Unstage)
        .unwrap();
    let message = refusal(repository.change_now("converted.txt", 1, BlockAction::Undo));
    assert!(message.contains("mixes"), "{message}");
    assert_eq!(repository.on_disk("converted.txt"), mixed.as_bytes());
}

#[test]
fn undoing_every_block_gives_the_file_git_would_check_out() {
    let settings = [
        (Some("true"), None, "", "\r\n"),
        (Some("input"), None, "", "\n"),
        (Some("true"), None, "* text=auto\n", "\r\n"),
        (Some("false"), None, "* text=auto eol=crlf\n", "\r\n"),
        (Some("false"), None, "*.txt eol=crlf\n", "\r\n"),
        (Some("true"), None, "*.txt eol=lf\n", "\n"),
        (Some("false"), Some("crlf"), "*.txt text\n", "\r\n"),
    ];
    let edits = [
        "ONE\ntwo\nthree\nfour\nFIVE",
        "ONE\ntwo\nthree\nfour\nFIVE\n",
        "zero\none\ntwo\nthree\nfour\nfive\nsix\n",
        "two\nTHREE\nfour",
        "one",
        "",
    ];
    for (autocrlf, eol, attributes, ending) in settings {
        for staged in [
            "one\ntwo\nthree\nfour\nfive\n",
            "one\ntwo\nthree\nfour\nfive",
        ] {
            let repository = Repository::with(&[
                (".gitattributes", attributes.as_bytes()),
                ("a.txt", staged.as_bytes()),
            ]);
            let root = repository.root();
            for (key, value) in [("core.autocrlf", autocrlf), ("core.eol", eol)] {
                if let Some(value) = value {
                    git(root, &["config", key, value]);
                }
            }
            for edited in edits {
                for last_first in [false, true] {
                    fs::remove_file(root.join("a.txt")).unwrap();
                    git(root, &["checkout", "-q", "--", "a.txt"]);
                    let checked_out = repository.on_disk("a.txt");
                    assert_eq!(checked_out, staged.replace('\n', ending).as_bytes());
                    repository.write("a.txt", edited.replace('\n', ending));
                    loop {
                        let shown = repository.blocks("a.txt", GitDiffScope::Unstaged);
                        let count = shown.diff.hunks.len();
                        if count == 0 {
                            break;
                        }
                        let block = if last_first { count - 1 } else { 0 };
                        repository
                            .change("a.txt", &shown, block, BlockAction::Undo)
                            .unwrap();
                    }
                    assert_eq!(
                        repository.on_disk("a.txt"),
                        checked_out,
                        "{autocrlf:?} {eol:?} {attributes:?} {edited:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn text_git_converts_in_another_way_is_never_guessed() {
    let repository = Repository::with(&[
        (".gitattributes", b"*.txt ident\n"),
        ("a.txt", b"$Id$\none\n"),
    ]);
    let edited = "$Id: 1234 $\nONE\n";
    repository.write("a.txt", edited);
    refusal(repository.change_now("a.txt", 0, BlockAction::Undo));
    assert_eq!(repository.on_disk("a.txt"), edited.as_bytes());

    let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:12\nsize 3\n";
    let repository = Repository::with(&[
        (".gitattributes", b"*.csv filter=lfs diff=lfs merge=lfs\n"),
        ("data.csv", pointer.as_bytes()),
        ("lines.txt", SEED.as_bytes()),
    ]);
    let crlf = EDITED.replace('\n', "\r\n");
    let mostly_crlf = crlf.replacen("\r\n", "\n", 1);
    for (name, edited, staged, reason) in [
        ("data.csv", "a;b\n1;2\n", pointer, "Git filter “lfs”"),
        ("lines.txt", crlf.as_str(), SEED, "another form"),
        ("lines.txt", mostly_crlf.as_str(), SEED, "another form"),
    ] {
        repository.write(name, edited);
        for action in [BlockAction::Undo, BlockAction::Stage] {
            let message = refusal(repository.change_now(name, 0, action));
            assert!(message.contains(reason), "{message}");
        }
        assert_eq!(repository.on_disk(name), edited.as_bytes());
        assert_eq!(repository.staged(name), staged);
    }
}

#[test]
fn a_filter_nobody_set_up_does_not_stop_a_block() {
    let repository = Repository::with(&[
        (".gitattributes", b"*.txt filter=sage-test-undefined\n"),
        ("a.txt", b"one\ntwo\n"),
    ]);
    repository.write("a.txt", "ONE\ntwo\n");
    repository
        .change_now("a.txt", 0, BlockAction::Stage)
        .unwrap();
    assert_eq!(repository.staged("a.txt"), "ONE\ntwo\n");
}

#[test]
fn undo_in_a_file_with_very_many_blocks_does_not_hang() {
    let seed = (0..60_000)
        .map(|n| format!("line {n}\n"))
        .collect::<String>();
    let edited = (0..60_000)
        .map(|n| format!("{} {n}\n", if n % 2 == 0 { "LINE" } else { "line" }))
        .collect::<String>();
    let repository = Repository::with(&[("a.txt", seed.as_bytes())]);
    repository.write("a.txt", &edited);
    let started = std::time::Instant::now();
    repository
        .change_now("a.txt", 29_999, BlockAction::Undo)
        .unwrap();
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    let left = edited.replace("LINE 59998\n", "line 59998\n");
    assert_eq!(repository.on_disk("a.txt"), left.as_bytes());
}

#[test]
fn staging_a_block_never_drops_what_another_program_staged_meanwhile() {
    let repository = Repository::with(&[("a.txt", SEED.as_bytes())]);
    let index = repository.root().join(".git/index");
    let others_index = repository.root().join(".git/others-index");
    let own_index = fs::read(&index).unwrap();
    repository.write("a.txt", "staged by another program\n");
    git(repository.root(), &["add", "a.txt"]);
    fs::rename(&index, &others_index).unwrap();
    fs::write(&index, own_index).unwrap();

    repository.write("a.txt", SEED.replace("five", "FIVE"));
    let oid = git_stdout(repository.root(), &["hash-object", "a.txt"]);
    let (folder, name) = oid.trim().split_at(2);
    let object = repository
        .root()
        .join(".git/objects")
        .join(folder)
        .join(name);
    let shown = repository.blocks("a.txt", GitDiffScope::Unstaged);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            let started = std::time::Instant::now();
            while !object.exists() && started.elapsed().as_secs() < 20 {
                std::hint::spin_loop();
            }
            fs::rename(&others_index, &index).unwrap();
        });
        repository.change("a.txt", &shown, 0, BlockAction::Stage)
    });
    let message = refusal(result);
    assert!(message.contains("changed since"), "{message}");
    assert_eq!(repository.staged("a.txt"), "staged by another program\n");
}

#[test]
fn renamed_files_and_unusual_names_and_bytes_work() {
    let name = "größe 日本 \u{1f980}.txt";
    let repository = Repository::with(&[("old name.txt", b"one\ntwo \xff\nthree\nfour\nfive\n")]);
    git(repository.root(), &["mv", "old name.txt", name]);
    repository.write(name, b"one\nTWO \xfe\nthree\nfour\nfive\n");
    git(repository.root(), &["add", "."]);
    let staged = repository.blocks(name, GitDiffScope::Staged);
    assert_eq!(staged.diff.hunks.len(), 1);
    repository
        .change(name, &staged, 0, BlockAction::Unstage)
        .unwrap();
    assert!(
        repository
            .blocks(name, GitDiffScope::Staged)
            .diff
            .hunks
            .is_empty()
    );
    repository.change_now(name, 0, BlockAction::Undo).unwrap();
    assert_eq!(
        repository.on_disk(name),
        b"one\ntwo \xff\nthree\nfour\nfive\n"
    );
}

#[test]
fn binary_new_and_deleted_files_have_no_single_block() {
    let repository = Repository::with(&[("image.bin", b"\0one"), ("gone.txt", b"one\n")]);
    repository.write("image.bin", b"\0two");
    fs::remove_file(repository.root().join("gone.txt")).unwrap();
    repository.write("new.txt", "new\n");
    git(repository.root(), &["add", "new.txt"]);
    let shown = repository.blocks("image.bin", GitDiffScope::Unstaged);
    assert!(shown.diff.binary && shown.diff.hunks.is_empty());
    for (name, action) in [
        ("image.bin", BlockAction::Undo),
        ("gone.txt", BlockAction::Undo),
        ("gone.txt", BlockAction::Stage),
        ("new.txt", BlockAction::Unstage),
    ] {
        refusal(repository.change_now(name, 0, action));
    }
    assert_eq!(repository.on_disk("image.bin"), b"\0two");
    assert_eq!(repository.staged("new.txt"), "new\n");
}

#[cfg(unix)]
#[test]
fn an_executable_stays_executable() {
    use std::os::unix::fs::PermissionsExt;
    let repository = Repository::with(&[("run.sh", b"one\n")]);
    let path = repository.root().join("run.sh");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    git(repository.root(), &["commit", "-qam", "executable"]);
    repository.write("run.sh", "ONE\n");
    repository
        .change_now("run.sh", 0, BlockAction::Stage)
        .unwrap();
    let entry = git_stdout(repository.root(), &["ls-files", "-s"]);
    assert!(entry.starts_with("100755 "), "{entry}");
    repository
        .change_now("run.sh", 0, BlockAction::Unstage)
        .unwrap();
    repository
        .change_now("run.sh", 0, BlockAction::Undo)
        .unwrap();
    assert_eq!(repository.on_disk("run.sh"), b"one\n");
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let left = fs::read_dir(repository.root()).unwrap().count();
    assert_eq!(left, 2, "no temporary file stays behind");
}

#[cfg(unix)]
#[test]
fn a_name_that_git_quotes_can_be_staged_and_unstaged() {
    let name = "a \"b\"\tc é.txt";
    let repository = Repository::with(&[(name, SEED.as_bytes())]);
    repository.write(name, EDITED);
    let shown = repository.blocks(name, GitDiffScope::Unstaged);
    repository
        .change(name, &shown, 0, BlockAction::Stage)
        .unwrap();
    assert_ne!(repository.staged(name), SEED);
    let shown = repository.blocks(name, GitDiffScope::Staged);
    repository
        .change(name, &shown, 0, BlockAction::Unstage)
        .unwrap();
    assert_eq!(repository.staged(name), SEED);
}

#[test]
fn a_whole_file_diff_has_every_line_until_the_file_is_too_long_for_it() {
    for (lines, hunks, shown) in [(400, 1, 402), (MAX_DIFF_LINES + 10, 2, 10)] {
        let text = "same\n".repeat(lines);
        let repo = Repository::with(&[("long.txt", text.as_bytes())]);
        let mut changed = text.lines().collect::<Vec<_>>();
        (changed[0], changed[lines - 1]) = ("first", "last");
        repo.write("long.txt", changed.join("\n") + "\n");
        let scope = Some(GitDiffScope::Unstaged);
        let diff = repo
            .runtime
            .block_on(whole_file_diff(
                &repo.workspace,
                &resource("long.txt"),
                scope,
            ))
            .unwrap();
        let total: usize = diff.hunks.iter().map(|hunk| hunk.lines.len()).sum();
        assert_eq!(
            (diff.hunks.len(), total, diff.truncated),
            (hunks, shown, false)
        );
    }
}
