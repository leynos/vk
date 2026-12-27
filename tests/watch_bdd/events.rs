//! Steps and scenarios for a watch that listens to GitHub's event stream.
//!
//! The scenarios in `tests/features/watch_events.feature` give each watch a
//! deadline far shorter than the pause a listening watch takes between
//! polls, so a watch that ignored its stream would time out.

use std::cell::RefCell;
use std::sync::{Arc, atomic::AtomicBool};

use rstest_bdd_macros::{given, scenario, then};

use super::state::World;
use super::stub_github::{Recorded, StreamStep};
use super::watch_support::field;
use super::{HEAD, world};

/// Check that exactly `expected` of the requests GitHub received satisfy
/// `is_counted`, naming `expectation` and every request when they do not.
fn assert_request_count(
    world: &RefCell<World>,
    is_counted: impl Fn(&Recorded) -> bool,
    expected: usize,
    expectation: &str,
) {
    let world = world.borrow();
    let requests = world.started_github().requests();
    let counted = requests
        .iter()
        .filter(|request| is_counted(request))
        .count();
    assert_eq!(counted, expected, "{expectation}: {requests:?}");
}

#[given("GitHub streams an event after the first checks read")]
fn github_streams_an_event(world: &RefCell<World>) {
    world
        .borrow_mut()
        .github()
        .stream_events(&[StreamStep::EventAfterReads(1)]);
}

#[given("GitHub reports a check that is pending twice and then succeeds")]
fn github_reports_pending_twice_then_success(world: &RefCell<World>) {
    let mut world = world.borrow_mut();
    let github = world.github();
    // Running on two reads, so the watch is in its long pause when the
    // stream hangs up; only the loss can cause the third read.
    for _ in 0..2 {
        github.enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    }
    github.enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);
}

#[given("GitHub streams an event after the first checks read and hangs up after the second")]
fn github_streams_an_event_and_hangs_up(world: &RefCell<World>) {
    let mut world = world.borrow_mut();
    let close_gate = Arc::new(AtomicBool::new(false));
    world.github().stream_events_with_close_gate(
        &[
            StreamStep::EventAfterReads(1),
            StreamStep::CloseAfterReads(2),
        ],
        Some(Arc::clone(&close_gate)),
    );
    world.stream_close_gate = Some(close_gate);
}

#[then("the stream reports the transport became {transport:string} because {reason:string}")]
fn stream_reports_transport_change(world: &RefCell<World>, transport: &str, reason: &str) {
    let world = world.borrow();
    let records = world.stdout_records();
    let change = records
        .iter()
        .find(|record| field(record, "event") == "transport_changed")
        .expect("the change of transport is a record");
    assert_eq!(
        (
            field(change, "transport").as_str(),
            field(change, "reason").as_str()
        ),
        (Some(transport), Some(reason)),
        "unexpected change of transport: {change}"
    );
}

#[given("GitHub answers the event stream request with a JSON document")]
fn github_answers_stream_with_json(world: &RefCell<World>) {
    world.borrow_mut().github().answer_streams_with_json();
}

#[then("GitHub received {count:usize} event stream request")]
fn github_received_stream_requests(world: &RefCell<World>, count: usize) {
    assert_request_count(
        world,
        |request| request.path.ends_with("/events"),
        count,
        "a reply that is not a stream is not asked for again",
    );
}

#[then("the result names the transport {transport:string}")]
fn result_names_transport(world: &RefCell<World>, transport: &str) {
    let world = world.borrow();
    let document = world.last_run().stdout_document().expect("parse stdout");
    assert_eq!(
        field(&document, "transport"),
        transport,
        "unexpected transport: {document}"
    );
}

#[then("GitHub was asked for an event subscription {count:usize} time")]
fn github_was_asked_for_subscriptions(world: &RefCell<World>, count: usize) {
    assert_request_count(
        world,
        |request| request.path == "/event-subscriptions",
        count,
        "unexpected number of subscription requests",
    );
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "An event ends the wait"
)]
fn an_event_ends_the_wait(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "A lost stream is reported and the watch goes on by polling"
)]
fn a_lost_stream_is_reported(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "A reply that is not a stream is polled around"
)]
fn a_reply_that_is_not_a_stream_is_polled_around(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "An account without event streams is polled"
)]
fn an_account_without_event_streams_is_polled(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "The next watch does not ask again"
)]
fn the_next_watch_does_not_ask_again(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "A required stream that is refused gives no verdict"
)]
fn a_required_stream_that_is_refused_gives_no_verdict(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_events.feature",
    name = "A workflow run is never watched over an event stream"
)]
fn a_workflow_run_is_never_watched_over_an_event_stream(world: RefCell<World>) {
    drop(world);
}
