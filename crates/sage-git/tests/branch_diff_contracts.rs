//! Multi-repo branch-vs-base diff scope contracts (`PR-10b`):
//! 1. Clean merge-base, bare remote without `origin/HEAD` (`R3`), `HEAD`-named file (`R11`),
//!    and lenient per-root gaps (detached, unborn, missing base, orphan, broken `.git`).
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
fn multi_repo_branch_diff_lenient_gaps_remote_base_and_50_file_perf_contract() {
    let dir = TestTempDir::new("sage-branch-diff");
    let mk = |n| {
        let d = dir.path().join(n);
        fs::create_dir_all(&d).unwrap();
        d
    };
    let (feat, det, unb, orph, brk, bare, trk, perf) = (
        mk("f"),
        mk("d"),
        mk("u"),
        mk("o"),
        mk("b"),
        mk("bare.git"),
        mk("t"),
        mk("p"),
    );

    init_main(&feat);
    git(&feat, &["checkout", "-q", "-b", "feat/review"]);
    fs::write(feat.join("src/lib.rs"), "pub fn base() -> i32 { 2 }\n").unwrap();
    git(&feat, &["add", "src/lib.rs"]);
    git(&feat, &["commit", "-q", "-m", "edit"]);
    fs::write(feat.join("src/extra.rs"), "pub fn extra() {}\n").unwrap();
    fs::write(feat.join("HEAD"), "not a ref\n").unwrap();

    git(&bare, &["init", "--bare", "-q"]);
    init_main(&trk);
    let url = bare.to_str().unwrap();
    git(&trk, &["remote", "add", "origin", url]);
    git(&trk, &["push", "-q", "-u", "origin", "main"]);
    git(&trk, &["checkout", "-q", "-b", "feat/x"]);
    fs::write(trk.join("src/lib.rs"), "pub fn base() -> i32 { 42 }\n").unwrap();
    git(&trk, &["add", "src/lib.rs"]);
    git(&trk, &["commit", "-q", "-m", "pushed"]);
    git(&trk, &["push", "-q", "-u", "origin", "feat/x"]);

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
        target("r-tracked", &trk, None),
        target("r-detach", &det, None),
        target("r-missing", &feat, Some("no-base")),
        target("r-unborn", &unb, None),
        target("r-orphan", &orph, Some("main")),
        target("r-broken", &brk, None),
    ]));
    let (r, miss, no_anc) = (
        &res.roots,
        Gap::MissingBaseRef {
            requested: Some("no-base".into()),
        },
        Gap::NoCommonAncestor {
            base_ref: "main".into(),
        },
    );
    assert!(r.len() == 7 && r[0].resolution == Res::MergeBase && r[0].changes.len() == 3);
    assert!(r[0].gaps.is_empty() && r[1].base_ref.as_deref() == Some("origin/main"));
    assert!(r[1].resolution == Res::MergeBase && r[1].gaps.is_empty() && r[1].changes.len() == 1);
    assert!(r[2].resolution == Res::MergeBase && r[2].gaps.contains(&Gap::DetachedHead));
    assert!(r[3].resolution == Res::WorkingTreeFallback && r[3].gaps.contains(&miss));
    assert!(r[4].resolution == Res::EmptyTreeFallback && r[4].changes.len() == 2);
    assert!(r[4].gaps.contains(&Gap::UnbornBranch) && r[5].gaps.contains(&no_anc));
    assert!(r[5].resolution == Res::WorkingTreeFallback && r[6].resolution == Res::Unavailable);
    assert!(matches!(
        r[6].gaps.first(),
        Some(Gap::RepositoryUnavailable { .. })
    ));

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
    let best_ms = (0..2)
        .map(|_| {
            let t0 = Instant::now();
            let out = rt.block_on(root_branch_diff(&ws, Some("main")));
            assert!(out.resolution == Res::MergeBase && out.changes.len() == 50);
            t0.elapsed().as_millis()
        })
        .min()
        .unwrap();
    assert!(
        best_ms < 500,
        "50-file branch diff took {best_ms} ms (limit < 500 ms)"
    );
}
