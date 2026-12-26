mod dialog;

use gpui::{AppContext as _, Context, Entity, FocusHandle, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use sage_core::error::AppResult;
use sage_workbench_store::{SavedThreadView, SettingsStore};

use super::ThreadsPage;
use super::filter::{HostFilter, ProjectFilter, ThreadFilter};
use super::menus::OpenMenu;

enum Change {
    Load,
    Save(SavedThreadView),
    Replace(SavedThreadView),
    Rename { name: String, to: String },
    Delete(String),
}

impl Change {
    const fn verb(&self) -> &'static str {
        match self {
            Self::Load => "load your saved views",
            Self::Save(_) | Self::Replace(_) => "save this view",
            Self::Rename { .. } => "rename this view",
            Self::Delete(_) => "delete this view",
        }
    }

    fn apply(self, settings: &SettingsStore) -> AppResult<Changed> {
        match &self {
            Self::Load => {}
            Self::Save(view) => {
                let views = settings.saved_thread_views()?;
                if views.iter().any(|saved| saved.name == view.name) {
                    let taken = Some(view.clone());
                    return Ok(Changed { views, taken });
                }
                settings.save_thread_view(view)?;
            }
            Self::Replace(view) => settings.save_thread_view(view)?,
            Self::Rename { name, to } => settings.rename_saved_thread_view(name, to)?,
            Self::Delete(name) => settings.delete_saved_thread_view(name)?,
        }
        Ok(Changed {
            views: settings.saved_thread_views()?,
            taken: None,
        })
    }
}

struct Changed {
    views: Vec<SavedThreadView>,
    taken: Option<SavedThreadView>,
}

struct Rename {
    view: String,
    name: Entity<InputState>,
    _saved: Subscription,
}

pub(super) struct SavedViews {
    views: Vec<SavedThreadView>,
    loaded: bool,
    error: Option<String>,
    name: Entity<InputState>,
    rename: Option<Rename>,
    replace: Option<SavedThreadView>,
    keep_focus: FocusHandle,
    change: Option<Task<()>>,
}

impl SavedViews {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ThreadsPage>) -> Self {
        Self {
            views: Vec::new(),
            loaded: false,
            error: None,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name this view")),
            rename: None,
            replace: None,
            keep_focus: cx.focus_handle(),
            change: None,
        }
    }

    fn can_retry(&self) -> bool {
        self.error.is_some() && !self.loaded
    }

    pub(super) fn save_on_enter(
        &self,
        window: &Window,
        cx: &mut Context<ThreadsPage>,
    ) -> Subscription {
        cx.subscribe_in(
            &self.name,
            window,
            |page, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => page.save_current_view(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
    }
}

impl ThreadsPage {
    pub(super) fn toggle_saved_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(OpenMenu::SavedViews, window, cx);
        (self.saved_views.rename, self.saved_views.replace) = (None, None);
        if self.menu.is_some() {
            self.saved_views
                .name
                .update(cx, |name, cx| name.focus(window, cx));
        }
        self.load_saved_views(window, cx);
    }

    fn load_saved_views(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.change_saved_views(Change::Load, window, cx);
    }

    fn change_saved_views(&mut self, change: Change, window: &Window, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let earlier = self.saved_views.change.take();
        self.saved_views.change = Some(cx.spawn_in(window, async move |page, cx| {
            if let Some(earlier) = earlier {
                earlier.await;
            }
            let (verb, renames) = (change.verb(), matches!(change, Change::Rename { .. }));
            let saves = matches!(change, Change::Save(_) | Change::Replace(_));
            let changed = cx
                .background_spawn(async move { change.apply(runtime.settings()) })
                .await;
            let _ = page.update_in(cx, |page, window, cx| {
                let known = &mut page.saved_views;
                match changed {
                    Ok(Changed { views, taken }) => {
                        (known.views, known.loaded, known.error) = (views, true, None);
                        if saves && taken.is_none() {
                            known
                                .name
                                .update(cx, |name, cx| name.set_value("", window, cx));
                        }
                        if taken.is_some() && matches!(page.menu, Some(OpenMenu::SavedViews)) {
                            known.replace = taken;
                            window.focus(&known.keep_focus, cx);
                        }
                        if renames {
                            page.stop_asking(window, cx);
                        }
                    }
                    Err(error) => {
                        known.error = Some(format!("Couldn't {verb}. {}", error.public_message()));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn rename_saved_view(&mut self, view: String, window: &mut Window, cx: &mut Context<Self>) {
        let whole = 0..view.len();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(view.clone()));
        name.update(cx, |name, cx| {
            name.focus(window, cx);
            name.set_selected_range(whole, cx);
        });
        let renamed = view.clone();
        let _saved = cx.subscribe_in(&name, window, move |page, name, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                let (name, to) = (renamed.clone(), name.read(cx).value().to_string());
                page.change_saved_views(Change::Rename { name, to }, window, cx);
            }
        });
        let known = &mut self.saved_views;
        known.rename = Some(Rename { view, name, _saved });
        (known.replace, known.error) = (None, None);
        cx.notify();
    }

    fn replace_saved_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.saved_views.replace.clone() {
            self.stop_asking(window, cx);
            self.change_saved_views(Change::Replace(view), window, cx);
        }
    }

    fn stop_asking(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let known = &mut self.saved_views;
        let (rename, replace) = (known.rename.take(), known.replace.take());
        let asked = rename.is_some() || replace.is_some();
        if asked && self.menu.is_some() {
            known.error = None;
            known.name.update(cx, |name, cx| name.focus(window, cx));
            cx.notify();
        }
        asked
    }

    fn current_view(&self, name: String, cx: &Context<Self>) -> SavedThreadView {
        SavedThreadView {
            name,
            status: self.filter.label().to_owned(),
            project: self.project.to_saved(),
            host_filter: self.host.to_saved(),
            query: self.search.read(cx).value().trim().to_owned(),
            layout: self.board.layout().to_owned(),
            has_pull_request: self.has_pull_request,
        }
    }

    fn save_current_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.saved_views.name.read(cx).value().trim().to_owned();
        if !name.is_empty() {
            let view = self.current_view(name, cx);
            self.change_saved_views(Change::Save(view), window, cx);
        }
    }

    fn delete_saved_view(&mut self, name: String, window: &Window, cx: &mut Context<Self>) {
        self.change_saved_views(Change::Delete(name), window, cx);
    }

    fn show_saved_view(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let views = &self.saved_views.views;
        let Some(view) = views.iter().find(|view| view.name == name).cloned() else {
            return;
        };
        self.close_menu(cx);
        self.filter = ThreadFilter::from_label(&view.status).unwrap_or_default();
        self.project = ProjectFilter::from_saved(view.project.as_deref());
        self.host = HostFilter::from_saved(view.host_filter.as_deref());
        self.board.show_layout(&view.layout);
        self.has_pull_request = view.has_pull_request;
        self.search
            .update(cx, |search, cx| search.set_value(view.query, window, cx));
        self.show_from_top(cx);
    }
}
