//! A short-lived, versioned part of the node heartbeat. The desired addresses
//! are in the accompanying network snapshot. Never echo all DNS and route data
//! to acknowledge the retirement of a few gateway hosts.
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use uuid::Uuid;

pub(crate) const GATEWAY_PROTOCOL: u8 = 1;
// Leave two slots for legacy bootstrap addresses discovered during an
// upgrade, even when the operator has filled the offline history.
pub(crate) const MAX_RETIRING_GATEWAYS: usize = 32 + 2;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct GatewayTransition {
    pub(crate) id: Uuid,
    pub(crate) retiring: Vec<IpAddr>,
}
