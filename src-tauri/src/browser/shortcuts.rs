use serde::Serialize;
#[cfg(windows)]
use std::{sync::mpsc, time::Duration};
#[cfg(windows)]
use tauri::{AppHandle, Emitter, Manager, Webview};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum BrowserShortcut {
    FocusAddress,
    Reload,
    Back,
    Forward,
    Find,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    NewTab,
    CloseTab,
    History,
    Stop,
    Annotate,
    LeaveAnnotate,
}

#[derive(Clone, Copy)]
pub(super) struct KeyChord {
    pub(super) key: u32,
    pub(super) ctrl: bool,
    pub(super) alt: bool,
    pub(super) shift: bool,
    pub(super) loading: bool,
    pub(super) annotating: bool,
}

pub(super) fn shortcut_for(chord: KeyChord) -> Option<BrowserShortcut> {
    if chord.ctrl && chord.shift && !chord.alt {
        return match chord.key {
            0xBB => Some(BrowserShortcut::ZoomIn),
            0x41 => Some(BrowserShortcut::Annotate),
            _ => None,
        };
    }
    if chord.ctrl && !chord.alt && !chord.shift {
        return match chord.key {
            0x4C => Some(BrowserShortcut::FocusAddress),
            0x52 => Some(BrowserShortcut::Reload),
            0x46 => Some(BrowserShortcut::Find),
            0x54 => Some(BrowserShortcut::NewTab),
            0x57 => Some(BrowserShortcut::CloseTab),
            0x48 => Some(BrowserShortcut::History),
            0x30 => Some(BrowserShortcut::ZoomReset),
            0xBB | 0x6B => Some(BrowserShortcut::ZoomIn),
            0xBD | 0x6D => Some(BrowserShortcut::ZoomOut),
            _ => None,
        };
    }
    if chord.alt && !chord.ctrl && !chord.shift {
        return match chord.key {
            0x25 => Some(BrowserShortcut::Back),
            0x27 => Some(BrowserShortcut::Forward),
            _ => None,
        };
    }
    if !chord.ctrl && !chord.alt && !chord.shift {
        return match chord.key {
            0x74 => Some(BrowserShortcut::Reload),
            // Escape leaves Annotate first; a loading page then stops on
            // the next Escape. (A navigation start already ends Annotate,
            // so both hold only briefly.)
            0x1B if chord.annotating => Some(BrowserShortcut::LeaveAnnotate),
            0x1B if chord.loading => Some(BrowserShortcut::Stop),
            _ => None,
        };
    }
    None
}

#[cfg(windows)]
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShortcutIntent {
    tab_id: String,
    action: BrowserShortcut,
}

#[cfg(windows)]
pub(super) async fn register_native(app: AppHandle, webview: Webview) -> Result<(), String> {
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use webview2_com_sys::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};

    let label = webview.label().to_owned();
    let (zoom_app, zoom_label) = (app.clone(), label.clone());
    let (sender, receiver) = mpsc::sync_channel(1);
    webview
        .with_webview(move |platform| {
            let result = {
                let controller = platform.controller();
                let callback = AcceleratorKeyPressedEventHandler::create(Box::new(
                    move |_controller, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                        let mut key = 0;
                        // SAFETY: `args` is a live COM event-args object on the UI STA thread.
                        unsafe {
                            args.KeyEventKind(&mut kind)?;
                            args.VirtualKey(&mut key)?;
                        }
                        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                            && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                        {
                            return Ok(());
                        }
                        let pressed = |virtual_key: u16| {
                            // SAFETY: `GetKeyState` queries Win32 key state on the UI message thread with no memory preconditions.
                            unsafe { GetKeyState(i32::from(virtual_key)) < 0 }
                        };
                        let state = app.state::<super::BrowserState>();
                        let loading = state
                            .tabs
                            .lock()
                            .ok()
                            .and_then(|tabs| tabs.snapshot(&label))
                            .is_some_and(|snapshot| snapshot.loading);
                        let chord = KeyChord {
                            key,
                            ctrl: pressed(VK_CONTROL.0),
                            alt: pressed(VK_MENU.0),
                            shift: pressed(VK_SHIFT.0),
                            loading,
                            annotating: state.annotate.is_annotating(&label),
                        };
                        if let Some(action) = shortcut_for(chord) {
                            // SAFETY: `args` is live on the UI STA thread during `AcceleratorKeyPressed`.
                            unsafe {
                                args.SetHandled(true)?;
                            }
                            if action == BrowserShortcut::LeaveAnnotate {
                                super::annotate::selection::escape(&app, &label);
                                return Ok(());
                            }
                            if action == BrowserShortcut::Annotate {
                                super::annotate::selection::trigger(&app, &label);
                                return Ok(());
                            }
                            let _ = app.emit_to(
                                "main",
                                "browser:shortcut",
                                ShortcutIntent {
                                    tab_id: label.clone(),
                                    action,
                                },
                            );
                        }
                        Ok(())
                    },
                ));
                let mut token = 0;
                // SAFETY: `controller` is a live COM interface on the UI STA thread and `&mut token` receives the event token.
                unsafe { controller.add_AcceleratorKeyPressed(&callback, &mut token) }
                    .map_err(|error| error.to_string())
                    .and_then(|()| watch_zoom(&controller, zoom_app, zoom_label))
            };
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Ctrl+wheel changes the zoom in WebView2 itself, so this one event covers
/// every page zoom.
#[cfg(windows)]
fn watch_zoom(
    controller: &webview2_com_sys::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
    app: AppHandle,
    label: String,
) -> Result<(), String> {
    use webview2_com::ZoomFactorChangedEventHandler;

    let callback = ZoomFactorChangedEventHandler::create(Box::new(move |_controller, _args| {
        if app
            .state::<super::BrowserState>()
            .annotate
            .is_annotating(&label)
        {
            super::annotate::zoom::zoomed(&app, &label);
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: `controller` is a live COM interface on the UI STA thread and `&mut token` receives the event token.
    unsafe { controller.add_ZoomFactorChanged(&callback, &mut token) }
        .map_err(|error| error.to_string())
}

#[cfg(not(windows))]
pub(super) async fn register_native(
    _app: tauri::AppHandle,
    _webview: tauri::Webview,
) -> Result<(), String> {
    Err("native browser shortcuts are unavailable on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(key: u32) -> KeyChord {
        KeyChord {
            key,
            ctrl: false,
            alt: false,
            shift: false,
            loading: false,
            annotating: false,
        }
    }

    #[test]
    fn browser_accelerators_map_only_the_admitted_chords() {
        let mut ctrl = chord(b'L' as u32);
        ctrl.ctrl = true;
        assert_eq!(shortcut_for(ctrl), Some(BrowserShortcut::FocusAddress));
        for (key, expected) in [
            (b'R', BrowserShortcut::Reload),
            (b'F', BrowserShortcut::Find),
            (b'T', BrowserShortcut::NewTab),
            (b'W', BrowserShortcut::CloseTab),
            (b'H', BrowserShortcut::History),
            (b'0', BrowserShortcut::ZoomReset),
            (0xBB, BrowserShortcut::ZoomIn),
            (0xBD, BrowserShortcut::ZoomOut),
        ] {
            assert_eq!(
                shortcut_for(KeyChord {
                    key: key as u32,
                    ..ctrl
                }),
                Some(expected)
            );
        }
        assert_eq!(shortcut_for(chord(0x74)), Some(BrowserShortcut::Reload));
        assert_eq!(
            shortcut_for(KeyChord {
                key: 0xBB,
                shift: true,
                ..ctrl
            }),
            Some(BrowserShortcut::ZoomIn)
        );
        let alt = KeyChord {
            alt: true,
            ..chord(0x25)
        };
        assert_eq!(shortcut_for(alt), Some(BrowserShortcut::Back));
        assert_eq!(
            shortcut_for(KeyChord { key: 0x27, ..alt }),
            Some(BrowserShortcut::Forward)
        );
        assert_eq!(
            shortcut_for(KeyChord {
                loading: true,
                ..chord(0x1B)
            }),
            Some(BrowserShortcut::Stop)
        );
    }

    #[test]
    fn zoom_in_accepts_ctrl_equals_shift_equals_and_numpad_plus() {
        for (key, shift) in [(0xBB, false), (0xBB, true), (0x6B, false)] {
            let zoom = KeyChord {
                ctrl: true,
                shift,
                ..chord(key)
            };
            assert_eq!(shortcut_for(zoom), Some(BrowserShortcut::ZoomIn));
            assert_eq!(shortcut_for(KeyChord { alt: true, ..zoom }), None);
            assert_eq!(
                shortcut_for(KeyChord {
                    ctrl: false,
                    ..zoom
                }),
                None
            );
        }
    }

    #[test]
    fn escape_leaves_annotate_before_it_stops_a_load() {
        let annotating = KeyChord {
            annotating: true,
            ..chord(0x1B)
        };
        assert_eq!(
            shortcut_for(annotating),
            Some(BrowserShortcut::LeaveAnnotate)
        );
        assert_eq!(
            shortcut_for(KeyChord {
                loading: true,
                ..annotating
            }),
            Some(BrowserShortcut::LeaveAnnotate)
        );
        for modified in [
            KeyChord {
                ctrl: true,
                ..annotating
            },
            KeyChord {
                alt: true,
                ..annotating
            },
            KeyChord {
                shift: true,
                ..annotating
            },
        ] {
            assert_eq!(shortcut_for(modified), None);
        }
        assert_eq!(
            shortcut_for(KeyChord {
                key: b'A' as u32,
                ..annotating
            }),
            None
        );
        assert_eq!(
            shortcut_for(KeyChord {
                key: 0x74,
                ..annotating
            }),
            Some(BrowserShortcut::Reload)
        );
    }

    #[test]
    fn ctrl_shift_a_triggers_annotate_without_capturing_select_all_or_typing() {
        let annotate = KeyChord {
            ctrl: true,
            shift: true,
            ..chord(0x41)
        };
        assert_eq!(shortcut_for(annotate), Some(BrowserShortcut::Annotate));
        assert_eq!(
            shortcut_for(KeyChord {
                annotating: true,
                ..annotate
            }),
            Some(BrowserShortcut::Annotate)
        );
        assert_eq!(
            shortcut_for(KeyChord {
                ctrl: true,
                ..chord(0x41)
            }),
            None,
            "Ctrl+A must pass through as Select All"
        );
        assert_eq!(
            shortcut_for(KeyChord {
                alt: true,
                ..annotate
            }),
            None
        );
        assert_eq!(
            shortcut_for(KeyChord {
                ctrl: false,
                shift: true,
                ..chord(0x41)
            }),
            None
        );
    }

    #[test]
    fn normal_page_typing_and_unrequested_modifier_combinations_pass_through() {
        assert_eq!(shortcut_for(chord(b'L' as u32)), None);
        assert_eq!(shortcut_for(chord(0x1B)), None);
        assert_eq!(
            shortcut_for(KeyChord {
                ctrl: true,
                alt: true,
                ..chord(b'L' as u32)
            }),
            None
        );
        assert_eq!(
            shortcut_for(KeyChord {
                ctrl: true,
                shift: true,
                ..chord(b'T' as u32)
            }),
            None
        );
    }
}
