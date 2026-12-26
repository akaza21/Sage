use std::sync::{Arc, Mutex};

use sage_acp_protocol::usage::UsageCell;
use sage_core::sync::lock;
use sage_domain::harness::OfferedAuthMethod;

use super::AdmittedStandardAcpBinding;

const NOTICE_CHARS: usize = 480;

type Recorded = (Option<String>, Vec<OfferedAuthMethod>);

#[derive(Debug, Default)]
pub struct SignIn(Mutex<Recorded>);

impl SignIn {
    pub fn record(&self, notice: &str, methods: Vec<OfferedAuthMethod>) {
        *lock(&self.0) = (Some(notice.chars().take(NOTICE_CHARS).collect()), methods);
    }

    pub fn recorded(&self) -> Recorded {
        lock(&self.0).clone()
    }

    pub fn clear(&self) {
        *lock(&self.0) = Recorded::default();
    }
}

pub trait StandardAcpBindingSource: Send + Sync {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>>;

    fn sign_in(&self) -> Option<&SignIn> {
        None
    }

    fn record_sign_in(&self, notice: &str, methods: Vec<OfferedAuthMethod>) {
        if let Some(sign_in) = self.sign_in() {
            sign_in.record(notice, methods);
        }
    }

    fn session_ready(&self) {
        if let Some(sign_in) = self.sign_in() {
            sign_in.clear();
        }
    }

    fn usage_cell(&self) -> Option<Arc<UsageCell>> {
        None
    }
}
