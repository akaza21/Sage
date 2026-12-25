use std::fs;

use sage_git::file_history::file_history;

use crate::support::Repository;

#[test]
fn a_file_keeps_its_commits_after_a_rename() {
    let repository = Repository::unborn();
    let subjects = |path: &str, count: usize| -> Vec<String> {
        let commits = repository.run(file_history(&repository.workspace, path, count));
        commits.unwrap().into_iter().map(|it| it.subject).collect()
    };
    assert!(subjects("old [1].ts", 9).is_empty());

    repository.write("old [1].ts", "one\ntwo\nthree\nfour\n");
    repository.commit("add the file");
    repository.write("other.ts", "else\n");
    repository.commit("another file");
    fs::rename(repository.path("old [1].ts"), repository.path("new.ts")).unwrap();
    repository.git(&["add", "-A"]);
    assert_eq!(subjects("new.ts", 9), ["add the file"]);
    repository.commit("rename it");
    repository.write("new.ts", "one\ntwo\nthree\nfive\n");
    repository.commit("change it");
    assert_eq!(
        subjects("new.ts", 9),
        ["change it", "rename it", "add the file"]
    );
    assert_eq!(subjects("new.ts", 1), ["change it"]);
}
