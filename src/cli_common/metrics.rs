//! Collect invocation-local metrics for watch and reply tests.

use metrics_util::debugging::{DebugValue, DebuggingRecorder};

/// Test support: the labels of every series named `name` that `run`
/// records, with a counter's value or a histogram's number of samples,
/// captured by a recorder local to the test.
pub(crate) async fn recorded<F: Future>(
    name: &str,
    run: impl FnOnce() -> F,
) -> Vec<(Vec<String>, u64)> {
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    {
        let _recording = metrics::set_default_local_recorder(&recorder);
        run().await;
    }
    let counted = snapshotter.snapshot().into_vec().into_iter();
    counted
        .filter_map(|(key, _, _, value)| match value {
            _ if key.key().name() != name => None,
            DebugValue::Counter(count) => Some((labels_of(&key), count)),
            DebugValue::Histogram(samples) => Some((
                labels_of(&key),
                u64::try_from(samples.len()).unwrap_or(u64::MAX),
            )),
            DebugValue::Gauge(_) => None,
        })
        .collect()
}

/// Test support: `key`'s labels as `name=value` strings.
fn labels_of(key: &metrics_util::CompositeKey) -> Vec<String> {
    key.key()
        .labels()
        .map(|label| format!("{}={}", label.key(), label.value()))
        .collect()
}
