mod app;
mod editor;

use gpui::Action;
use sage_domain::chat::WorkbenchWindowMode::{self, Agent, Editor, Surface};

use super::keybindings::WORKBENCH_KEY_CONTEXT;
use crate::browser::keys::BROWSER_TAB_KEY_CONTEXT as BROWSER;
use crate::editor::CODE_EDITOR_KEY_CONTEXT as CODE;
use crate::platform::{TargetPlatform, choose};

pub(crate) fn all_commands() -> impl Iterator<Item = &'static Command> {
    app::COMMANDS.iter().chain(editor::COMMANDS)
}

const EVERYWHERE: &[WorkbenchWindowMode] = &[Surface, Agent, Editor];
const NOT_IN_PALETTE: &[WorkbenchWindowMode] = &[];

const ANYWHERE: &str = WORKBENCH_KEY_CONTEXT;
const OUTSIDE_PAGE: &str = "Workbench && !BrowserPage";
const OUTSIDE_TERMINAL: &str = "Workbench && !BrowserPage && !Terminal";
const OUTSIDE_FIELDS: &str = "Workbench && !Input && !Terminal && !CodeEditor && !BrowserPage";
const OTHER_FIELDS: &str = "Workbench > (Input && !CodeEditor)";
const FILES: &str = "FileTree";

pub(crate) struct Command {
    pub(crate) label: &'static str,
    pub(crate) action: &'static (dyn Action + Sync),
    pub(super) levels: &'static [WorkbenchWindowMode],
    pub(super) keys: &'static [Keys],
}

pub(super) struct Keys {
    mac: &'static str,
    other: &'static str,
    pub(super) place: &'static str,
}

impl Keys {
    pub(super) fn on(&self, platform: TargetPlatform) -> Option<&'static str> {
        Some(choose(platform, self.mac, self.other)).filter(|keys| !keys.is_empty())
    }
}

const fn keys(mac: &'static str, other: &'static str, place: &'static str) -> Keys {
    Keys { mac, other, place }
}

const fn both(on_all: &'static str, place: &'static str) -> Keys {
    keys(on_all, on_all, place)
}

const fn mac(on_mac: &'static str, place: &'static str) -> Keys {
    keys(on_mac, "", place)
}

const fn other(on_others: &'static str, place: &'static str) -> Keys {
    keys("", on_others, place)
}

const fn command(
    label: &'static str,
    action: &'static (dyn Action + Sync),
    levels: &'static [WorkbenchWindowMode],
    keys: &'static [Keys],
) -> Command {
    Command {
        label,
        action,
        levels,
        keys,
    }
}
