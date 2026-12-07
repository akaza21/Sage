use std::path::{Path, PathBuf};

use sage_browser::downloads::{
    DownloadRegistry, NavigationProvenance,
    folder::{Plan, admit_folder, folder_of_choice, plan},
};

use crate::commands::settings::browser_download_folder::{remember_first_choice, remember_folder};
use sage_workbench_store::settings_store::SettingsStore;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "sage-download-folder-{name}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(admit_folder(&path).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn silent_path(plan: &Plan) -> Option<PathBuf> {
    match plan {
        Plan::Silent(reserved) => Some(reserved.path.clone()),
        Plan::Ask { .. } => None,
    }
}

fn free(_: &Path) -> bool {
    false
}

async fn download(
    store: &SettingsStore,
    registry: &mut DownloadRegistry,
    suggested: &str,
    dialog_choice: Option<&Path>,
) -> (Plan, Option<PathBuf>) {
    let id = registry
        .begin("browser-one", "https://example.com/file", suggested)
        .unwrap();
    let stored = store.browser_download_folder_record().unwrap().path;
    let claimed = registry.claimed();
    let plan = plan(stored.as_deref(), suggested, None, |path| {
        claimed.contains(path)
    });
    let destination = match &plan {
        Plan::Silent(reserved) => Some(reserved.path.clone()),
        Plan::Ask { file_name, .. } => dialog_choice.map(|folder| folder.join(file_name)),
    };
    if let Some(path) = &destination {
        assert!(registry.record_destination(id, path.clone()));
        assert!(registry.destination_chosen(id));
        if matches!(plan, Plan::Ask { remember: true, .. }) {
            let folder = folder_of_choice(path).unwrap();
            remember_folder(store, &folder).await.unwrap();
        }
    }
    (plan, destination)
}

fn user_registry() -> DownloadRegistry {
    let mut registry = DownloadRegistry::default();
    registry.set_provenance("browser-one", NavigationProvenance::User);
    registry
}

#[tokio::test]
async fn first_download_asks_then_later_downloads_save_silently_to_that_folder() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let chosen = Scratch::new("first-ask");

    let (first, destination) = download(&store, &mut registry, "report.pdf", Some(&chosen.0)).await;
    assert_eq!(
        first,
        Plan::Ask {
            file_name: "report.pdf".into(),
            remember: true,
            directory: None,
        }
    );
    assert_eq!(destination, Some(chosen.0.join("report.pdf")));
    assert_eq!(
        store.browser_download_folder_record().unwrap().path,
        Some(chosen.0.clone())
    );

    let (second, _) = download(&store, &mut registry, "photo.png", None).await;
    assert_eq!(silent_path(&second), Some(chosen.0.join("photo.png")));
}

#[tokio::test]
async fn a_first_dangerous_download_remembers_the_explicit_choice() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let chosen = Scratch::new("first-dangerous");
    let (first, _) = download(&store, &mut registry, "setup.exe", Some(&chosen.0)).await;
    assert!(matches!(first, Plan::Ask { remember: true, .. }));
    assert_eq!(
        store.browser_download_folder_record().unwrap().path,
        Some(chosen.0.clone())
    );
    let (second, _) = download(&store, &mut registry, "report.pdf", None).await;
    assert_eq!(silent_path(&second), Some(chosen.0.join("report.pdf")));
}

#[tokio::test]
async fn a_canceled_first_save_dialog_saves_no_folder() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let (plan, destination) = download(&store, &mut registry, "report.pdf", None).await;
    assert!(matches!(plan, Plan::Ask { remember: true, .. }));
    assert_eq!(destination, None);
    assert_eq!(store.browser_download_folder_record().unwrap().path, None);
}

#[tokio::test]
async fn a_silent_save_never_overwrites_an_existing_file_or_an_in_flight_download() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let folder = Scratch::new("suffix");
    remember_folder(&store, &folder.0).await.unwrap();
    std::fs::write(folder.0.join("data.csv"), b"keep me").unwrap();

    let (first, _) = download(&store, &mut registry, "data.csv", None).await;
    assert_eq!(silent_path(&first), Some(folder.0.join("data (1).csv")));
    let (second, _) = download(&store, &mut registry, "data.csv", None).await;
    assert_eq!(silent_path(&second), Some(folder.0.join("data (2).csv")));
    assert_eq!(
        std::fs::read(folder.0.join("data.csv")).unwrap(),
        b"keep me"
    );
}

#[tokio::test]
async fn a_missing_saved_folder_asks_again_and_remembers_the_new_choice() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let old = Scratch::new("missing-old");
    remember_folder(&store, &old.0).await.unwrap();
    std::fs::remove_dir_all(&old.0).unwrap();
    let new = Scratch::new("missing-new");

    let (plan, _) = download(&store, &mut registry, "notes.txt", Some(&new.0)).await;
    assert!(matches!(
        plan,
        Plan::Ask {
            remember: true,
            directory: None,
            ..
        }
    ));
    assert_eq!(
        store.browser_download_folder_record().unwrap().path,
        Some(new.0.clone())
    );
}

#[tokio::test]
async fn dangerous_types_always_ask_and_keep_the_saved_folder() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let saved = Scratch::new("dangerous-saved");
    let elsewhere = Scratch::new("dangerous-elsewhere");
    remember_folder(&store, &saved.0).await.unwrap();
    for name in [
        "setup.exe",
        "Installer.MSI",
        "run.bat",
        "script.ps1",
        "screen.scr",
        "shortcut.lnk",
        "invoice.pdf.exe",
        "trailing.exe. . ",
    ] {
        let (plan, _) = download(&store, &mut registry, name, Some(&elsewhere.0)).await;
        let Plan::Ask {
            remember,
            directory,
            ..
        } = plan
        else {
            panic!("{name} saved without asking");
        };
        assert!(!remember, "{name}");
        assert_eq!(directory.as_deref(), Some(saved.0.as_path()), "{name}");
    }
    assert_eq!(
        store.browser_download_folder_record().unwrap().path,
        Some(saved.0.clone())
    );
    assert_eq!(
        silent_path(&plan(Some(&saved.0), "stream.exe:zone", None, free)),
        Some(saved.0.join("stream.exe_zone"))
    );
}

#[tokio::test]
async fn dangerous_downloads_keep_an_unavailable_remembered_folder() {
    let store = SettingsStore::in_memory().unwrap();
    let saved = Scratch::new("dangerous-unavailable");
    store.set_browser_download_folder(&saved.0).unwrap();
    std::fs::remove_dir_all(&saved.0).unwrap();
    let chosen = Scratch::new("dangerous-choice");

    for (name, mime) in [
        ("setup.exe", None),
        ("report.txt", Some("application/x-msdownload")),
    ] {
        let record = store.browser_download_folder_record().unwrap();
        let Plan::Ask {
            file_name,
            remember,
            directory,
        } = plan(record.path.as_deref(), name, mime, free)
        else {
            panic!("{name} saved without asking");
        };
        assert_eq!(directory, None);
        if remember {
            assert!(
                remember_first_choice(&store, record.revision, &chosen.0.join(file_name),).await
            );
        }
        assert_eq!(
            store.browser_download_folder_record().unwrap().path,
            Some(saved.0.clone()),
            "{name} changed the remembered folder",
        );
    }
}

#[tokio::test]
async fn downloads_differing_only_in_case_never_share_a_destination() {
    let store = SettingsStore::in_memory().unwrap();
    let mut registry = user_registry();
    let folder = Scratch::new("case");
    remember_folder(&store, &folder.0).await.unwrap();
    let (first, _) = download(&store, &mut registry, "Report.pdf", None).await;
    assert_eq!(silent_path(&first), Some(folder.0.join("Report.pdf")));
    let (second, _) = download(&store, &mut registry, "report.pdf", None).await;
    assert_eq!(silent_path(&second), Some(folder.0.join("report (1).pdf")));
}
