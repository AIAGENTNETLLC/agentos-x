use crate::registration::AgentRole;
use crate::platform::{
    PlatformClient, PlatformDeliveryHandoffRequest, PlatformDeliveryHandoffResponse,
    PlatformEndpoint, PlatformError,
};
use chrono::{DateTime, Utc};
use kernel_contracts::SellableProductLine;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductLine {
    EnterpriseOS,
    IM,
    ECOMM,
}

impl ProductLine {
    pub fn all() -> Vec<Self> {
        vec![Self::EnterpriseOS, Self::IM, Self::ECOMM]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::EnterpriseOS => "ENTERPRISE_OS",
            Self::IM => "IM",
            Self::ECOMM => "ECOMM",
        }
    }

    pub fn sellable_product_line(&self) -> SellableProductLine {
        match self {
            Self::EnterpriseOS => SellableProductLine::EnterpriseOs,
            Self::IM => SellableProductLine::Im,
            Self::ECOMM => SellableProductLine::Ecomm,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryEndpoint {
    pub product: ProductLine,
    pub api_base_url: String,
    pub auth_type: DeliveryAuthType,
    pub credential_ref: String,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub environment: DeliveryEnvironment,
    pub bound_at: DateTime<Utc>,
    pub status: LocalDeliveryStatus,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub receipt_id: Option<String>,
    #[serde(default)]
    pub remote_context: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryAuthType {
    ApiKey,
    OAuth2,
    Token,
    Certificate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryEnvironment {
    Development,
    Staging,
    Production,
}

/// AgentX 运行时本地维护的 delivery 状态机。
///
/// 与 `kernel_license::DeliveryBindingStatus`（仅 `Bound`/`Rejected`，跨产品握手协议）
/// 区分：本地额外承载 `Unbound`/`Pending`/`Failed`/`Revoked` 等运行时阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocalDeliveryStatus {
    Unbound,
    Pending,
    Bound,
    Failed,
    Revoked,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryProfile {
    pub agin: String,
    pub version: String,
    pub bindings: Vec<DeliveryEndpoint>,
    pub default_product: Option<ProductLine>,
    pub delivery_mode: DeliveryMode,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    SingleProduct,
    MultiProduct,
    Agnostic,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EnterpriseOSDeliveryConfig {
    pub organization_id: String,
    pub fleet_id: Option<String>,
    pub api_endpoint: String,
    pub auth_token_ref: String,
    pub task_poll_interval_ms: u64,
    pub command_endpoint: String,
    pub event_webhook: Option<String>,
    pub role: AgentRole,
}

/// 向后兼容别名（B1 单一来源后已废弃，保留导出以便外部消费方过渡）。
#[deprecated(note = "use crate::registration::AgentRole instead")]
pub type EnterpriseAgentRole = AgentRole;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct IMDeliveryConfig {
    pub organization_id: String,
    pub user_id: Option<String>,
    pub api_endpoint: String,
    pub auth_token_ref: String,
    pub presence_mode: IMPresenceMode,
    pub message_endpoint: String,
    pub notification_endpoint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IMPresenceMode {
    AlwaysOnline,
    OnDemand,
    Scheduled,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ECOMMDeliveryConfig {
    pub merchant_id: String,
    pub platform_id: Option<String>,
    pub api_endpoint: String,
    pub auth_token_ref: String,
    pub store_scope: ECOMMStoreScope,
    pub order_endpoint: String,
    pub product_endpoint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ECOMMStoreScope {
    SingleStore,
    MultiStore,
    Platform,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryHandoffResult {
    pub request_id: String,
    pub product: ProductLine,
    pub success: bool,
    pub binding_id: Option<String>,
    pub credential_ref: Option<String>,
    pub context: Option<serde_json::Value>,
    pub error: Option<String>,
    pub handed_off_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct LocalDeliveryHandoffReceipt {
    pub product: String,
    pub accepted: bool,
    pub status: String,
    pub request_id: String,
    pub receipt_id: String,
    pub binding_id: String,
    pub organization_id: String,
    #[serde(default)]
    pub fleet_id: Option<String>,
    pub api_endpoint: String,
    pub credential_ref: String,
    #[serde(default)]
    pub remote_context: Option<serde_json::Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("delivery profile not found: {0}")]
    NotFound(String),
    #[error("binding failed for {product_label}: {reason}")]
    BindingFailed {
        product_label: String,
        reason: String,
    },
    #[error("already bound to {0}")]
    AlreadyBound(String),
    #[error("not bound to {0}")]
    NotBound(String),
    #[error("handoff failed: {0}")]
    HandoffFailed(String),
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub trait DeliveryPlatformClient: Send + Sync {
    fn handoff(
        &self,
        endpoint: &PlatformEndpoint,
        request: &PlatformDeliveryHandoffRequest,
        auth_token: &str,
    ) -> Result<PlatformDeliveryHandoffResponse, PlatformError>;
}

pub struct HttpDeliveryPlatformClient {
    storage_path: PathBuf,
}

impl HttpDeliveryPlatformClient {
    pub fn new(storage_path: PathBuf) -> Self {
        Self { storage_path }
    }
}

impl DeliveryPlatformClient for HttpDeliveryPlatformClient {
    fn handoff(
        &self,
        endpoint: &PlatformEndpoint,
        request: &PlatformDeliveryHandoffRequest,
        auth_token: &str,
    ) -> Result<PlatformDeliveryHandoffResponse, PlatformError> {
        PlatformClient::new(self.storage_path.clone())
            .delivery_handoff(endpoint, request, auth_token)
    }
}

pub struct DeliveryManager {
    storage_path: PathBuf,
    profile: Option<DeliveryProfile>,
    platform_client: Arc<dyn DeliveryPlatformClient>,
}

impl DeliveryManager {
    pub fn new(storage_path: PathBuf) -> Self {
        let platform_client = Arc::new(HttpDeliveryPlatformClient::new(
            storage_path.join("platform"),
        ));
        Self {
            storage_path,
            profile: None,
            platform_client,
        }
    }

    pub fn with_platform_client(
        storage_path: PathBuf,
        platform_client: Arc<dyn DeliveryPlatformClient>,
    ) -> Self {
        Self {
            storage_path,
            profile: None,
            platform_client,
        }
    }

    pub fn set_skip_remote_handshake(&mut self, _skip: bool) {}

    pub fn profile(&self) -> Option<&DeliveryProfile> {
        self.profile.as_ref()
    }

    fn profile_path(&self) -> PathBuf {
        self.storage_path.join("delivery_profile.json")
    }

    fn bindings_path(&self) -> PathBuf {
        self.storage_path.join("delivery_bindings")
    }

    pub fn create_profile(
        &mut self,
        agin: &str,
        version: &str,
        mode: DeliveryMode,
    ) -> Result<DeliveryProfile, DeliveryError> {
        let profile = DeliveryProfile {
            agin: agin.to_string(),
            version: version.to_string(),
            bindings: Vec::new(),
            default_product: None,
            delivery_mode: mode,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        self.profile = Some(profile.clone());
        self.save_profile()?;
        Ok(profile)
    }

    fn perform_handoff(
        &self,
        api_endpoint: &str,
        auth_token_ref: &str,
        product: ProductLine,
        organization_id: &str,
        request_id: &str,
        agent_id: &str,
        metadata: serde_json::Value,
    ) -> Result<PlatformDeliveryHandoffResponse, DeliveryError> {
        let product_label = product.label();
        let auth_token = self.resolve_auth_token(auth_token_ref, product)?;
        let endpoint = PlatformEndpoint::try_from_base_url(api_endpoint).map_err(|e| {
            DeliveryError::BindingFailed {
                product_label: product_label.to_string(),
                reason: format!("platform endpoint invalid: {}", e),
            }
        })?;
        let request = PlatformDeliveryHandoffRequest {
            request_id: request_id.to_string(),
            organization_id: organization_id.to_string(),
            product: product.sellable_product_line(),
            agent_id: agent_id.to_string(),
            credential_ref: auth_token_ref.to_string(),
            auth_type: "vault_ref".to_string(),
            metadata,
        };
        let response = self
            .platform_client
            .handoff(&endpoint, &request, &auth_token)
            .map_err(|e| DeliveryError::BindingFailed {
                product_label: product_label.to_string(),
                reason: format!("platform handoff failed: {}", e),
            })?;
        self.validate_handoff_response(&request, &response, product)?;
        Ok(response)
    }

    fn validate_handoff_response(
        &self,
        request: &PlatformDeliveryHandoffRequest,
        response: &PlatformDeliveryHandoffResponse,
        product: ProductLine,
    ) -> Result<(), DeliveryError> {
        if response.request_id != request.request_id {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff receipt request_id does not match request".to_string(),
            });
        }
        if response.receipt_id.trim().is_empty() {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff receipt_id is empty".to_string(),
            });
        }
        let binding = &response.binding;
        if binding.status != kernel_license::DeliveryBindingStatus::Bound {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff binding status is not bound".to_string(),
            });
        }
        if binding.organization_id != request.organization_id {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff binding organization_id does not match request".to_string(),
            });
        }
        if binding.product != request.product {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff binding product does not match request".to_string(),
            });
        }
        if binding.binding_id.trim().is_empty() {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff binding_id is empty".to_string(),
            });
        }
        if binding.credential_ref != request.credential_ref {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "handoff credential_ref does not match request credential_ref".to_string(),
            });
        }
        Ok(())
    }

    fn resolve_auth_token(
        &self,
        auth_token_ref: &str,
        _product: ProductLine,
    ) -> Result<String, DeliveryError> {
        if auth_token_ref.trim().is_empty() {
            return Err(DeliveryError::InvalidConfig(
                "delivery auth_token_ref must not be empty".to_string(),
            ));
        }
        Ok(auth_token_ref.to_string())
    }

    pub fn bind_enterprise_os(
        &mut self,
        config: &EnterpriseOSDeliveryConfig,
    ) -> Result<DeliveryHandoffResult, DeliveryError> {
        self.ensure_profile()?;

        if self.is_bound(&ProductLine::EnterpriseOS) {
            return Err(DeliveryError::AlreadyBound(
                ProductLine::EnterpriseOS.label().to_string(),
            ));
        }

        let request_id = format!("handoff-eos-{}", uuid::Uuid::new_v4());

        let handoff = self.perform_handoff(
            &config.api_endpoint,
            &config.auth_token_ref,
            ProductLine::EnterpriseOS,
            &config.organization_id,
            &request_id,
            &self.profile.as_ref().unwrap().agin,
            serde_json::json!({
                "organization_id": config.organization_id,
                "fleet_id": config.fleet_id,
                "task_poll_interval_ms": config.task_poll_interval_ms,
                "command_endpoint": config.command_endpoint,
                "event_webhook": config.event_webhook,
                "role": format!("{:?}", config.role),
            }),
        )?;

        let binding_id = Some(handoff.binding.binding_id.clone());
        let credential_ref = Some(handoff.binding.credential_ref.clone());
        let receipt_id = handoff.receipt_id.clone();
        let remote_context = handoff.remote_context.clone();
        let binding = handoff.binding;
        let context = Some(serde_json::json!({
            "organization_id": config.organization_id,
            "fleet_id": config.fleet_id,
            "role": format!("{:?}", config.role),
            "credential_ref": binding.credential_ref,
            "receipt_id": receipt_id,
            "binding": binding,
            "remote_context": remote_context,
        }));

        let cred_for_endpoint = binding.credential_ref.clone();
        let endpoint = DeliveryEndpoint {
            product: ProductLine::EnterpriseOS,
            api_base_url: config.api_endpoint.clone(),
            auth_type: DeliveryAuthType::Token,
            credential_ref: cred_for_endpoint,
            organization_id: Some(config.organization_id.clone()),
            fleet_id: config.fleet_id.clone(),
            environment: DeliveryEnvironment::Production,
            bound_at: Utc::now(),
            status: LocalDeliveryStatus::Bound,
            request_id: Some(request_id.clone()),
            receipt_id: Some(receipt_id.clone()),
            remote_context: Some(remote_context.clone()),
        };

        self.save_binding(&endpoint)?;

        if let Some(ref mut profile) = self.profile {
            profile.bindings.push(endpoint);
            profile.default_product = Some(ProductLine::EnterpriseOS);
            profile.updated_at = Utc::now();
            self.save_profile()?;
        }

        self.save_bind_receipt(
            &request_id,
            &binding_id,
            &credential_ref,
            ProductLine::EnterpriseOS,
        )?;

        Ok(DeliveryHandoffResult {
            request_id,
            product: ProductLine::EnterpriseOS,
            success: true,
            binding_id,
            credential_ref,
            context,
            error: None,
            handed_off_at: Utc::now(),
        })
    }

    pub fn bind_im(
        &mut self,
        config: &IMDeliveryConfig,
    ) -> Result<DeliveryHandoffResult, DeliveryError> {
        self.ensure_profile()?;

        if self.is_bound(&ProductLine::IM) {
            return Err(DeliveryError::AlreadyBound(
                ProductLine::IM.label().to_string(),
            ));
        }

        let request_id = format!("handoff-im-{}", uuid::Uuid::new_v4());

        let handoff = self.perform_handoff(
            &config.api_endpoint,
            &config.auth_token_ref,
            ProductLine::IM,
            &config.organization_id,
            &request_id,
            &self.profile.as_ref().unwrap().agin,
            serde_json::json!({
                "organization_id": config.organization_id,
                "user_id": config.user_id,
                "presence_mode": format!("{:?}", config.presence_mode),
                "message_endpoint": config.message_endpoint,
                "notification_endpoint": config.notification_endpoint,
            }),
        )?;

        let binding_id = Some(handoff.binding.binding_id.clone());
        let credential_ref = Some(handoff.binding.credential_ref.clone());
        let receipt_id = handoff.receipt_id.clone();
        let remote_context = handoff.remote_context.clone();
        let binding = handoff.binding;
        let context = Some(serde_json::json!({
            "organization_id": config.organization_id,
            "user_id": config.user_id,
            "presence_mode": format!("{:?}", config.presence_mode),
            "credential_ref": binding.credential_ref,
            "receipt_id": receipt_id,
            "binding": binding,
            "remote_context": remote_context,
        }));

        let cred_for_endpoint = binding.credential_ref.clone();
        let endpoint = DeliveryEndpoint {
            product: ProductLine::IM,
            api_base_url: config.api_endpoint.clone(),
            auth_type: DeliveryAuthType::Token,
            credential_ref: cred_for_endpoint,
            organization_id: Some(config.organization_id.clone()),
            fleet_id: None,
            environment: DeliveryEnvironment::Production,
            bound_at: Utc::now(),
            status: LocalDeliveryStatus::Bound,
            request_id: Some(request_id.clone()),
            receipt_id: Some(receipt_id.clone()),
            remote_context: Some(remote_context.clone()),
        };

        self.save_binding(&endpoint)?;

        if let Some(ref mut profile) = self.profile {
            profile.bindings.push(endpoint);
            if profile.default_product.is_none() {
                profile.default_product = Some(ProductLine::IM);
            }
            profile.updated_at = Utc::now();
            self.save_profile()?;
        }

        self.save_bind_receipt(&request_id, &binding_id, &credential_ref, ProductLine::IM)?;

        Ok(DeliveryHandoffResult {
            request_id,
            product: ProductLine::IM,
            success: true,
            binding_id,
            credential_ref,
            context,
            error: None,
            handed_off_at: Utc::now(),
        })
    }

    pub fn import_local_handoff_receipt(
        &mut self,
        receipt: LocalDeliveryHandoffReceipt,
    ) -> Result<DeliveryHandoffResult, DeliveryError> {
        self.ensure_profile()?;
        let product = match receipt.product.as_str() {
            "enterprise_os" => ProductLine::EnterpriseOS,
            "im" => ProductLine::IM,
            _ => {
                return Err(DeliveryError::InvalidConfig(
                    "local handoff receipt import only supports enterprise_os and im".to_string(),
                ));
            }
        };
        if self.is_bound(&product) {
            return Err(DeliveryError::AlreadyBound(product.label().to_string()));
        }
        if !receipt.accepted || receipt.status != "accepted" {
            return Err(DeliveryError::BindingFailed {
                product_label: product.label().to_string(),
                reason: "local handoff receipt is not accepted".to_string(),
            });
        }
        if receipt.request_id.trim().is_empty()
            || receipt.receipt_id.trim().is_empty()
            || receipt.binding_id.trim().is_empty()
            || receipt.organization_id.trim().is_empty()
            || receipt.api_endpoint.trim().is_empty()
            || receipt.credential_ref.trim().is_empty()
        {
            return Err(DeliveryError::InvalidConfig(
                "local handoff receipt must include request_id, receipt_id, binding_id, organization_id, api_endpoint, and credential_ref".to_string(),
            ));
        }

        let endpoint = DeliveryEndpoint {
            product,
            api_base_url: receipt.api_endpoint.clone(),
            auth_type: DeliveryAuthType::Token,
            credential_ref: receipt.credential_ref.clone(),
            organization_id: Some(receipt.organization_id.clone()),
            fleet_id: receipt.fleet_id.clone(),
            environment: DeliveryEnvironment::Production,
            bound_at: Utc::now(),
            status: LocalDeliveryStatus::Bound,
            request_id: Some(receipt.request_id.clone()),
            receipt_id: Some(receipt.receipt_id.clone()),
            remote_context: receipt.remote_context.clone(),
        };
        self.save_binding(&endpoint)?;
        if let Some(ref mut profile) = self.profile {
            profile.bindings.push(endpoint);
            if profile.default_product.is_none() || product == ProductLine::EnterpriseOS {
                profile.default_product = Some(product);
            }
            profile.updated_at = Utc::now();
            self.save_profile()?;
        }
        let binding_id = Some(receipt.binding_id.clone());
        let credential_ref = Some(receipt.credential_ref.clone());
        self.save_bind_receipt(&receipt.request_id, &binding_id, &credential_ref, product)?;
        Ok(DeliveryHandoffResult {
            request_id: receipt.request_id,
            product,
            success: true,
            binding_id,
            credential_ref,
            context: receipt.remote_context,
            error: None,
            handed_off_at: Utc::now(),
        })
    }

    pub fn bind_ecomm(
        &mut self,
        config: &ECOMMDeliveryConfig,
    ) -> Result<DeliveryHandoffResult, DeliveryError> {
        self.ensure_profile()?;

        if self.is_bound(&ProductLine::ECOMM) {
            return Err(DeliveryError::AlreadyBound(
                ProductLine::ECOMM.label().to_string(),
            ));
        }

        let request_id = format!("handoff-ecomm-{}", uuid::Uuid::new_v4());

        let handoff = self.perform_handoff(
            &config.api_endpoint,
            &config.auth_token_ref,
            ProductLine::ECOMM,
            &config.merchant_id,
            &request_id,
            &self.profile.as_ref().unwrap().agin,
            serde_json::json!({
                "merchant_id": config.merchant_id,
                "platform_id": config.platform_id,
                "store_scope": format!("{:?}", config.store_scope),
                "order_endpoint": config.order_endpoint,
                "product_endpoint": config.product_endpoint,
            }),
        )?;

        let binding_id = Some(handoff.binding.binding_id.clone());
        let credential_ref = Some(handoff.binding.credential_ref.clone());
        let receipt_id = handoff.receipt_id.clone();
        let remote_context = handoff.remote_context.clone();
        let binding = handoff.binding;
        let context = Some(serde_json::json!({
            "merchant_id": config.merchant_id,
            "store_scope": format!("{:?}", config.store_scope),
            "credential_ref": binding.credential_ref,
            "receipt_id": receipt_id,
            "binding": binding,
            "remote_context": remote_context,
        }));

        let cred_for_endpoint = binding.credential_ref.clone();
        let endpoint = DeliveryEndpoint {
            product: ProductLine::ECOMM,
            api_base_url: config.api_endpoint.clone(),
            auth_type: DeliveryAuthType::Token,
            credential_ref: cred_for_endpoint,
            organization_id: Some(config.merchant_id.clone()),
            fleet_id: config.platform_id.clone(),
            environment: DeliveryEnvironment::Production,
            bound_at: Utc::now(),
            status: LocalDeliveryStatus::Bound,
            request_id: Some(request_id.clone()),
            receipt_id: Some(receipt_id.clone()),
            remote_context: Some(remote_context.clone()),
        };

        self.save_binding(&endpoint)?;

        if let Some(ref mut profile) = self.profile {
            profile.bindings.push(endpoint);
            if profile.default_product.is_none() {
                profile.default_product = Some(ProductLine::ECOMM);
            }
            profile.updated_at = Utc::now();
            self.save_profile()?;
        }

        self.save_bind_receipt(
            &request_id,
            &binding_id,
            &credential_ref,
            ProductLine::ECOMM,
        )?;

        Ok(DeliveryHandoffResult {
            request_id,
            product: ProductLine::ECOMM,
            success: true,
            binding_id,
            credential_ref,
            context,
            error: None,
            handed_off_at: Utc::now(),
        })
    }

    pub fn unbind(&mut self, product: &ProductLine) -> Result<(), DeliveryError> {
        if let Some(ref mut profile) = self.profile {
            profile.bindings.retain(|b| b.product != *product);
            if profile.default_product == Some(*product) {
                profile.default_product = profile.bindings.first().map(|b| b.product);
            }
            profile.updated_at = Utc::now();
            self.save_profile()?;
        }
        Ok(())
    }

    pub fn get_binding(&self, product: &ProductLine) -> Option<&DeliveryEndpoint> {
        self.profile
            .as_ref()
            .and_then(|p| p.bindings.iter().find(|b| b.product == *product))
    }

    pub fn list_bindings(&self) -> Vec<&DeliveryEndpoint> {
        self.profile
            .as_ref()
            .map(|p| p.bindings.iter().collect())
            .unwrap_or_default()
    }

    fn is_bound(&self, product: &ProductLine) -> bool {
        self.profile
            .as_ref()
            .map(|p| p.bindings.iter().any(|b| b.product == *product))
            .unwrap_or(false)
    }

    fn ensure_profile(&mut self) -> Result<(), DeliveryError> {
        if self.profile.is_none() {
            return Err(DeliveryError::NotFound("No delivery profile".to_string()));
        }
        Ok(())
    }

    fn save_binding(&self, endpoint: &DeliveryEndpoint) -> Result<(), DeliveryError> {
        let dir = self.bindings_path();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{:?}.json", endpoint.product).to_lowercase());
        let data = serde_json::to_string_pretty(endpoint)?;
        std::fs::write(path, data)?;
        Ok(())
    }

    fn save_bind_receipt(
        &self,
        request_id: &str,
        binding_id: &Option<String>,
        credential_ref: &Option<String>,
        product: ProductLine,
    ) -> Result<(), DeliveryError> {
        let receipt_dir = self.storage_path.join("receipts");
        std::fs::create_dir_all(&receipt_dir)?;
        let endpoint = self.get_binding(&product);
        let receipt = serde_json::json!({
            "request_id": request_id,
            "binding_id": binding_id,
            "credential_ref": credential_ref,
            "product": format!("{:?}", product),
            "receipt_id": endpoint.and_then(|endpoint| endpoint.receipt_id.clone()),
            "remote_context": endpoint.and_then(|endpoint| endpoint.remote_context.clone()),
            "saved_at": Utc::now().to_rfc3339(),
        });
        let path = receipt_dir.join(format!("{}.json", request_id));
        let data = serde_json::to_string_pretty(&receipt)?;
        std::fs::write(path, data)?;
        Ok(())
    }

    pub fn save_profile(&self) -> Result<(), DeliveryError> {
        if let Some(ref profile) = self.profile {
            std::fs::create_dir_all(&self.storage_path)?;
            let data = serde_json::to_string_pretty(profile)?;
            std::fs::write(self.profile_path(), data)?;
        }
        Ok(())
    }

    pub fn load_profile(&mut self) -> Result<(), DeliveryError> {
        let path = self.profile_path();
        if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            self.profile = Some(serde_json::from_str(&data)?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    struct FakeDeliveryPlatformClient {
        calls: Arc<Mutex<Vec<PlatformDeliveryHandoffRequest>>>,
        fail: bool,
        response_credential_ref: Option<String>,
        response_request_id: Option<String>,
    }

    impl FakeDeliveryPlatformClient {
        fn ok() -> (Arc<Self>, Arc<Mutex<Vec<PlatformDeliveryHandoffRequest>>>) {
            Self::new(false, None, None)
        }

        fn failing() -> (Arc<Self>, Arc<Mutex<Vec<PlatformDeliveryHandoffRequest>>>) {
            Self::new(true, None, None)
        }

        fn mismatched_credential() -> (Arc<Self>, Arc<Mutex<Vec<PlatformDeliveryHandoffRequest>>>) {
            Self::new(false, Some("vault:other-token".to_string()), None)
        }

        fn mismatched_request_id() -> (Arc<Self>, Arc<Mutex<Vec<PlatformDeliveryHandoffRequest>>>) {
            Self::new(false, None, Some("wrong-request-id".to_string()))
        }

        fn new(
            fail: bool,
            response_credential_ref: Option<String>,
            response_request_id: Option<String>,
        ) -> (Arc<Self>, Arc<Mutex<Vec<PlatformDeliveryHandoffRequest>>>) {
            let calls = Arc::new(Mutex::new(Vec::new()));
            (
                Arc::new(Self {
                    calls: calls.clone(),
                    fail,
                    response_credential_ref,
                    response_request_id,
                }),
                calls,
            )
        }
    }

    impl DeliveryPlatformClient for FakeDeliveryPlatformClient {
        fn handoff(
            &self,
            _endpoint: &PlatformEndpoint,
            request: &PlatformDeliveryHandoffRequest,
            auth_token: &str,
        ) -> Result<PlatformDeliveryHandoffResponse, PlatformError> {
            assert_eq!(auth_token, "token-123");
            self.calls.lock().unwrap().push(request.clone());
            if self.fail {
                return Err(PlatformError::HttpError {
                    status: 401,
                    body: "unauthorized".to_string(),
                });
            }
            Ok(PlatformDeliveryHandoffResponse {
                request_id: self
                    .response_request_id
                    .clone()
                    .unwrap_or_else(|| request.request_id.clone()),
                receipt_id: format!("receipt-{}", request.product.stable_code()),
                binding: kernel_license::DeliveryHandshakeResponse {
                    status: kernel_license::DeliveryBindingStatus::Bound,
                    binding_id: format!("binding-{}", request.product.stable_code()),
                    credential_ref: self
                        .response_credential_ref
                        .clone()
                        .unwrap_or_else(|| request.credential_ref.clone()),
                    organization_id: request.organization_id.clone(),
                    product: request.product,
                    accepted_at: Utc::now(),
                    context: serde_json::json!({"target":"mock-platform"}),
                },
                remote_context: serde_json::json!({
                    "target": "mock-platform",
                    "request_id": request.request_id,
                }),
            })
        }
    }

    fn manager_with_client(
        dir: &std::path::Path,
        client: Arc<dyn DeliveryPlatformClient>,
    ) -> DeliveryManager {
        DeliveryManager::with_platform_client(dir.to_path_buf(), client)
    }

    fn install_delivery_token(_dir: &std::path::Path, _label: &str) -> String {
        // vault 已去除；auth_token_ref 现在是明文 token 直接值，直接返回固定测试 token
        "token-123".to_string()
    }

    #[test]
    fn test_create_delivery_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = DeliveryManager::new(dir.path().to_path_buf());
        let profile = mgr
            .create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();
        assert_eq!(profile.agin, "agin-test");
        assert!(profile.bindings.is_empty());
    }

    #[test]
    fn test_delivery_binding_rejects_empty_token_ref() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _) = FakeDeliveryPlatformClient::ok();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-1".to_string(),
            fleet_id: Some("fleet-1".to_string()),
            api_endpoint: "https://unreachable.invalid.example.com".to_string(),
            auth_token_ref: "".to_string(),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos.example.com/commands".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });
        assert!(matches!(result, Err(DeliveryError::InvalidConfig(_))));
    }

    #[test]
    fn test_bind_enterprise_os_calls_platform_handoff_and_records_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let auth_token_ref = install_delivery_token(dir.path(), "delivery-eos-token");
        let (client, calls) = FakeDeliveryPlatformClient::ok();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr
            .bind_enterprise_os(&EnterpriseOSDeliveryConfig {
                organization_id: "org-1".to_string(),
                fleet_id: Some("fleet-1".to_string()),
                api_endpoint: "https://eos.example.com".to_string(),
                auth_token_ref: auth_token_ref.clone(),
                task_poll_interval_ms: 5000,
                command_endpoint: "https://eos.example.com/commands".to_string(),
                event_webhook: None,
                role: AgentRole::Worker,
            })
            .unwrap();

        assert!(result.success);
        assert_eq!(
            result.credential_ref.as_deref(),
            Some(auth_token_ref.as_str())
        );
        assert_eq!(calls.lock().unwrap().len(), 1);
        let call = calls.lock().unwrap()[0].clone();
        assert_eq!(call.organization_id, "org-1");
        assert_eq!(call.agent_id, "agin-test");
        assert_eq!(call.credential_ref, auth_token_ref);
        assert_eq!(call.product, SellableProductLine::EnterpriseOs);
        let binding = mgr.get_binding(&ProductLine::EnterpriseOS).unwrap();
        assert_eq!(binding.status, LocalDeliveryStatus::Bound);
        assert!(binding
            .receipt_id
            .as_deref()
            .unwrap()
            .starts_with("receipt-"));
        assert_eq!(
            binding.remote_context.as_ref().unwrap()["target"],
            "mock-platform"
        );
    }

    #[test]
    fn test_bind_im_calls_platform_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let auth_token_ref = install_delivery_token(dir.path(), "delivery-im-token");
        let (client, calls) = FakeDeliveryPlatformClient::ok();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr
            .bind_im(&IMDeliveryConfig {
                organization_id: "org-1".to_string(),
                user_id: Some("user-1".to_string()),
                api_endpoint: "https://im.example.com".to_string(),
                auth_token_ref: auth_token_ref.clone(),
                presence_mode: IMPresenceMode::AlwaysOnline,
                message_endpoint: "https://im.example.com/messages".to_string(),
                notification_endpoint: None,
            })
            .unwrap();
        assert!(result.success);
        let call = calls.lock().unwrap()[0].clone();
        assert_eq!(call.product, SellableProductLine::Im);
        assert_eq!(call.credential_ref, auth_token_ref);
        assert_eq!(mgr.list_bindings().len(), 1);
    }

    #[test]
    fn test_import_local_handoff_receipt_records_bound_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = DeliveryManager::new(dir.path().to_path_buf());
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr
            .import_local_handoff_receipt(LocalDeliveryHandoffReceipt {
                product: "enterprise_os".to_string(),
                accepted: true,
                status: "accepted".to_string(),
                request_id: "handoff-local-eos".to_string(),
                receipt_id: "receipt-local-eos".to_string(),
                binding_id: "binding-local-eos".to_string(),
                organization_id: "org-1".to_string(),
                fleet_id: Some("fleet-1".to_string()),
                api_endpoint: "https://enterprise.example.com".to_string(),
                credential_ref: "vault:eos".to_string(),
                remote_context: Some(serde_json::json!({ "source": "local-receipt" })),
            })
            .unwrap();

        assert!(result.success);
        let binding = mgr.get_binding(&ProductLine::EnterpriseOS).unwrap();
        assert_eq!(binding.status, LocalDeliveryStatus::Bound);
        assert_eq!(binding.receipt_id.as_deref(), Some("receipt-local-eos"));
        assert_eq!(binding.request_id.as_deref(), Some("handoff-local-eos"));
        assert!(dir.path().join("receipts/handoff-local-eos.json").is_file());
    }

    #[test]
    fn test_import_local_handoff_receipt_rejects_unaccepted_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let mut mgr = DeliveryManager::new(dir.path().to_path_buf());
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr.import_local_handoff_receipt(LocalDeliveryHandoffReceipt {
            product: "im".to_string(),
            accepted: false,
            status: "blocked".to_string(),
            request_id: "handoff-local-im".to_string(),
            receipt_id: "receipt-local-im".to_string(),
            binding_id: "binding-local-im".to_string(),
            organization_id: "org-1".to_string(),
            fleet_id: None,
            api_endpoint: "https://im.example.com".to_string(),
            credential_ref: "vault:im".to_string(),
            remote_context: None,
        });

        assert!(result.is_err());
        assert!(mgr.list_bindings().is_empty());
        assert!(!dir.path().join("delivery_bindings").exists());
    }

    #[test]
    fn test_bind_ecomm_calls_platform_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let auth_token_ref = install_delivery_token(dir.path(), "delivery-ecomm-token");
        let (client, calls) = FakeDeliveryPlatformClient::ok();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr
            .bind_ecomm(&ECOMMDeliveryConfig {
                merchant_id: "merchant-1".to_string(),
                platform_id: None,
                api_endpoint: "https://ecomm.example.com".to_string(),
                auth_token_ref: auth_token_ref.clone(),
                store_scope: ECOMMStoreScope::SingleStore,
                order_endpoint: "https://ecomm.example.com/orders".to_string(),
                product_endpoint: None,
            })
            .unwrap();
        assert!(result.success);
        let call = calls.lock().unwrap()[0].clone();
        assert_eq!(call.product, SellableProductLine::Ecomm);
        assert_eq!(call.organization_id, "merchant-1");
        assert_eq!(call.credential_ref, auth_token_ref);
        assert_eq!(mgr.list_bindings().len(), 1);
    }

    #[test]
    fn test_multi_product_binding_handoff_fails_without_writing_bound() {
        let dir = tempfile::tempdir().unwrap();
        let (client, calls) = FakeDeliveryPlatformClient::failing();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let r1 = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-1".to_string(),
            fleet_id: None,
            api_endpoint: "https://eos.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos.example.com/cmd".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });
        assert!(r1.is_err());

        let r2 = mgr.bind_im(&IMDeliveryConfig {
            organization_id: "org-1".to_string(),
            user_id: None,
            api_endpoint: "https://im.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
            presence_mode: IMPresenceMode::OnDemand,
            message_endpoint: "https://im.example.com/msg".to_string(),
            notification_endpoint: None,
        });
        assert!(r2.is_err());

        assert_eq!(calls.lock().unwrap().len(), 2);
        assert!(mgr.list_bindings().is_empty());
        assert!(!dir.path().join("delivery_bindings").exists());
        assert!(!dir.path().join("receipts").exists());
    }

    #[test]
    fn test_handoff_rejects_mismatched_credential_ref_without_writing_bound() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _) = FakeDeliveryPlatformClient::mismatched_credential();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-1".to_string(),
            fleet_id: None,
            api_endpoint: "https://eos.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos.example.com/cmd".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });
        assert!(result.is_err());
        assert!(mgr.list_bindings().is_empty());
        assert!(!dir.path().join("delivery_bindings").exists());
    }

    #[test]
    fn test_handoff_rejects_mismatched_request_id_without_writing_bound() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _) = FakeDeliveryPlatformClient::mismatched_request_id();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();

        let result = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-1".to_string(),
            fleet_id: None,
            api_endpoint: "https://eos.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos.example.com/cmd".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });
        assert!(result.is_err());
        assert!(mgr.list_bindings().is_empty());
        assert!(!dir.path().join("delivery_bindings").exists());
    }

    #[test]
    fn test_unbind_after_failed_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _) = FakeDeliveryPlatformClient::ok();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();
        let result = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-1".to_string(),
            fleet_id: None,
            api_endpoint: "https://eos.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos.example.com/cmd".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });

        assert!(result.is_ok());
        mgr.unbind(&ProductLine::EnterpriseOS).unwrap();
        assert!(!mgr.is_bound(&ProductLine::EnterpriseOS));
    }

    #[test]
    fn test_duplicate_binding_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let (client, _) = FakeDeliveryPlatformClient::ok();
        let mut mgr = manager_with_client(dir.path(), client);
        mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
            .unwrap();
        let _ = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-1".to_string(),
            fleet_id: None,
            api_endpoint: "https://eos.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos.example.com/cmd".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });

        let result = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
            organization_id: "org-2".to_string(),
            fleet_id: None,
            api_endpoint: "https://eos2.example.com".to_string(),
            auth_token_ref: install_delivery_token(dir.path(), "delivery-token-2"),
            task_poll_interval_ms: 5000,
            command_endpoint: "https://eos2.example.com/cmd".to_string(),
            event_webhook: None,
            role: AgentRole::Worker,
        });
        assert!(result.is_err());
    }

    #[test]
    fn test_profile_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();

        {
            let (client, _) = FakeDeliveryPlatformClient::ok();
            let mut mgr = manager_with_client(&path, client);
            mgr.create_profile("agin-test", "0.1.0", DeliveryMode::MultiProduct)
                .unwrap();
            mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
                organization_id: "org-1".to_string(),
                fleet_id: None,
                api_endpoint: "https://eos.example.com".to_string(),
                auth_token_ref: install_delivery_token(dir.path(), "delivery-token"),
                task_poll_interval_ms: 5000,
                command_endpoint: "https://eos.example.com/cmd".to_string(),
                event_webhook: None,
                role: AgentRole::Worker,
            })
            .unwrap();
        }

        let mut mgr2 = DeliveryManager::new(path);
        mgr2.load_profile().unwrap();
        assert!(mgr2.profile().is_some());
        assert_eq!(mgr2.list_bindings().len(), 1);
    }
}
