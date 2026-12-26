use crate::errors::{CoreError, Phase};
use std::{
    net::SocketAddr,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

/// Cancellation and deadline state passed to every blocking platform call.
/// The core never assumes a particular async runtime.
#[derive(Debug)]
pub struct OperationContext<'a> {
    pub deadline: Instant,
    pub cancelled: &'a AtomicBool,
}

impl<'a> OperationContext<'a> {
    pub fn check(&self, phase: Phase) -> Result<(), CoreError> {
        if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(CoreError::cancelled(phase));
        }
        if Instant::now() >= self.deadline {
            return Err(CoreError::timeout(phase));
        }
        Ok(())
    }

    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub tunnel: bool,
    pub routes: bool,
    pub probe: bool,
    pub dns_proxy: bool,
    pub firewall: bool,
    pub p2p: bool,
    pub credentials: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TunnelConfig {
    pub name: String,
    pub private_key: String,
    pub address_v4: Option<String>,
    pub address_v6: Option<String>,
    pub endpoint: SocketAddr,
    pub server_public_key: String,
    pub allowed_ips: Vec<String>,
    pub mtu: u16,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct RouteSpec {
    pub cidr: String,
    pub metric: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeResult {
    pub endpoint: SocketAddr,
    pub latency_ms: Option<u64>,
    pub mode: ProbeMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeMode {
    Udp,
    Icmp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtuResult {
    pub path_mtu: Option<u16>,
    pub tunnel_mtu: u16,
    pub source: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TunnelTraffic {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsConfig {
    pub node_servers: Vec<String>,
    pub local_servers: Vec<String>,
    pub split_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct P2pConfig {
    pub device_id: String,
    pub public_key: String,
    pub node_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct P2pPeerState {
    pub peer_id: String,
    pub path: String,
    pub connected: bool,
    pub traffic: TunnelTraffic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlSession {
    pub user_id: String,
    pub username: String,
    pub token: String,
    pub token_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeCandidate {
    pub entry_id: String,
    pub physical_node_id: String,
    pub name: String,
    pub endpoint: String,
    pub probe_endpoint: String,
    pub healthy: bool,
    pub latency_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRegistration {
    pub node_id: String,
    pub entry_id: Option<String>,
    pub public_key: String,
    pub ipv4_mode: String,
    pub ipv6_mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistrationResult {
    pub device_id: String,
    pub config_version: u64,
    pub server_public_key: String,
    pub endpoint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirewallRule {
    pub protocol: String,
    pub target_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortForwardSummary {
    pub forward_id: String,
    pub state: String,
    pub protocol: String,
    pub public_port: u16,
    pub target_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub available: bool,
    pub download_url: Option<String>,
}

/// The platform ports used by the core connection lifecycle.  Implementors
/// must keep each method bounded by `OperationContext::remaining()`.
pub trait TunnelPort: Send + Sync {
    fn install(&self, config: &TunnelConfig, ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn start(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn wait_for_handshake(
        &self,
        peer_public_key: &str,
        ctx: &OperationContext<'_>,
    ) -> Result<(), CoreError>;
    fn stop(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn remove(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;

    fn traffic(&self, _ctx: &OperationContext<'_>) -> Result<TunnelTraffic, CoreError> {
        Err(CoreError::unsupported(Phase::Tunnel))
    }
}

pub trait RoutePort: Send + Sync {
    fn install(&self, routes: &[RouteSpec], ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn clear_owned(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;

    fn owned(&self) -> Vec<RouteSpec> {
        Vec::new()
    }
}

pub trait ProbePort: Send + Sync {
    fn probe(
        &self,
        endpoint: SocketAddr,
        mode: ProbeMode,
        ctx: &OperationContext<'_>,
    ) -> Result<ProbeResult, CoreError>;
    fn path_mtu(
        &self,
        endpoint: SocketAddr,
        ctx: &OperationContext<'_>,
    ) -> Result<MtuResult, CoreError>;

    fn physical_egress(
        &self,
        _endpoint: SocketAddr,
        _ctx: &OperationContext<'_>,
    ) -> Result<Option<SocketAddr>, CoreError> {
        Err(CoreError::unsupported(Phase::Probe))
    }
}

pub trait DnsPort: Send + Sync {
    fn start(&self, config: &DnsConfig, ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn stop(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;

    fn local_servers(&self) -> Result<Vec<String>, CoreError> {
        Err(CoreError::unsupported(Phase::Dns))
    }
}

pub trait FirewallPort: Send + Sync {
    fn sync(&self, rules: &[FirewallRule], ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn clear(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;
}

pub trait P2pPort: Send + Sync {
    fn start(&self, config: &P2pConfig, ctx: &OperationContext<'_>) -> Result<(), CoreError>;
    fn stop(&self, ctx: &OperationContext<'_>) -> Result<(), CoreError>;

    fn peers(&self) -> Result<Vec<P2pPeerState>, CoreError> {
        Err(CoreError::unsupported(Phase::P2p))
    }
}

pub trait CredentialStorePort: Send + Sync {
    fn load(&self) -> Result<Option<(String, String)>, CoreError>;
    fn save(&self, username: &str, password: &str) -> Result<(), CoreError>;
    fn clear(&self) -> Result<(), CoreError>;
}

pub trait DiagnosticsPort: Send + Sync {
    fn event(&self, category: &str, event: &str, fields: &[(&str, &str)]);
    fn upload(&self, ctx: &OperationContext<'_>) -> Result<String, CoreError>;

    fn rotate(&self) -> Result<(), CoreError> {
        Ok(())
    }
}

pub trait ControlPlanePort: Send + Sync {
    fn login(
        &self,
        username: &str,
        password: &str,
        ctx: &OperationContext<'_>,
    ) -> Result<ControlSession, CoreError>;
    fn refresh(
        &self,
        session: &ControlSession,
        ctx: &OperationContext<'_>,
    ) -> Result<ControlSession, CoreError>;
    fn list_nodes(
        &self,
        session: &ControlSession,
        ctx: &OperationContext<'_>,
    ) -> Result<Vec<NodeCandidate>, CoreError>;
    fn register(
        &self,
        session: &ControlSession,
        request: &DeviceRegistration,
        ctx: &OperationContext<'_>,
    ) -> Result<RegistrationResult, CoreError>;
    fn heartbeat(
        &self,
        session: &ControlSession,
        device_id: &str,
        ctx: &OperationContext<'_>,
    ) -> Result<(), CoreError>;
    fn revoke(
        &self,
        session: &ControlSession,
        device_id: &str,
        ctx: &OperationContext<'_>,
    ) -> Result<(), CoreError>;
    fn upload_diagnostics(
        &self,
        session: &ControlSession,
        ctx: &OperationContext<'_>,
    ) -> Result<String, CoreError>;

    fn list_port_forwards(
        &self,
        _session: &ControlSession,
        _ctx: &OperationContext<'_>,
    ) -> Result<Vec<PortForwardSummary>, CoreError> {
        Err(CoreError::unsupported(Phase::ControlPlane))
    }

    fn create_port_forward(
        &self,
        _session: &ControlSession,
        _protocol: &str,
        _target_port: u16,
        _ctx: &OperationContext<'_>,
    ) -> Result<PortForwardSummary, CoreError> {
        Err(CoreError::unsupported(Phase::ControlPlane))
    }

    fn release_port_forward(
        &self,
        _session: &ControlSession,
        _forward_id: &str,
        _ctx: &OperationContext<'_>,
    ) -> Result<(), CoreError> {
        Err(CoreError::unsupported(Phase::ControlPlane))
    }

    fn update(&self, _ctx: &OperationContext<'_>) -> Result<UpdateInfo, CoreError> {
        Err(CoreError::unsupported(Phase::ControlPlane))
    }
}

/// Explicit dependency bundle used by the core orchestration layer.  Keeping
/// this bundle separate from `service::ServiceState` makes future Linux and
/// Android composition roots independent from Windows globals.
pub struct PlatformApiV1<'a> {
    pub capabilities: PlatformCapabilities,
    pub control_plane: &'a dyn ControlPlanePort,
    pub tunnel: &'a dyn TunnelPort,
    pub routes: &'a dyn RoutePort,
    pub probe: &'a dyn ProbePort,
    pub dns: &'a dyn DnsPort,
    pub firewall: &'a dyn FirewallPort,
    pub p2p: &'a dyn P2pPort,
    pub credentials: &'a dyn CredentialStorePort,
    pub diagnostics: &'a dyn DiagnosticsPort,
}
