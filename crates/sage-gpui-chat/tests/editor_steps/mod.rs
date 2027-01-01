#![allow(
    dead_code,
    reason = "shared helpers are selectively used across integration test binaries"
)]

use std::time::{Duration, Instant};

use gpui::{Modifiers, VisualTestContext};

pub(crate) fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..5 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

pub(crate) fn wait_until(
    vcx: &mut VisualTestContext,
    why: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(vcx) {
        assert!(Instant::now() < deadline, "timed out waiting for: {why}");
        settle(vcx);
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(vcx);
}

pub(crate) fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let target = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(target.center(), Modifiers::default());
    settle(vcx);
}
