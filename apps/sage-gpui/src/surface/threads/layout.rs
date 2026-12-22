#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Wide,
    Mid,
    Narrow,
}

pub(super) struct Columns {
    pub(super) gap: f32,
    pub(super) subagents: Option<f32>,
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
        } else {
            Self::Narrow
        }
    }

    pub(super) const fn inset(self) -> f32 {
        match self {
            Self::Wide => 55.0,
            Self::Mid => 28.0,
            Self::Narrow => 16.0,
        }
    }

    pub(super) const fn columns(self) -> Columns {
        match self {
            Self::Wide => Columns {
                gap: 15.0,
                subagents: Some(161.0),
                update: Some(377.0),
                status: 124.0,
                updated: 58.0,
                actions: 66.0,
            },
            Self::Mid => Columns {
                gap: 10.0,
                subagents: Some(144.0),
                update: Some(190.0),
                status: 104.0,
                updated: 56.0,
                actions: 66.0,
            },
            Self::Narrow => Columns {
                gap: 10.0,
                subagents: None,
                update: None,
                status: 104.0,
                updated: 56.0,
                actions: 66.0,
            },
        }
    }
}
