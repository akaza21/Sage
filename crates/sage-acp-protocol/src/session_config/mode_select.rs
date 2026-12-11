//! Selecting a session mode by id. ACP lets an agent restate its modes as a
//! select option of category `mode`. Claude Code's adapter keeps that option
//! current on every path, and setting it also reports `current_mode_update`,
//! so when the option exists it is both the truth to compare with and the
//! control to set; otherwise the plain session modes are used.

use super::{ConfigId, ConfigKind, ConfigMutation, ConfigOption, ConfigValue, SessionConfig};

#[derive(Debug, PartialEq, Eq)]
pub enum ModeSelection {
    Current,
    /// Apply this mutation; `previous` is the mode it leaves.
    Change {
        previous: Option<String>,
        mutation: ConfigMutation,
    },
    NotOffered,
}

impl SessionConfig {
    fn mode_option(&self) -> Option<&ConfigOption> {
        self.config_options.as_slice().iter().find(|option| {
            option
                .category
                .as_ref()
                .is_some_and(|category| category.as_str() == "mode")
                && matches!(option.kind, ConfigKind::Select { .. })
        })
    }

    /// The session's current mode, preferring the `mode` option.
    pub fn current_mode(&self) -> Option<&str> {
        match self.mode_option().map(|option| &option.kind) {
            Some(ConfigKind::Select { current_value, .. }) => Some(current_value.as_str()),
            _ => self
                .modes
                .as_ref()
                .map(|modes| modes.current_mode_id.as_str()),
        }
    }

    pub(super) fn set_mode_option(&mut self, mode: &ConfigId) {
        let Some(option) = self.mode_option() else {
            return;
        };
        if self
            .validate_value(option.id.as_str(), &select(mode))
            .is_err()
        {
            return;
        }
        let id = option.id.clone();
        for option in self.config_options.as_mut_slice() {
            if option.id == id
                && let ConfigKind::Select { current_value, .. } = &mut option.kind
            {
                *current_value = mode.clone();
            }
        }
    }

    pub fn follow_mode_option(&mut self) {
        let Some(ConfigKind::Select { current_value, .. }) =
            self.mode_option().map(|option| option.kind.clone())
        else {
            return;
        };
        if self.validate_mode(current_value.as_str()).is_ok()
            && let Some(modes) = &mut self.modes
        {
            modes.current_mode_id = current_value;
        }
    }

    pub fn in_mode(&self, mode: &str) -> bool {
        let option = self.mode_option().map(|option| match &option.kind {
            ConfigKind::Select { current_value, .. } => current_value.as_str() == mode,
            _ => false,
        });
        let modes = self
            .modes
            .as_ref()
            .map(|modes| modes.current_mode_id.as_str() == mode);
        (option.is_some() || modes.is_some()) && option.unwrap_or(true) && modes.unwrap_or(true)
    }

    /// What it takes to put the session in `mode`. The session is in it only
    /// when its sources agree; otherwise the mode is set again.
    pub fn select_mode(&self, mode: &str) -> ModeSelection {
        let current = self.current_mode();
        if self.in_mode(mode) {
            return ModeSelection::Current;
        }
        let Ok(id) = ConfigId::new("modeId", mode) else {
            return ModeSelection::NotOffered;
        };
        let mutation = match self.mode_option() {
            Some(option) => ConfigMutation::Option {
                config_id: option.id.clone(),
                value: ConfigValue::Select { value: id },
            },
            None => ConfigMutation::Mode(id),
        };
        let offered = match &mutation {
            ConfigMutation::Option { config_id, value } => {
                self.validate_value(config_id.as_str(), value)
            }
            ConfigMutation::Mode(id) => self.validate_mode(id.as_str()),
        };
        if offered.is_err() {
            return ModeSelection::NotOffered;
        }
        ModeSelection::Change {
            previous: current.map(str::to_owned),
            mutation,
        }
    }

    pub fn changes_mode(&self, mutation: &ConfigMutation) -> bool {
        match mutation {
            ConfigMutation::Mode(_) => true,
            ConfigMutation::Option { config_id, .. } => {
                self.mode_option()
                    .is_some_and(|option| option.id == *config_id)
                    || Self::may_change_mode(mutation)
            }
        }
    }

    /// The same question without a reported config: any mode change, and an
    /// option named `mode`, are treated as changing the mode.
    pub fn may_change_mode(mutation: &ConfigMutation) -> bool {
        match mutation {
            ConfigMutation::Mode(_) => true,
            ConfigMutation::Option { config_id, .. } => {
                config_id.as_str().eq_ignore_ascii_case("mode")
            }
        }
    }
}

fn select(mode: &ConfigId) -> ConfigValue {
    ConfigValue::Select {
        value: mode.clone(),
    }
}
