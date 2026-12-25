use std::{fs, path::Path, time::Instant};

use sage_test_support::{
    factories::{percentile_95, read_runtime_budget_ms},
    temp_dir::TestTempDir,
};
use sage_workspace::{
    Workspace,
    path_index::{
        self, IndexInputs,
        query::{Outcome, QuickOpenQuery},
    },
    search::{SearchControl, WorkspaceSearchOptions, search_workspaces},
};

const FILES_WITH_NEEDLE: usize = 30;

fn workspace_fixture() -> TestTempDir {
    let root = TestTempDir::new("sage-search-budget");
    for package in 0..10 {
        let dir = root.join(format!("src/pkg_{package:02}"));
        fs::create_dir_all(&dir).unwrap();
        for module in 0..20 {
            let mut body = "export const value = 1;\n".repeat(30);
            if module < FILES_WITH_NEEDLE / 10 {
                body.push_str("export const marker = 'sageBudgetSearchNeedle';\n");
            }
            fs::write(dir.join(format!("module_{module:02}.ts")), body).unwrap();
        }
    }
    let target = root.join("src/pkg_07/quick_open_budget_target.ts");
    fs::write(target, "export const quickOpenTarget = true;\n").unwrap();
    root
}

fn assert_p95_within(budget_key: &str, mut run: impl FnMut()) {
    let budget = read_runtime_budget_ms(env!("CARGO_MANIFEST_DIR"), budget_key);
    run();
    let samples: Vec<f64> = (0..20)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    let p95 = percentile_95(&samples);
    assert!(
        p95 <= budget,
        "{budget_key}: p95 {p95:.2} ms is over {budget:.2} ms, samples {samples:?}"
    );
}

fn open(root: &Path) -> Workspace {
    Workspace::open("project-budget", "root-budget", root).unwrap()
}

#[test]
fn quick_open_first_result_p95_stays_within_budget() {
    let root = workspace_fixture();
    let inputs = IndexInputs {
        project_id: "project-budget".into(),
        roots: vec![("root-budget".into(), open(&root).root().to_path_buf())],
        use_ignore_files: true,
        files_exclude: Vec::new(),
        global_excludes: None,
    };
    path_index::focus_project(&inputs.project_id);
    let ticket = path_index::ticket();
    let mut generation = 0;
    assert_p95_within("quickOpenFirstResultP95Ms", || {
        generation += 1;
        let query = QuickOpenQuery {
            text: "quick_open_budget",
            limit: 50,
            generation: Some(generation),
            session: 1,
            recent: &[],
            browse: false,
        };
        let Outcome::Ready { results, files, .. } = path_index::query::run(&inputs, &query, ticket)
        else {
            panic!("the only quick-open query was superseded");
        };
        assert_eq!(files, 201);
        assert_eq!(
            results[0].relative_path,
            "src/pkg_07/quick_open_budget_target.ts"
        );
    });
    let every_file = QuickOpenQuery {
        text: "",
        limit: 5_000,
        generation: None,
        session: 2,
        recent: &[],
        browse: true,
    };
    let listing = path_index::query::run(&inputs, &every_file, ticket);
    assert!(
        matches!(listing, Outcome::Ready { results, .. } if results.len() == 201),
        "a newer query must not empty the file list of the tree or of @ mentions"
    );
    path_index::forget_project(&inputs.project_id);
}

#[test]
fn search_first_batch_p95_stays_within_budget() {
    let root = workspace_fixture();
    assert_p95_within("searchFirstBatchP95Ms", || {
        let (hits, truncated) = search_workspaces(
            &[open(&root)],
            "sageBudgetSearchNeedle",
            &WorkspaceSearchOptions::default(),
            &SearchControl::default(),
        )
        .unwrap();
        assert_eq!(hits.len(), FILES_WITH_NEEDLE);
        assert!(!truncated);
    });
}
