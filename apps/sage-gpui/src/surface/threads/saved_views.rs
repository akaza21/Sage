mod dialog;

use gpui::{AppContext as _, Context, Entity, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use sage_core::error::AppResult;
use sage_workbench_store::{SavedThreadView, SettingsStore};

use super::ThreadsPage;
use super::filter::{ProjectFilter, ThreadFilter};
use super::menus::OpenMenu;

enum Change {
    Load,
    Save(SavedThreadView),
    Delete(String),
}

impl Change {
    const fn verb(&self) -> &'static str {
        match self {
            Self::Load => "load your saved views",
            Self::Save(_) => "save this view",
            Self::Delete(_) => "delete this view",
        }
    }

    fn apply(&self, settings: &SettingsStore) -> AppResult<Vec<SavedThreadView>> {
        match self {
            Self::Load => {}
            Self::Save(view) => settings.save_thread_view(view)?,
            Self::Delete(name) => settings.delete_saved_thread_view(name)?,
        }
        settings.saved_thread_views()
    }
}

pub(super) struct SavedViews {
    views: Vec<SavedThreadView>,
    loaded: bool,
    error: Option<String>,
    name: Entity<InputState>,
    change: Option<Task<()>>,
}

impl SavedViews {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ThreadsPage>) -> Self {
        Self {
            views: Vec::new(),
            loaded: false,
            error: None,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name this view")),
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
            let (change, saved) = cx
                .background_spawn(async move {
                    let saved = change.apply(runtime.settings());
                    (change, saved)
                })
                .await;
            let _ = page.update_in(cx, |page, window, cx| {
                let known = &mut page.saved_views;
                match saved {
                    Ok(views) => {
                        if matches!(change, Change::Save(_)) {
                            known
                                .name
                                .update(cx, |name, cx| name.set_value("", window, cx));
                        }
                        (known.views, known.loaded, known.error) = (views, true, None);
                    }
                    Err(error) => {
                        known.error = Some(format!(
                            "Couldn't {}. {}",
                            change.verb(),
                            error.public_message()
                        ));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn current_view(&self, name: String, cx: &Context<Self>) -> SavedThreadView {
        SavedThreadView {
            name,
            status: self.filter.label().to_owned(),
            project: self.project.to_saved(),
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
        self.board.show_layout(&view.layout);
        self.has_pull_request = view.has_pull_request;
        self.search
            .update(cx, |search, cx| search.set_value(view.query, window, cx));
        self.show_from_top(cx);
    }
}
