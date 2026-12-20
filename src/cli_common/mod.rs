//! Share CLI grammar, timeout parsing and signal handling across commands.

pub(crate) mod duration;
pub(crate) mod early_mode;
#[cfg(test)]
pub(crate) mod metrics;

/// Resolve when the caller cancels: Ctrl-C, or a termination signal.
///
/// If a handler cannot be installed the signal's default action still ends
/// the process, so that source simply never resolves here.
pub(crate) async fn cancellation() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = interrupt => {}
        () = termination() => {}
    }
}

/// Resolve on `SIGTERM`, which supervisors send to stop a child.
#[cfg(unix)]
async fn termination() {
    use tokio::signal::unix::{SignalKind, signal};

    match signal(SignalKind::terminate()) {
        Ok(mut stream) => {
            stream.recv().await;
        }
        Err(_) => std::future::pending::<()>().await,
    }
}

/// Platforms without `SIGTERM` are cancelled by Ctrl-C alone.
#[cfg(not(unix))]
async fn termination() {
    std::future::pending::<()>().await;
}
