use tauri::{AppHandle, State};

use super::BrowserState;
#[cfg(windows)]
use sage_browser::Left;
#[cfg(not(windows))]
use sage_browser::UNAVAILABLE_REASON;
pub(crate) use sage_browser::{
    DeviceEmulation, DeviceFailure, DeviceHeld, DeviceRequest, TabDevice, admit_device as admit,
    device_unavailable_reason as unavailable_reason,
};
#[cfg(windows)]
pub(crate) use sage_browser::{apply_with, device_held_after as held_after};

#[cfg(windows)]
mod native;

impl<T> super::BrowserTabs<T> {
    pub(super) fn device_held(&self, label: &str) -> DeviceHeld {
        self.entries
            .get(label)
            .map_or_else(DeviceHeld::default, |tab| tab.device.held())
    }
}

#[cfg(any(windows, test))]
impl<T> super::BrowserTabs<T> {
    pub(super) fn request_device(&mut self, label: &str) -> Option<u64> {
        Some(self.entries.get_mut(label)?.device.begin_request())
    }

    pub(super) fn latest_device(&self, label: &str, request: u64) -> bool {
        self.entries
            .get(label)
            .is_some_and(|tab| tab.device.is_latest(request))
    }

    pub(super) fn settle_device(&mut self, label: &str, request: u64, held: DeviceHeld) -> bool {
        self.entries
            .get_mut(label)
            .is_some_and(|tab| tab.device.settle(request, held))
    }
}

#[tauri::command]
pub(crate) async fn browser_set_device(
    app: AppHandle,
    state: State<'_, BrowserState>,
    tab_id: String,
    device: Option<DeviceRequest>,
) -> Result<(), DeviceFailure> {
    let device = match device.as_ref().map(admit).transpose() {
        Ok(device) => device,
        Err(message) => {
            let held = state
                .tabs
                .lock()
                .map_or(DeviceHeld::Unconfirmed, |tabs| tabs.device_held(&tab_id));
            return Err(DeviceFailure::new(message.to_string(), held));
        }
    };
    #[cfg(windows)]
    {
        native::set(&app, &state, tab_id, device).await
    }
    #[cfg(not(windows))]
    {
        let _ = (app, tab_id, device);
        Err(DeviceFailure::new(
            UNAVAILABLE_REASON.unwrap_or_default(),
            DeviceHeld::default(),
        ))
    }
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
