use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrafficCounters {
    pub node_tx_bytes: u64,
    pub node_rx_bytes: u64,
    pub direct_tx_bytes: u64,
    pub direct_rx_bytes: u64,
    pub relay_tx_bytes: u64,
    pub relay_rx_bytes: u64,
}

impl TrafficCounters {
    pub fn saturating_delta(self, previous: Self) -> Self {
        Self {
            node_tx_bytes: self.node_tx_bytes.saturating_sub(previous.node_tx_bytes),
            node_rx_bytes: self.node_rx_bytes.saturating_sub(previous.node_rx_bytes),
            direct_tx_bytes: self
                .direct_tx_bytes
                .saturating_sub(previous.direct_tx_bytes),
            direct_rx_bytes: self
                .direct_rx_bytes
                .saturating_sub(previous.direct_rx_bytes),
            relay_tx_bytes: self.relay_tx_bytes.saturating_sub(previous.relay_tx_bytes),
            relay_rx_bytes: self.relay_rx_bytes.saturating_sub(previous.relay_rx_bytes),
        }
    }
}
