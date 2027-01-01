macro_rules! commands {
    ($($id:literal, $label:literal, $action:expr, $levels:expr $(, $keys:expr)*;)*) => {
        pub(super) const COMMANDS: &[Command] = &[$(Command {
            id: $id,
            label: $label,
            action: &$action,
            levels: $levels,
            keys: &[$($keys),*],
        }),*];
    };
}

mod app;
mod editor;
mod editor_menu;

use std::any::Any;

use gpui::Action;
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use sage_domain::chat::WorkbenchWindowMode::{self, Agent, Editor, Surface};

use super::keybindings::WORKBENCH_KEY_CONTEXT;
use crate::actions::{CODE_EDITOR_KEY_CONTEXT as CODE, RunSideCommand};
use crate::browser::keys::BROWSER_TAB_KEY_CONTEXT as BROWSER;
use crate::platform::{TargetPlatform, choose};
use crate::state::SideCommand;

pub fn all_commands() -> impl Iterator<Item = &'static Command> {
    app::COMMANDS
        .iter()
        .chain(editor::COMMANDS)
        .chain(editor_menu::COMMANDS)
}

pub fn side_of(command: &Command) -> Option<SideCommand> {
    let action: &dyn Any = command.action;
    Some(action.downcast_ref::<RunSideCommand>()?.0)
}

pub fn side_commands() -> impl Iterator<Item = (SideCommand, &'static str)> {
    all_commands().filter_map(|command| Some((side_of(command)?, command.label)))
}

const EVERYWHERE: &[WorkbenchWindowMode] = &[Surface, Agent, Editor];
const NOT_IN_PALETTE: &[WorkbenchWindowMode] = &[];

const ANYWHERE: &str = WORKBENCH_KEY_CONTEXT;
const OUTSIDE_PAGE: &str = "Workbench && !BrowserPage";
const EDITOR_LEVEL: &str = "Workbench && EditorLevel && !BrowserPage";
const OUTSIDE_EDITOR_LEVEL: &str = "Workbench && !EditorLevel";
const OUTSIDE_TERMINAL: &str = "Workbench && !BrowserPage && !Terminal";
const OUTSIDE_CODE: &str = "Workbench && !BrowserPage && !Terminal && !CodeEditor";
const OUTSIDE_FIELDS: &str = "Workbench && !Input && !Terminal && !CodeEditor && !BrowserPage";
const OTHER_FIELDS: &str = "Workbench > (Input && !CodeEditor)";
const FILES: &str = "FileTree";

pub struct Command {
    pub(super) id: &'static str,
    pub label: &'static str,
    pub action: &'static (dyn Action + Sync),
    pub levels: &'static [WorkbenchWindowMode],
    keys: &'static [Keys],
}

struct Keys {
    mac: &'static str,
    other: &'static str,
    place: &'static str,
}

impl Keys {
    fn on(&self, platform: TargetPlatform) -> Option<&'static str> {
        Some(choose(platform, self.mac, self.other)).filter(|keys| !keys.is_empty())
    }

    fn part(&self) -> Option<&'static str> {
        match self.place {
            BROWSER | FILES => Some(self.place),
            place if place.starts_with(ANYWHERE) => None,
            _ => Some(CODE),
        }
    }
}

const TEXT_ACTIONS: [&(dyn Action + Sync); 6] = [&Copy, &Cut, &Paste, &Redo, &SelectAll, &Undo];

pub fn is_text_action(action: &dyn Action) -> bool {
    TEXT_ACTIONS.iter().any(|text| text.partial_eq(action))
}

impl Command {
    pub(super) fn default_keys(
        &self,
        platform: TargetPlatform,
    ) -> impl Iterator<Item = (&'static str, &'static str)> {
        let keys = self.keys.iter();
        keys.filter_map(move |keys| Some((keys.on(platform)?, keys.place)))
    }

    pub(super) fn places(&self, platform: TargetPlatform) -> Vec<&'static str> {
        let places = self.default_keys(platform).map(|(_, place)| place);
        let mut places: Vec<_> = places.collect();
        places.sort_unstable();
        places.dedup();
        if places.is_empty() {
            places.push(ANYWHERE);
        }
        places
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        let anywhere = self.keys.is_empty() || other.keys.is_empty();
        let mut parts = self.keys.iter().map(Keys::part);
        anywhere
            || parts.any(|part| {
                let mut others = other.keys.iter().map(Keys::part);
                others.any(|other| part.is_none() || other.is_none() || part == other)
            })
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
