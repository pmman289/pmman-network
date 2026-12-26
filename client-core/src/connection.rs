use crate::{
    errors::{CoreError, Phase},
    platform::{
        DnsConfig, FirewallRule, OperationContext, P2pConfig, PlatformApiV1, RouteSpec,
        TunnelConfig,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    CleanupPending,
}

impl Default for ConnectionState {
    fn default() -> Self {
        Self::Disconnected
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectPlan {
    pub tunnel: Option<TunnelConfig>,
    pub routes: Vec<RouteSpec>,
    pub dns: Option<DnsConfig>,
    pub p2p: Option<P2pConfig>,
    /// These rules are best-effort. A firewall adapter failure is reported in
    /// `ConnectionReport::warnings` and never turns an otherwise usable
    /// tunnel into a failed connection.
    pub firewall_rules: Vec<FirewallRule>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectionReport {
    pub state: ConnectionState,
    pub warnings: Vec<CoreError>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Resources {
    tunnel_installed: bool,
    tunnel_started: bool,
    routes_installed: bool,
    routes_attempted: bool,
    dns_started: bool,
    p2p_started: bool,
    firewall_synced: bool,
}

/// Connection lifecycle with reverse-order rollback.  The service remains the
/// owner of authentication and snapshot storage; this type owns only the
/// platform resource ordering and failure semantics.
pub struct ConnectionOrchestrator<'a> {
    pub platform: PlatformApiV1<'a>,
    resources: Resources,
    state: ConnectionState,
}

impl<'a> ConnectionOrchestrator<'a> {
    pub fn new(platform: PlatformApiV1<'a>) -> Self {
        Self {
            platform,
            resources: Resources::default(),
            state: ConnectionState::Disconnected,
        }
    }

    pub fn state(&self) -> ConnectionState {
        self.state
    }

    pub fn connect(
        &mut self,
        plan: &ConnectPlan,
        ctx: &OperationContext<'_>,
    ) -> Result<ConnectionState, CoreError> {
        Ok(self.connect_with_report(plan, ctx)?.state)
    }

    pub fn connect_with_report(
        &mut self,
        plan: &ConnectPlan,
        ctx: &OperationContext<'_>,
    ) -> Result<ConnectionReport, CoreError> {
        match self.state {
            ConnectionState::Disconnected => {}
            ConnectionState::CleanupPending => {
                return Err(CoreError::new("cleanup_pending", Phase::Cleanup).retryable())
            }
            ConnectionState::Connected
            | ConnectionState::Connecting
            | ConnectionState::Disconnecting => {
                return Err(CoreError::new("connection_already_active", Phase::Prepare));
            }
        }
        self.state = ConnectionState::Connecting;
        let (result, warnings) = self.connect_inner(plan, ctx);
        if let Err(error) = result {
            let cleanup = self.rollback(ctx);
            if let Err(cleanup_error) = cleanup {
                self.state = ConnectionState::CleanupPending;
                return Err(
                    CoreError::new("connect_failed_cleanup_pending", Phase::Cleanup)
                        .retryable()
                        .source(format!("{}; original={}", cleanup_error.code, error.code)),
                );
            }
            self.state = ConnectionState::Disconnected;
            return Err(error);
        }
        self.state = ConnectionState::Connected;
        Ok(ConnectionReport {
            state: self.state,
            warnings,
        })
    }

    fn connect_inner(
        &mut self,
        plan: &ConnectPlan,
        ctx: &OperationContext<'_>,
    ) -> (Result<(), CoreError>, Vec<CoreError>) {
        let mut warnings = Vec::new();
        let result = self.connect_inner_impl(plan, ctx, &mut warnings);
        (result, warnings)
    }

    fn connect_inner_impl(
        &mut self,
        plan: &ConnectPlan,
        ctx: &OperationContext<'_>,
        warnings: &mut Vec<CoreError>,
    ) -> Result<(), CoreError> {
        ctx.check(Phase::Prepare)?;
        if !self.platform.capabilities.tunnel || !self.platform.capabilities.routes {
            return Err(CoreError::new(
                "platform_capability_missing",
                Phase::Prepare,
            ));
        }
        let tunnel = plan
            .tunnel
            .as_ref()
            .ok_or_else(|| CoreError::new("tunnel_config_missing", Phase::Prepare))?;
        self.platform.tunnel.install(tunnel, ctx)?;
        self.resources.tunnel_installed = true;
        self.platform.tunnel.start(ctx)?;
        self.resources.tunnel_started = true;
        self.platform
            .tunnel
            .wait_for_handshake(&tunnel.server_public_key, ctx)
            .map_err(|error| CoreError {
                phase: Phase::Tunnel,
                ..error
            })?;
        // Mark the attempt before calling the adapter. The adapter contract is
        // transactional, but this also cleans up adapters that had to add a
        // few OS routes before discovering an error.
        self.resources.routes_attempted = true;
        self.platform
            .routes
            .install(&plan.routes, ctx)
            .map_err(|error| CoreError {
                phase: Phase::Routes,
                ..error
            })?;
        self.resources.routes_installed = true;
        if let Some(dns) = &plan.dns {
            if !self.platform.capabilities.dns_proxy {
                return Err(CoreError::new("dns_capability_missing", Phase::Dns));
            }
            self.platform.dns.start(dns, ctx)?;
            self.resources.dns_started = true;
        }
        if let Some(p2p) = &plan.p2p {
            if !self.platform.capabilities.p2p {
                return Err(CoreError::new("p2p_capability_missing", Phase::P2p));
            }
            self.platform.p2p.start(p2p, ctx)?;
            self.resources.p2p_started = true;
        }
        if !plan.firewall_rules.is_empty() {
            if !self.platform.capabilities.firewall {
                warnings.push(CoreError::unsupported(Phase::Firewall));
            } else if let Err(error) = self.platform.firewall.sync(&plan.firewall_rules, ctx) {
                // A user's Windows firewall may be managed by policy. The
                // tunnel and mapping remain valid, so preserve the warning
                // separately for the UI/diagnostics.
                warnings.push(CoreError {
                    phase: Phase::Firewall,
                    ..error
                });
            } else {
                self.resources.firewall_synced = true;
            }
        }
        Ok(())
    }

    pub fn disconnect(&mut self, ctx: &OperationContext<'_>) -> Result<ConnectionState, CoreError> {
        if self.state == ConnectionState::Disconnected {
            return Ok(ConnectionState::Disconnected);
        }
        self.state = ConnectionState::Disconnecting;
        let result = self.rollback(ctx);
        if result.is_ok() {
            self.state = ConnectionState::Disconnected;
            Ok(self.state)
        } else {
            self.state = ConnectionState::CleanupPending;
            Err(result.unwrap_err())
        }
    }

    fn rollback(&mut self, ctx: &OperationContext<'_>) -> Result<(), CoreError> {
        let mut errors = Vec::new();
        if self.resources.firewall_synced {
            if let Err(error) = self.platform.firewall.clear(ctx) {
                errors.push(error);
            } else {
                self.resources.firewall_synced = false;
            }
        }
        if self.resources.p2p_started {
            if let Err(error) = self.platform.p2p.stop(ctx) {
                errors.push(error);
            } else {
                self.resources.p2p_started = false;
            }
        }
        if self.resources.dns_started {
            if let Err(error) = self.platform.dns.stop(ctx) {
                errors.push(error);
            } else {
                self.resources.dns_started = false;
            }
        }
        if self.resources.routes_attempted {
            if let Err(error) = self.platform.routes.clear_owned(ctx) {
                errors.push(error);
            } else {
                self.resources.routes_attempted = false;
                self.resources.routes_installed = false;
            }
        }
        if self.resources.tunnel_started {
            if let Err(error) = self.platform.tunnel.stop(ctx) {
                errors.push(error);
            } else {
                self.resources.tunnel_started = false;
            }
        }
        if self.resources.tunnel_installed {
            if let Err(error) = self.platform.tunnel.remove(ctx) {
                errors.push(error);
            } else {
                self.resources.tunnel_installed = false;
            }
        }
        // Keep flags for failed cleanup so a later idempotent disconnect can
        // retry the exact resources that remain owned by this orchestrator.
        if errors.is_empty() {
            Ok(())
        } else {
            Err(CoreError::new("resource_cleanup_failed", Phase::Cleanup)
                .retryable()
                .source(
                    errors
                        .into_iter()
                        .map(|error| error.code)
                        .collect::<Vec<_>>()
                        .join(","),
                ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{errors::CoreError, platform::*};
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        },
        time::{Duration, Instant},
    };

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<&'static str>>,
        fail_route: bool,
        fail_firewall: bool,
    }
    impl TunnelPort for Fake {
        fn install(&self, _: &TunnelConfig, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("install");
            Ok(())
        }
        fn start(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("start");
            Ok(())
        }
        fn wait_for_handshake(&self, _: &str, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("handshake");
            Ok(())
        }
        fn stop(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("stop");
            Ok(())
        }
        fn remove(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("remove");
            Ok(())
        }
    }
    impl RoutePort for Fake {
        fn install(&self, _: &[RouteSpec], _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("routes");
            if self.fail_route {
                Err(CoreError::new("route_failed", Phase::Routes))
            } else {
                Ok(())
            }
        }
        fn clear_owned(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("clear_routes");
            Ok(())
        }
    }
    impl ProbePort for Fake {
        fn probe(
            &self,
            endpoint: SocketAddr,
            mode: ProbeMode,
            _: &OperationContext<'_>,
        ) -> Result<ProbeResult, CoreError> {
            Ok(ProbeResult {
                endpoint,
                latency_ms: Some(1),
                mode,
            })
        }
        fn path_mtu(
            &self,
            endpoint: SocketAddr,
            _: &OperationContext<'_>,
        ) -> Result<MtuResult, CoreError> {
            Ok(MtuResult {
                path_mtu: Some(1500),
                tunnel_mtu: 1420,
                source: endpoint.to_string(),
            })
        }
    }
    impl DnsPort for Fake {
        fn start(&self, _: &DnsConfig, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("dns");
            Ok(())
        }
        fn stop(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("stop_dns");
            Ok(())
        }
    }
    impl FirewallPort for Fake {
        fn sync(&self, _: &[FirewallRule], _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("firewall");
            if self.fail_firewall {
                Err(CoreError::new("firewall_denied", Phase::Firewall))
            } else {
                Ok(())
            }
        }
        fn clear(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("clear_firewall");
            Ok(())
        }
    }
    impl P2pPort for Fake {
        fn start(&self, _: &P2pConfig, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("p2p");
            Ok(())
        }
        fn stop(&self, _: &OperationContext<'_>) -> Result<(), CoreError> {
            self.calls.lock().unwrap().push("stop_p2p");
            Ok(())
        }
    }
    impl CredentialStorePort for Fake {
        fn load(&self) -> Result<Option<(String, String)>, CoreError> {
            Ok(None)
        }
        fn save(&self, _: &str, _: &str) -> Result<(), CoreError> {
            Ok(())
        }
        fn clear(&self) -> Result<(), CoreError> {
            Ok(())
        }
    }
    impl DiagnosticsPort for Fake {
        fn event(&self, _: &str, _: &str, _: &[(&str, &str)]) {}
        fn upload(&self, _: &OperationContext<'_>) -> Result<String, CoreError> {
            Ok("id".into())
        }
    }
    impl ControlPlanePort for Fake {
        fn login(
            &self,
            _: &str,
            _: &str,
            _: &OperationContext<'_>,
        ) -> Result<ControlSession, CoreError> {
            unreachable!()
        }
        fn refresh(
            &self,
            session: &ControlSession,
            _: &OperationContext<'_>,
        ) -> Result<ControlSession, CoreError> {
            Ok(session.clone())
        }
        fn list_nodes(
            &self,
            _: &ControlSession,
            _: &OperationContext<'_>,
        ) -> Result<Vec<NodeCandidate>, CoreError> {
            Ok(Vec::new())
        }
        fn register(
            &self,
            _: &ControlSession,
            _: &DeviceRegistration,
            _: &OperationContext<'_>,
        ) -> Result<RegistrationResult, CoreError> {
            unreachable!()
        }
        fn heartbeat(
            &self,
            _: &ControlSession,
            _: &str,
            _: &OperationContext<'_>,
        ) -> Result<(), CoreError> {
            Ok(())
        }
        fn revoke(
            &self,
            _: &ControlSession,
            _: &str,
            _: &OperationContext<'_>,
        ) -> Result<(), CoreError> {
            Ok(())
        }
        fn upload_diagnostics(
            &self,
            _: &ControlSession,
            _: &OperationContext<'_>,
        ) -> Result<String, CoreError> {
            Ok("id".into())
        }
    }

    fn context(cancelled: &AtomicBool) -> OperationContext<'_> {
        OperationContext {
            deadline: Instant::now() + Duration::from_secs(2),
            cancelled,
        }
    }
    fn plan() -> ConnectPlan {
        ConnectPlan {
            tunnel: Some(TunnelConfig {
                name: "pmman".into(),
                private_key: "redacted".into(),
                address_v4: None,
                address_v6: None,
                endpoint: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 51820),
                server_public_key: "peer".into(),
                allowed_ips: vec![],
                mtu: 1280,
            }),
            routes: vec![],
            dns: None,
            p2p: None,
            firewall_rules: vec![],
        }
    }

    #[test]
    fn route_failure_rolls_back_started_resources_in_reverse_order() {
        let fake = Fake {
            fail_route: true,
            ..Default::default()
        };
        let api = PlatformApiV1 {
            capabilities: PlatformCapabilities {
                tunnel: true,
                routes: true,
                ..Default::default()
            },
            control_plane: &fake,
            tunnel: &fake,
            routes: &fake,
            probe: &fake,
            dns: &fake,
            firewall: &fake,
            p2p: &fake,
            credentials: &fake,
            diagnostics: &fake,
        };
        let mut orchestrator = ConnectionOrchestrator::new(api);
        let cancelled = AtomicBool::new(false);
        let error = orchestrator
            .connect(&plan(), &context(&cancelled))
            .unwrap_err();
        assert_eq!(error.phase, Phase::Routes);
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![
                "install",
                "start",
                "handshake",
                "routes",
                "clear_routes",
                "stop",
                "remove"
            ]
        );
        assert!(!cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn firewall_failure_is_a_warning_after_the_tunnel_is_connected() {
        let fake = Fake {
            fail_firewall: true,
            ..Default::default()
        };
        let api = PlatformApiV1 {
            capabilities: PlatformCapabilities {
                tunnel: true,
                routes: true,
                firewall: true,
                ..Default::default()
            },
            control_plane: &fake,
            tunnel: &fake,
            routes: &fake,
            probe: &fake,
            dns: &fake,
            firewall: &fake,
            p2p: &fake,
            credentials: &fake,
            diagnostics: &fake,
        };
        let mut orchestrator = ConnectionOrchestrator::new(api);
        let cancelled = AtomicBool::new(false);
        let mut plan = plan();
        plan.firewall_rules.push(FirewallRule {
            protocol: "TCP".into(),
            target_port: 443,
        });
        let report = orchestrator
            .connect_with_report(&plan, &context(&cancelled))
            .unwrap();
        assert_eq!(report.state, ConnectionState::Connected);
        assert_eq!(report.warnings[0].code, "firewall_denied");
    }

    #[test]
    fn repeated_connect_is_rejected_and_disconnect_is_idempotent() {
        let fake = Fake::default();
        let api = PlatformApiV1 {
            capabilities: PlatformCapabilities {
                tunnel: true,
                routes: true,
                ..Default::default()
            },
            control_plane: &fake,
            tunnel: &fake,
            routes: &fake,
            probe: &fake,
            dns: &fake,
            firewall: &fake,
            p2p: &fake,
            credentials: &fake,
            diagnostics: &fake,
        };
        let mut orchestrator = ConnectionOrchestrator::new(api);
        let cancelled = AtomicBool::new(false);
        let ctx = context(&cancelled);
        assert_eq!(
            orchestrator.connect(&plan(), &ctx).unwrap(),
            ConnectionState::Connected
        );
        assert_eq!(
            orchestrator.connect(&plan(), &ctx).unwrap_err().code,
            "connection_already_active"
        );
        assert_eq!(
            orchestrator.disconnect(&ctx).unwrap(),
            ConnectionState::Disconnected
        );
        assert_eq!(
            orchestrator.disconnect(&ctx).unwrap(),
            ConnectionState::Disconnected
        );
    }
}
