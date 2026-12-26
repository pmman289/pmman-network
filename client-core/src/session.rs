use crate::{
    errors::{CoreError, Phase},
    platform::OperationContext,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionState {
    pub user_id: String,
    pub username: String,
    pub token_epoch: u64,
}

pub fn ensure_current(ctx: &OperationContext<'_>) -> Result<(), CoreError> {
    ctx.check(Phase::ControlPlane)
}

pub fn should_retry_auth(status: u16) -> bool {
    status == 401
}
