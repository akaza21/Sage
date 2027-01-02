//! Black-box contract tests for remote terminal local-echo prediction (`LocalEchoPredictor`)
//! and `RemoteHostsPreferences.terminal_local_echo` persistence.
//!
//! Contracts locked in:
//! 1. Mosh safe prediction & zero password leakage: first keystroke per line stays `Tentative`
//!    (unpainted) until confirmed by remote echo, password prompts block prediction outright,
//!    confirmed lines predict ASCII/single-column UTF-8 + Backspace without mutating `Term`.
//! 2. Immediate pause & rollback on TUI modes (`ALT_SCREEN`, `APP_CURSOR`, `MOUSE_MODE`, hidden
//!    cursor), masked `*`/divergence, stale timeout, or disconnect; `terminal_local_echo` mode
//!    persists cleanly across `SettingsStore` reopen.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::WindowSize;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Config;
use alacritty_terminal::vte::ansi::Processor;
use sage_gpui_core::terminal::events::TerminalEventListener;
use sage_gpui_core::terminal::local_echo::{
    LocalEchoContext, LocalEchoPredictor, PredictedCell, is_secret_prompt_line,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{SettingsStore, TerminalLocalEchoMode};

struct Grid80x24;

impl Dimensions for Grid80x24 {
    fn total_lines(&self) -> usize {
        24
    }
    fn screen_lines(&self) -> usize {
        24
    }
    fn columns(&self) -> usize {
        80
    }
}

fn new_term() -> (Term<TerminalEventListener>, Processor) {
    let size = WindowSize {
        num_lines: 24,
        num_cols: 80,
        cell_width: 8,
        cell_height: 16,
    };
    let listener = TerminalEventListener::new(true, size);
    (
        Term::new(Config::default(), &Grid80x24, listener),
        Processor::new(),
    )
}

fn ctx(mode: TerminalLocalEchoMode, rtt_ms: Option<u32>) -> LocalEchoContext {
    LocalEchoContext {
        mode,
        rtt_ms,
        connected: true,
        ended: false,
        ime_composing: false,
    }
}

fn row_text(term: &Term<TerminalEventListener>, row: usize, len: usize) -> String {
    let grid = term.grid();
    (0..len)
        .map(|col| match grid[Line(row as i32)][Column(col)].c {
            '\0' => ' ',
            ch => ch,
        })
        .collect()
}

fn confirm_line(
    pred: &mut LocalEchoPredictor,
    term: &mut Term<TerminalEventListener>,
    parser: &mut Processor,
    c: LocalEchoContext,
    now: Instant,
) {
    parser.advance(term, b"dev@box:~$ ");
    pred.reconcile_output(term, b"dev@box:~$ ", c, now);
    assert!(!pred.record_input(term, b"e", c, now));
    assert!(pred.visible_predictions().is_empty());
    parser.advance(term, b"e");
    pred.reconcile_output(term, b"e", c, now + Duration::from_millis(120));
    assert!(pred.is_line_confirmed());
}

#[test]
fn mosh_safe_prediction_zero_password_leak_and_non_mutation_contract() {
    let now = Instant::now();
    let high_rtt = ctx(TerminalLocalEchoMode::Auto, Some(150));

    let (mut term, mut parser) = new_term();
    parser.advance(&mut term, b"$ ");
    let mut local = LocalEchoPredictor::new(false, None);
    assert!(!local.record_input(
        &term,
        b"a",
        ctx(TerminalLocalEchoMode::Always, Some(200)),
        now
    ));
    assert!(!local.is_active());

    let mut hyst = LocalEchoPredictor::new(true, None);
    for (rtt, expect) in [(90, false), (100, true), (75, true), (59, false)] {
        hyst.sync_before_render(&term, ctx(TerminalLocalEchoMode::Auto, Some(rtt)), now);
        assert_eq!(hyst.is_active(), expect, "rtt={rtt}");
    }

    // Custom `read -s` / `stty -echo` prompt (not matching secret regex) NEVER paints a single char.
    let custom_prompt = "Custom prompt > ";
    assert!(!is_secret_prompt_line(custom_prompt));
    let (mut sterm, mut sparser) = new_term();
    sparser.advance(&mut sterm, custom_prompt.as_bytes());
    let mut spred = LocalEchoPredictor::new(true, None);
    for byte in b"hunter2" {
        assert!(!spred.record_input(&sterm, std::slice::from_ref(byte), high_rtt, now));
        assert!(spred.visible_predictions().is_empty());
        assert_eq!(spred.predicted_cursor(), None);
    }
    spred.record_input(&sterm, b"\r", high_rtt, now);
    assert_eq!(spred.pending_count(), 0);

    for prompt in [
        "[sudo] password for alice: ",
        "Enter passphrase for key: ",
        "API Token: ",
        "OTP: ",
        "Verification code: ",
        "gpg: ",
        "ssh-add ",
    ] {
        assert!(is_secret_prompt_line(prompt), "{prompt:?}");
        let (mut pt, mut pp) = new_term();
        pp.advance(&mut pt, prompt.as_bytes());
        let mut p = LocalEchoPredictor::new(true, None);
        assert!(!p.record_input(&pt, b"x", high_rtt, now));
        assert_eq!(p.pending_count(), 0);
    }

    let (mut term, mut parser) = new_term();
    let mut pred = LocalEchoPredictor::new(true, None);
    confirm_line(&mut pred, &mut term, &mut parser, high_rtt, now);
    assert!(pred.record_input(&term, b"c", high_rtt, now));
    assert!(pred.record_input(&term, "é".as_bytes(), high_rtt, now));
    assert!(pred.record_input(&term, b"x", high_rtt, now));
    assert!(pred.record_input(&term, b"\x7f", high_rtt, now));
    assert_eq!(
        pred.visible_predictions(),
        vec![
            PredictedCell {
                row: 0,
                col: 12,
                ch: 'c',
                visible: true
            },
            PredictedCell {
                row: 0,
                col: 13,
                ch: 'é',
                visible: true
            },
        ]
    );
    assert_eq!(pred.predicted_cursor(), Some((0, 14)));
    assert_eq!(row_text(&term, 0, 14), "dev@box:~$ e  ");
    assert_eq!(term.grid().cursor.point.column.0, 12);

    parser.advance(&mut term, "cé".as_bytes());
    pred.reconcile_output(
        &term,
        "cé".as_bytes(),
        high_rtt,
        now + Duration::from_millis(160),
    );
    assert!(pred.visible_predictions().is_empty());
    assert!(pred.is_line_confirmed());
}

#[test]
fn tui_divergence_timeout_disconnect_rollback_and_preference_persistence_contract() {
    let now = Instant::now();
    let c = ctx(TerminalLocalEchoMode::Auto, Some(150));
    enum Trigger {
        Output(&'static [u8]),
        Stale(Duration),
        Disconnect,
    }
    let cases = [
        ("alt_screen", Trigger::Output(b"\x1b[?1049h")),
        ("app_cursor", Trigger::Output(b"\x1b[?1h")),
        ("mouse_mode", Trigger::Output(b"\x1b[?1000h")),
        ("hide_cursor", Trigger::Output(b"\x1b[?25l")),
        ("masked_star", Trigger::Output(b"*")),
        ("tab_divergence", Trigger::Output(b"cargo ")),
        (
            "stale_timeout",
            Trigger::Stale(Duration::from_millis(1_050)),
        ),
        ("disconnect", Trigger::Disconnect),
    ];
    for (name, trigger) in cases {
        let flag = Arc::new(AtomicBool::new(false));
        let (mut term, mut parser) = new_term();
        let mut pred = LocalEchoPredictor::new(true, Some(Arc::clone(&flag)));
        confirm_line(&mut pred, &mut term, &mut parser, c, now);
        assert!(pred.record_input(&term, b"a", c, now), "{name}");
        match trigger {
            Trigger::Output(bytes) => {
                parser.advance(&mut term, bytes);
                pred.reconcile_output(&term, bytes, c, now + Duration::from_millis(50));
            }
            Trigger::Stale(elapsed) => {
                assert!(pred.sync_before_render(&term, c, now + elapsed), "{name}");
            }
            Trigger::Disconnect => {
                flag.store(true, Ordering::Release);
                assert!(
                    pred.sync_before_render(&term, c, now + Duration::from_millis(10)),
                    "{name}"
                );
            }
        }
        assert!(pred.visible_predictions().is_empty(), "{name}");
        assert!(!pred.is_line_confirmed(), "{name}");
    }

    let dir = TestTempDir::new("sage-local-echo-prefs");
    let db = dir.join("settings.db");
    for mode in [
        TerminalLocalEchoMode::Off,
        TerminalLocalEchoMode::Always,
        TerminalLocalEchoMode::Auto,
    ] {
        let store = SettingsStore::open(&db).unwrap();
        let mut prefs = store.remote_hosts_preferences().unwrap();
        prefs.terminal_local_echo = mode;
        store.set_remote_hosts_preferences(prefs.clone()).unwrap();
        drop(store);
        assert_eq!(
            SettingsStore::open(&db)
                .unwrap()
                .remote_hosts_preferences()
                .unwrap(),
            prefs
        );
    }
}
