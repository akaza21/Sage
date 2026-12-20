//! Multi-repo branch-vs-base diff scope contracts (`PR-10b`):
//! 1. Clean merge-base + lenient per-root gaps (detached, unborn, missing base, orphan, broken `.git`).
//! 2. 50 changed files on a feature branch complete via `MergeBase` in `< 500 ms`.

use std::{fs, path::Path, time::Instant};

use sage_git::{
    BranchDiffGap as Gap, BranchDiffResolution as Res, BranchDiffTarget, multi_repo_branch_diff,
    root_branch_diff,
};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

fn init_main(dir: &Path) {
    init_fixture_git_repo(dir);
    git(dir, &["checkout", "-q", "-b", "main"]);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn base() -> i32 { 1 }\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "base"]);
}

fn target(id: &str, dir: &Path, base: Option<&str>) -> BranchDiffTarget {
    BranchDiffTarget {
        root_id: id.into(),
        workspace: Workspace::open("p", id, dir).map_err(|e| e.to_string()),
        preferred_base: base.map(str::to_owned),
    }
}

#[test]
fn multi_repo_branch_diff_lenient_gaps_and_50_file_perf_contract() {
    let dir = TestTempDir::new("sage-branch-diff");
    let mk = |n| {
        let d = dir.path().join(n);
        fs::create_dir_all(&d).unwrap();
        d
    };
    let (feat, det, unb, orph, brk, perf) = (mk("f"), mk("d"), mk("u"), mk("o"), mk("b"), mk("p"));

    init_main(&feat);
    git(&feat, &["checkout", "-q", "-b", "feat/review"]);
    fs::write(feat.join("src/lib.rs"), "pub fn base() -> i32 { 2 }\n").unwrap();
    git(&feat, &["add", "src/lib.rs"]);
    git(&feat, &["commit", "-q", "-m", "edit"]);
    fs::write(feat.join("src/extra.rs"), "pub fn extra() {}\n").unwrap();

    init_main(&det);
    git(&det, &["checkout", "-q", "--detach", "HEAD"]);
    fs::write(det.join("src/lib.rs"), "pub fn base() -> i32 { 9 }\n").unwrap();

    init_fixture_git_repo(&unb);
    fs::write(unb.join("a.txt"), "a\n").unwrap();
    git(&unb, &["add", "a.txt"]);
    fs::write(unb.join("b.txt"), "b\n").unwrap();

    init_main(&orph);
    git(&orph, &["checkout", "-q", "--orphan", "lonely"]);
    git(&orph, &["rm", "-rf", "-q", "."]);
    fs::write(orph.join("o.txt"), "a\n").unwrap();
    git(&orph, &["add", "o.txt"]);
    git(&orph, &["commit", "-q", "-m", "orphan"]);
    fs::write(orph.join("o.txt"), "b\n").unwrap();

    fs::write(brk.join(".git"), "gitdir: /nonexistent/corrupt\n").unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let res = rt.block_on(multi_repo_branch_diff(vec![
        target("r-feat", &feat, None),
        target("r-detach", &det, None),
        target("r-missing", &feat, Some("no-base")),
        target("r-unborn", &unb, None),
        target("r-orphan", &orph, Some("main")),
        target("r-broken", &brk, None),
    ]));
    let r = &res.roots;
    assert_eq!(r.len(), 6);
    assert!(r[0].resolution == Res::MergeBase && r[0].gaps.is_empty() && r[0].changes.len() == 2);
    assert!(r[1].resolution == Res::MergeBase && r[1].gaps.contains(&Gap::DetachedHead));
    let miss = Gap::MissingBaseRef {
        requested: Some("no-base".into()),
    };
    assert!(r[2].resolution == Res::WorkingTreeFallback && r[2].gaps.contains(&miss));
    assert!(
        r[3].resolution == Res::EmptyTreeFallback
            && r[3].changes.len() == 2
            && r[3].gaps.contains(&Gap::UnbornBranch)
    );
    let no_anc = Gap::NoCommonAncestor {
        base_ref: "main".into(),
    };
    assert!(r[4].resolution == Res::WorkingTreeFallback && r[4].gaps.contains(&no_anc));
    assert!(
        r[5].resolution == Res::Unavailable
            && matches!(r[5].gaps.first(), Some(Gap::RepositoryUnavailable { .. }))
    );

    init_main(&perf);
    git(&perf, &["checkout", "-q", "-b", "feat/perf50"]);
    for i in 0..50 {
        fs::write(
            perf.join(format!("src/f_{i:02}.rs")),
            format!("pub const V_{i}: usize = {i};\n"),
        )
        .unwrap();
    }
    git(&perf, &["add", "."]);
    git(&perf, &["commit", "-q", "-m", "50 files"]);
    let ws = Workspace::open("p", "r-perf", &perf).unwrap();
    let _ = rt.block_on(root_branch_diff(&ws, Some("main")));
    let t0 = Instant::now();
    let out = rt.block_on(root_branch_diff(&ws, Some("main")));
    let ms = t0.elapsed().as_millis();
    assert!(out.resolution == Res::MergeBase && out.changes.len() == 50);
    assert!(ms < 500, "took {ms} ms (limit < 500 ms)");
}
