//! Shared Sage UI kit (`PR-05`): Linear-style controls promoted from Settings, accessible
//! icon buttons whose tooltip and AccessKit name come from one label (`W57-P2-8`), and the
//! single toast / copy-and-toast helper every surface uses.

mod controls;
mod icon_button;
mod toast;

pub use controls::{
    SegmentSize, action_button, divider, inline_pill, section_header, segment_pill, segmented_bar,
    status_badge, switch_control,
};
pub use icon_button::{Labeled, ghost_icon_button, icon_button};
pub use toast::{copy_and_toast, toast};
