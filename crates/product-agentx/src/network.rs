use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InterconnectProvider {
    HeadscaleWireguard,
    TailscaleSaas,
    WireguardNative,
    Ipsec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    MacOperator,
    AgentnetServer01,
    TencentCloud,
    Aliyun,
    CustomerServer,
    EdgeNode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InterconnectPeerStatus {
    Online,
    Degraded,
    Offline,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ServicePortPolicy {
    pub service: String,
    pub protocol: String,
    pub port: u16,
    pub allowed_peer_roles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InterconnectPeer {
    pub peer_id: String,
    pub asset_kind: AssetKind,
    pub role: String,
    pub endpoint: Option<String>,
    pub tunnel_ips: Vec<String>,
    pub allowed_routes: Vec<String>,
    pub allowed_services: Vec<ServicePortPolicy>,
    pub status: InterconnectPeerStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InterconnectFabric {
    pub fabric_id: String,
    pub provider: InterconnectProvider,
    pub peers: Vec<InterconnectPeer>,
    pub default_public_ingress: String,
    pub audit_required: bool,
    pub rollback_strategy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InterconnectStatusCheck {
    pub peer_id: String,
    pub peer_online: bool,
    pub endpoint_reachable: bool,
    pub tunnel_active: bool,
    pub allowed_routes_ok: bool,
    pub service_port_policy_ok: bool,
    pub status: InterconnectPeerStatus,
    pub blockers: Vec<String>,
}

pub fn first_version_provider() -> InterconnectProvider {
    InterconnectProvider::HeadscaleWireguard
}

pub fn standard_service_port_policy() -> Vec<ServicePortPolicy> {
    vec![
        ServicePortPolicy {
            service: "enterprise_os_api".to_string(),
            protocol: "tcp".to_string(),
            port: 18082,
            allowed_peer_roles: vec!["operator".to_string(), "fleet_node".to_string()],
        },
        ServicePortPolicy {
            service: "agentx_command_poll".to_string(),
            protocol: "tcp".to_string(),
            port: 18082,
            allowed_peer_roles: vec!["fleet_node".to_string()],
        },
        ServicePortPolicy {
            service: "ssh_overlay_only".to_string(),
            protocol: "tcp".to_string(),
            port: 22,
            allowed_peer_roles: vec!["operator".to_string()],
        },
        ServicePortPolicy {
            service: "receipt_upload".to_string(),
            protocol: "tcp".to_string(),
            port: 18082,
            allowed_peer_roles: vec!["fleet_node".to_string(), "customer_server".to_string()],
        },
    ]
}

pub fn standard_agentnet_fabric(peers: Vec<InterconnectPeer>) -> InterconnectFabric {
    InterconnectFabric {
        fabric_id: "agentnet-headscale-wireguard-v1".to_string(),
        provider: first_version_provider(),
        peers,
        default_public_ingress: "deny_unless_declared".to_string(),
        audit_required: true,
        rollback_strategy: "revoke_peer_routes_restore_firewall_snapshot".to_string(),
    }
}

pub fn evaluate_peer_status(peer: &InterconnectPeer) -> InterconnectStatusCheck {
    let peer_online = peer.status == InterconnectPeerStatus::Online;
    let endpoint_reachable = peer
        .endpoint
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let tunnel_active = !peer.tunnel_ips.is_empty();
    let allowed_routes_ok = !peer.allowed_routes.is_empty();
    let service_port_policy_ok = service_policy_is_scoped(&peer.allowed_services);
    let mut blockers = Vec::new();
    if !peer_online {
        blockers.push("peer_not_online".to_string());
    }
    if !endpoint_reachable {
        blockers.push("missing_endpoint".to_string());
    }
    if !tunnel_active {
        blockers.push("missing_tunnel_ip".to_string());
    }
    if !allowed_routes_ok {
        blockers.push("missing_allowed_routes".to_string());
    }
    if !service_port_policy_ok {
        blockers.push("service_port_policy_not_scoped".to_string());
    }
    let status = if blockers.is_empty() {
        InterconnectPeerStatus::Online
    } else if blockers
        .iter()
        .any(|item| item == "service_port_policy_not_scoped")
    {
        InterconnectPeerStatus::Blocked
    } else if peer_online {
        InterconnectPeerStatus::Degraded
    } else {
        InterconnectPeerStatus::Offline
    };

    InterconnectStatusCheck {
        peer_id: peer.peer_id.clone(),
        peer_online,
        endpoint_reachable,
        tunnel_active,
        allowed_routes_ok,
        service_port_policy_ok,
        status,
        blockers,
    }
}

pub fn service_policy_is_scoped(policies: &[ServicePortPolicy]) -> bool {
    if policies.is_empty() {
        return false;
    }
    policies.iter().all(|policy| {
        policy.port > 0
            && !policy.service.trim().is_empty()
            && !policy.allowed_peer_roles.is_empty()
            && !policy
                .allowed_peer_roles
                .iter()
                .any(|role| role.trim().is_empty() || role == "*")
    })
}

pub fn fabric_allowed_service_names(fabric: &InterconnectFabric) -> Vec<String> {
    let mut services = BTreeSet::new();
    for peer in &fabric.peers {
        for policy in &peer.allowed_services {
            services.insert(policy.service.clone());
        }
    }
    services.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn online_peer(peer_id: &str, asset_kind: AssetKind, role: &str) -> InterconnectPeer {
        InterconnectPeer {
            peer_id: peer_id.to_string(),
            asset_kind,
            role: role.to_string(),
            endpoint: Some(format!("{peer_id}.agentnet.internal:41641")),
            tunnel_ips: vec!["100.64.0.10".to_string()],
            allowed_routes: vec!["100.64.0.0/10".to_string()],
            allowed_services: standard_service_port_policy(),
            status: InterconnectPeerStatus::Online,
        }
    }

    #[test]
    fn first_version_interconnect_provider_is_headscale_wireguard() {
        assert_eq!(
            first_version_provider(),
            InterconnectProvider::HeadscaleWireguard
        );
    }

    #[test]
    fn standard_fabric_models_mac_server_and_cloud_assets() {
        let fabric = standard_agentnet_fabric(vec![
            online_peer("mac-operator", AssetKind::MacOperator, "operator"),
            online_peer(
                "example-server-01",
                AssetKind::AgentnetServer01,
                "fleet_node",
            ),
            online_peer("tencent-cloud-sg", AssetKind::TencentCloud, "cloud_node"),
            online_peer("aliyun-cn", AssetKind::Aliyun, "cloud_node"),
            online_peer(
                "customer-node-01",
                AssetKind::CustomerServer,
                "customer_server",
            ),
        ]);

        assert_eq!(fabric.provider, InterconnectProvider::HeadscaleWireguard);
        assert_eq!(fabric.default_public_ingress, "deny_unless_declared");
        assert!(fabric.audit_required);
        assert!(fabric_allowed_service_names(&fabric)
            .iter()
            .any(|service| service == "enterprise_os_api"));
    }

    #[test]
    fn peer_status_check_blocks_unscoped_service_policy() {
        let mut peer = online_peer(
            "example-server-01",
            AssetKind::AgentnetServer01,
            "fleet_node",
        );
        peer.allowed_services[0].allowed_peer_roles = vec!["*".to_string()];

        let check = evaluate_peer_status(&peer);
        assert_eq!(check.status, InterconnectPeerStatus::Blocked);
        assert!(check
            .blockers
            .iter()
            .any(|blocker| blocker == "service_port_policy_not_scoped"));
    }

    #[test]
    fn peer_status_check_marks_missing_tunnel_as_degraded() {
        let mut peer = online_peer(
            "customer-node-01",
            AssetKind::CustomerServer,
            "customer_server",
        );
        peer.tunnel_ips.clear();

        let check = evaluate_peer_status(&peer);
        assert_eq!(check.status, InterconnectPeerStatus::Degraded);
        assert!(check
            .blockers
            .iter()
            .any(|blocker| blocker == "missing_tunnel_ip"));
    }
}
