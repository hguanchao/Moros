use std::sync::Arc;
use std::time::Duration;

use moros_core::harness::{
    QuestionAnswer, QuestionBroker, QuestionBrokerError, QuestionBrokerOptions, QuestionItem,
    QuestionOption, QuestionOutcome, QuestionRequest, QuestionRequestFuture, QuestionResult,
    create_question_broker,
};
use tokio_util::sync::CancellationToken;

fn broker(timeout_ms: u64) -> QuestionBroker {
    create_question_broker(QuestionBrokerOptions::with_timeout_ms(timeout_ms))
}

fn request(id: &str) -> QuestionRequest {
    QuestionRequest {
        id: id.to_owned(),
        tool_call_id: format!("call-{id}"),
        questions: vec![QuestionItem {
            header: "方案".to_owned(),
            question: "用哪种方案？".to_owned(),
            options: vec![
                QuestionOption {
                    label: "A".to_owned(),
                    description: Some("简洁".to_owned()),
                },
                QuestionOption {
                    label: "B".to_owned(),
                    description: None,
                },
            ],
            multi_select: false,
        }],
    }
}

fn answers() -> Vec<QuestionAnswer> {
    vec![QuestionAnswer {
        question: "用哪种方案？".to_owned(),
        selected: vec!["A".to_owned()],
        custom: None,
    }]
}

async fn recv(future: QuestionRequestFuture) -> Result<QuestionResult, QuestionBrokerError> {
    tokio::time::timeout(Duration::from_secs(2), future)
        .await
        .expect("question future should resolve promptly")
}

fn pending_ids(broker: &QuestionBroker) -> Vec<String> {
    broker
        .pending_all()
        .iter()
        .map(|request| request.id.clone())
        .collect()
}

#[tokio::test]
async fn answer_responds_with_selected_answers_and_clears_pending() {
    let broker = broker(0);
    let future = broker.request(request("q1"), None, Some("s1"));

    assert_eq!(broker.pending_id().as_deref(), Some("q1"));
    let pending = broker.pending().expect("pending request");
    assert_eq!(*pending, request("q1"));
    let all = broker.pending_all();
    assert_eq!(all.len(), 1);
    assert!(Arc::ptr_eq(&pending, &all[0]));

    broker.respond("q1", answers());
    let result = recv(future).await.expect("answered result");
    assert_eq!(
        result,
        QuestionResult {
            id: "q1".to_owned(),
            outcome: QuestionOutcome::Answered,
            answers: answers(),
        }
    );
    assert!(broker.pending().is_none());
    assert!(broker.pending_all().is_empty());
    assert_eq!(broker.pending_id(), None);
}

#[tokio::test]
async fn decline_and_timeout_are_distinct_outcomes() {
    let first = broker(0);
    let declined = first.request(request("q1"), None, Some("s1"));
    first.decline("q1");
    let result = recv(declined).await.expect("declined result");
    assert_eq!(result.id, "q1");
    assert_eq!(result.outcome, QuestionOutcome::Declined);
    assert!(result.answers.is_empty());
    assert!(first.pending().is_none());

    let timed = broker(10);
    let future = timed.request(request("q2"), None, Some("s1"));
    let result = recv(future).await.expect("timed out result");
    assert_eq!(result.id, "q2");
    assert_eq!(result.outcome, QuestionOutcome::Timeout);
    assert!(result.answers.is_empty());
    assert!(timed.pending().is_none());
}

#[tokio::test]
async fn abort_signal_declines_pending_and_leaves_no_entry() {
    let broker = broker(0);
    let token = CancellationToken::new();
    let future = broker.request(request("q1"), Some(token.clone()), Some("s1"));
    assert!(broker.pending().is_some());

    token.cancel();
    let result = recv(future).await.expect("aborted result");
    assert_eq!(result.outcome, QuestionOutcome::Declined);
    assert!(result.answers.is_empty());
    assert!(broker.pending().is_none());
    assert_eq!(broker.pending_id(), None);
}

#[tokio::test]
async fn pre_cancelled_signal_resolves_declined_without_registering() {
    let broker = broker(0);
    let token = CancellationToken::new();
    token.cancel();
    let future = broker.request(request("q1"), Some(token), Some("s1"));

    assert!(broker.pending().is_none());
    assert!(broker.pending_all().is_empty());
    let result = recv(future).await.expect("pre-cancelled result");
    assert_eq!(
        result,
        QuestionResult {
            id: "q1".to_owned(),
            outcome: QuestionOutcome::Declined,
            answers: Vec::new(),
        }
    );
}

#[tokio::test]
async fn only_matching_session_is_cancelled_like_ts() {
    let broker = broker(0);
    let a = broker.request(request("a"), None, Some("s1"));
    let b = broker.request(request("b"), None, Some("s2"));

    broker.cancel_session("s1");
    let result_a = recv(a).await.expect("session s1 result");
    assert_eq!(result_a.outcome, QuestionOutcome::Declined);
    assert_eq!(broker.pending_id().as_deref(), Some("b"));

    broker.respond("b", answers());
    let result_b = recv(b).await.expect("session s2 result");
    assert_eq!(result_b.outcome, QuestionOutcome::Answered);
    assert_eq!(result_b.answers, answers());
}

#[tokio::test]
async fn pending_snapshots_preserve_insertion_order_and_stay_stable() {
    let broker = broker(0);
    let a = broker.request(request("a"), None, Some("s1"));
    let b = broker.request(request("b"), None, Some("s1"));
    let c = broker.request(request("c"), None, Some("s2"));

    let snapshot = broker.pending_all();
    assert_eq!(pending_ids(&broker), vec!["a", "b", "c"]);
    let latest = broker.pending().expect("latest request");
    assert_eq!(latest.id, "c");
    assert!(Arc::ptr_eq(&latest, snapshot.last().unwrap()));
    assert_eq!(broker.pending_id().as_deref(), Some("c"));

    broker.cancel_session("s1");
    assert_eq!(pending_ids(&broker), vec!["c"]);
    assert_eq!(snapshot.len(), 3);
    assert_eq!(snapshot[0].id, "a");
    assert_eq!(snapshot[1].id, "b");

    broker.respond("c", answers());
    assert_eq!(
        recv(a).await.expect("a result").outcome,
        QuestionOutcome::Declined
    );
    assert_eq!(
        recv(b).await.expect("b result").outcome,
        QuestionOutcome::Declined
    );
    assert_eq!(
        recv(c).await.expect("c result").outcome,
        QuestionOutcome::Answered
    );
}

#[tokio::test]
async fn duplicate_pending_id_is_rejected_and_id_can_be_reused_after_finish() {
    let broker = broker(0);
    let first = broker.request(request("q1"), None, Some("s1"));
    let duplicate = broker.request(request("q1"), None, Some("s2"));
    assert_eq!(
        recv(duplicate).await,
        Err(QuestionBrokerError::AlreadyPending("q1".to_owned()))
    );
    assert_eq!(broker.pending_all().len(), 1);

    broker.respond("q1", answers());
    assert_eq!(
        recv(first).await.expect("first result").outcome,
        QuestionOutcome::Answered
    );

    let second = broker.request(request("q1"), None, Some("s2"));
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));
    broker.decline("q1");
    assert_eq!(
        recv(second).await.expect("second result").outcome,
        QuestionOutcome::Declined
    );
}

#[tokio::test]
async fn duplicate_check_precedes_pre_cancelled_signal_without_consuming_slot() {
    let broker = broker(0);
    let existing = broker.request(request("q1"), None, Some("s1"));
    let token = CancellationToken::new();
    token.cancel();

    let duplicate = broker.request(request("q1"), Some(token.clone()), Some("s1"));
    assert_eq!(
        recv(duplicate).await,
        Err(QuestionBrokerError::AlreadyPending("q1".to_owned()))
    );
    assert_eq!(broker.pending_all().len(), 1);

    broker.respond("q1", answers());
    assert_eq!(
        recv(existing).await.expect("existing result").outcome,
        QuestionOutcome::Answered
    );

    let pre_cancelled = broker.request(request("q1"), Some(token), Some("s1"));
    assert!(broker.pending().is_none());
    assert_eq!(
        recv(pre_cancelled)
            .await
            .expect("pre-cancelled result")
            .outcome,
        QuestionOutcome::Declined
    );
}

#[tokio::test]
async fn respond_and_decline_missing_or_repeated_are_silent_noops() {
    let broker = broker(0);
    let future = broker.request(request("q1"), None, None);

    broker.respond("missing", answers());
    broker.decline("missing");
    broker.cancel_session("missing");
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));

    broker.respond("q1", answers());
    assert_eq!(
        recv(future).await.expect("first response").outcome,
        QuestionOutcome::Answered
    );

    broker.respond("q1", Vec::new());
    broker.decline("q1");
    broker.cancel_session("");
    assert!(broker.pending().is_none());
    assert!(broker.pending_all().is_empty());
}

#[tokio::test]
async fn custom_answers_round_trip_unchanged() {
    let broker = broker(0);
    let future = broker.request(request("q1"), None, Some("s1"));
    let custom = vec![QuestionAnswer {
        question: "用哪种方案？".to_owned(),
        selected: vec!["A".to_owned(), "Other".to_owned()],
        custom: Some("或者 C".to_owned()),
    }];

    broker.respond("q1", custom.clone());
    let result = recv(future).await.expect("custom answer");
    assert_eq!(result.outcome, QuestionOutcome::Answered);
    assert_eq!(result.answers, custom);
}

#[tokio::test]
async fn timeout_zero_disables_auto_timeout_until_explicit_decision() {
    let broker = broker(0);
    let future = broker.request(request("q1"), None, Some("s1"));

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));
    broker.decline("q1");
    assert_eq!(
        recv(future).await.expect("declined result").outcome,
        QuestionOutcome::Declined
    );
}

#[tokio::test]
async fn early_decision_stops_timer_and_reused_id_is_safe() {
    let broker = broker(100);
    let first = broker.request(request("q1"), None, Some("s1"));
    broker.respond("q1", answers());
    assert_eq!(
        recv(first).await.expect("first result").outcome,
        QuestionOutcome::Answered
    );

    tokio::time::sleep(Duration::from_millis(60)).await;
    let second = broker.request(request("q1"), None, Some("s1"));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));
    broker.respond("q1", answers());
    assert_eq!(
        recv(second).await.expect("second result").outcome,
        QuestionOutcome::Answered
    );
}

#[tokio::test]
async fn dropping_request_future_removes_pending_entry() {
    let broker = broker(0);
    let token = CancellationToken::new();
    let future = broker.request(request("q1"), Some(token.clone()), Some("s1"));
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));

    drop(future);
    assert!(broker.pending().is_none());
    assert!(broker.pending_all().is_empty());

    token.cancel();
    tokio::task::yield_now().await;
    assert!(broker.pending().is_none());

    let reused = broker.request(request("q1"), None, Some("s1"));
    broker.respond("q1", answers());
    assert_eq!(
        recv(reused).await.expect("reused result").outcome,
        QuestionOutcome::Answered
    );
}

#[tokio::test]
async fn dropping_stale_completed_future_does_not_remove_reused_id() {
    let broker = broker(0);
    let first = broker.request(request("q1"), None, Some("s1"));
    broker.respond("q1", answers());
    let second = broker.request(request("q1"), None, Some("s1"));
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));

    drop(first);
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));

    broker.decline("q1");
    assert_eq!(
        recv(second).await.expect("second result").outcome,
        QuestionOutcome::Declined
    );
}

#[tokio::test]
async fn dropping_broker_resolves_waiting_future_with_aborted() {
    let broker = broker(0);
    let future = broker.request(request("q1"), None, Some("s1"));
    assert_eq!(broker.pending_id().as_deref(), Some("q1"));

    drop(broker);
    assert_eq!(recv(future).await, Err(QuestionBrokerError::Aborted));
}

#[tokio::test]
async fn cancel_session_resolves_all_matches_keeps_others_and_ignores_new_requests() {
    let broker = broker(0);
    let a1 = broker.request(request("a1"), None, Some("s1"));
    let b = broker.request(request("b"), None, Some("s2"));
    let a2 = broker.request(request("a2"), None, Some("s1"));
    let c = broker.request(request("c"), None, Some("s3"));
    let a3 = broker.request(request("a3"), None, Some("s1"));

    broker.cancel_session("s1");
    assert_eq!(pending_ids(&broker), vec!["b", "c"]);
    assert_eq!(broker.pending_id().as_deref(), Some("c"));
    for future in [a1, a2, a3] {
        let result = recv(future).await.expect("cancelled session result");
        assert_eq!(result.outcome, QuestionOutcome::Declined);
        assert!(result.answers.is_empty());
    }

    let a4 = broker.request(request("a4"), None, Some("s1"));
    assert_eq!(pending_ids(&broker), vec!["b", "c", "a4"]);
    broker.respond("a4", answers());
    assert_eq!(
        recv(a4).await.expect("new s1 request").outcome,
        QuestionOutcome::Answered
    );

    broker.decline("b");
    broker.decline("c");
    assert_eq!(
        recv(b).await.expect("b result").outcome,
        QuestionOutcome::Declined
    );
    assert_eq!(
        recv(c).await.expect("c result").outcome,
        QuestionOutcome::Declined
    );
    assert!(broker.pending_all().is_empty());
}

#[tokio::test]
async fn unscoped_session_defaults_to_empty_string_and_can_be_cancelled() {
    let broker = broker(0);
    let unscoped = broker.request(request("u"), None, None);
    let scoped = broker.request(request("s"), None, Some("s1"));

    broker.cancel_session("");
    assert_eq!(
        recv(unscoped).await.expect("unscoped result").outcome,
        QuestionOutcome::Declined
    );
    assert_eq!(broker.pending_id().as_deref(), Some("s"));
    broker.respond("s", answers());
    assert_eq!(
        recv(scoped).await.expect("scoped result").outcome,
        QuestionOutcome::Answered
    );
}

#[tokio::test]
async fn concurrent_requests_and_resolution_are_thread_safe() {
    let broker = broker(0);
    let mut tasks = Vec::new();
    for index in 0..32 {
        let broker = broker.clone();
        tasks.push(tokio::spawn(async move {
            let id = format!("q-{index}");
            let session = if index % 2 == 0 { "even" } else { "odd" };
            let result = broker.request(request(&id), None, Some(session)).await;
            (index, result)
        }));
    }

    for _ in 0..200 {
        if broker.pending_all().len() == 32 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(broker.pending_all().len(), 32);
    let mut ids = pending_ids(&broker);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 32);

    let cancel_broker = broker.clone();
    let cancel = tokio::spawn(async move {
        cancel_broker.cancel_session("even");
    });
    let mut responses = Vec::new();
    for index in (1..32).step_by(2) {
        let responder = broker.clone();
        responses.push(tokio::spawn(async move {
            responder.respond(&format!("q-{index}"), answers());
        }));
    }
    cancel.await.expect("cancel task");
    for response in responses {
        response.await.expect("respond task");
    }

    for task in tasks {
        let (index, result) = task.await.expect("request task");
        let result = result.expect("request result");
        let expected = if index % 2 == 0 {
            QuestionOutcome::Declined
        } else {
            QuestionOutcome::Answered
        };
        assert_eq!(result.outcome, expected);
    }
    assert!(broker.pending_all().is_empty());
    assert_eq!(broker.pending_id(), None);
}

#[tokio::test]
async fn clone_shares_state_and_future_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<QuestionRequestFuture>();

    let broker = QuestionBroker::default();
    let clone = broker.clone();
    let future = broker.request(request("q1"), None, Some("s1"));
    assert_eq!(clone.pending_id().as_deref(), Some("q1"));
    clone.respond("q1", answers());
    assert_eq!(
        recv(future).await.expect("cloned broker result").outcome,
        QuestionOutcome::Answered
    );
    assert!(broker.pending_all().is_empty());
}
