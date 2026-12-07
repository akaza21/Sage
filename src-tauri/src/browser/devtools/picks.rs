use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

use serde_json::{Value, json};
use tauri::{AppHandle, Webview};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
    DevToolsProtocolEventReceivedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2Controller, ICoreWebView2DevToolsProtocolEventReceiver,
    },
};
use windows_core::{PCWSTR, PWSTR};

use sage_browser::BrowserFailure;

use super::oopif_native::{
    self, call_session_async, enable_session_inspect_async, event_session_id,
    parse_attached_target, parse_detached_session,
};
use sage_browser::devtools::cdp_port::{
    inspect::{
        HIDE_OUTLINE, box_bounds, box_model_params, hovered_node, quads_bounds,
        shifted_outline_params,
    },
    oopif::{content_origin, oopif_chain},
    select::inspected_node,
};

const PICK: &str = "Overlay.inspectNodeRequested";
const HOVER: &str = "Overlay.nodeHighlightRequested";
const ATTACHED: &str = "Target.attachedToTarget";
const DETACHED: &str = "Target.detachedFromTarget";

type Registration = (ICoreWebView2DevToolsProtocolEventReceiver, i64);

thread_local! {
    static PICKS: RefCell<HashMap<String, Vec<Registration>>> = RefCell::new(HashMap::new());
}

pub(crate) fn watch_picks(
    webview: &Webview,
    on_pick: impl Fn(u64, Option<String>) + Send + 'static,
) -> Result<(), BrowserFailure> {
    let label = webview.label().to_owned();
    on_main(webview, move |core, controller| {
        oopif_native::clear_active(&label);
        let pick = listen(core, PICK, move |_, payload, session_id| {
            if let Some(node) = inspected_node(payload) {
                on_pick(node, session_id);
            }
        })?;
        let controller = controller.clone();
        let hover_seq = Rc::new(Cell::new(0u64));
        let hover_label = label.clone();
        let hover = listen(core, HOVER, move |core, payload, session_id| {
            let seq = hover_seq.get().wrapping_add(1);
            hover_seq.set(seq);
            outline(
                core,
                &hover_label,
                payload,
                session_id,
                page_zoom(&controller),
                seq,
                &hover_seq,
            );
        })
        .inspect_err(|_| unregister(pick.clone()))?;
        let attach_label = label.clone();
        let attached = listen(core, ATTACHED, move |core, payload, parent_session| {
            let Some(core) = core else {
                return;
            };
            let Some(session) = parse_attached_target(payload, parent_session) else {
                return;
            };
            if oopif_native::record_active(&attach_label, session.clone()) {
                enable_session_inspect_async(core, session.session_id);
            }
        })
        .inspect_err(|_| {
            unregister(pick.clone());
            unregister(hover.clone());
        })?;
        let detach_label = label.clone();
        let detached = listen(core, DETACHED, move |_, payload, _| {
            if let Some(session_id) = parse_detached_session(payload) {
                oopif_native::remove_active(&detach_label, &session_id);
            }
        })
        .inspect_err(|_| {
            unregister(pick.clone());
            unregister(hover.clone());
            unregister(attached.clone());
        })?;
        let previous = PICKS.with(|picks| {
            picks
                .borrow_mut()
                .insert(label, vec![pick, hover, attached, detached])
        });
        previous.into_iter().flatten().for_each(unregister);
        Ok(())
    })
}

/// Needs only the app, so a tab whose webview is already gone still lets go
/// of its listeners.
pub(crate) fn unwatch_picks(app: &AppHandle, label: &str) -> Result<(), BrowserFailure> {
    let label = label.to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        oopif_native::clear_active(&label);
        let removed = PICKS.with(|picks| picks.borrow_mut().remove(&label));
        removed.into_iter().flatten().for_each(unregister);
        let _ = sender.send(());
    })
    .map_err(|_| BrowserFailure::Unavailable)?;
    receiver
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| BrowserFailure::Unavailable)
}

fn listen(
    core: &ICoreWebView2,
    event: &str,
    on_event: impl Fn(Option<&ICoreWebView2>, &str, Option<String>) + 'static,
) -> Result<Registration, BrowserFailure> {
    let name = wide(event);
    // SAFETY: `core` is a live WebView2 COM interface on the UI STA thread and `name` is NUL-terminated UTF-16.
    let source = unsafe { core.GetDevToolsProtocolEventReceiver(PCWSTR(name.as_ptr())) }
        .map_err(|_| BrowserFailure::Unavailable)?;
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |core, args| {
        if let Some(args) = args {
            let mut raw = PWSTR::null();
            // SAFETY: `args` is a live COM event-args interface during the callback; `CoTaskMemPWSTR` frees `raw`.
            unsafe { args.ParameterObjectAsJson(&mut raw)? };
            let session_id = event_session_id(&args);
            on_event(
                core.as_ref(),
                &CoTaskMemPWSTR::from(raw).to_string(),
                session_id,
            );
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: `source` is a live COM event receiver on the UI STA thread and `&mut token` receives the registration token.
    unsafe { source.add_DevToolsProtocolEventReceived(&handler, &mut token) }
        .map_err(|_| BrowserFailure::Unavailable)?;
    Ok((source, token))
}

/// Leaving or pausing inspect mode removes the outline one round trip after
/// hovering ends, so this outline always lands first. A monotonic sequence
/// drops stale `DOM.getBoxModel` completions so fast pointer movement from a
/// toolbar into the document body never reverts the outline to the toolbar.
fn outline(
    core: Option<&ICoreWebView2>,
    label: &str,
    payload: &str,
    session_id: Option<String>,
    zoom: f64,
    seq: u64,
    latest: &Rc<Cell<u64>>,
) {
    let Some(core) = core else {
        return;
    };
    let Some(node) = hovered_node(payload) else {
        hide_outline(core);
        return;
    };
    let chain = match session_id.as_deref() {
        Some(sid) => oopif_chain(&oopif_native::snapshot_active(label), sid),
        None => Vec::new(),
    };
    let params = box_model_params(node);
    let drawer = core.clone();
    let quads_params = params.clone();
    let latest_box = latest.clone();
    let sid_box = session_id.clone();
    let measured =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |outcome, model| {
            if latest_box.get() != seq {
                return Ok(());
            }
            if let Some(bounds) = outcome.ok().and_then(|()| box_bounds(&model)) {
                draw_with_chain(drawer, bounds, chain, (0.0, 0.0), zoom, seq, latest_box);
                return Ok(());
            }
            let quad_drawer = drawer.clone();
            let latest_quads = latest_box.clone();
            let measured_quads = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |quad_outcome, quads| {
                    if latest_quads.get() != seq {
                        return Ok(());
                    }
                    match quad_outcome.ok().and_then(|()| quads_bounds(&quads)) {
                        Some(bounds) => draw_with_chain(
                            quad_drawer,
                            bounds,
                            chain,
                            (0.0, 0.0),
                            zoom,
                            seq,
                            latest_quads,
                        ),
                        None => hide_outline(&quad_drawer),
                    }
                    Ok(())
                },
            ));
            call_session_async(
                &drawer,
                sid_box.as_deref(),
                "DOM.getContentQuads",
                &quads_params,
                &measured_quads,
            );
            Ok(())
        }));
    call_session_async(
        core,
        session_id.as_deref(),
        "DOM.getBoxModel",
        &params,
        &measured,
    );
}

fn draw_with_chain(
    core: ICoreWebView2,
    bounds: (f64, f64, f64, f64),
    mut chain: Vec<(Option<String>, String)>,
    offset: (f64, f64),
    zoom: f64,
    seq: u64,
    latest: Rc<Cell<u64>>,
) {
    if latest.get() != seq {
        return;
    }
    if chain.is_empty() {
        let hinge = shifted_outline_params(bounds, offset, zoom);
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        call_session_async(
            &core,
            None,
            HIDE_OUTLINE.0,
            hinge.as_deref().unwrap_or(HIDE_OUTLINE.1),
            &done,
        );
        return;
    }
    let (parent_sid, target_id) = chain.remove(0);
    let next_core = core.clone();
    let owner_parent = parent_sid.clone();
    let owner_done =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |outcome, owner_json| {
            if latest.get() != seq {
                return Ok(());
            }
            let backend_node_id = outcome
                .ok()
                .and_then(|()| serde_json::from_str::<Value>(&owner_json).ok())
                .and_then(|v| v["backendNodeId"].as_u64());
            let Some(backend_node_id) = backend_node_id else {
                hide_outline(&next_core);
                return Ok(());
            };
            let box_core = next_core.clone();
            let box_latest = latest.clone();
            let box_done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |box_outcome, box_json| {
                    if box_latest.get() != seq {
                        return Ok(());
                    }
                    let origin = box_outcome
                        .ok()
                        .and_then(|()| serde_json::from_str::<Value>(&box_json).ok())
                        .and_then(|v| content_origin(&v));
                    match origin {
                        Some((dx, dy)) => draw_with_chain(
                            box_core,
                            bounds,
                            chain,
                            (offset.0 + dx, offset.1 + dy),
                            zoom,
                            seq,
                            box_latest,
                        ),
                        None => hide_outline(&box_core),
                    }
                    Ok(())
                },
            ));
            call_session_async(
                &next_core,
                owner_parent.as_deref(),
                "DOM.getBoxModel",
                &json!({"backendNodeId": backend_node_id}).to_string(),
                &box_done,
            );
            Ok(())
        }));
    call_session_async(
        &core,
        parent_sid.as_deref(),
        "DOM.getFrameOwner",
        &json!({"frameId": target_id}).to_string(),
        &owner_done,
    );
}

fn hide_outline(core: &ICoreWebView2) {
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
    call_session_async(core, None, HIDE_OUTLINE.0, HIDE_OUTLINE.1, &done);
}

/// The page zoom WebView2 applies (1.0 at 100%), read when the pointer
/// reaches an element so Sage's zoom controls and Ctrl+wheel both count.
fn page_zoom(controller: &ICoreWebView2Controller) -> f64 {
    let mut zoom = 1.0;
    // SAFETY: `controller` is a live COM interface on the UI STA thread and `&mut zoom` is a valid out-parameter.
    match unsafe { controller.ZoomFactor(&mut zoom) } {
        Ok(()) => zoom,
        Err(_) => f64::NAN,
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn unregister((source, token): Registration) {
    // SAFETY: `source` is an apartment-bound COM receiver accessed on the UI STA thread with its registered `token`.
    let _ = unsafe { source.remove_DevToolsProtocolEventReceived(token) };
}

fn on_main(
    webview: &Webview,
    step: impl FnOnce(&ICoreWebView2, &ICoreWebView2Controller) -> Result<(), BrowserFailure>
    + Send
    + 'static,
) -> Result<(), BrowserFailure> {
    let (sender, receiver) = mpsc::sync_channel(1);
    webview
        .with_webview(move |platform| {
            let controller = platform.controller();
            // SAFETY: `with_webview` executes on the WebView2 UI STA thread with a live controller.
            let result = unsafe { controller.CoreWebView2() }
                .map_err(|_| BrowserFailure::Unavailable)
                .and_then(|core| step(&core, &controller));
            let _ = sender.send(result);
        })
        .map_err(|_| BrowserFailure::Unavailable)?;
    receiver
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| BrowserFailure::Unavailable)?
}
