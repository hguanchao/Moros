use std::sync::{Arc, Mutex};
use std::time::Duration;

use moros_core::harness::{
    ApprovalAnswer, ApprovalBroker, ApprovalBrokerError, ApprovalBrokerOptions, ApprovalDecision,
    ApprovalRequest, ApprovalRequestFuture, ApprovalSubscription, DEFAULT_APPROVAL_TIMEOUT_MS,
    RiskLevel, approval_scope, create_approval_broker,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

type SeenIds = Arc<Mutex<Vec<Option<String>>>>;

fn broker(timeout_ms: u64) -> ApprovalBroker {
    create_approval_broker(ApprovalBrokerOptions::with_timeout_ms(timeout_ms))
}

fn request(id: &str) -> ApprovalRequest {
    ApprovalRequest {
        id: id.to_owned(),
        tool: "bash".to_owned(),
        args: json!({ "command": "ls" }),
        reason: "low risk".to_owned(),
        risk: RiskLevel::Low,
    }
}

fn record_ids(broker: &ApprovalBroker) -> (SeenIds, ApprovalSubscription) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let subscription = broker.subscribe(move |request| {
        sink.lock()
            .unwrap()
            .push(request.map(|request| request.id.clone()));
    });
    (seen, subscription)
}

async fn recv(future: ApprovalRequestFuture) -> Result<ApprovalDecision, ApprovalBrokerError> {
    tokio::time::timeout(Duration::from_secs(2), future)
        .await
        .expect("approval future should resolve promptly")
}

fn seen_ids(values: &SeenIds) -> Vec<Option<String>> {
    values.lock().unwrap().clone()
}

#[tokio::test]
async fn request_registers_synchronously_with_snapshot_accessors() {
    let broker = broker(0);
    let future = broker.request(request("a"), None, Some("session-a"));

    assert_eq!(broker.pending_id(), Some(1));
    let current = broker.current().expect("current request");
    assert_eq!(current.id, "a");
    let prompt = broker.pending().expect("pending prompt");
    assert_eq!(prompt.tool, "bash");
    assert_eq!(prompt.risk, RiskLevel::Low);
    assert_eq!(prompt.detail, "low risk");
    assert_eq!(prompt.preview_label.as_deref(), Some("Arguments"));
    assert_eq!(
        prompt.save_short.as_deref(),
        Some(
            approval_scope("bash", &json!({ "command": "ls" }))
                .label
                .as_str()
        )
    );
    assert!(
        prompt
            .summary
            .as_deref()
            .is_some_and(|summary| summary.starts_with("bash · {"))
    );
    assert_eq!(
        prompt.preview.as_deref(),
        Some(
            serde_json::to_string_pretty(&json!({ "command": "ls" }))
                .unwrap()
                .as_str()
        )
    );
    assert_eq!(broker.pending_all().len(), 1);

    broker.resolve(ApprovalAnswer::Once, Some(1));
    assert!(broker.current().is_none());
    assert!(broker.pending().is_none());
    assert!(broker.pending_all().is_empty());
    assert_eq!(broker.pending_id(), None);
    assert_eq!(recv(future).await, Ok(ApprovalDecision::Allow));
}

#[tokio::test]
async fn allow_session_only_resolves_matching_session_like_ts() {
    let broker = broker(0);
    let a = broker.request(request("a"), None, Some("session-a"));
    let b = broker.request(request("b"), None, Some("session-b"));

    assert_eq!(broker.pending_all().len(), 2);
    assert_eq!(broker.pending_id(), Some(2));

    broker.allow_session("session-a");
    assert_eq!(recv(a).await, Ok(ApprovalDecision::Allow));
    assert_eq!(broker.pending_all().len(), 1);
    assert_eq!(broker.current().expect("current").id, "b");
    assert_eq!(broker.pending_id(), Some(2));

    broker.allow_session("session-b");
    assert_eq!(recv(b).await, Ok(ApprovalDecision::Allow));
    assert!(broker.pending_all().is_empty());
    assert_eq!(broker.pending_id(), None);
}

#[tokio::test]
async fn allow_session_unknown_is_noop_and_notifies_in_matching_order() {
    let broker = broker(0);
    let (seen, _subscription) = record_ids(&broker);
    let a = broker.request(request("a"), None, Some("session-a"));
    let b = broker.request(request("b"), None, Some("session-b"));
    let c = broker.request(request("c"), None, Some("session-a"));

    broker.allow_session("no-such-session");
    assert_eq!(broker.pending_all().len(), 3);

    broker.allow_session("session-a");
    assert_eq!(recv(a).await, Ok(ApprovalDecision::Allow));
    assert_eq!(recv(c).await, Ok(ApprovalDecision::Allow));
    assert_eq!(broker.current().expect("current").id, "b");
    assert_eq!(broker.pending_id(), Some(2));
    assert_eq!(
        seen_ids(&seen),
        vec![
            None,
            Some("a".to_owned()),
            Some("b".to_owned()),
            Some("c".to_owned()),
            Some("c".to_owned()),
            Some("b".to_owned()),
        ]
    );

    broker.deny_all();
    assert_eq!(recv(b).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn respond_resolves_and_reports_missing_id() {
    let broker = broker(0);
    let future = broker.request(request("a"), None, None);

    assert_eq!(broker.respond("a", ApprovalDecision::AllowSession), Ok(()));
    assert_eq!(recv(future).await, Ok(ApprovalDecision::AllowSession));
    assert_eq!(
        broker.respond("a", ApprovalDecision::Allow),
        Err(ApprovalBrokerError::NoLongerPending("a".to_owned()))
    );
}

#[tokio::test]
async fn duplicate_pending_id_is_rejected_and_id_can_be_reused_after_finish() {
    let broker = broker(0);
    let first = broker.request(request("same"), None, None);
    let duplicate = broker.request(request("same"), None, None);

    assert_eq!(
        recv(duplicate).await,
        Err(ApprovalBrokerError::AlreadyPending("same".to_owned()))
    );
    assert_eq!(broker.pending_id(), Some(1));
    assert_eq!(broker.pending_all().len(), 1);

    assert_eq!(broker.respond("same", ApprovalDecision::Allow), Ok(()));
    assert_eq!(recv(first).await, Ok(ApprovalDecision::Allow));

    let reused = broker.request(request("same"), None, None);
    assert_eq!(broker.pending_id(), Some(2));
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(reused).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn resolve_maps_answers_and_honors_explicit_display_id() {
    let broker = broker(0);
    let a = broker.request(request("a"), None, None);
    let b = broker.request(request("b"), None, None);
    assert_eq!(broker.pending_id(), Some(2));

    broker.resolve(ApprovalAnswer::Deny, Some(1));
    assert_eq!(recv(a).await, Ok(ApprovalDecision::Deny));
    assert_eq!(broker.current().expect("current").id, "b");

    broker.resolve(ApprovalAnswer::Always, None);
    assert_eq!(recv(b).await, Ok(ApprovalDecision::AllowSession));

    let c = broker.request(request("c"), None, None);
    broker.resolve(ApprovalAnswer::Once, Some(999));
    assert_eq!(broker.pending_id(), Some(3));
    broker.resolve(ApprovalAnswer::Once, Some(3));
    assert_eq!(recv(c).await, Ok(ApprovalDecision::Allow));

    let d = broker.request(request("d"), None, None);
    broker.resolve(ApprovalAnswer::Deny, Some(999));
    assert_eq!(broker.current().expect("current").id, "d");
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(d).await, Ok(ApprovalDecision::Deny));
    assert_eq!(broker.pending_id(), None);
}

#[tokio::test]
async fn deny_all_denies_every_pending_and_publishes_each_removal() {
    let broker = broker(0);
    let (seen, _subscription) = record_ids(&broker);
    let a = broker.request(request("a"), None, None);
    let b = broker.request(request("b"), None, None);
    let c = broker.request(request("c"), None, None);

    broker.deny_all();
    assert_eq!(recv(a).await, Ok(ApprovalDecision::Deny));
    assert_eq!(recv(b).await, Ok(ApprovalDecision::Deny));
    assert_eq!(recv(c).await, Ok(ApprovalDecision::Deny));
    assert!(broker.pending_all().is_empty());
    assert_eq!(
        seen_ids(&seen),
        vec![
            None,
            Some("a".to_owned()),
            Some("b".to_owned()),
            Some("c".to_owned()),
            Some("c".to_owned()),
            Some("c".to_owned()),
            None,
        ]
    );

    let next = broker.request(request("d"), None, None);
    assert_eq!(broker.pending_id(), Some(4));
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(next).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn subscribe_immediately_emits_latest_updates_and_unsubscribes_on_drop() {
    let broker = broker(0);
    let first = broker.request(request("first"), None, None);
    let (seen, subscription) = record_ids(&broker);
    assert_eq!(seen_ids(&seen), vec![Some("first".to_owned())]);

    let second = broker.request(request("second"), None, None);
    assert_eq!(
        seen_ids(&seen),
        vec![Some("first".to_owned()), Some("second".to_owned())]
    );

    assert_eq!(broker.respond("second", ApprovalDecision::Allow), Ok(()));
    assert_eq!(recv(second).await, Ok(ApprovalDecision::Allow));
    assert_eq!(
        seen_ids(&seen),
        vec![
            Some("first".to_owned()),
            Some("second".to_owned()),
            Some("first".to_owned()),
        ]
    );

    assert_eq!(broker.respond("first", ApprovalDecision::Deny), Ok(()));
    assert_eq!(recv(first).await, Ok(ApprovalDecision::Deny));
    assert_eq!(
        seen_ids(&seen),
        vec![
            Some("first".to_owned()),
            Some("second".to_owned()),
            Some("first".to_owned()),
            None,
        ]
    );

    drop(subscription);
    let third = broker.request(request("third"), None, None);
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(third).await, Ok(ApprovalDecision::Deny));
    assert_eq!(seen_ids(&seen).len(), 4);
}

#[tokio::test]
async fn multiple_subscribers_receive_independently() {
    let broker = broker(0);
    let (seen_one, subscription_one) = record_ids(&broker);
    let (seen_two, subscription_two) = record_ids(&broker);
    assert_eq!(seen_ids(&seen_one), vec![None]);
    assert_eq!(seen_ids(&seen_two), vec![None]);

    let future = broker.request(request("a"), None, None);
    assert_eq!(seen_ids(&seen_one), vec![None, Some("a".to_owned())]);
    assert_eq!(seen_ids(&seen_two), vec![None, Some("a".to_owned())]);

    drop(subscription_one);
    assert_eq!(broker.respond("a", ApprovalDecision::Allow), Ok(()));
    assert_eq!(recv(future).await, Ok(ApprovalDecision::Allow));
    assert_eq!(seen_ids(&seen_one), vec![None, Some("a".to_owned())]);
    assert_eq!(seen_ids(&seen_two), vec![None, Some("a".to_owned()), None]);
    drop(subscription_two);
}

#[tokio::test]
async fn subscriber_can_respond_inside_callback_without_deadlock() {
    let broker = broker(0);
    let responder = broker.clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen_sink = Arc::clone(&seen);
    let observed_sink = Arc::clone(&observed);
    let _subscription = broker.subscribe(move |request| {
        observed_sink
            .lock()
            .unwrap()
            .push((responder.pending_id(), request.is_some()));
        seen_sink
            .lock()
            .unwrap()
            .push(request.as_ref().map(|request| request.id.clone()));
        if let Some(request) = request {
            assert_eq!(
                responder.respond(&request.id, ApprovalDecision::Allow),
                Ok(())
            );
        }
    });

    let future = broker.request(request("a"), None, None);
    assert_eq!(recv(future).await, Ok(ApprovalDecision::Allow));
    assert!(broker.pending().is_none());
    assert_eq!(
        *seen.lock().unwrap(),
        vec![None, Some("a".to_owned()), None]
    );
    assert_eq!(
        *observed.lock().unwrap(),
        vec![(None, false), (Some(1), true), (None, false)]
    );
}

#[tokio::test]
async fn pre_cancelled_signal_fails_after_duplicate_check_without_consuming_slot() {
    let broker = broker(0);
    let pending = broker.request(request("same"), None, None);
    let (seen, _subscription) = record_ids(&broker);
    assert_eq!(seen_ids(&seen), vec![Some("same".to_owned())]);

    let token = CancellationToken::new();
    token.cancel();
    let pre_cancelled = broker.request(request("fresh"), Some(token.clone()), None);
    assert_eq!(recv(pre_cancelled).await, Err(ApprovalBrokerError::Aborted));
    assert_eq!(broker.pending_all().len(), 1);
    assert_eq!(seen_ids(&seen), vec![Some("same".to_owned())]);

    let duplicate = broker.request(request("same"), Some(token), None);
    assert_eq!(
        recv(duplicate).await,
        Err(ApprovalBrokerError::AlreadyPending("same".to_owned()))
    );
    assert_eq!(broker.pending_id(), Some(1));

    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(pending).await, Ok(ApprovalDecision::Deny));

    let fresh = broker.request(request("fresh"), None, None);
    assert_eq!(broker.pending_id(), Some(2));
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(fresh).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn cancellation_rejects_pending_request_and_notifies() {
    let broker = broker(0);
    let (seen, _subscription) = record_ids(&broker);
    let token_a = CancellationToken::new();
    let token_b = CancellationToken::new();
    let a = broker.request(request("a"), Some(token_a.clone()), None);
    let b = broker.request(request("b"), Some(token_b.clone()), None);
    assert_eq!(broker.pending_id(), Some(2));

    token_b.cancel();
    assert_eq!(recv(b).await, Err(ApprovalBrokerError::Aborted));
    assert_eq!(broker.pending_id(), Some(1));
    assert_eq!(broker.current().expect("current").id, "a");
    assert_eq!(
        seen_ids(&seen),
        vec![
            None,
            Some("a".to_owned()),
            Some("b".to_owned()),
            Some("a".to_owned()),
        ]
    );

    token_a.cancel();
    assert_eq!(recv(a).await, Err(ApprovalBrokerError::Aborted));
    assert!(broker.pending().is_none());
    assert_eq!(
        seen_ids(&seen),
        vec![
            None,
            Some("a".to_owned()),
            Some("b".to_owned()),
            Some("a".to_owned()),
            None,
        ]
    );
}

#[tokio::test]
async fn timeout_auto_denies_and_publishes_removal() {
    let broker = broker(40);
    let (seen, _subscription) = record_ids(&broker);
    let future = broker.request(request("a"), None, None);

    assert_eq!(recv(future).await, Ok(ApprovalDecision::Deny));
    assert!(broker.pending().is_none());
    assert_eq!(broker.pending_id(), None);
    assert_eq!(seen_ids(&seen), vec![None, Some("a".to_owned()), None]);
}

#[tokio::test]
async fn timeout_zero_disables_auto_deny_until_explicit_decision() {
    let broker = broker(0);
    let future = broker.request(request("a"), None, None);
    tokio::time::sleep(Duration::from_millis(60)).await;

    assert_eq!(broker.pending_id(), Some(1));
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(future).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn early_decision_stops_timer_and_reused_id_is_safe() {
    let broker = broker(60);
    let (seen, _subscription) = record_ids(&broker);
    let future = broker.request(request("a"), None, None);

    assert_eq!(broker.respond("a", ApprovalDecision::Allow), Ok(()));
    assert_eq!(recv(future).await, Ok(ApprovalDecision::Allow));
    let after_decision = seen_ids(&seen);
    assert_eq!(after_decision, vec![None, Some("a".to_owned()), None]);

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(seen_ids(&seen), after_decision);

    let reused = broker.request(request("a"), None, None);
    assert_eq!(broker.pending_id(), Some(2));
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(reused).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn dropping_request_future_removes_pending_and_notifies() {
    let broker = broker(0);
    let (seen, _subscription) = record_ids(&broker);
    let future = broker.request(request("a"), None, None);
    assert_eq!(broker.pending_id(), Some(1));

    drop(future);
    assert!(broker.pending().is_none());
    assert_eq!(seen_ids(&seen), vec![None, Some("a".to_owned()), None]);

    let again = broker.request(request("a"), None, None);
    assert_eq!(broker.pending_id(), Some(2));
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(again).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn dropping_stale_completed_future_does_not_remove_reused_id() {
    let broker = broker(0);
    let old = broker.request(request("same"), None, None);
    assert_eq!(broker.respond("same", ApprovalDecision::Allow), Ok(()));

    let fresh = broker.request(request("same"), None, None);
    assert_eq!(broker.pending_id(), Some(2));
    drop(old);

    assert_eq!(broker.pending_id(), Some(2));
    assert_eq!(broker.current().expect("current").id, "same");
    broker.resolve(ApprovalAnswer::Deny, None);
    assert_eq!(recv(fresh).await, Ok(ApprovalDecision::Deny));
}

#[tokio::test]
async fn dropping_broker_resolves_waiting_future_with_aborted() {
    let broker = broker(0);
    let future = broker.request(request("a"), None, None);
    assert_eq!(broker.pending_id(), Some(1));

    drop(broker);
    assert_eq!(recv(future).await, Err(ApprovalBrokerError::Aborted));
}

#[tokio::test]
async fn concurrent_requests_and_explicit_display_resolution_are_thread_safe() {
    let broker = broker(0);
    let mut tasks = Vec::new();
    for index in 0..32 {
        let broker = broker.clone();
        tasks.push(tokio::spawn(async move {
            let mut item = request(&format!("req-{index}"));
            item.args = json!({ "command": format!("echo {index}") });
            let session = if index % 2 == 0 { "even" } else { "odd" };
            broker.request(item, None, Some(session)).await
        }));
    }

    for _ in 0..200 {
        if broker.pending_all().len() == 32 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(broker.pending_all().len(), 32);
    assert_eq!(broker.pending_id(), Some(32));
    let mut summaries: Vec<String> = broker
        .pending_all()
        .iter()
        .filter_map(|prompt| prompt.summary.clone())
        .collect();
    summaries.sort();
    summaries.dedup();
    assert_eq!(summaries.len(), 32);

    for display_id in (1..=32).rev() {
        broker.resolve(ApprovalAnswer::Once, Some(display_id));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap(), Ok(ApprovalDecision::Allow));
    }
    assert!(broker.pending_all().is_empty());
    assert_eq!(broker.pending_id(), None);
}

#[test]
fn empty_broker_and_default_options_match_ts_contract() {
    assert_eq!(DEFAULT_APPROVAL_TIMEOUT_MS, 120_000);
    assert_eq!(
        ApprovalBrokerOptions::default().timeout_ms,
        DEFAULT_APPROVAL_TIMEOUT_MS
    );
    assert_eq!(
        ApprovalBrokerOptions::new(),
        ApprovalBrokerOptions::default()
    );

    let broker = ApprovalBroker::default();
    broker.resolve(ApprovalAnswer::Once, None);
    broker.resolve(ApprovalAnswer::Deny, Some(7));
    broker.deny_all();
    broker.allow_session("missing");
    assert!(broker.pending_all().is_empty());
    assert_eq!(
        broker.respond("missing", ApprovalDecision::Allow),
        Err(ApprovalBrokerError::NoLongerPending("missing".to_owned()))
    );
}
