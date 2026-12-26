use crate::platform::FirewallRule;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardTarget {
    pub protocol: String,
    pub target_port: u16,
    pub state: String,
}

pub fn desired_firewall_rules(forwards: &[ForwardTarget]) -> Vec<FirewallRule> {
    let mut unique = BTreeSet::new();
    for forward in forwards {
        if matches!(forward.state.as_str(), "pending" | "applying" | "active") {
            unique.insert((forward.protocol.to_ascii_uppercase(), forward.target_port));
        }
    }
    unique
        .into_iter()
        .map(|(protocol, target_port)| FirewallRule {
            protocol,
            target_port,
        })
        .collect()
}
