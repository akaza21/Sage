//! Shared `Add / Install harness` modal used by Onboarding Step 2 and `Settings -> Harnesses`.

use gpui::{Context, IntoElement, Render, Window, div};

pub(super) struct AddHarnessModal;

impl Render for AddHarnessModal {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
