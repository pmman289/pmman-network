//! The node registry is the durable owner of old gateway addresses. Settings,
//! self-reports, and ACKs are published only after committing the same document.
use super::*;
use address_pools::gateway_addresses;
use gateway_transition::MAX_RETIRING_GATEWAYS;

impl Node {
    pub(crate) fn reserved_gateways(&self) -> impl Iterator<Item = IpAddr> + '_ {
        gateway_addresses(&self.network)
            .chain(self.network_override.iter().flat_map(gateway_addresses))
            .chain(self.pending_gateways().iter().copied())
    }

    pub(crate) fn pending_gateways(&self) -> &[IpAddr] {
        self.gateway_transition
            .as_ref()
            .map_or(&[], |change| change.retiring.as_slice())
    }

    pub(super) fn gateway_wait_message(&self) -> &'static str {
        if self.gateway_protocol != GATEWAY_PROTOCOL {
            "旧版节点不能确认网关迁移。请管理员升级并启用节点，等待旧网关地址回收后再连接"
        } else {
            "节点正在迁移网关地址，暂时不能接入。请等待节点确认后重试"
        }
    }

    /// Each host can be in many snapshots while a node is disconnected.
    /// Preserve all possibly installed hosts, including interrupted changes,
    /// but never send the new target itself as a deletion candidate.
    pub(super) fn plan_gateways(
        &self,
        devices: &HashMap<Uuid, Device>,
        desired: &NodeNetworkConfig,
        legacy_bootstrap: Option<&NodeRegistrationRequest>,
    ) -> Result<Option<GatewayTransition>, String> {
        let previous = self.network_override.as_ref().unwrap_or(&self.network);
        // The client keeps the DNS and gateway from its original configuration
        // through renewals. A published device is already active while waiting
        // for the first kernel install ACK. Keep the devices lock until commit.
        let replaces_host = gateway_addresses(previous)
            .any(|old| !gateway_addresses(desired).any(|target| target == old));
        if replaces_host
            && devices
                .values()
                .any(|d| d.status == "active" && d.belongs_to_node(&self.node_id))
        {
            return Err("节点仍有活动连接或正在安装的设备。请先单独关闭“允许客户端连接”并保存，撤销现有连接后再迁移网关。待节点确认旧地址已回收后重新开放接入".into());
        }
        for (family, before, after) in [
            (4, &previous.gateway_ipv4, &desired.gateway_ipv4),
            (6, &previous.gateway_ipv6, &desired.gateway_ipv6),
        ] {
            if before.is_some() && after.is_none() {
                return Err(format!(
                    "已配置的 IPv{family} 网关不能直接清空，请填写新的 IPv{family} 网关地址进行迁移"
                ));
            }
        }
        let mut retiring: Vec<_> = self
            .reserved_gateways()
            .chain(
                legacy_bootstrap
                    .into_iter()
                    .flat_map(|r| gateway_addresses(&r.network)),
            )
            .filter(|ip| !ip.is_unspecified() && !ip.is_multicast())
            .filter(|ip| !gateway_addresses(desired).any(|target| target == *ip))
            .collect();
        retiring.sort_unstable();
        retiring.dedup();
        if retiring.is_empty() {
            return Ok(None);
        }
        let upgrading = legacy_bootstrap.is_some_and(|r| r.gateway_protocol == GATEWAY_PROTOCOL);
        let limit = if upgrading {
            MAX_RETIRING_GATEWAYS
        } else {
            (MAX_RETIRING_GATEWAYS - 2).max(self.pending_gateways().len())
        };
        if retiring.len() > limit {
            return Err("待回收网关地址过多，请先启用并升级节点，等待地址迁移确认".into());
        }
        if previous.gateway_ipv4 == desired.gateway_ipv4
            && previous.gateway_ipv6 == desired.gateway_ipv6
            && self.pending_gateways() == retiring
        {
            return Ok(self.gateway_transition.clone());
        }
        Ok(Some(GatewayTransition {
            id: Uuid::new_v4(),
            retiring,
        }))
    }

    pub(super) fn invalidate_gateway_ack(&mut self) {
        if let Some(change) = &mut self.gateway_transition {
            change.id = Uuid::new_v4();
        }
    }

    pub(super) fn confirms_gateway(&self, input: &NodeHeartbeatRequest) -> bool {
        self.gateway_protocol == GATEWAY_PROTOCOL
            && input.cleanup_ok
            && !input.cleanup_only
            && input.errors.is_empty()
            && input.port_forward_errors.is_empty()
            && self
                .gateway_transition
                .as_ref()
                .is_some_and(|change| input.applied_gateway_transition == Some(change.id))
    }
}
