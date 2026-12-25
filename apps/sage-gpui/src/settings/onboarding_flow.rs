//! Pure 3-step Paseo-inspired onboarding flow state machine shared by `shell/onboarding.rs`
//! and black-box contract tests.

/// Ordered steps in Sage's 3-step guided Welcome & Initial Setup wizard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OnboardingStep {
    #[default]
    Welcome,
    Harnesses,
    Launch,
}

impl OnboardingStep {
    pub const ALL: [Self; 3] = [Self::Welcome, Self::Harnesses, Self::Launch];

    pub const fn index(self) -> usize {
        match self {
            Self::Welcome => 0,
            Self::Harnesses => 1,
            Self::Launch => 2,
        }
    }

    pub const fn number(self) -> usize {
        self.index() + 1
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Harnesses => "Harnesses",
            Self::Launch => "Launch",
        }
    }

    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Welcome => Some(Self::Harnesses),
            Self::Harnesses => Some(Self::Launch),
            Self::Launch => None,
        }
    }

    pub const fn prev(self) -> Option<Self> {
        match self {
            Self::Welcome => None,
            Self::Harnesses => Some(Self::Welcome),
            Self::Launch => Some(Self::Harnesses),
        }
    }
}
