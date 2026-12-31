use std::fs;

use sage_domain::resource::ResourceRef;
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::Workspace;

use super::{GitDiffScope, scoped_file_diff};
use crate::test_fixture::{git, init};

async fn shown(
    workspace: &Workspace,
    path: &str,
    scope: Option<GitDiffScope>,
) -> Vec<(String, String)> {
    let resource = ResourceRef {
        root_id: "root-test".into(),
        relative_path: path.into(),
    };
    let diff = scoped_file_diff(workspace, &resource, scope).await.unwrap();
    let lines = diff.hunks.into_iter().flat_map(|hunk| hunk.lines);
    lines.map(|line| (line.kind, line.text)).collect()
}

#[tokio::test]
async fn staged_and_unstaged_content_stay_separate() {
    let root = TestTempDir::new("sage-scoped-diff");
    init(&root);
    let workspace = Workspace::open("project-test", "root-test", root.path()).unwrap();
    let write = |path: &str, text: &str| fs::write(root.join(path), text).unwrap();
    let check = async |path: &str, scope: Option<GitDiffScope>, expected: &[(&str, &str)]| {
        let shown = shown(&workspace, path, scope.clone()).await;
        let shown = shown.iter().map(|(kind, text)| (&**kind, &**text));
        assert_eq!(shown.collect::<Vec<_>>(), expected, "{path} {scope:?}");
    };
    let (staged, unstaged) = (Some(GitDiffScope::Staged), Some(GitDiffScope::Unstaged));

    write("new.txt", "indexed\n");
    git(&root, &["add", "."]);
    write("new.txt", "working\n");
    let edit = [("removed", "indexed"), ("added", "working")];
    check("new.txt", staged.clone(), &[("added", "indexed")]).await;
    check("new.txt", unstaged.clone(), &edit).await;
    write("untracked.txt", "untracked\n");
    check("untracked.txt", staged.clone(), &[]).await;
    check("untracked.txt", unstaged.clone(), &[("added", "untracked")]).await;

    for path in ["edited.txt", "deleted.txt"] {
        write(path, "base\n");
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "fixture"]);
    for path in ["edited.txt", "deleted.txt"] {
        write(path, "indexed\n");
    }
    git(&root, &["add", "."]);
    crate::status::status_without_index_refresh(&workspace)
        .await
        .unwrap();
    write("edited.txt", "working\n");
    fs::remove_file(root.join("deleted.txt")).unwrap();
    let both = [("removed", "base"), ("added", "working")];
    check("edited.txt", None, &both).await;
    let indexed = [("removed", "base"), ("added", "indexed")];
    for path in ["edited.txt", "deleted.txt"] {
        check(path, staged.clone(), &indexed).await;
    }
    check("edited.txt", unstaged.clone(), &edit).await;
    check("deleted.txt", unstaged.clone(), &[("removed", "indexed")]).await;
    git(&root, &["add", "-u"]);
    check("deleted.txt", staged.clone(), &[("removed", "base")]).await;
    check("deleted.txt", unstaged.clone(), &[]).await;

    git(&root, &["rm", "-q", "--cached", "new.txt"]);
    write("new.txt", "working\nmore\n");
    let rest = [("added", "working"), ("added", "more")];
    let since_the_commit = [("context", "working"), ("added", "more")];
    check("new.txt", staged, &[("removed", "working")]).await;
    check("new.txt", unstaged, &rest).await;
    check("new.txt", None, &since_the_commit).await;
}
