//! End-to-end widget block annotation + selectable prose contract test (lives in L8 `sage-gpui-chat`
//! because it exercises both `sage_gpui_diagrams::widgets` and `sage_gpui_chat::agent::selectable_md`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, ParentElement as _,
    Render, ScrollHandle, Styled as _, TestAppContext, VisualTestContext, Window, point, px, size,
};
use gpui_component::Root;
use sage_core::artifacts::{ArtifactAnnotation, format_widget_anchor};
use sage_gpui_chat::agent::annotations::compose_annotations_feedback;
use sage_gpui_chat::agent::selectable_md::{
    AnnotationMarks, SelectableMarkdown, SelectionCapture, SelectionScope, pane_scope_container,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_diagrams::widgets::{
    AnnotatedWidgetBlock, WidgetAnnotationHooks, WidgetBlockHit,
    render_widget_artifact_with_annotations,
};
use sage_test_support::TestTempDir;
use serde_json::json;

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(bounds.center(), Modifiers::none());
    settle(vcx);
}

#[gpui::test]
fn widget_block_annotations_and_selectable_prose_target_innermost_block_and_focus_badges(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_component::init);
    let folder = TestTempDir::new("sage-widget-ann");
    let state = cx.new(|_| {
        let runtime = BackendRuntime::open_in(folder.to_owned()).unwrap();
        let mut state = WorkbenchState::new(runtime);
        state.active_chat_id = Some("chat".into());
        state
    });
    let hits: Rc<RefCell<Vec<WidgetBlockHit>>> = Rc::default();
    let focused: Rc<RefCell<Vec<String>>> = Rc::default();
    let captured: Rc<RefCell<Option<SelectionCapture>>> = Rc::default();
    let hooks = WidgetAnnotationHooks {
        annotated_blocks: Arc::new(vec![AnnotatedWidgetBlock {
            id: "ann-kpi".into(),
            path: "0.0".into(),
            comment: "Check p99".into(),
        }]),
        text_marks: AnnotationMarks {
            marks: Arc::new(Vec::new()),
            on_click: Arc::new(|_, _, _| {}),
        },
        scroll: ScrollHandle::new(),
        on_selection: {
            let captured = Rc::clone(&captured);
            Rc::new(move |cap, _, _| *captured.borrow_mut() = cap)
        },
        on_annotate_block: {
            let hits = Rc::clone(&hits);
            Rc::new(move |hit, _, _| hits.borrow_mut().push(hit))
        },
        on_focus: {
            let focused = Rc::clone(&focused);
            Rc::new(move |id, _, _| focused.borrow_mut().push(id))
        },
        render_markdown: Rc::new(|id, markdown, scroll, part_marks, on_selection| {
            SelectableMarkdown::new(id, markdown, SelectionScope::ArtifactPane)
                .reveal_in(scroll)
                .on_selection_change(on_selection)
                .annotation_marks(part_marks)
                .into_any_element()
        }),
    };
    let source = json!({
        "title": "Overview",
        "subtitle": "Executive brief",
        "root": {
            "type": "card",
            "title": "Performance",
            "children": [
                { "type": "kpi", "label": "Latency", "value": "12ms" },
                { "type": "text", "content": "Key findings paragraph for review." },
                {
                    "type": "chart",
                    "chart_type": "bar",
                    "title": "Throughput",
                    "series": [{ "name": "req", "data": [{ "label": "A", "value": 10.0 }] }]
                },
                {
                    "type": "table",
                    "caption": "Steps",
                    "columns": ["Name", "Ms"],
                    "rows": [["Init", "4"]]
                }
            ]
        }
    });

    struct AnnotatedWidget {
        source: String,
        state: Entity<WorkbenchState>,
        hooks: WidgetAnnotationHooks,
    }
    impl Render for AnnotatedWidget {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let palette = SagePalette::dark();
            let widget = render_widget_artifact_with_annotations(
                "widget",
                &self.source,
                self.state.clone(),
                Some(self.hooks.clone()),
                &palette,
            );
            pane_scope_container(
                "test-widget-scope",
                SelectionScope::ArtifactPane,
                Some(self.hooks.on_selection.clone()),
            )
            .w(px(560.))
            .h_full()
            .p(px(12.))
            .child(widget)
        }
    }

    let window = cx.add_window(|window, cx| {
        let view = cx.new(|_| AnnotatedWidget {
            source: source.to_string(),
            state: state.clone(),
            hooks: hooks.clone(),
        });
        Root::new(view, window, cx)
    });
    let vcx = &mut VisualTestContext::from_window(window.into(), cx);
    vcx.simulate_resize(size(px(640.), px(1200.)));
    settle(vcx);

    assert!(vcx.debug_bounds("widget-comment-count-0.0").is_some());
    click(vcx, "widget-comment-count-0.0");
    assert_eq!(*focused.borrow(), vec!["ann-kpi".to_owned()]);

    let kpi = vcx.debug_bounds("widget-blk-0.0").expect("nested kpi");
    vcx.simulate_mouse_down(kpi.center(), MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(kpi.center(), MouseButton::Right, Modifiers::none());
    settle(vcx);
    assert_eq!(
        hits.borrow().len(),
        1,
        "right-click must not bubble to Card"
    );
    assert_eq!(hits.borrow()[0].block_kind, "Metric");
    assert_eq!(hits.borrow()[0].path, "0.0");

    for (blk, btn, want_kind, want_path, want_label) in [
        (
            "widget-blk-0.2",
            "widget-comment-0.2",
            "Chart",
            "0.2",
            "Throughput",
        ),
        (
            "widget-blk-0.3",
            "widget-comment-0.3",
            "Table",
            "0.3",
            "Steps",
        ),
    ] {
        let area = vcx.debug_bounds(blk).expect(blk);
        vcx.simulate_mouse_move(area.center(), None, Modifiers::none());
        settle(vcx);
        click(vcx, btn);
        let last = hits.borrow().last().cloned().expect("block hit");
        assert_eq!(
            (last.block_kind, last.path.as_str(), last.label.as_str()),
            (want_kind, want_path, want_label)
        );
    }

    let text_box = vcx.debug_bounds("widget-blk-0.1").expect("text block");
    let start = point(text_box.left() + px(1.), text_box.center().y);
    let end = point(text_box.left() + px(120.), text_box.center().y);
    vcx.simulate_mouse_move(start, None, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    settle(vcx);
    let sel = captured.borrow().clone().expect("widget prose selection");
    assert_eq!(sel.scope, SelectionScope::ArtifactPane);
    assert!(
        sel.selected_text.contains("Key"),
        "expected selected widget prose, got {:?}",
        sel.selected_text
    );

    let feedback = compose_annotations_feedback(
        "Overview",
        Some("dash"),
        &[ArtifactAnnotation {
            id: "ann-kpi".into(),
            project_id: "p1".into(),
            chat_id: "chat".into(),
            artifact_id: "dash".into(),
            version: 1,
            quote: "Latency: 12ms".into(),
            anchor: format_widget_anchor("Metric", "0.0", Some("Latency")),
            anchor_kind: "widget".into(),
            anchor_json: None,
            comment: "Check p99".into(),
            resolved: false,
            created_at: 1,
            resolved_at: None,
        }],
    )
    .expect("widget feedback");
    assert!(feedback.contains("Metric: Latency"), "{feedback}");
}
