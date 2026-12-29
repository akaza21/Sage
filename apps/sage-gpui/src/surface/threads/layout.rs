#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Wide,
    Mid,
    Narrow,
    Compact,
}

pub(super) struct Columns {
    pub(super) gap: f32,
    pub(super) host: Option<f32>,
    pub(super) update: Option<f32>,
    pub(super) status: f32,
    pub(super) updated: f32,
    pub(super) actions: f32,
}

impl Layout {
    pub(super) fn of_width(page_width: f32) -> Self {
        if page_width >= 1120.0 {
            Self::Wide
        } else if page_width >= 820.0 {
            Self::Mid
        } else if page_width >= 620.0 {
            Self::Narrow
        } else {
            Self::Compact
        }
    }

    pub(super) const fn is_narrow(self) -> bool {
        matches!(self, Self::Narrow | Self::Compact)
    }

    pub(super) const fn shows_cached_badge(self) -> bool {
        matches!(self, Self::Wide)
    }

    pub(super) const fn inset(self) -> f32 {
        match self {
            Self::Wide => 55.0,
            Self::Mid => 28.0,
            Self::Narrow => 16.0,
            Self::Compact => 12.0,
        }
    }

    pub(super) const fn columns(self) -> Columns {
        match self {
            Self::Wide => Columns {
                gap: 15.0,
                host: Some(156.0),
                update: Some(345.0),
                status: 124.0,
                updated: 58.0,
                actions: 98.0,
            },
            Self::Mid => Columns {
                gap: 10.0,
                host: Some(136.0),
                update: Some(190.0),
                status: 104.0,
                updated: 56.0,
                actions: 92.0,
            },
            Self::Narrow => Columns {
                gap: 10.0,
                host: Some(116.0),
                update: None,
                status: 104.0,
                updated: 52.0,
                actions: 88.0,
            },
            Self::Compact => Columns {
                gap: 8.0,
                host: None,
                update: None,
                status: 96.0,
                updated: 48.0,
                actions: 84.0,
            },
        }
    }
}
