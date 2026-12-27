//! The keys a person chose for a command, and which keys they can choose.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{
    App, Global, KeyBinding, KeyBindingContextPredicate, KeyContext, KeybindingKeystroke, Keystroke,
};
use sage_core::error::AppResult;
use sage_workbench_store::SettingsStore;

use super::command_list::{Command, all_commands, is_text_action};
use crate::platform::{TargetPlatform, label};
use crate::terminal::vt_keys::{is_copy_shortcut, is_paste_shortcut};

type ByCommand = BTreeMap<String, String>;

#[derive(Default)]
pub(crate) struct ChosenKeys(ByCommand);

impl Global for ChosenKeys {}

const NEEDS_MODIFIER: &str = label(
    "Add ⌘, ⌃ or ⌥, or use a function key.",
    "Add Ctrl or Alt, or use a function key.",
);
const TYPES_TEXT: &str = "These keys type a character.";
const USED_BY_SYSTEM: &str = label("macOS uses these keys.", "The system uses these keys.");
const USED_BY_TERMINAL: &str = "The terminal copies and pastes with these keys.";
const USED_BY_TEXT_FIELDS: &str = "Text fields use these keys.";

impl Command {
    pub(crate) fn can_change_keys(&self) -> bool {
        !is_text_action(self.action)
    }

    pub(crate) fn has_chosen_keys(&self, cx: &App) -> bool {
        self.chosen_keys(cx).is_some()
    }

    fn chosen_keys<'a>(&self, cx: &'a App) -> Option<&'a str> {
        let chosen = cx.try_global::<ChosenKeys>()?.0.get(self.id)?;
        let usable =
            |keys| parse(keys, cx).is_some_and(|keys| self.why_not_possible(&keys, cx).is_none());
        chosen.split_whitespace().all(usable).then_some(chosen)
    }

    fn keys_and_places(&self, platform: TargetPlatform, cx: &App) -> Vec<(String, &'static str)> {
        let defaults: Vec<_> = self.default_keys(platform).collect();
        let Some(chosen) = self.chosen_keys(cx) else {
            return defaults
                .into_iter()
                .map(|(keys, place)| (keys.to_owned(), place))
                .collect();
        };
        let places_of = |keys: &str| {
            let is_same = |default| parse(default, cx) == parse(keys, cx);
            let own = defaults.iter().filter(|(default, _)| is_same(default));
            let own: Vec<_> = own.map(|(_, place)| *place).collect();
            if own.is_empty() {
                self.places(platform)
            } else {
                own
            }
        };
        let keys = chosen.split_whitespace();
        keys.flat_map(|keys| {
            places_of(keys)
                .into_iter()
                .map(|place| (keys.to_owned(), place))
        })
        .collect()
    }

    fn uses(&self, keys: &KeybindingKeystroke, cx: &App) -> bool {
        let own = self.keys_and_places(TargetPlatform::CURRENT, cx);
        own.iter()
            .any(|(own, _)| parse(own, cx).as_ref() == Some(keys))
    }

    fn gives_up(&self, default: &str, chosen: &[&Self], cx: &App) -> bool {
        parse(default, cx).is_some_and(|keys| {
            chosen.iter().any(|other| {
                other.overlaps(self) && other.uses(&keys, cx) && !other.uses_by_default(&keys, cx)
            })
        })
    }

    fn uses_by_default(&self, keys: &KeybindingKeystroke, cx: &App) -> bool {
        self.default_keys(TargetPlatform::CURRENT)
            .any(|(own, _)| parse(own, cx).as_ref() == Some(keys))
    }

    pub(crate) fn why_not_possible(
        &self,
        keys: &KeybindingKeystroke,
        cx: &App,
    ) -> Option<&'static str> {
        let typed = keys.inner();
        let held = typed.modifiers;
        let number = typed.key.strip_prefix('f');
        let is_function_key = number.is_some_and(|number| number.parse::<u8>().is_ok());
        if self.uses_by_default(keys, cx) {
            None
        } else if typed.key_char.is_some() {
            Some(TYPES_TEXT)
        } else if !(is_function_key || held.control || held.alt || held.platform) {
            Some(NEEDS_MODIFIER)
        } else if is_used_by_system(typed) {
            Some(USED_BY_SYSTEM)
        } else if is_copy_shortcut(typed) || is_paste_shortcut(typed) {
            Some(USED_BY_TERMINAL)
        } else {
            is_used_by_text_fields(typed, cx).then_some(USED_BY_TEXT_FIELDS)
        }
    }

    pub(crate) fn others_with(&self, keys: &KeybindingKeystroke, cx: &App) -> Vec<&'static Self> {
        let is_shared_default = self.uses_by_default(keys, cx);
        let mut others: Vec<_> = all_commands()
            .filter(|other| other.id != self.id && other.overlaps(self) && other.uses(keys, cx))
            .filter(|other| !(is_shared_default && other.uses_by_default(keys, cx)))
            .collect();
        others.dedup_by_key(|other| other.id);
        others
    }
}

pub(crate) fn pressed_keys(pressed: &Keystroke, cx: &App) -> KeybindingKeystroke {
    let held = pressed.modifiers;
    let typed = pressed.key_char.clone();
    let types_other_text = held.alt && !held.platform;
    let key_char = typed.filter(|it| types_other_text && !it.eq_ignore_ascii_case(&pressed.key));
    mapped(
        Keystroke {
            key_char,
            ..pressed.clone()
        },
        cx,
    )
}

fn parse(keys: &str, cx: &App) -> Option<KeybindingKeystroke> {
    let keys = Keystroke::parse_with_os(keys, cx.platform_info().os).ok()?;
    Some(mapped(keys, cx))
}

fn mapped(keys: Keystroke, cx: &App) -> KeybindingKeystroke {
    KeybindingKeystroke::new_with_mapper(keys, false, cx.keyboard_mapper().as_ref())
}

fn is_used_by_system(typed: &Keystroke) -> bool {
    let held = typed.modifiers;
    let key = typed.key.as_str();
    if cfg!(target_os = "macos") {
        return held.platform && matches!(key, "tab" | "space" | "h" | "m" | "`");
    }
    held.platform
        || (held.alt && matches!(key, "f4" | "tab" | "space" | "escape"))
        || (held.control && key == "escape")
}

fn is_used_by_text_fields(typed: &Keystroke, cx: &App) -> bool {
    let Ok(field) = KeyContext::parse("Input") else {
        return false;
    };
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    keymap.bindings().any(|binding| {
        binding.match_keystrokes(std::slice::from_ref(typed)) == Some(false)
            && binding
                .predicate()
                .is_some_and(|place| place.eval(std::slice::from_ref(&field)))
    })
}

pub fn command_bindings_for(platform: TargetPlatform, cx: &App) -> Vec<KeyBinding> {
    let chosen: Vec<_> = all_commands()
        .filter(|command| command.has_chosen_keys(cx))
        .collect();
    let commands = all_commands().flat_map(|command| {
        let keys = command.keys_and_places(platform, cx).into_iter();
        keys.filter(|(keys, _)| command.has_chosen_keys(cx) || !command.gives_up(keys, &chosen, cx))
            .map(|(keys, place)| (command.action, keys, place))
    });
    commands
        .filter_map(|(action, keys, place)| {
            let place = Rc::new(KeyBindingContextPredicate::parse(place).ok()?);
            KeyBinding::load(&keys, action.boxed_clone(), Some(place), false, None, cx).ok()
        })
        .collect()
}

pub fn load_shortcuts(store: &SettingsStore, cx: &mut App) {
    crate::runtime::BackendRuntime::register_settings_quit_flush(flush_pending_shortcuts);
    match store.keyboard_shortcuts() {
        Ok(chosen) => {
            *sage_core::sync::lock(&LAST_SAVED_SHORTCUTS) = Some(chosen.clone());
            cx.set_global(ChosenKeys(chosen));
        }
        Err(error) => tracing::warn!("the saved shortcuts can't be read: {error}"),
    }
}

pub(crate) fn choose_keys(
    command: &Command,
    keys: Option<&KeybindingKeystroke>,
    store: &SettingsStore,
    cx: &mut App,
) -> AppResult<()> {
    let mut chosen = all_chosen(store, cx)?;
    let others = keys.map(|keys| (keys, command.others_with(keys, cx)));
    for (keys, other) in others
        .into_iter()
        .flat_map(|(keys, others)| others.into_iter().map(move |other| (keys, other)))
    {
        let mut kept = other.keys_and_places(TargetPlatform::CURRENT, cx);
        kept.retain(|(own, _)| parse(own, cx).as_ref() != Some(keys));
        kept.dedup_by(|a, b| a.0 == b.0);
        let kept: Vec<_> = kept.into_iter().map(|(own, _)| own).collect();
        chosen.insert(other.id.to_owned(), kept.join(" "));
    }
    let os = cx.platform_info().os;
    let keys = keys.map_or_else(String::new, |keys| keys.unparse(os));
    chosen.insert(command.id.to_owned(), keys);
    save(chosen, store, cx)
}

pub(crate) fn reset_keys(
    command: &Command,
    store: &SettingsStore,
    cx: &mut App,
) -> AppResult<Option<&'static Command>> {
    let mut defaults = command.default_keys(TargetPlatform::CURRENT);
    let taken = defaults.find_map(|(keys, _)| {
        let others = command.others_with(&parse(keys, cx)?, cx);
        others.first().copied()
    });
    if taken.is_none() {
        let mut chosen = all_chosen(store, cx)?;
        chosen.remove(command.id);
        save(chosen, store, cx)?;
    }
    Ok(taken)
}

fn all_chosen(store: &SettingsStore, cx: &App) -> AppResult<ByCommand> {
    cx.try_global::<ChosenKeys>()
        .map_or_else(|| store.keyboard_shortcuts(), |chosen| Ok(chosen.0.clone()))
}

fn save(chosen: ByCommand, store: &SettingsStore, cx: &mut App) -> AppResult<()> {
    crate::runtime::BackendRuntime::register_settings_quit_flush(flush_pending_shortcuts);
    let save_gen = SHORTCUT_SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
    cx.set_global(ChosenKeys(chosen.clone()));
    bind_commands_again(cx);
    persist_shortcuts_async(save_gen, chosen, store, cx);
    Ok(())
}

static PENDING_SHORTCUTS: std::sync::Mutex<Option<(u64, ByCommand)>> = std::sync::Mutex::new(None);
static LAST_SAVED_SHORTCUTS: std::sync::Mutex<Option<ByCommand>> = std::sync::Mutex::new(None);
static SHORTCUT_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SHORTCUT_SAVE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHORTCUT_WRITER_BUSY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn flush_pending_shortcuts(store: &SettingsStore) {
    let _writer = sage_core::sync::lock(&SHORTCUT_WRITE_LOCK);
    while let Some((_, next)) = sage_core::sync::lock(&PENDING_SHORTCUTS).take() {
        match store.set_keyboard_shortcuts(&next) {
            Ok(()) => *sage_core::sync::lock(&LAST_SAVED_SHORTCUTS) = Some(next),
            Err(err) => tracing::warn!(%err, "failed to flush pending shortcuts on exit"),
        }
    }
}

fn persist_shortcuts_async(save_gen: u64, chosen: ByCommand, store: &SettingsStore, cx: &mut App) {
    *sage_core::sync::lock(&PENDING_SHORTCUTS) = Some((save_gen, chosen));
    if SHORTCUT_WRITER_BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let store = store.clone();
    cx.spawn(async move |cx| {
        let failed = cx
            .background_executor()
            .spawn(async move {
                let mut failure = None;
                loop {
                    let _writer = sage_core::sync::lock(&SHORTCUT_WRITE_LOCK);
                    let next = sage_core::sync::lock(&PENDING_SHORTCUTS).take();
                    let Some((write_gen, next)) = next else {
                        SHORTCUT_WRITER_BUSY.store(false, std::sync::atomic::Ordering::Release);
                        drop(_writer);
                        if sage_core::sync::lock(&PENDING_SHORTCUTS).is_some()
                            && !SHORTCUT_WRITER_BUSY.swap(true, std::sync::atomic::Ordering::AcqRel)
                        {
                            continue;
                        }
                        break;
                    };
                    match store.set_keyboard_shortcuts(&next) {
                        Ok(()) => {
                            *sage_core::sync::lock(&LAST_SAVED_SHORTCUTS) = Some(next);
                            failure = None;
                        }
                        Err(err) => {
                            tracing::warn!(%err, "the shortcut was not saved");
                            let fallback = store
                                .keyboard_shortcuts()
                                .ok()
                                .or_else(|| sage_core::sync::lock(&LAST_SAVED_SHORTCUTS).clone());
                            failure = Some((
                                write_gen,
                                format!("The shortcut was not saved: {err}"),
                                fallback,
                            ));
                        }
                    }
                }
                failure
            })
            .await;
        if let Some((failed_gen, message, fallback)) = failed {
            crate::runtime::BackendRuntime::emit_active_toast(message, true);
            if SHORTCUT_SAVE_GEN.load(std::sync::atomic::Ordering::Acquire) == failed_gen {
                cx.update(|cx| {
                    if SHORTCUT_SAVE_GEN.load(std::sync::atomic::Ordering::Acquire) == failed_gen {
                        cx.set_global(ChosenKeys(fallback.unwrap_or_default()));
                        bind_commands_again(cx);
                    }
                });
            }
        }
    })
    .detach();
}

pub(super) fn bind_commands_again(cx: &mut App) {
    let is_of_command = |binding: &KeyBinding| {
        let mut commands = all_commands().filter(|command| command.can_change_keys());
        commands.any(|command| command.action.partial_eq(binding.action()))
    };
    let keymap = cx.key_bindings();
    let others: Vec<_> = keymap
        .borrow()
        .bindings()
        .filter(|binding| !is_of_command(binding))
        .cloned()
        .collect();
    cx.clear_key_bindings();
    cx.bind_keys(others);
    let commands = command_bindings_for(TargetPlatform::CURRENT, cx);
    cx.bind_keys(commands);
}
