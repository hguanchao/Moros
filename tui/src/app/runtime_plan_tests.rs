use super::*;
use std::path::PathBuf;
use std::time::Duration;

use crate::app::copy;
use crate::app::menus::{Menu, MenuListState};
use crate::app::state::{App, PageState, Selection, TextPoint};
use crate::app::transcript::{SpecStage, TranscriptPlan, TranscriptSpec};

fn test_app() -> App {
    App::new(
        "s".to_owned(),
        PathBuf::from("."),
        moros_core::session::SessionMeta {
            id: "s".to_owned(),
            title: String::new(),
            project_root: ".".to_owned(),
            workspace_root: None,
            roots: None,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            mode: moros_core::events::Mode::Creator,
            archived: false,
            forked_from: None,
        },
        PathBuf::from("."),
    )
}

fn sample_plan(text: &str) -> TranscriptPlan {
    TranscriptPlan {
        text: text.to_owned(),
    }
}

fn sample_spec(stage: SpecStage, text: &str) -> TranscriptSpec {
    TranscriptSpec {
        stage,
        text: text.to_owned(),
    }
}

#[test]
fn empty_draft_opens_plan_and_clears_menus_selection_and_scroll_without_notice() {
    let mut app = test_app();
    app.pending_plan = Some(sample_plan("plan body"));
    app.menu = Some(Menu::Effort {
        state: MenuListState::default(),
        items: vec!["medium".to_owned()],
        current: "medium".to_owned(),
    });
    app.selection = Some(Selection {
        anchor: TextPoint { line: 1, col: 1 },
        focus: TextPoint { line: 1, col: 2 },
        dragging: false,
        persistent: false,
    });
    app.page_scroll = 12;

    apply_runtime_event(
        &mut app,
        RuntimeEvent::RunEnd {
            aborted: false,
            error: None,
        },
    );

    assert!(matches!(
        app.page,
        Some(PageState::Plan(ref review)) if review.plan.text == "plan body"
    ));
    assert_eq!(app.page_scroll, 0);
    assert!(app.menu.is_none());
    assert!(app.selection.is_none());
    assert!(app.toast.active().is_none());
    assert!(app.status.text.is_empty());
    assert!(app.review_completed);
    assert!(app.pending_plan.is_none());
}

#[test]
fn empty_draft_opens_spec_page_without_ready_notice() {
    let mut app = test_app();
    app.pending_spec = Some(sample_spec(SpecStage::Design, "design body"));

    apply_runtime_event(
        &mut app,
        RuntimeEvent::RunEnd {
            aborted: false,
            error: None,
        },
    );

    assert!(matches!(
        app.page,
        Some(PageState::Spec(ref review))
            if review.spec.stage == SpecStage::Design && review.spec.text == "design body"
    ));
    assert!(app.toast.active().is_none());
    assert!(app.review_completed);
}

#[test]
fn draft_defers_plan_and_spec_auto_open_with_ready_notice() {
    for (spec, expected) in [(None, copy::PLAN_READY), (Some(()), copy::SPEC_READY)] {
        let mut app = test_app();
        app.input.text = "keep this draft".to_owned();
        app.input.cursor = 4;
        if spec.is_some() {
            app.pending_spec = Some(sample_spec(SpecStage::Tasks, "tasks body"));
        } else {
            app.pending_plan = Some(sample_plan("plan body"));
        }
        let before = Instant::now();

        apply_runtime_event(
            &mut app,
            RuntimeEvent::RunEnd {
                aborted: false,
                error: None,
            },
        );

        assert!(app.page.is_none());
        assert_eq!(app.input.text, "keep this draft");
        assert_eq!(app.input.cursor, 4);
        assert_eq!(app.toast.active_text(), Some(expected));
        assert_eq!(
            app.toast.active_tone(),
            Some(crate::kit::toast::ToastTone::Info)
        );
        let until = app
            .toast
            .transient_until()
            .expect("ready toast has timeout");
        assert!(until > before);
        assert!(until <= before + Duration::from_millis(3200));
        assert!(app.review_completed);
        assert!(app.pending_plan.is_none());
        assert!(app.pending_spec.is_none());
    }
}

#[test]
fn aborted_or_failed_run_discards_pending_review_and_clears_gate() {
    let mut aborted = test_app();
    aborted.pending_plan = Some(sample_plan("plan"));
    aborted.pending_spec = Some(sample_spec(SpecStage::Requirements, "spec"));
    aborted.review_completed = true;
    apply_runtime_event(
        &mut aborted,
        RuntimeEvent::RunEnd {
            aborted: true,
            error: None,
        },
    );
    assert!(aborted.page.is_none());
    assert!(aborted.pending_plan.is_none());
    assert!(aborted.pending_spec.is_none());
    assert!(!aborted.review_completed);
    assert!(aborted.status.text.is_empty());

    let mut failed = test_app();
    failed.pending_spec = Some(sample_spec(SpecStage::Requirements, "spec"));
    failed.review_completed = true;
    apply_runtime_event(
        &mut failed,
        RuntimeEvent::RunEnd {
            aborted: false,
            error: Some("provider failed".to_owned()),
        },
    );
    assert!(failed.page.is_none());
    assert!(failed.pending_spec.is_none());
    assert!(!failed.review_completed);
    assert!(failed.status.text.is_empty());
    assert_eq!(failed.toast.active_text(), Some(ERROR));
    assert_eq!(
        failed.toast.active_tone(),
        Some(crate::kit::toast::ToastTone::Error)
    );
}

#[test]
fn new_turn_resets_review_gate() {
    let mut app = test_app();
    app.review_completed = true;
    app.start_turn("next".to_owned());
    assert!(!app.review_completed);
}
