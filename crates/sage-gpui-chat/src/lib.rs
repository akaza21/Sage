//! Agent Mode chat workspace: thread sidebar, split chat panes, composer,
//! chat right pane, overview panel, chat markdown, permission/question requests,
//! and thread actions menu.

pub mod agent;
pub mod markdown;
pub mod overview;
pub mod overview_actions;
mod overview_git;
mod overview_git_section;
mod overview_goal;
mod overview_model;
pub mod overview_parts;
mod overview_pr_card;
mod overview_sections;
mod overview_tasks;
pub mod requests;
pub mod thread_menu;
