//! Check fallback announcements independently of the reducer's transport history.

use super::{
    Input, StreamLoss, StreamPolicy, StreamSignal, Transport, answer, pending, reads, started,
};
use proptest::prelude::*;

proptest! {
    #[test]
    fn generated_transitions_report_each_entry_to_polling(
        signals in prop::collection::vec(0u8..4, 0..80),
    ) {
        let (mut state, _) = started(StreamPolicy::Preferred);
        let mut attachments = 0u32;
        let mut polling = false;
        // Include a completed read, a changed loss reason and a reconnection
        // even in the smallest counterexample.
        for choice in [0, 1, 2, 0, 1].into_iter().chain(signals) {
            let signal = match choice {
                0 => StreamSignal::Attached,
                1 => StreamSignal::Detached(StreamLoss::Disconnected),
                2 => StreamSignal::Unavailable(StreamLoss::NotEnabled),
                _ => StreamSignal::Hint,
            };
            let expected = match signal {
                StreamSignal::Attached => {
                    attachments += 1;
                    polling = false;
                    None
                }
                StreamSignal::Detached(reason) | StreamSignal::Unavailable(reason) => {
                    let entering = !polling;
                    polling = true;
                    entering.then_some((reason, attachments))
                }
                StreamSignal::Hint => None,
            };
            let (effects, fallback) = state.step_with_fallback(Input::Stream(signal));
            prop_assert_eq!(fallback, expected, "only entry to polling emits a fallback");
            if reads(&effects) {
                answer(&mut state, &effects, pending());
            }
            let (transport, total) = state.transport_summary();
            prop_assert_eq!(total, attachments, "count every attachment");
            prop_assert_eq!(transport == Transport::Poll, polling, "follow the adapter signal");
        }
    }
}
