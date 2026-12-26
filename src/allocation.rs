// Native allocation errors, propagated before constructing Ruby exceptions.

use alloc::collections::TryReserveError;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AllocationError {
    CapacityOverflow,
    AllocationFailed,
}

impl From<TryReserveError> for AllocationError {
    fn from(_: TryReserveError) -> Self {
        Self::AllocationFailed
    }
}

pub(crate) type AllocationResult<T> = Result<T, AllocationError>;
