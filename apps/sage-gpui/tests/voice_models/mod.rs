use std::path::Path;

use sage_test_support::TestTempDir;

/// Sage checks the size of the voice models, so the stand-ins have the full size. They are
/// removed first and on their own: an open file elsewhere in the profile must not keep them.
pub(crate) struct ProfileWithVoiceModels(TestTempDir);

impl ProfileWithVoiceModels {
    pub(crate) fn new() -> Self {
        let profile = Self(TestTempDir::new("sage-voice-models"));
        let voice = sage_voice::VoicePaths::new(profile.path().join("voice"));
        let ort = sage_voice::current_ort_runtime_spec().expect("voice runs on this platform");
        let models = sage_voice::PARAKEET_V3_FILES
            .iter()
            .map(|spec| (voice.model_file(spec.filename), spec.expected_bytes));
        for (path, bytes) in models.chain([(voice.ort_library_path(ort), ort.expected_bytes)]) {
            std::fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
            let file = std::fs::File::create(path).expect("create file");
            file.set_len(bytes).expect("size file");
        }
        profile
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for ProfileWithVoiceModels {
    fn drop(&mut self) {
        let voice = self.path().join("voice");
        let removed = std::fs::remove_dir_all(&voice);
        if !std::thread::panicking() {
            removed.expect("remove the voice models");
        }
    }
}
