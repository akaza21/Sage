use std::fs::{self, File};
use std::path::Path;

use sage_test_support::TestTempDir;
use sage_voice::{
    COHERE_NANO, PARAKEET_V3, VoiceError, VoiceModel, VoicePaths, check_shared_folder,
    delete_model, delete_unused_engine,
};

fn stand_ins(folder: &Path, model: &VoiceModel) {
    fs::create_dir_all(folder).unwrap();
    for file in model.files {
        let stand_in = File::create(folder.join(file.filename)).unwrap();
        stand_in.set_len(file.expected_bytes.min(1 << 20)).unwrap();
    }
}

#[test]
fn a_folder_that_does_not_fit_is_refused_with_its_reason() {
    let folder = TestTempDir::new("sage-shared-folder");
    let refused = || check_shared_folder(&folder, &folder.join("voice")).unwrap_err();
    assert!(matches!(refused(), VoiceError::FolderHasNoModel));

    fs::write(folder.join("model.GGUF"), "gguf").unwrap();
    assert!(matches!(refused(), VoiceError::FolderHoldsGguf));

    let place = folder.join(PARAKEET_V3.id);
    stand_ins(&place, &PARAKEET_V3);
    let name = PARAKEET_V3.name;
    assert!(matches!(refused(), VoiceError::FolderHasOtherVersion(model) if model == name));

    fs::remove_file(place.join("vocab.txt")).unwrap();
    let reason = refused().to_string();
    assert!(reason.contains("vocab.txt"), "{reason}");
}

#[test]
fn delete_removes_the_own_copy_and_never_touches_the_shared_folder() {
    let dir = TestTempDir::new("sage-shared-delete");
    let shared = dir.join("shared");
    for folder in [shared.clone(), shared.join(COHERE_NANO.id)] {
        stand_ins(&folder, &COHERE_NANO);
    }
    let paths = VoicePaths::new(dir.join("voice"), Some(shared.clone()));
    stand_ins(&paths.model_dir(&COHERE_NANO), &COHERE_NANO);
    fs::create_dir_all(paths.runtime_dir()).unwrap();

    let own = check_shared_folder(&dir.join("voice/models"), paths.root()).unwrap_err();
    assert!(matches!(own, VoiceError::FolderIsSages));
    delete_model(&paths, &COHERE_NANO).unwrap();

    assert!(!paths.model_dir(&COHERE_NANO).exists());
    assert!(paths.runtime_dir().exists(), "the shared model needs it");
    for file in COHERE_NANO.files {
        assert!(shared.join(file.filename).is_file());
        assert!(shared.join(COHERE_NANO.id).join(file.filename).is_file());
    }
    let without_folder = VoicePaths::new(dir.join("voice"), None);
    delete_unused_engine(&without_folder).unwrap();
    assert!(!paths.runtime_dir().exists());
}

#[test]
fn a_kept_part_is_not_offered_for_download_again() {
    let dir = TestTempDir::new("sage-voice-kept-part");
    let paths = VoicePaths::new(dir.join("voice"), None);
    let ort = sage_voice::current_ort_runtime_spec().expect("voice runs on this platform");
    let whole = paths.remaining_download_bytes(ort, &COHERE_NANO);
    assert_eq!(whole, paths.missing_download_bytes(ort, &COHERE_NANO));

    fs::create_dir_all(paths.temp_dir()).unwrap();
    let file = &COHERE_NANO.files[0];
    let part = format!("{}.{}.part", file.filename, &file.sha256[..12]);
    fs::write(paths.temp_dir().join(part), [0; 1000]).unwrap();
    let left = paths.remaining_download_bytes(ort, &COHERE_NANO);
    assert_eq!(left, whole - 1000);
    assert!(paths.has_own_files(&COHERE_NANO), "it can be deleted");

    let engine = format!("{}.deflate.part", ort.library_filename);
    fs::write(paths.temp_dir().join(&engine), [0; 1000]).unwrap();
    delete_model(&paths, &PARAKEET_V3).unwrap();
    let left = paths.remaining_download_bytes(ort, &COHERE_NANO);
    assert_eq!(left, whole - 1000, "the other model keeps its part");
    delete_model(&paths, &COHERE_NANO).unwrap();
    assert!(!paths.has_own_files(&COHERE_NANO));

    fs::create_dir_all(paths.temp_dir()).unwrap();
    fs::write(paths.temp_dir().join(engine), [0; 1000]).unwrap();
    assert!(paths.has_own_files(&COHERE_NANO), "the engine alone");
    delete_model(&paths, &COHERE_NANO).unwrap();
    assert!(!paths.has_own_files(&COHERE_NANO));
}
