use std::time::Duration;

use gpui::{AppContext as _, Context, Task, Window};

pub fn load<V: 'static, T: Send + 'static>(
    cx: &Context<V>,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> Task<()> {
    let work = cx.background_spawn(async move { work() });
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| then(this, result, cx));
    })
}

pub fn load_in<V: 'static, T: Send + 'static>(
    window: &Window,
    cx: &Context<V>,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> Task<()> {
    let work = cx.background_spawn(async move { work() });
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = this.update_in(cx, |this, window, cx| then(this, result, window, cx));
    })
}

pub fn after<V: 'static>(
    pause: Duration,
    cx: &Context<V>,
    then: impl FnOnce(&mut V, &mut Context<V>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(pause).await;
        let _ = this.update(cx, then);
    })
}

pub fn after_in<V: 'static>(
    pause: Duration,
    window: &Window,
    cx: &Context<V>,
    then: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        cx.background_executor().timer(pause).await;
        let _ = this.update_in(cx, then);
    })
}
