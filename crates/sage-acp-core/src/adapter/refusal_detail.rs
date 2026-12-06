use sage_acp_protocol::contract::SafeText;
use sage_domain::harness::OfferedAuthMethod;

const REFUSAL_DETAIL_CHARS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalDetail {
    message: Option<SafeText<REFUSAL_DETAIL_CHARS>>,
    remediation: Option<&'static str>,
    offered_auth_methods: Vec<OfferedAuthMethod>,
}

impl RefusalDetail {
    pub fn new(message: Option<&str>, remediation: Option<&'static str>) -> Option<Self> {
        Self::with_auth_methods(message, remediation, Vec::new())
    }

    pub fn with_auth_methods(
        message: Option<&str>,
        remediation: Option<&'static str>,
        offered_auth_methods: Vec<OfferedAuthMethod>,
    ) -> Option<Self> {
        let message = message.and_then(|value| SafeText::new("refusalMessage", value).ok());
        let remediation = remediation.filter(|value| !value.trim().is_empty());
        (message.is_some() || remediation.is_some() || !offered_auth_methods.is_empty()).then_some(
            Self {
                message,
                remediation,
                offered_auth_methods,
            },
        )
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().map(SafeText::as_str)
    }

    pub fn remediation(&self) -> Option<&'static str> {
        self.remediation
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn offered_auth_methods(&self) -> &[OfferedAuthMethod] {
        &self.offered_auth_methods
    }
}
