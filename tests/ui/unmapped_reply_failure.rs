//! A new failure category must require a production exit-code arm.

mod reply {
    //! Supply the domain categories expected by the production adapter.
    pub(crate) mod outcome {
        //! Add one future category to the current domain surface.
        #[derive(Clone, Copy)]
        pub(crate) enum FailureClass {
            Usage,
            Authentication,
            TargetUnavailable,
            OutcomeUnverified,
            RateLimited,
            UpstreamUnavailable,
            Timeout,
            Interrupted,
            Failed,
            FutureCategory,
        }
    }
}

#[path = "../../src/reply/entry/exit_code.rs"]
mod exit_code;

fn main() {}
