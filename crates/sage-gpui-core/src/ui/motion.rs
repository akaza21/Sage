use gpui::{App, SpringConfig};
use gpui_base::{ReduceMotionPreference, set_reduce_motion_preference};

pub const GROW_HEIGHT: SpringConfig = SpringConfig::new(320.0, 26.5, 1.0);
pub const GROW_WIDTH: SpringConfig = SpringConfig::new(520.0, 37.0, 1.0);
pub const SHRINK_WIDTH: SpringConfig = SpringConfig::new(200.0, 28.3, 1.0);
pub const SETTLE: SpringConfig = SpringConfig::new(420.0, 41.0, 1.0);

pub fn apply_reduced_motion(reduced: bool, cx: &mut App) {
    if reduced {
        set_reduce_motion_preference(ReduceMotionPreference::Reduce, cx);
    } else {
        cx.set_reduce_motion(false);
        set_reduce_motion_preference(ReduceMotionPreference::System, cx);
    }
}
