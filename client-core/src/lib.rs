//! Platform-independent client domain and orchestration layer.
//!
//! This crate deliberately contains no operating-system, GUI, process,
//! socket, registry, service-manager, or filesystem integration.  Concrete
//! clients provide those capabilities through the ports in [`platform`].

pub mod connection;
pub mod connection_retry;
pub mod diagnostics;
pub mod dns;
pub mod errors;
pub mod mtu;
pub mod p2p;
pub mod platform;
pub mod port_forward;
pub mod routing;
pub mod session;
pub mod split_routes;

pub use errors::{CoreError, Phase};
pub use platform::{OperationContext, PlatformApiV1, PlatformCapabilities};
