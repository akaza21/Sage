use serde_json::json;

use super::{DeviceEmulation, DeviceHeld, DeviceRequest, admit};
use crate::browser::BrowserTabs;
use sage_browser::device::RESPONSIVE;

fn admitted(preset: &str, width: u32, height: u32, scale_percent: u16) -> DeviceEmulation {
    admit(&DeviceRequest {
        preset: preset.into(),
        width,
        height,
        scale_percent,
    })
    .expect("admitted device")
}

#[test]
fn the_tab_holds_its_emulation_without_changing_the_page_revision() {
    let mut tabs = BrowserTabs::<usize>::new();
    tabs.insert("browser-1".into(), 1, false);
    let before = tabs.snapshot("browser-1").unwrap().revision;
    let device = admitted(RESPONSIVE, 400, 800, 100);
    let request = tabs.request_device("browser-1").unwrap();
    assert!(tabs.settle_device("browser-1", request, DeviceHeld::Known(Some(device))));
    let snapshot = tabs.snapshot("browser-1").unwrap();
    assert_eq!(snapshot.device, DeviceHeld::Known(Some(device)));
    assert_eq!(snapshot.revision, before);
    assert_eq!(
        serde_json::to_value(device).unwrap(),
        json!({"preset": "responsive", "width": 400, "height": 800, "scalePercent": 100})
    );
    let request = tabs.request_device("browser-1").unwrap();
    assert!(tabs.settle_device("browser-1", request, DeviceHeld::Known(None)));
    assert_eq!(
        tabs.snapshot("browser-1").unwrap().device,
        DeviceHeld::Known(None)
    );
    let request = tabs.request_device("browser-1").unwrap();
    assert!(tabs.settle_device("browser-1", request, DeviceHeld::Unconfirmed));
    let held = tabs.snapshot("browser-1").unwrap().device;
    assert_eq!(held, DeviceHeld::Unconfirmed);
    assert_eq!((held.confirmed(), held.is_unconfirmed()), (None, true));
    assert_eq!(tabs.device_held("browser-1"), DeviceHeld::Unconfirmed);
    assert_eq!(tabs.request_device("browser-2"), None);
}

#[test]
fn only_the_latest_overlapping_update_is_recorded() {
    let mut tabs = BrowserTabs::<usize>::new();
    tabs.insert("browser-1".into(), 1, false);
    let older = tabs.request_device("browser-1").unwrap();
    let newer = tabs.request_device("browser-1").unwrap();
    assert!(!tabs.latest_device("browser-1", older));
    assert!(tabs.latest_device("browser-1", newer));
    let device = admitted("iphone-se", 375, 667, 100);
    assert!(!tabs.settle_device("browser-1", older, DeviceHeld::Known(Some(device))));
    assert_eq!(
        tabs.snapshot("browser-1").unwrap().device,
        DeviceHeld::Known(None)
    );
    assert!(tabs.settle_device("browser-1", newer, DeviceHeld::Known(Some(device))));
    assert_eq!(
        tabs.snapshot("browser-1").unwrap().device,
        DeviceHeld::Known(Some(device))
    );
}
