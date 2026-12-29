//! Exhaustive process status policy for reply failure categories.

use crate::reply::outcome::FailureClass;

/// Only this adapter assigns process status values to domain categories.
pub(super) fn exit_code(class: FailureClass) -> u8 {
    match class {
        FailureClass::Usage => 2,
        FailureClass::Authentication => 3,
        FailureClass::TargetUnavailable => 4,
        FailureClass::OutcomeUnverified => 5,
        FailureClass::RateLimited => 6,
        FailureClass::UpstreamUnavailable => 7,
        FailureClass::Timeout => 8,
        FailureClass::Interrupted => 130,
        FailureClass::Failed => 1,
    }
}
