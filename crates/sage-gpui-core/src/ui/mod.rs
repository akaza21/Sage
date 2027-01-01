//! Shared Sage UI kit (`PR-05`): Linear-style controls promoted from Settings, accessible
//! icon buttons whose tooltip and AccessKit name come from one label (`W57-P2-8`), status marks,
//! menus, dialogs, headings, springs, and the single toast / copy-and-toast helper every surface
//! uses.

mod cached_view;
mod calm_banner;
mod can_disable;
mod computer_status;
mod context_menu;
mod controls;
mod dialog;
mod icon_button;
mod key_caps;
mod keyboard_stop;
mod menu;
mod menu_scroll;
mod motion;
mod project_mark;
mod section_heading;
mod status;
mod toast;

pub use cached_view::cached_unless_screen_reader;
pub use calm_banner::{
    BannerActionStyle, banner_button, calm_card, render_calm_banner_strip, render_calm_error_card,
};
pub use can_disable::{CanDisable, ReadAsDisabled};
pub use computer_status::{
    ComputerStatus, REMOTE_COMPUTER_ICON, SavedComputer, host_chip, host_icon_for, saved_computers,
    system_name,
};
pub use context_menu::{ContextMenu, ContextMenuItem};
pub use controls::{
    SegmentSize, action_button, change_counts, check_mark, confirm_buttons, divider, first_click,
    fold_icon, inline_pill, outlined_button, section_header, segment_pill, segmented_bar,
    status_badge, switch_control, switch_track, text_button, tinted_icon, words,
};
pub use controls::{line_width, marked_button};
pub use dialog::{ButtonTone, Dialog, DialogButton, dialog_over_window, modal_card, over_window};
pub use icon_button::icon_square;
pub use icon_button::{
    Labeled, ghost_icon_button, icon_button, marked_icon_button, panel_icon_button, quiet_button,
};
pub use key_caps::key_caps;
pub use keyboard_stop::{KeyboardStop, Named, follow_keyboard, keyboard_ring, on_reached};
pub use menu::with_menu_keys;
pub use menu::{
    MenuRow, asks_for_menu, context_menu_separator, context_menu_surface, menu_caption,
    menu_separator, menu_width, picks,
};
pub use menu_scroll::MenuScroll;
pub use motion::{GROW_HEIGHT, GROW_WIDTH, SETTLE, SHRINK_WIDTH, apply_reduced_motion};
pub use project_mark::{project_letter_and_color, project_mark};
pub use section_heading::section_heading;
pub use status::{
    NoticeTone, Status, status_label, status_mark, subagent_status_label, subagent_status_text,
    unread_dot,
};
pub use toast::{copy_and_toast, toast};
