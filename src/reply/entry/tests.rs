//! Verify the preference-loading deadline without relying on filesystem timing.

use std::path::Path;
use std::time::Duration;

use tokio::time::Instant;

use super::{ReplyArgs, load_preferences};

#[tokio::test(start_paused = true)]
async fn stalled_selected_configuration_obeys_the_cli_deadline() {
    let cli = ReplyArgs {
        timeout: Some("1s".into()),
        json: true,
        ..ReplyArgs::default()
    };
    let path = Path::new("selected.toml");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let start = Instant::now();
    let pending = tokio::spawn(load_preferences(
        cli,
        Some(path),
        start,
        move |args, selected| {
            assert_eq!(
                selected,
                Some(path),
                "must exercise the selected config path"
            );
            let _ = entered.send(());
            // Real time is only a safety backstop if scheduling regresses.
            let _ = wait.recv_timeout(Duration::from_secs(5));
            Ok(args.clone())
        },
    ));
    started
        .await
        .expect("the selected loader should have started");
    tokio::time::advance(Duration::from_secs(1)).await;
    let failure = pending
        .await
        .expect("deadline task")
        .expect_err("the read is still blocked");
    release
        .send(())
        .expect("the blocking read must still be waiting");
    assert_eq!(
        failure.exit_code, 8,
        "a stalled configuration must time out"
    );
    assert_eq!(
        failure.write_state, "not_posted",
        "loading must precede dispatch"
    );
}
