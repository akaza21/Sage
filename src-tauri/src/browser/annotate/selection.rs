use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::{AnnotateChange, AnnotateMode, BrowserState, Exit, InspectOverlay, change, emit};
use sage_browser::{
    BrowserElement, ElementBox, ElementViewport as Viewport, PickedElement as Picked,
    confirm_element,
};

use sage_browser::AnnotateFrame as Frame;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Selection {
    pub picked: Picked,
    pub viewport: Viewport,
    pub frame: Frame,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SelectionView {
    label: String,
    #[serde(rename = "box")]
    bounds: ElementBox,
    viewport: Viewport,
}

impl Selection {
    pub(super) fn view(&self) -> SelectionView {
        SelectionView {
            label: label(&self.picked.role, &self.picked.name),
            bounds: self.picked.outline,
            viewport: self.viewport,
        }
    }
}

pub(crate) fn label(role: &str, name: &str) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    match role {
        "link" | "button" | "heading" | "paragraph" | "checkbox" | "switch" | "slider" | "list"
        | "table" | "row" | "cell" | "form" | "navigation" | "dialog" | "tab" | "menu"
        | "article" | "banner" | "figure" | "region" | "search" | "separator" | "progressbar"
        | "tooltip" | "main" | "group" | "image" => role,
        "img" | "graphics-symbol" | "Canvas" | "Svg" | "video" | "Video" => "image",
        "LabelText" => "label",
        "StaticText" | "InlineTextBox" | "text" => "text",
        "textbox" | "searchbox" | "spinbutton" => "text field",
        "combobox" | "listbox" => "drop-down",
        "radio" => "radio button",
        "listitem" | "ListMarker" => "list item",
        "menuitem" | "menuitemcheckbox" | "menuitemradio" => "menu item",
        "gridcell" | "columnheader" | "rowheader" => "cell",
        "RootWebArea" | "WebArea" | "document" => "page",
        _ => "element",
    }
    .to_owned()
}

#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows build uses it")
)]
pub(crate) fn escape(app: &AppHandle, label: &str) {
    let app = app.clone();
    let label = label.to_owned();
    std::thread::spawn(move || {
        let state = app.state::<BrowserState>();
        let overlay = super::overlay_bridge(&state, &app);
        let _ = state.annotate.run(
            |change| emit(&app, change),
            |mode| mode.escape(&overlay, &label, state.annotate.is_covered(&label)),
        );
        super::zoom::show_deferred(&app, &label);
    });
}

#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "only the Windows build uses it")
)]
pub(crate) fn trigger(app: &AppHandle, label: &str) {
    let app = app.clone();
    let label = label.to_owned();
    std::thread::spawn(move || {
        let state = app.state::<BrowserState>();
        let overlay = super::overlay_bridge(&state, &app);
        let _ = state.annotate.run(
            |change| emit(&app, change),
            |mode| {
                if mode.tab.as_deref() == Some(&label) {
                    return mode.trigger(&overlay, &label, &|| state.annotate.freeze(&label));
                }
                let admitted = state
                    .tabs
                    .lock()
                    .map_err(|_| "browser unavailable".to_owned())
                    .and_then(|tabs| super::target(&tabs, &label));
                match admitted {
                    Ok(_) => mode.trigger(&overlay, &label, &|| state.annotate.freeze(&label)),
                    Err(error) => (Vec::new(), Err(error)),
                }
            },
        );
    });
}

impl AnnotateMode {
    pub(super) fn trigger(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
        freeze: &dyn Fn(),
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        if self.tab.as_deref() == Some(label) {
            if self.pending.is_some() {
                return (Vec::new(), Ok(()));
            }
            return self.leave(overlay, label, Exit::Reveal);
        }
        self.start_with_selection(overlay, label, freeze)
    }
    pub(super) fn escape(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
        covered: bool,
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        if self.pending.is_some() {
            self.cancel(overlay, label, covered)
        } else {
            self.leave(overlay, label, Exit::Reveal)
        }
    }

    pub(super) fn pick(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
        backend_node_id: u64,
        session_id: Option<&str>,
        freeze: &dyn Fn(),
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        if self.tab.as_deref() != Some(label) || self.pending.is_some() {
            return (Vec::new(), Ok(()));
        }
        let mut announced = change(label.to_owned(), true);
        match overlay.pick(label, backend_node_id, session_id, freeze) {
            Ok(selection) => {
                announced.selection = Some(selection.view());
                self.pending = Some(selection);
                let _ = overlay.focus(label, false);
            }
            Err(error) => announced.error = Some(error),
        }
        (vec![announced], Ok(()))
    }

    pub(super) fn cancel(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
        covered: bool,
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        if self.tab.as_deref() != Some(label) || self.pending.take().is_none() {
            return (Vec::new(), Ok(()));
        }
        let was_selection = std::mem::replace(&mut self.from_selection, false);
        let released = overlay.release(label, !covered, !was_selection);
        if !covered {
            let _ = overlay.focus(label, true);
        }
        if was_selection {
            self.tab = None;
            return (vec![change(label.to_owned(), false)], released);
        }
        (vec![self.resumed(label, &released)], released)
    }

    pub(super) fn confirm(
        &self,
        label: &str,
        ordinal: u8,
        comment: &str,
    ) -> (Vec<AnnotateChange>, Result<BrowserElement, String>) {
        let Some(selection) = self
            .pending
            .as_ref()
            .filter(|_| self.tab.as_deref() == Some(label))
        else {
            return (Vec::new(), Err("no browser element is waiting".into()));
        };
        (
            Vec::new(),
            confirm_element(&selection.picked, ordinal, comment).map_err(|error| error.to_string()),
        )
    }

    pub(super) fn frame(&self, label: &str) -> Result<Frame, String> {
        self.pending
            .as_ref()
            .filter(|_| self.tab.as_deref() == Some(label))
            .map(|selection| selection.frame.clone())
            .ok_or("no browser element is waiting".into())
    }

    pub(super) fn resumed(&self, label: &str, released: &Result<(), String>) -> AnnotateChange {
        let mut announced = change(label.to_owned(), true);
        announced.error = released.clone().err();
        announced
    }
}

#[cfg(test)]
#[path = "selection_tests.rs"]
pub(super) mod tests;
