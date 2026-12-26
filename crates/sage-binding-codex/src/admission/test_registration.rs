use super::*;

impl CodexBindingRegistration {
    #[cfg(any(test, feature = "test-support"))]
    pub fn unavailable_for_test() -> Self {
        startup_codex_binding_registration()
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn admitted_for_test() -> Self {
        Self::starting(Ok(std::sync::Arc::new(
            authenticate_tests::admitted_binding_fixture(),
        )))
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn induce_drift_for_test(&self) {
        let binding = self.admitted().expect("registration already unavailable");
        std::fs::write(&binding.entrypoint().path, b"@echo off\r\nrem drifted\r\n").unwrap();
    }
}
