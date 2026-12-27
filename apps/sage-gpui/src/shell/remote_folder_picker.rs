//! Remote computer folder browser & path input modal (`RC 5062632714`).

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::rpc::RemoteDirEntry;

use crate::loading::{SpinnerSize, render_spinner};
use crate::state::{RemoteFolderPickerPurpose, RemoteFolderPickerRequest, WorkbenchState};
use crate::theme::ui_px;
use crate::ui::{Labeled as _, ghost_icon_button, words};

pub(crate) struct RemoteFolderPickerView {
    state: Entity<WorkbenchState>,
    path_input: Entity<InputState>,
    focus_handle: FocusHandle,
    request: Option<RemoteFolderPickerRequest>,
    current_path: Option<RemotePath>,
    parent_path: Option<RemotePath>,
    entries: Vec<RemoteDirEntry>,
    loading: bool,
    error: Option<String>,
    load_gen: u64,
    load_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Focusable for RemoteFolderPickerView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RemoteFolderPickerView {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Enter remote folder path (e.g. /home/user/repo)")
        });
        let sub = cx.subscribe_in(&path_input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.browse_typed_path(window, cx);
            }
        });
        Self {
            state,
            path_input,
            focus_handle: cx.focus_handle(),
            request: None,
            current_path: None,
            parent_path: None,
            entries: Vec::new(),
            loading: false,
            error: None,
            load_gen: 0,
            load_task: None,
            _subs: vec![sub],
        }
    }

    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request = self.state.read(cx).hosts.remote_folder_picker.clone();
        self.current_path = None;
        self.parent_path = None;
        self.entries.clear();
        self.error = None;
        self.path_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.path_input.update(cx, |inp, cx| inp.focus(window, cx));
        self.load_dir(None, window, cx);
    }

    fn host_id(&self) -> HostId {
        self.request.as_ref().map_or(HostId::Local, |r| r.host_id)
    }

    fn browse_typed_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.path_input.read(cx).value().trim().to_owned();
        if raw.is_empty() {
            self.load_dir(None, window, cx);
            return;
        }
        match RemotePath::new(raw) {
            Ok(path) => self.load_dir(Some(path), window, cx),
            Err(err) => {
                self.error = Some(format!("Invalid remote folder path: {err}"));
                cx.notify();
            }
        }
    }

    fn load_dir(&mut self, path: Option<RemotePath>, window: &mut Window, cx: &mut Context<Self>) {
        let host_id = self.host_id();
        self.load_gen = self.load_gen.wrapping_add(1);
        let gen_id = self.load_gen;
        self.loading = true;
        self.error = None;
        let rt = self.state.read(cx).runtime.clone();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = rt.list_remote_dirs_on_host(host_id, path).await;
            let _ = this.update_in(cx, |view, window, cx| {
                if view.load_gen != gen_id {
                    return;
                }
                view.loading = false;
                match res {
                    Ok((current, parent, entries)) => {
                        view.path_input.update(cx, |inp, cx| {
                            inp.set_value(current.as_str().to_owned(), window, cx);
                        });
                        view.current_path = Some(current);
                        view.parent_path = parent;
                        view.entries = entries;
                        view.error = None;
                    }
                    Err(err) => {
                        view.error = Some(err.public_message());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(req) = self.request.clone() else {
            return;
        };
        let typed = self.path_input.read(cx).value().trim().to_owned();
        let chosen = if !typed.is_empty() {
            match RemotePath::new(typed) {
                Ok(p) => p,
                Err(err) => {
                    self.error = Some(format!("Invalid remote folder path: {err}"));
                    cx.notify();
                    return;
                }
            }
        } else if let Some(cur) = self.current_path.clone() {
            cur
        } else {
            self.error = Some("Enter or choose a folder path first.".to_owned());
            cx.notify();
            return;
        };
        self.state.update(cx, |s, cx| {
            s.hosts.remote_folder_picker = None;
            s.close_overlay(cx);
            match req.purpose {
                RemoteFolderPickerPurpose::OpenProject => {
                    s.open_remote_folder_path(req.host_id, chosen, cx);
                }
                RemoteFolderPickerPurpose::AddProjectRoot { project_id } => {
                    s.add_remote_project_root(req.host_id, project_id, chosen, cx);
                }
                RemoteFolderPickerPurpose::CloneRepository { address, name } => {
                    s.clone_into_remote(req.host_id, address, name, chosen, cx);
                }
            }
        });
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.hosts.remote_folder_picker = None;
            s.close_overlay(cx);
        });
    }
}

impl Render for RemoteFolderPickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let p = s.palette();
        let host_name = s.host_display_name(&self.host_id());
        let (title, confirm_label) = match self.request.as_ref().map(|r| &r.purpose) {
            Some(RemoteFolderPickerPurpose::AddProjectRoot { .. }) => {
                (format!("Add folder on {host_name}"), "Add folder")
            }
            Some(RemoteFolderPickerPurpose::CloneRepository { name, .. }) => {
                (format!("Clone “{name}” on {host_name}"), "Clone here")
            }
            _ => (format!("Open folder on {host_name}"), "Open folder"),
        };
        let parent_path = self.parent_path.clone();
        let can_confirm =
            !self.path_input.read(cx).value().trim().is_empty() || self.current_path.is_some();

        let mut list = v_flex().w_full().gap(px(2.0));
        if let Some(parent) = parent_path.clone() {
            list = list.child(
                h_flex()
                    .id("remote-folder-up-row")
                    .labeled("Parent folder")
                    .w_full()
                    .h(px(30.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.row_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.load_dir(Some(parent.clone()), window, cx);
                    }))
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(px(13.0))
                            .text_color(p.text_muted),
                    )
                    .child(words(12.5, p.text_secondary, ".. (parent folder)")),
            );
        }
        if self.entries.is_empty() && !self.loading && self.error.is_none() {
            list = list.child(
                words(12.0, p.text_muted, "No subfolders in this directory.")
                    .px(px(10.0))
                    .py(px(12.0)),
            );
        } else {
            for (idx, entry) in self.entries.iter().enumerate() {
                let target = entry.path.clone();
                let name = entry.name.clone();
                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("remote-folder-row-{idx}")))
                        .labeled(format!("Open folder {name}"))
                        .w_full()
                        .h(px(30.0))
                        .px(px(10.0))
                        .gap(px(8.0))
                        .items_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.row_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.load_dir(Some(target.clone()), window, cx);
                        }))
                        .child(
                            Icon::new(IconName::Folder)
                                .size(px(14.0))
                                .text_color(p.text_muted),
                        )
                        .child(
                            words(12.5, p.text_primary, name)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        ),
                );
            }
        }

        v_flex()
            .id("remote-folder-picker-modal")
            .debug_selector(|| "remote-folder-picker-modal".to_owned())
            .track_focus(&self.focus_handle)
            .w(px(540.0))
            .max_w(relative(0.92))
            .bg(p.popover)
            .border_1()
            .border_color(p.hairline_strong)
            .rounded(px(12.0))
            .shadow_lg()
            .p(px(16.0))
            .gap(px(12.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        words(14.5, p.text_primary, title)
                            .font_semibold()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        ghost_icon_button("remote-folder-close", IconName::Close, "Close")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.path_input).small()),
                    )
                    .child(
                        Button::new("remote-folder-go")
                            .small()
                            .label("Go")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_typed_path(window, cx);
                            })),
                    )
                    .when_some(parent_path, |row, parent| {
                        row.child(
                            Button::new("remote-folder-up-btn")
                                .small()
                                .label("Up")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.load_dir(Some(parent.clone()), window, cx);
                                })),
                        )
                    }),
            )
            .when(self.loading, |col| {
                col.child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(render_spinner(
                            "remote-folder-spinner",
                            SpinnerSize::Xs,
                            p.text_muted,
                            true,
                        ))
                        .child(words(12.0, p.text_muted, "Listing folders…")),
                )
            })
            .when_some(self.error.clone(), |col, err| {
                col.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(p.danger_surface)
                        .text_size(ui_px(12.0))
                        .text_color(p.danger)
                        .child(err),
                )
            })
            .child(
                div()
                    .w_full()
                    .h(px(260.0))
                    .rounded(px(8.0))
                    .bg(p.card)
                    .border_1()
                    .border_color(p.hairline)
                    .p(px(4.0))
                    .overflow_y_scrollbar()
                    .child(list),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("remote-folder-cancel")
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(
                        Button::new("remote-folder-confirm")
                            .debug_selector(|| "remote-folder-confirm".to_owned())
                            .small()
                            .primary()
                            .disabled(!can_confirm)
                            .label(confirm_label)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                    ),
            )
    }
}
