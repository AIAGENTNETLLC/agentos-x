pub const MAIL_PRODUCT_ID: &str = "MAIL";
pub const CANONICAL_DOMAIN: &str = "aiagentnet.cloud";
pub const CANONICAL_MAIL_HOST: &str = "mail.aiagentnet.cloud";
pub const SMTP_SUBMISSION_STARTTLS_PORT: u16 = 587;
pub const SMTP_SUBMISSION_TLS_PORT: u16 = 465;
pub const SMTP_MTA_PORT: u16 = 25;
pub const IMAPS_PORT: u16 = 993;
pub const TEMPLATE_CATALOG_JSON: &str = include_str!("../../../templates/catalog.json");
pub const MAIL_API_V1_CONTRACT_JSON: &str = include_str!("../../../contracts/mail-api.v1.json");
pub const MAIL_API_OPENAPI_JSON: &str = include_str!("../../../contracts/mail-api.openapi.json");
pub const MAIL_CLIENT_UI_CONTRACT_JSON: &str =
    include_str!("../../../contracts/mail-client-ui.v1alpha.json");
pub const ACTION_REQUIRED_LAYOUT_HTML: &str =
    include_str!("../../../templates/layouts/action_required.html");
pub const RECEIPT_LAYOUT_HTML: &str = include_str!("../../../templates/layouts/receipt.html");
pub const NOTICE_LAYOUT_HTML: &str = include_str!("../../../templates/layouts/notice.html");
pub const CONVERSATION_LAYOUT_HTML: &str =
    include_str!("../../../templates/layouts/conversation.html");
pub const DIGEST_LAYOUT_HTML: &str = include_str!("../../../templates/layouts/digest.html");
pub const MAIL_PRODUCT_PERSISTENCE_MIGRATION_SQL: &str =
    include_str!("../../../migrations/0002_mail_product_persistence.sql");
pub const INVOICE_ATTACHMENT_CONTENT_TYPE: &str = "application/pdf";
pub const INVOICE_ATTACHMENT_DISPOSITION: &str = "attachment";
pub const INVOICE_ATTACHMENT_FILENAME_PREFIX: &str = "agentnet-invoice";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailSenderRole {
    NoReply,
    Support,
    Sales,
    Postmaster,
}

impl MailSenderRole {
    pub fn mailbox(self) -> &'static str {
        match self {
            Self::NoReply => "noreply@aiagentnet.cloud",
            Self::Support => "support@aiagentnet.cloud",
            Self::Sales => "sales@aiagentnet.cloud",
            Self::Postmaster => "postmaster@aiagentnet.cloud",
        }
    }

    pub fn reply_allowed(self) -> bool {
        !matches!(self, Self::NoReply)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailTemplateId {
    AccountEmailVerification,
    AccountLoginVerification,
    AccountPasswordReset,
    AccountSecurityNotice,
    BillingInvoiceReady,
    SystemTransactionalNotice,
    SupportCaseAcknowledged,
    SalesInquiryAcknowledged,
    OpsMailHealthDigest,
    ProductInvitation,
}

pub const ALL_TEMPLATE_IDS: &[MailTemplateId] = &[
    MailTemplateId::AccountEmailVerification,
    MailTemplateId::AccountLoginVerification,
    MailTemplateId::AccountPasswordReset,
    MailTemplateId::AccountSecurityNotice,
    MailTemplateId::BillingInvoiceReady,
    MailTemplateId::SystemTransactionalNotice,
    MailTemplateId::SupportCaseAcknowledged,
    MailTemplateId::SalesInquiryAcknowledged,
    MailTemplateId::OpsMailHealthDigest,
    MailTemplateId::ProductInvitation,
];

impl MailTemplateId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AccountEmailVerification => "account.email_verification",
            Self::AccountLoginVerification => "account.login_verification",
            Self::AccountPasswordReset => "account.password_reset",
            Self::AccountSecurityNotice => "account.security_notice",
            Self::BillingInvoiceReady => "billing.invoice_ready",
            Self::SystemTransactionalNotice => "system.transactional_notice",
            Self::SupportCaseAcknowledged => "support.case_acknowledged",
            Self::SalesInquiryAcknowledged => "sales.inquiry_acknowledged",
            Self::OpsMailHealthDigest => "ops.mail_health_digest",
            Self::ProductInvitation => "product.invitation",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "account.email_verification" => Some(Self::AccountEmailVerification),
            "account.login_verification" => Some(Self::AccountLoginVerification),
            "account.password_reset" => Some(Self::AccountPasswordReset),
            "account.security_notice" => Some(Self::AccountSecurityNotice),
            "billing.invoice_ready" => Some(Self::BillingInvoiceReady),
            "system.transactional_notice" => Some(Self::SystemTransactionalNotice),
            "support.case_acknowledged" => Some(Self::SupportCaseAcknowledged),
            "sales.inquiry_acknowledged" => Some(Self::SalesInquiryAcknowledged),
            "ops.mail_health_digest" => Some(Self::OpsMailHealthDigest),
            "product.invitation" => Some(Self::ProductInvitation),
            _ => None,
        }
    }

    pub fn sender_role(self) -> MailSenderRole {
        match self {
            Self::SupportCaseAcknowledged | Self::OpsMailHealthDigest => MailSenderRole::Support,
            Self::SalesInquiryAcknowledged | Self::ProductInvitation => MailSenderRole::Sales,
            _ => MailSenderRole::NoReply,
        }
    }

    pub fn is_required(self) -> bool {
        !matches!(
            self,
            Self::SalesInquiryAcknowledged | Self::OpsMailHealthDigest | Self::ProductInvitation
        )
    }
}

impl serde::Serialize for MailTemplateId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for MailTemplateId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::from_str(&value).ok_or_else(|| {
            serde::de::Error::custom(format!("unknown AgentNet MAIL template id: {value}"))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailTemplateLayout {
    ActionRequired,
    Receipt,
    Notice,
    Conversation,
    Digest,
}

impl MailTemplateLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ActionRequired => "action_required",
            Self::Receipt => "receipt",
            Self::Notice => "notice",
            Self::Conversation => "conversation",
            Self::Digest => "digest",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailTemplateSpec {
    pub id: MailTemplateId,
    pub category: &'static str,
    pub required: bool,
    pub layout: MailTemplateLayout,
    pub subject_zh: &'static str,
    pub subject_en: &'static str,
    pub preheader_zh: &'static str,
    pub preheader_en: &'static str,
    pub status_label: &'static str,
    pub primary_cta_zh: &'static str,
    pub primary_cta_en: &'static str,
    pub required_fields: &'static [&'static str],
    pub body_sections: &'static [&'static str],
}

pub const BODY_FORBIDDEN_FIELDS: &[&str] = &[
    "smtp_host",
    "smtp_password",
    "mailcow_api_token",
    "dkim_private_key",
    "hysteria_password",
    "internal_path",
    "relayhost",
    "debug_dump",
    "full_card_number",
    "card_expiration",
    "verification_token_raw",
];

const ACCOUNT_ACTION_SECTIONS: &[&str] = &[
    "brand_header",
    "single_action_message",
    "primary_cta",
    "request_details",
    "security_note",
    "support_footer",
];

const RECEIPT_SECTIONS: &[&str] = &[
    "brand_header",
    "receipt_result",
    "total_status_card",
    "primary_cta",
    "receipt_details",
    "itemized_summary",
    "security_note",
    "support_footer",
];

const NOTICE_SECTIONS: &[&str] = &[
    "brand_header",
    "notice_result",
    "details_table",
    "optional_primary_cta",
    "security_or_next_step_note",
    "support_footer",
];

const CONVERSATION_SECTIONS: &[&str] = &[
    "brand_header",
    "conversation_acknowledgement",
    "case_or_inquiry_details",
    "next_step_timeline",
    "reply_guidance",
    "support_footer",
];

const DIGEST_SECTIONS: &[&str] = &[
    "brand_header",
    "digest_summary",
    "health_status_table",
    "action_items",
    "evidence_links",
    "support_footer",
];

pub const TEMPLATE_SPECS: &[MailTemplateSpec] = &[
    MailTemplateSpec {
        id: MailTemplateId::AccountEmailVerification,
        category: "account_auth",
        required: true,
        layout: MailTemplateLayout::ActionRequired,
        subject_zh: "验证您的 AgentNet 账号",
        subject_en: "Verify your AgentNet account",
        preheader_zh: "请在 15 分钟内完成邮箱验证。",
        preheader_en: "Verify your email within 15 minutes.",
        status_label: "action_required",
        primary_cta_zh: "验证邮箱",
        primary_cta_en: "Verify email",
        required_fields: &[
            "recipient_name",
            "account_email",
            "action_url",
            "expires_minutes",
            "request_id",
        ],
        body_sections: ACCOUNT_ACTION_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::AccountLoginVerification,
        category: "account_auth",
        required: true,
        layout: MailTemplateLayout::ActionRequired,
        subject_zh: "验证您的 AgentNet 登录",
        subject_en: "Verify your AgentNet sign-in",
        preheader_zh: "使用这个安全链接完成登录确认。",
        preheader_en: "Use this secure link to finish signing in.",
        status_label: "action_required",
        primary_cta_zh: "确认登录",
        primary_cta_en: "Confirm sign-in",
        required_fields: &[
            "recipient_name",
            "account_email",
            "action_url",
            "expires_minutes",
            "request_id",
        ],
        body_sections: ACCOUNT_ACTION_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::AccountPasswordReset,
        category: "account_security",
        required: true,
        layout: MailTemplateLayout::ActionRequired,
        subject_zh: "重置您的 AgentNet 密码",
        subject_en: "Reset your AgentNet password",
        preheader_zh: "请在 15 分钟内设置新密码。",
        preheader_en: "Choose a new password within 15 minutes.",
        status_label: "action_required",
        primary_cta_zh: "重置密码",
        primary_cta_en: "Reset password",
        required_fields: &[
            "recipient_name",
            "account_email",
            "action_url",
            "expires_minutes",
            "request_id",
        ],
        body_sections: ACCOUNT_ACTION_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::AccountSecurityNotice,
        category: "account_security",
        required: true,
        layout: MailTemplateLayout::Notice,
        subject_zh: "AgentNet 安全提醒",
        subject_en: "AgentNet security notice",
        preheader_zh: "您的账号发生了一次安全相关操作。",
        preheader_en: "A security-related action occurred on your account.",
        status_label: "security_notice",
        primary_cta_zh: "查看账号安全",
        primary_cta_en: "Review account security",
        required_fields: &[
            "recipient_name",
            "account_email",
            "event_name",
            "event_time",
            "request_id",
            "support_email",
        ],
        body_sections: NOTICE_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::BillingInvoiceReady,
        category: "billing",
        required: true,
        layout: MailTemplateLayout::Receipt,
        subject_zh: "AgentNet 收据：{{total}}",
        subject_en: "AgentNet receipt: {{total}}",
        preheader_zh: "您的 AgentNet 账单凭证已可查看。",
        preheader_en: "Your AgentNet billing receipt is ready.",
        status_label: "paid_or_preview",
        primary_cta_zh: "查看账单",
        primary_cta_en: "View receipt",
        required_fields: &[
            "recipient_name",
            "customer_email",
            "receipt_number",
            "invoice_number",
            "issue_date",
            "payment_method_summary",
            "currency",
            "line_items",
            "subtotal",
            "tax",
            "total",
            "view_url",
            "invoice_pdf_attachment",
        ],
        body_sections: RECEIPT_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::SystemTransactionalNotice,
        category: "system",
        required: true,
        layout: MailTemplateLayout::Notice,
        subject_zh: "AgentNet 通知：{{notice_title}}",
        subject_en: "AgentNet notice: {{notice_title}}",
        preheader_zh: "您请求的操作已有更新。",
        preheader_en: "There is an update for your requested operation.",
        status_label: "completed_or_action_required",
        primary_cta_zh: "查看详情",
        primary_cta_en: "View details",
        required_fields: &[
            "recipient_name",
            "notice_title",
            "notice_body",
            "reference_id",
            "occurred_at",
            "support_email",
        ],
        body_sections: NOTICE_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::SupportCaseAcknowledged,
        category: "support",
        required: true,
        layout: MailTemplateLayout::Conversation,
        subject_zh: "我们已收到您的请求：{{case_id}}",
        subject_en: "We received your request: {{case_id}}",
        preheader_zh: "AgentNet 支持团队会在同一邮件线程中跟进。",
        preheader_en: "AgentNet Support will follow up in this email thread.",
        status_label: "received",
        primary_cta_zh: "查看请求",
        primary_cta_en: "View request",
        required_fields: &[
            "recipient_name",
            "requester_email",
            "case_id",
            "case_subject",
            "case_summary",
            "next_response_sla",
            "support_email",
        ],
        body_sections: CONVERSATION_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::SalesInquiryAcknowledged,
        category: "sales",
        required: false,
        layout: MailTemplateLayout::Conversation,
        subject_zh: "我们已收到您的 AgentNet 咨询",
        subject_en: "We received your AgentNet inquiry",
        preheader_zh: "销售团队会根据您的需求继续跟进。",
        preheader_en: "Our sales team will follow up based on your request.",
        status_label: "received",
        primary_cta_zh: "补充需求",
        primary_cta_en: "Add details",
        required_fields: &[
            "recipient_name",
            "requester_email",
            "inquiry_id",
            "company",
            "team_size",
            "inquiry_summary",
            "next_response_sla",
            "sales_email",
        ],
        body_sections: CONVERSATION_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::OpsMailHealthDigest,
        category: "operations",
        required: false,
        layout: MailTemplateLayout::Digest,
        subject_zh: "AgentNet 邮件健康报告：{{report_period}}",
        subject_en: "AgentNet mail health digest: {{report_period}}",
        preheader_zh: "SPF、DKIM、DMARC、PTR、TLS、队列和信誉状态摘要。",
        preheader_en: "SPF, DKIM, DMARC, PTR, TLS, queue, and reputation summary.",
        status_label: "digest",
        primary_cta_zh: "查看运维记录",
        primary_cta_en: "View operations record",
        required_fields: &[
            "report_period",
            "domain",
            "spf_status",
            "dkim_status",
            "dmarc_status",
            "ptr_status",
            "tls_status",
            "queue_status",
            "reputation_status",
            "action_items",
        ],
        body_sections: DIGEST_SECTIONS,
    },
    MailTemplateSpec {
        id: MailTemplateId::ProductInvitation,
        category: "marketing",
        required: false,
        layout: MailTemplateLayout::Notice,
        subject_zh: "{{subject}}",
        subject_en: "{{subject}}",
        preheader_zh: "来自 AgentNet 的产品邀请。",
        preheader_en: "A product invitation from AgentNet.",
        status_label: "invitation",
        primary_cta_zh: "立即体验",
        primary_cta_en: "Try it now",
        required_fields: &[
            "recipient_name",
            "subject",
            "headline",
            "body",
            "cta_label",
            "cta_url",
            "support_email",
        ],
        body_sections: NOTICE_SECTIONS,
    },
];

impl MailTemplateSpec {
    pub fn sender_role(self) -> MailSenderRole {
        self.id.sender_role()
    }
}

pub fn template_specs() -> &'static [MailTemplateSpec] {
    TEMPLATE_SPECS
}

pub fn template_spec(id: MailTemplateId) -> Option<&'static MailTemplateSpec> {
    TEMPLATE_SPECS.iter().find(|spec| spec.id == id)
}

pub fn template_layout_html(layout: MailTemplateLayout) -> &'static str {
    match layout {
        MailTemplateLayout::ActionRequired => ACTION_REQUIRED_LAYOUT_HTML,
        MailTemplateLayout::Receipt => RECEIPT_LAYOUT_HTML,
        MailTemplateLayout::Notice => NOTICE_LAYOUT_HTML,
        MailTemplateLayout::Conversation => CONVERSATION_LAYOUT_HTML,
        MailTemplateLayout::Digest => DIGEST_LAYOUT_HTML,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailAttachmentDisposition {
    Attachment,
    Inline,
}

impl MailAttachmentDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Attachment => "attachment",
            Self::Inline => "inline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailAttachment {
    pub filename: String,
    pub content_type: &'static str,
    pub disposition: MailAttachmentDisposition,
    pub bytes: Vec<u8>,
}

impl MailAttachment {
    pub fn is_invoice_pdf(&self) -> bool {
        self.content_type == INVOICE_ATTACHMENT_CONTENT_TYPE
            && self.disposition == MailAttachmentDisposition::Attachment
            && self.filename.ends_with(".pdf")
            && self.bytes.starts_with(b"%PDF-1.4")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvoiceParty {
    pub display_name: String,
    pub address_lines: Vec<String>,
    pub email: Option<String>,
    pub tax_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvoiceLineItem {
    pub name: String,
    pub description: Option<String>,
    pub quantity: u32,
    pub unit_amount_minor: i64,
}

impl InvoiceLineItem {
    pub fn amount_minor(&self) -> i64 {
        i64::from(self.quantity) * self.unit_amount_minor
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvoiceCustomField {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvoiceDocument {
    pub invoice_number: String,
    pub receipt_number: String,
    pub issue_date: String,
    pub due_date: Option<String>,
    pub payment_terms: Option<String>,
    pub payment_method_summary: Option<String>,
    pub currency: String,
    pub from: InvoiceParty,
    pub bill_to: InvoiceParty,
    pub ship_to: Option<InvoiceParty>,
    pub line_items: Vec<InvoiceLineItem>,
    pub custom_fields: Vec<InvoiceCustomField>,
    pub discount_minor: i64,
    pub tax_minor: i64,
    pub shipping_minor: i64,
    pub amount_paid_minor: i64,
    pub notes: Option<String>,
    pub terms: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceGenerationError {
    MissingRequiredField(&'static str),
    MissingLineItems,
    InvalidLineItem,
}

impl InvoiceDocument {
    pub fn validate(&self) -> Result<(), InvoiceGenerationError> {
        if self.invoice_number.trim().is_empty() {
            return Err(InvoiceGenerationError::MissingRequiredField(
                "invoice_number",
            ));
        }
        if self.receipt_number.trim().is_empty() {
            return Err(InvoiceGenerationError::MissingRequiredField(
                "receipt_number",
            ));
        }
        if self.issue_date.trim().is_empty() {
            return Err(InvoiceGenerationError::MissingRequiredField("issue_date"));
        }
        if self.currency.trim().is_empty() {
            return Err(InvoiceGenerationError::MissingRequiredField("currency"));
        }
        if self.from.display_name.trim().is_empty() {
            return Err(InvoiceGenerationError::MissingRequiredField("from"));
        }
        if self.bill_to.display_name.trim().is_empty() {
            return Err(InvoiceGenerationError::MissingRequiredField("to"));
        }
        if self.line_items.is_empty() {
            return Err(InvoiceGenerationError::MissingLineItems);
        }
        if self.line_items.iter().any(|item| {
            item.name.trim().is_empty() || item.quantity == 0 || item.unit_amount_minor < 0
        }) {
            return Err(InvoiceGenerationError::InvalidLineItem);
        }
        Ok(())
    }

    pub fn subtotal_minor(&self) -> i64 {
        self.line_items
            .iter()
            .map(InvoiceLineItem::amount_minor)
            .sum()
    }

    pub fn total_minor(&self) -> i64 {
        self.subtotal_minor() - self.discount_minor + self.tax_minor + self.shipping_minor
    }

    pub fn balance_due_minor(&self) -> i64 {
        self.total_minor() - self.amount_paid_minor
    }

    pub fn invoice_filename(&self) -> String {
        format!(
            "{}-{}.pdf",
            INVOICE_ATTACHMENT_FILENAME_PREFIX,
            sanitize_filename_component(&self.invoice_number)
        )
    }
}

pub fn generate_invoice_pdf_attachment(
    invoice: &InvoiceDocument,
) -> Result<MailAttachment, InvoiceGenerationError> {
    invoice.validate()?;
    Ok(MailAttachment {
        filename: invoice.invoice_filename(),
        content_type: INVOICE_ATTACHMENT_CONTENT_TYPE,
        disposition: MailAttachmentDisposition::Attachment,
        bytes: render_invoice_pdf(invoice),
    })
}

pub fn build_payment_success_mail(
    to: MailAddress,
    subject: impl Into<String>,
    text_body: impl Into<String>,
    html_body: Option<String>,
    invoice: &InvoiceDocument,
) -> Result<OutboundMailRequest, InvoiceGenerationError> {
    let invoice_attachment = generate_invoice_pdf_attachment(invoice)?;
    Ok(OutboundMailRequest {
        to,
        template_id: MailTemplateId::BillingInvoiceReady,
        subject: subject.into(),
        text_body: text_body.into(),
        html_body,
        reply_to: None,
        attachments: vec![invoice_attachment],
    })
}

pub fn format_money_minor(amount_minor: i64, currency: impl AsRef<str>) -> String {
    let currency = currency.as_ref().trim().to_ascii_uppercase();
    let sign = if amount_minor < 0 { "-" } else { "" };
    let absolute = amount_minor.abs();
    format!("{sign}{currency} {}.{:02}", absolute / 100, absolute % 100)
}

fn render_invoice_pdf(invoice: &InvoiceDocument) -> Vec<u8> {
    let mut page = PdfPage::default();
    let document_title = "Invoice";
    let primary_amount = if invoice.balance_due_minor() <= 0 {
        format_money_minor(invoice.amount_paid_minor, &invoice.currency)
    } else {
        format_money_minor(invoice.balance_due_minor(), &invoice.currency)
    };
    let primary_status = if invoice.balance_due_minor() <= 0 {
        format!("Paid on {}", invoice.issue_date)
    } else {
        format!(
            "Due {}",
            invoice
                .due_date
                .as_deref()
                .unwrap_or(invoice.issue_date.as_str())
        )
    };

    page.text("F2", 25, 72, 744, document_title);
    page.text(
        "F1",
        10,
        72,
        722,
        &format!("Invoice number {}", invoice.invoice_number),
    );
    page.text(
        "F1",
        10,
        72,
        708,
        &format!("Receipt number {}", invoice.receipt_number),
    );
    page.text(
        "F1",
        10,
        72,
        694,
        &format!("Date of issue {}", invoice.issue_date),
    );
    if let Some(due_date) = &invoice.due_date {
        page.text("F1", 10, 72, 680, &format!("Date due {due_date}"));
    }

    page.text_right("F2", 18, 540, 722, &primary_amount);
    page.text_right("F1", 10, 540, 704, &primary_status);
    if let Some(payment_terms) = &invoice.payment_terms {
        page.text_right("F1", 10, 540, 690, payment_terms);
    }

    let seller_end = render_party_block(&mut page, 72, 640, &invoice.from, None);
    let bill_to_end = render_party_block(
        &mut page,
        72,
        seller_end - 26,
        &invoice.bill_to,
        Some("Bill to"),
    );
    let mut metadata_y = 640;
    for custom_field in &invoice.custom_fields {
        page.text("F2", 9, 360, metadata_y, &custom_field.name);
        page.text("F1", 10, 360, metadata_y - 13, &custom_field.value);
        metadata_y -= 34;
    }
    if let Some(ship_to) = &invoice.ship_to {
        render_party_block(&mut page, 360, metadata_y, ship_to, Some("Ship to"));
    }

    let mut table_y = bill_to_end.min(metadata_y) - 44;
    table_y = table_y.max(430);
    page.line(72, table_y + 16, 540, table_y + 16);
    page.text("F2", 9, 72, table_y, "Description");
    page.text("F2", 9, 320, table_y, "Qty");
    page.text("F2", 9, 365, table_y, "Unit price");
    page.text("F2", 9, 445, table_y, "Tax");
    page.text_right("F2", 9, 540, table_y, "Amount");
    page.line(72, table_y - 10, 540, table_y - 10);
    table_y -= 30;

    for item in &invoice.line_items {
        page.text("F1", 10, 72, table_y, &truncate_pdf_text(&item.name, 52));
        page.text("F1", 10, 322, table_y, &item.quantity.to_string());
        page.text(
            "F1",
            10,
            365,
            table_y,
            &format_money_minor(item.unit_amount_minor, &invoice.currency),
        );
        page.text("F1", 10, 448, table_y, "-");
        page.text_right(
            "F1",
            10,
            540,
            table_y,
            &format_money_minor(item.amount_minor(), &invoice.currency),
        );
        table_y -= 14;
        if let Some(description) = &item.description {
            page.text("F1", 8, 72, table_y, &truncate_pdf_text(description, 72));
            table_y -= 18;
        } else {
            table_y -= 8;
        }
    }

    page.line(340, table_y + 6, 540, table_y + 6);
    let mut totals_y = table_y - 10;
    render_total_row(
        &mut page,
        &mut totals_y,
        "Subtotal",
        invoice.subtotal_minor(),
        &invoice.currency,
        false,
    );
    if invoice.discount_minor != 0 {
        render_total_row(
            &mut page,
            &mut totals_y,
            "Discount",
            -invoice.discount_minor,
            &invoice.currency,
            false,
        );
    }
    if invoice.tax_minor != 0 {
        render_total_row(
            &mut page,
            &mut totals_y,
            "Tax",
            invoice.tax_minor,
            &invoice.currency,
            false,
        );
    }
    if invoice.shipping_minor != 0 {
        render_total_row(
            &mut page,
            &mut totals_y,
            "Shipping",
            invoice.shipping_minor,
            &invoice.currency,
            false,
        );
    }
    render_total_row(
        &mut page,
        &mut totals_y,
        "Total",
        invoice.total_minor(),
        &invoice.currency,
        true,
    );
    render_total_row(
        &mut page,
        &mut totals_y,
        "Amount paid",
        invoice.amount_paid_minor,
        &invoice.currency,
        false,
    );
    render_total_row(
        &mut page,
        &mut totals_y,
        "Balance due",
        invoice.balance_due_minor(),
        &invoice.currency,
        true,
    );

    if invoice.amount_paid_minor > 0 {
        totals_y -= 12;
        page.text("F2", 11, 72, totals_y, "Payment history");
        totals_y -= 18;
        page.line(72, totals_y + 12, 540, totals_y + 12);
        page.text("F2", 9, 72, totals_y, "Payment method");
        page.text("F2", 9, 260, totals_y, "Date");
        page.text_right("F2", 9, 540, totals_y, "Amount paid");
        totals_y -= 18;
        page.text("F1", 10, 72, totals_y, payment_method_summary(invoice));
        page.text("F1", 10, 260, totals_y, &invoice.issue_date);
        page.text_right(
            "F1",
            10,
            540,
            totals_y,
            &format_money_minor(invoice.amount_paid_minor, &invoice.currency),
        );
        totals_y -= 18;
        page.text("F2", 9, 72, totals_y, "Receipt number");
        page.text(
            "F1",
            9,
            180,
            totals_y,
            &truncate_pdf_text(&invoice.receipt_number, 60),
        );
        totals_y -= 18;
        page.line(72, totals_y + 8, 540, totals_y + 8);
    }

    let mut footer_y = totals_y.min(118);
    if let Some(notes) = &invoice.notes {
        page.text("F1", 8, 72, footer_y, &truncate_pdf_text(notes, 95));
        footer_y -= 12;
    }
    if let Some(terms) = &invoice.terms {
        page.text("F1", 8, 72, footer_y, &truncate_pdf_text(terms, 95));
    }

    build_single_page_pdf(&page.content)
}

#[derive(Default)]
struct PdfPage {
    content: String,
}

impl PdfPage {
    fn text(&mut self, font: &str, size: i32, x: i32, y: i32, value: &str) {
        self.content.push_str(&format!(
            "BT /{font} {size} Tf {x} {y} Td ({}) Tj ET\n",
            pdf_escape(value)
        ));
    }

    fn text_right(&mut self, font: &str, size: i32, right_x: i32, y: i32, value: &str) {
        let width = estimated_pdf_text_width(value, size);
        self.text(font, size, right_x - width, y, value);
    }

    fn line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32) {
        self.content.push_str(&format!(
            "0.82 0.84 0.86 RG 0.7 w {x1} {y1} m {x2} {y2} l S\n"
        ));
    }
}

fn render_party_block(
    page: &mut PdfPage,
    x: i32,
    mut y: i32,
    party: &InvoiceParty,
    label: Option<&str>,
) -> i32 {
    if let Some(label) = label {
        page.text("F2", 9, x, y, label);
        y -= 15;
    }
    page.text("F2", 10, x, y, &party.display_name);
    y -= 13;
    for line in &party.address_lines {
        page.text("F1", 9, x, y, &truncate_pdf_text(line, 48));
        y -= 12;
    }
    if let Some(email) = &party.email {
        page.text("F1", 9, x, y, email);
        y -= 12;
    }
    if let Some(tax_id) = &party.tax_id {
        page.text("F1", 9, x, y, &format!("Tax ID {tax_id}"));
        y -= 12;
    }
    y
}

fn render_total_row(
    page: &mut PdfPage,
    y: &mut i32,
    label: &str,
    amount_minor: i64,
    currency: &str,
    bold: bool,
) {
    let font = if bold { "F2" } else { "F1" };
    let size = if bold { 11 } else { 10 };
    page.text(font, size, 360, *y, label);
    page.text_right(
        font,
        size,
        540,
        *y,
        &format_money_minor(amount_minor, currency),
    );
    *y -= if bold { 18 } else { 15 };
}

fn payment_method_summary(invoice: &InvoiceDocument) -> &str {
    invoice
        .payment_method_summary
        .as_deref()
        .or(invoice.payment_terms.as_deref())
        .unwrap_or("Paid online")
}

fn estimated_pdf_text_width(value: &str, font_size: i32) -> i32 {
    (value.chars().count() as i32 * font_size * 52) / 100
}

fn truncate_pdf_text(value: &str, max_chars: usize) -> String {
    let mut output = String::new();
    for character in value.chars().take(max_chars) {
        output.push(character);
    }
    if value.chars().count() > max_chars {
        output.push_str("...");
    }
    output
}

fn build_single_page_pdf(content: &str) -> Vec<u8> {
    let objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> /Contents 6 0 R >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_string(),
        format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content.len(),
            content
        ),
    ];
    let mut pdf = Vec::from("%PDF-1.4\n".as_bytes());
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", index + 1, object).as_bytes());
    }
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    pdf
}

fn pdf_escape(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            '(' => "\\(".to_string(),
            ')' => "\\)".to_string(),
            '\\' => "\\\\".to_string(),
            '\n' | '\r' | '\t' => " ".to_string(),
            character if character.is_ascii() && !character.is_control() => character.to_string(),
            _ => "?".to_string(),
        })
        .collect()
}

fn sanitize_filename_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect();
    sanitized.trim_matches('-').to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailAddress {
    pub local_part: String,
    pub domain: String,
}

impl MailAddress {
    pub fn parse(value: impl AsRef<str>) -> Option<Self> {
        let value = value.as_ref().trim();
        let (local_part, domain) = value.split_once('@')?;
        if local_part.is_empty() || domain.is_empty() || domain.contains('@') {
            return None;
        }
        Some(Self {
            local_part: local_part.to_ascii_lowercase(),
            domain: domain.to_ascii_lowercase(),
        })
    }

    pub fn as_email(&self) -> String {
        format!("{}@{}", self.local_part, self.domain)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundMailRequest {
    pub to: MailAddress,
    pub template_id: MailTemplateId,
    pub subject: String,
    pub text_body: String,
    pub html_body: Option<String>,
    pub reply_to: Option<MailAddress>,
    pub attachments: Vec<MailAttachment>,
}

impl OutboundMailRequest {
    pub fn sender_role(&self) -> MailSenderRole {
        self.template_id.sender_role()
    }

    pub fn submission_port() -> u16 {
        SMTP_SUBMISSION_STARTTLS_PORT
    }

    pub fn is_submission_ready(&self) -> bool {
        !self.subject.trim().is_empty()
            && !self.text_body.trim().is_empty()
            && self.to.domain.contains('.')
            && self
                .html_body
                .as_ref()
                .map(|body| body.to_ascii_lowercase().contains("charset"))
                .unwrap_or(true)
            && self.attachments.iter().all(|attachment| {
                !attachment.filename.trim().is_empty()
                    && !attachment.content_type.trim().is_empty()
                    && !attachment.bytes.is_empty()
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MimeRenderError {
    SubmissionNotReady,
    MissingFrom,
    MissingMessageId,
}

pub fn render_outbound_mime(
    request: &OutboundMailRequest,
    from: impl AsRef<str>,
    message_id: impl AsRef<str>,
) -> Result<String, MimeRenderError> {
    if !request.is_submission_ready() {
        return Err(MimeRenderError::SubmissionNotReady);
    }
    let from = sanitize_header_value(from.as_ref());
    if from.trim().is_empty() {
        return Err(MimeRenderError::MissingFrom);
    }
    let message_id = sanitize_header_value(message_id.as_ref());
    if message_id.trim().is_empty() {
        return Err(MimeRenderError::MissingMessageId);
    }

    let mixed_boundary = format!("agentnet-mail-mixed-{}", stable_boundary_seed(&message_id));
    let alternative_boundary = format!(
        "agentnet-mail-alt-{}",
        stable_boundary_seed(&request.subject)
    );
    let html_body = request.html_body.clone().unwrap_or_else(|| {
        format!(
            "<meta charset=\"UTF-8\"><pre>{}</pre>",
            escape_html(&request.text_body)
        )
    });

    let mut mime = String::new();
    mime.push_str(&format!("From: {from}\r\n"));
    mime.push_str(&format!("To: {}\r\n", request.to.as_email()));
    mime.push_str(&format!(
        "Subject: {}\r\n",
        sanitize_header_value(&request.subject)
    ));
    mime.push_str(&format!("Message-ID: <{message_id}>\r\n"));
    mime.push_str("MIME-Version: 1.0\r\n");
    mime.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{mixed_boundary}\"\r\n\r\n"
    ));

    mime.push_str(&format!("--{mixed_boundary}\r\n"));
    mime.push_str(&format!(
        "Content-Type: multipart/alternative; boundary=\"{alternative_boundary}\"\r\n\r\n"
    ));
    mime.push_str(&format!("--{alternative_boundary}\r\n"));
    mime.push_str("Content-Type: text/plain; charset=UTF-8\r\n");
    mime.push_str("Content-Transfer-Encoding: 8bit\r\n\r\n");
    mime.push_str(&request.text_body);
    mime.push_str("\r\n\r\n");
    mime.push_str(&format!("--{alternative_boundary}\r\n"));
    mime.push_str("Content-Type: text/html; charset=UTF-8\r\n");
    mime.push_str("Content-Transfer-Encoding: 8bit\r\n\r\n");
    mime.push_str(&html_body);
    mime.push_str("\r\n\r\n");
    mime.push_str(&format!("--{alternative_boundary}--\r\n"));

    for attachment in &request.attachments {
        mime.push_str(&format!("--{mixed_boundary}\r\n"));
        mime.push_str(&format!(
            "Content-Type: {}; name=\"{}\"\r\n",
            attachment.content_type,
            sanitize_header_value(&attachment.filename)
        ));
        mime.push_str("Content-Transfer-Encoding: base64\r\n");
        mime.push_str(&format!(
            "Content-Disposition: {}; filename=\"{}\"\r\n\r\n",
            attachment.disposition.as_str(),
            sanitize_header_value(&attachment.filename)
        ));
        mime.push_str(&base64_encode_wrapped(&attachment.bytes));
        mime.push_str("\r\n");
    }
    mime.push_str(&format!("--{mixed_boundary}--\r\n"));

    Ok(mime)
}

fn stable_boundary_seed(value: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn sanitize_header_value(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            '\r' | '\n' | '\t' => ' ',
            _ => character,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn escape_html(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&#39;".to_string(),
            _ => character.to_string(),
        })
        .collect()
}

fn base64_encode_wrapped(bytes: &[u8]) -> String {
    let encoded = base64_encode(bytes);
    let mut wrapped = String::with_capacity(encoded.len() + encoded.len() / 76 + 1);
    for chunk in encoded.as_bytes().chunks(76) {
        wrapped.push_str(std::str::from_utf8(chunk).unwrap());
        wrapped.push_str("\r\n");
    }
    wrapped
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = *chunk.get(1).unwrap_or(&0);
        let third = *chunk.get(2).unwrap_or(&0);
        let triple = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);

        encoded.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        encoded.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            encoded.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
        if chunk.len() > 2 {
            encoded.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
    }
    encoded
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailEventKind {
    OutboundRequested,
    OutboundAccepted,
    OutboundDeferred,
    OutboundBounced,
    InboundReceived,
    InvoiceGenerated,
    BackupCompleted,
    ReputationCheckCompleted,
}

impl MailEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OutboundRequested => "mail.outbound.requested",
            Self::OutboundAccepted => "mail.outbound.accepted",
            Self::OutboundDeferred => "mail.outbound.deferred",
            Self::OutboundBounced => "mail.outbound.bounced",
            Self::InboundReceived => "mail.inbound.received",
            Self::InvoiceGenerated => "mail.invoice.generated",
            Self::BackupCompleted => "mail.backup.completed",
            Self::ReputationCheckCompleted => "mail.reputation.check_completed",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "mail.outbound.requested" | "outbound_requested" => Some(Self::OutboundRequested),
            "mail.outbound.accepted" | "outbound_accepted" => Some(Self::OutboundAccepted),
            "mail.outbound.deferred" | "outbound_deferred" => Some(Self::OutboundDeferred),
            "mail.outbound.bounced" | "outbound_bounced" => Some(Self::OutboundBounced),
            "mail.inbound.received" | "inbound_received" => Some(Self::InboundReceived),
            "mail.invoice.generated" | "invoice_generated" => Some(Self::InvoiceGenerated),
            "mail.backup.completed" | "backup_completed" => Some(Self::BackupCompleted),
            "mail.reputation.check_completed" | "reputation_check_completed" => {
                Some(Self::ReputationCheckCompleted)
            }
            _ => None,
        }
    }
}

impl serde::Serialize for MailEventKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for MailEventKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::from_str(&value).ok_or_else(|| {
            serde::de::Error::custom(format!("unknown AgentNet MAIL event kind: {value}"))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MailCallerProduct {
    Website,
    Im,
    Eos,
    Ecc,
    Ax,
    Forge,
}

impl MailCallerProduct {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Website => "WEBSITE",
            Self::Im => "IM",
            Self::Eos => "EOS",
            Self::Ecc => "ECC",
            Self::Ax => "AX",
            Self::Forge => "FORGE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailLocale {
    Zh,
    En,
}

impl MailLocale {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailTemplateParam {
    pub key: String,
    pub value: String,
}

impl MailTemplateParam {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailBusinessContext {
    pub product: String,
    pub object_id: String,
    pub request_id: String,
}

impl MailBusinessContext {
    pub fn new(
        product: impl Into<String>,
        object_id: impl Into<String>,
        request_id: impl Into<String>,
    ) -> Self {
        Self {
            product: product.into(),
            object_id: object_id.into(),
            request_id: request_id.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailApiError {
    MissingIdempotencyKey,
    MissingActorPrincipal,
    MissingRequiredField(&'static str),
    InvalidTemplateId,
    InvalidWebhookTarget,
    SecretMustUseReference,
    BackupMustBeEncrypted,
    InvalidStorageRef,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailStableIdempotencyKey {
    value: String,
}

impl MailStableIdempotencyKey {
    pub fn new(
        caller_product: MailCallerProduct,
        idempotency_key: impl AsRef<str>,
    ) -> Result<Self, MailApiError> {
        let key = idempotency_key.as_ref().trim();
        if key.is_empty() {
            return Err(MailApiError::MissingIdempotencyKey);
        }
        Ok(Self {
            value: format!("{}:{key}", caller_product.as_str()),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailSendCommand {
    pub template_id: MailTemplateId,
    pub idempotency_key: String,
    pub caller_product: MailCallerProduct,
    pub actor_principal_id: String,
    pub to: MailAddress,
    pub locale: MailLocale,
    pub params: Vec<MailTemplateParam>,
    pub business_context: MailBusinessContext,
}

impl MailSendCommand {
    pub fn sender_role(&self) -> MailSenderRole {
        self.template_id.sender_role()
    }

    pub fn stable_idempotency_key(&self) -> Result<MailStableIdempotencyKey, MailApiError> {
        MailStableIdempotencyKey::new(self.caller_product, &self.idempotency_key)
    }

    pub fn validate(&self) -> Result<(), MailApiError> {
        self.stable_idempotency_key()?;
        if !is_principal_id(&self.actor_principal_id) {
            return Err(MailApiError::MissingActorPrincipal);
        }
        let spec = template_spec(self.template_id).ok_or(MailApiError::InvalidTemplateId)?;
        for required_field in spec.required_fields {
            if !self.has_param(required_field) {
                return Err(MailApiError::MissingRequiredField(required_field));
            }
        }
        Ok(())
    }

    pub fn has_param(&self, key: &str) -> bool {
        self.params
            .iter()
            .any(|param| param.key == key && !param.value.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailAttachmentSummary {
    pub filename: String,
    pub content_type: &'static str,
    pub disposition: &'static str,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_ref: Option<String>,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// artifact 稳定 id（由内容 sha256 派生，幂等重放同值）；WEBSITE 侧宽容映射读 artifact_id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    /// artifact 地址（与 storage_ref 同值的 agentnet-mail:// 地址）；WEBSITE 侧宽容映射读 artifact_url。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_url: Option<String>,
    /// 内联 base64 兜底：artifact 落盘不可用（未配 MAIL_ARTIFACT_ROOT）时携带附件原文，
    /// 保证 worker 投递路径仍能把发票 PDF 作为 MIME 附件带上；HTTP 响应里会被剥除。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
}

/// 标准 base64（带 padding）编码，用于附件内联兜底；自实现避免新增依赖。
pub fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

/// 标准 base64（带 padding）解码；非法输入返回 Err(非法字符/长度)。
pub fn decode_base64(encoded: &str) -> Result<Vec<u8>, String> {
    fn value_of(character: u8) -> Result<u32, String> {
        match character {
            b'A'..=b'Z' => Ok((character - b'A') as u32),
            b'a'..=b'z' => Ok((character - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((character - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            other => Err(format!("invalid base64 character: {}", other as char)),
        }
    }
    let trimmed: Vec<u8> = encoded
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if trimmed.len() % 4 != 0 {
        return Err("base64 length is not a multiple of 4".to_string());
    }
    let mut out = Vec::with_capacity(trimmed.len() / 4 * 3);
    for chunk in trimmed.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&byte| byte == b'=').count();
        if pad > 2 || chunk[..4 - pad].iter().any(|&byte| byte == b'=') {
            return Err("invalid base64 padding".to_string());
        }
        let mut triple: u32 = 0;
        for &byte in &chunk[..4 - pad] {
            triple = (triple << 6) | value_of(byte)?;
        }
        triple <<= 6 * pad as u32;
        out.push((triple >> 16) as u8);
        if pad < 2 {
            out.push((triple >> 8) as u8);
        }
        if pad < 1 {
            out.push(triple as u8);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PaymentSuccessCommand {
    pub send: MailSendCommand,
    pub invoice: InvoiceDocument,
}

impl PaymentSuccessCommand {
    pub fn validate(&self) -> Result<(), MailApiError> {
        if self.send.template_id != MailTemplateId::BillingInvoiceReady {
            return Err(MailApiError::InvalidTemplateId);
        }
        self.send.validate()
    }

    pub fn invoice_attachment_summary(
        &self,
    ) -> Result<MailAttachmentSummary, InvoiceGenerationError> {
        let attachment = generate_invoice_pdf_attachment(&self.invoice)?;
        Ok(MailAttachmentSummary {
            filename: attachment.filename,
            content_type: INVOICE_ATTACHMENT_CONTENT_TYPE,
            disposition: INVOICE_ATTACHMENT_DISPOSITION,
            storage_ref: None,
            size_bytes: attachment.bytes.len() as u64,
            sha256: None,
            artifact_id: None,
            artifact_url: None,
            content_base64: None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailHealthStatus {
    Ok,
    Degraded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailHealthComponent {
    pub name: String,
    pub status: MailHealthStatus,
    pub detail: String,
}

impl MailHealthComponent {
    pub fn ok(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: MailHealthStatus::Ok,
            detail: detail.into(),
        }
    }

    pub fn degraded(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: MailHealthStatus::Degraded,
            detail: detail.into(),
        }
    }

    pub fn failed(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: MailHealthStatus::Failed,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailHealthReport {
    pub host: String,
    pub checked_at: String,
    pub components: Vec<MailHealthComponent>,
}

impl MailHealthReport {
    pub fn component(&self, name: &str) -> Option<&MailHealthComponent> {
        self.components
            .iter()
            .find(|component| component.name == name)
    }

    pub fn overall_status(&self) -> MailHealthStatus {
        if self
            .components
            .iter()
            .any(|component| component.status == MailHealthStatus::Failed)
        {
            MailHealthStatus::Failed
        } else if self
            .components
            .iter()
            .any(|component| component.status == MailHealthStatus::Degraded)
        {
            MailHealthStatus::Degraded
        } else {
            MailHealthStatus::Ok
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailWebhookSubscription {
    pub id: String,
    pub caller_product: MailCallerProduct,
    pub target_url: String,
    pub event_kinds: Vec<MailEventKind>,
    pub signing_secret_ref: String,
    pub created_at: String,
}

impl MailWebhookSubscription {
    pub fn validate(&self) -> Result<(), MailApiError> {
        if !(self.target_url.starts_with("https://")
            || self.target_url.starts_with("http://127.0.0.1"))
        {
            return Err(MailApiError::InvalidWebhookTarget);
        }
        if !(self.signing_secret_ref.starts_with("vault://")
            || self.signing_secret_ref.starts_with("secret://")
            || self.signing_secret_ref.starts_with("secrets://"))
        {
            return Err(MailApiError::SecretMustUseReference);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailBackupRunReceipt {
    pub backup_id: String,
    pub source_host: String,
    pub anchor_host: String,
    pub encrypted: bool,
    pub storage_ref: String,
    pub bytes_written: u64,
    pub completed_at: String,
}

impl MailBackupRunReceipt {
    pub fn event_kind(&self) -> MailEventKind {
        MailEventKind::BackupCompleted
    }

    pub fn validate(&self) -> Result<(), MailApiError> {
        if !self.encrypted {
            return Err(MailApiError::BackupMustBeEncrypted);
        }
        if !(self.storage_ref.starts_with("yu://")
            || self.storage_ref.starts_with("s3://")
            || self.storage_ref.starts_with("seafile://"))
        {
            return Err(MailApiError::InvalidStorageRef);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailReputationClassification {
    Good,
    Watch,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MailReputationReport {
    pub check_id: String,
    pub target: String,
    pub score: u8,
    pub blacklisted: bool,
    pub blacklist_hits: Vec<String>,
    pub checked_at: String,
}

impl MailReputationReport {
    pub fn event_kind(&self) -> MailEventKind {
        MailEventKind::ReputationCheckCompleted
    }

    pub fn classification(&self) -> MailReputationClassification {
        if self.blacklisted || self.score < 60 {
            MailReputationClassification::Bad
        } else if self.score < 85 {
            MailReputationClassification::Watch
        } else {
            MailReputationClassification::Good
        }
    }
}

fn is_principal_id(value: &str) -> bool {
    value.starts_with("human:") || value.starts_with("agent:") || value.starts_with("org:")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPolicy {
    pub anchor_host: &'static str,
    pub source_host: &'static str,
    pub minimum_restore_drill: &'static str,
    pub secret_rule: &'static str,
}

pub fn backup_policy() -> BackupPolicy {
    BackupPolicy {
        anchor_host: "example-server-01",
        source_host: CANONICAL_MAIL_HOST,
        minimum_restore_drill: "quarterly_restore_drill_required",
        secret_rule: "secrets_stay_in_vault_or_project_secrets_not_repo",
    }
}

pub fn required_template_ids() -> Vec<&'static str> {
    TEMPLATE_SPECS
        .into_iter()
        .filter(|template| template.required)
        .map(|template| template.id.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_templates_cover_account_billing_system_and_support() {
        let templates = required_template_ids();
        assert!(templates.contains(&"account.email_verification"));
        assert!(templates.contains(&"account.login_verification"));
        assert!(templates.contains(&"account.password_reset"));
        assert!(templates.contains(&"account.security_notice"));
        assert!(templates.contains(&"billing.invoice_ready"));
        assert!(templates.contains(&"system.transactional_notice"));
        assert!(templates.contains(&"support.case_acknowledged"));
        assert!(!templates.contains(&"sales.inquiry_acknowledged"));
    }

    #[test]
    fn template_id_json_uses_public_dotted_contract_id() {
        let encoded = serde_json::to_string(&MailTemplateId::AccountEmailVerification).unwrap();
        assert_eq!(encoded, "\"account.email_verification\"");
        let decoded: MailTemplateId = serde_json::from_str("\"billing.invoice_ready\"").unwrap();
        assert_eq!(decoded, MailTemplateId::BillingInvoiceReady);
        assert!(serde_json::from_str::<MailTemplateId>("\"account_email_verification\"").is_err());
    }

    #[test]
    fn template_specs_cover_every_template_id() {
        let spec_ids: Vec<_> = template_specs().iter().map(|spec| spec.id).collect();
        assert_eq!(spec_ids.len(), ALL_TEMPLATE_IDS.len());
        for id in ALL_TEMPLATE_IDS {
            assert!(
                spec_ids.contains(id),
                "missing template spec for {}",
                id.as_str()
            );
        }
    }

    #[test]
    fn fixed_templates_have_commercial_structure() {
        for spec in template_specs() {
            assert!(!spec.subject_zh.trim().is_empty());
            assert!(!spec.subject_en.trim().is_empty());
            assert!(!spec.preheader_zh.trim().is_empty());
            assert!(!spec.preheader_en.trim().is_empty());
            assert!(!spec.primary_cta_zh.trim().is_empty());
            assert!(!spec.primary_cta_en.trim().is_empty());
            assert!(spec.required_fields.len() >= 4, "{}", spec.id.as_str());
            assert!(spec.body_sections.len() >= 5, "{}", spec.id.as_str());
            assert!(
                spec.body_sections.contains(&"brand_header"),
                "{}",
                spec.id.as_str()
            );
            assert!(
                spec.body_sections.contains(&"support_footer"),
                "{}",
                spec.id.as_str()
            );
        }
    }

    #[test]
    fn receipt_template_has_itemized_payment_shape() {
        let spec = template_spec(MailTemplateId::BillingInvoiceReady).unwrap();
        assert_eq!(spec.layout, MailTemplateLayout::Receipt);
        for field in [
            "receipt_number",
            "line_items",
            "subtotal",
            "tax",
            "total",
            "view_url",
            "invoice_pdf_attachment",
        ] {
            assert!(spec.required_fields.contains(&field), "missing {field}");
        }
        assert!(spec.body_sections.contains(&"itemized_summary"));
        assert!(spec.body_sections.contains(&"total_status_card"));
    }

    #[test]
    fn payment_success_mail_requires_generated_invoice_pdf_attachment() {
        let parsed: serde_json::Value = serde_json::from_str(TEMPLATE_CATALOG_JSON).unwrap();
        let billing_template = parsed["templates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|template| template["id"] == "billing.invoice_ready")
            .unwrap();
        let required_fields = billing_template["required_fields"].as_array().unwrap();
        assert!(
            required_fields
                .iter()
                .any(|field| field == "invoice_pdf_attachment"),
            "billing.invoice_ready must require the generated PDF invoice attachment"
        );
        assert_eq!(
            billing_template["attachment_contract"]["content_type"],
            "application/pdf"
        );
        assert_eq!(
            billing_template["attachment_contract"]["disposition"],
            "attachment"
        );
    }

    #[test]
    fn invoice_generator_calculates_itemized_totals() {
        let invoice = sample_invoice_document();
        assert_eq!(invoice.subtotal_minor(), 12900);
        assert_eq!(invoice.total_minor(), 13720);
        assert_eq!(invoice.balance_due_minor(), 0);
        assert_eq!(
            format_money_minor(invoice.total_minor(), &invoice.currency),
            "USD 137.20"
        );
    }

    #[test]
    fn invoice_pdf_attachment_is_generated_for_payment_success_mail() {
        let invoice = sample_invoice_document();
        let to = MailAddress::parse("customer@example.com").unwrap();
        let mail = build_payment_success_mail(
            to,
            "AgentNet receipt: USD 137.20",
            "Your payment succeeded. The invoice PDF is attached.",
            Some("<meta charset=\"UTF-8\"><p>Your payment succeeded.</p>".to_string()),
            &invoice,
        )
        .unwrap();

        assert_eq!(mail.template_id, MailTemplateId::BillingInvoiceReady);
        assert_eq!(mail.sender_role(), MailSenderRole::NoReply);
        assert_eq!(mail.attachments.len(), 1);
        assert!(mail.is_submission_ready());

        let attachment = &mail.attachments[0];
        assert_eq!(attachment.content_type, INVOICE_ATTACHMENT_CONTENT_TYPE);
        assert_eq!(
            attachment.disposition.as_str(),
            INVOICE_ATTACHMENT_DISPOSITION
        );
        assert_eq!(attachment.filename, "agentnet-invoice-INV-2026-0001.pdf");
        assert!(attachment.is_invoice_pdf());

        let pdf_text = String::from_utf8_lossy(&attachment.bytes);
        assert!(pdf_text.contains("(Invoice) Tj"));
        assert!(!pdf_text.contains("(Receipt) Tj"));
        assert!(pdf_text.contains("Invoice number INV-2026-0001"));
        assert!(pdf_text.contains("Receipt number RCP-2026-0001"));
        assert!(pdf_text.contains("Description"));
        assert!(pdf_text.contains("Amount paid"));
        assert!(pdf_text.contains("Payment history"));
        assert!(pdf_text.contains("USD 137.20"));
        assert!(pdf_text.ends_with("%%EOF\n"));
    }

    #[test]
    fn payment_success_mime_contains_generated_invoice_pdf_attachment() {
        let invoice = sample_invoice_document();
        let to = MailAddress::parse("customer@example.com").unwrap();
        let mail = build_payment_success_mail(
            to,
            "AgentNet receipt: USD 137.20",
            "Your payment succeeded. The invoice PDF is attached.",
            Some("<meta charset=\"UTF-8\"><p>Your payment succeeded.</p>".to_string()),
            &invoice,
        )
        .unwrap();

        let mime = render_outbound_mime(
            &mail,
            MailSenderRole::NoReply.mailbox(),
            "mail-2026-0001@aiagentnet.cloud",
        )
        .unwrap();

        assert!(mime.contains("Content-Type: multipart/mixed;"));
        assert!(mime.contains("Content-Type: multipart/alternative;"));
        assert!(mime.contains(
            "Content-Type: application/pdf; name=\"agentnet-invoice-INV-2026-0001.pdf\""
        ));
        assert!(mime.contains(
            "Content-Disposition: attachment; filename=\"agentnet-invoice-INV-2026-0001.pdf\""
        ));
        assert!(mime.contains("Content-Transfer-Encoding: base64"));
        assert!(mime.contains("JVBERi0xLjQ"));
    }

    #[test]
    fn base64_helpers_roundtrip_and_reject_invalid_input() {
        let bytes: Vec<u8> = (0u8..=255).collect();
        assert_eq!(decode_base64(&encode_base64(&bytes)).unwrap(), bytes);
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert!(decode_base64("Zg=").is_err());
        assert!(decode_base64("####").is_err());
        assert!(decode_base64("Z===").is_err());
    }

    #[test]
    fn invoice_filename_with_chinese_invoice_number_stays_ascii_header_safe() {
        // MIME 头里的 filename 参数必须 ASCII 安全：中文发票号经清洗后不进文件名，
        // 避免依赖各邮件客户端对 RFC2231/5987 编码的兼容差异。
        let mut invoice = sample_invoice_document();
        invoice.invoice_number = "发票-2026-0001号".to_string();
        let filename = invoice.invoice_filename();
        assert!(filename.is_ascii(), "filename must be ASCII: {filename}");
        assert!(filename.starts_with("agentnet-invoice-"));
        assert!(filename.ends_with("-2026-0001.pdf"));
        assert!(!filename.contains(' '));
    }

    #[test]
    fn invoice_generation_rejects_empty_line_items() {
        let mut invoice = sample_invoice_document();
        invoice.line_items.clear();
        assert_eq!(
            generate_invoice_pdf_attachment(&invoice),
            Err(InvoiceGenerationError::MissingLineItems)
        );
    }

    #[test]
    fn account_action_templates_have_expiry_and_action_url() {
        for id in [
            MailTemplateId::AccountEmailVerification,
            MailTemplateId::AccountLoginVerification,
            MailTemplateId::AccountPasswordReset,
        ] {
            let spec = template_spec(id).unwrap();
            assert_eq!(spec.layout, MailTemplateLayout::ActionRequired);
            assert!(spec.required_fields.contains(&"action_url"));
            assert!(spec.required_fields.contains(&"expires_minutes"));
            assert_eq!(spec.sender_role(), MailSenderRole::NoReply);
        }
    }

    #[test]
    fn template_catalog_json_matches_contract_specs() {
        let parsed: serde_json::Value = serde_json::from_str(TEMPLATE_CATALOG_JSON).unwrap();
        let templates = parsed
            .get("templates")
            .and_then(|value| value.as_array())
            .expect("templates array");
        assert_eq!(templates.len(), template_specs().len());
        let json_ids: Vec<&str> = templates
            .iter()
            .map(|value| {
                value
                    .get("id")
                    .and_then(|id| id.as_str())
                    .expect("template id")
            })
            .collect();
        for spec in template_specs() {
            assert!(json_ids.contains(&spec.id.as_str()), "{}", spec.id.as_str());
        }
        assert_eq!(
            parsed["body_forbidden_fields"].as_array().unwrap().len(),
            BODY_FORBIDDEN_FIELDS.len()
        );
        let layout_assets = parsed["layout_assets"].as_object().unwrap();
        for layout in [
            MailTemplateLayout::ActionRequired,
            MailTemplateLayout::Receipt,
            MailTemplateLayout::Notice,
            MailTemplateLayout::Conversation,
            MailTemplateLayout::Digest,
        ] {
            assert!(
                layout_assets.contains_key(layout.as_str()),
                "missing layout asset {}",
                layout.as_str()
            );
        }
    }

    #[test]
    fn mail_api_v1_contract_json_is_consumer_protocol_source() {
        let parsed: serde_json::Value = serde_json::from_str(MAIL_API_V1_CONTRACT_JSON).unwrap();
        assert_eq!(parsed["product"].as_str().unwrap(), "MAIL");
        assert_eq!(
            parsed["canonical_host"].as_str().unwrap(),
            CANONICAL_MAIL_HOST
        );
        assert_eq!(parsed["base_path"].as_str().unwrap(), "/mail/v1");
        assert!(parsed["boundary"]["consumer_rule"]
            .as_str()
            .unwrap()
            .contains("must not fork MAIL templates"));

        let endpoints = parsed["endpoints"].as_array().unwrap();
        for required_path in [
            "/mail/v1/send",
            "/mail/v1/payment-success",
            "/mail/v1/messages",
            "/mail/v1/messages/{message_id}",
            "/mail/v1/messages/{message_id}/events",
            "/mail/v1/messages/{message_id}/attachments",
            "/mail/v1/events",
            "/mail/v1/inbound/messages",
            "/mail/v1/inbound/messages/{inbound_id}",
            "/mail/v1/templates",
            "/mail/v1/templates/{template_id}",
            "/mail/v1/openapi.json",
            "/mail/v1/contract.json",
            "/mail/v1/health",
            "/mail/v1/webhooks/subscriptions",
            "/mail/v1/webhooks/subscriptions/{subscription_id}",
            "/mail/v1/webhooks/deliveries",
            "/mail/v1/webhooks/deliveries/{delivery_id}",
            "/mail/v1/webhooks/deliveries/{delivery_id}/retry",
        ] {
            assert!(
                endpoints
                    .iter()
                    .any(|endpoint| endpoint["path"].as_str() == Some(required_path)),
                "missing endpoint {required_path}"
            );
        }

        assert_eq!(parsed["schemas"]["MailAddress"]["type"], "object");
        assert_eq!(parsed["schemas"]["MailTemplateParam"]["type"], "object");
        assert!(parsed["schemas"]["MailSendCommand"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field.as_str() == Some("business_context")));
        assert_eq!(
            parsed["schemas"]["MailMessageListResponse"]["properties"]["messages"]
                .as_str()
                .unwrap(),
            "MailMessageResponse[]"
        );
        assert_eq!(
            parsed["schemas"]["MailEventListResponse"]["properties"]["events"]
                .as_str()
                .unwrap(),
            "MailEventRecord[]"
        );
        assert_eq!(
            parsed["schemas"]["MailTemplateListResponse"]["properties"]["templates"]
                .as_str()
                .unwrap(),
            "MailTemplateRecord[]"
        );
        assert_eq!(
            parsed["schemas"]["MailWebhookDeliveryListResponse"]["properties"]["deliveries"]
                .as_str()
                .unwrap(),
            "MailWebhookDeliveryRecord[]"
        );
        assert_eq!(
            parsed["schemas"]["MailBusinessContext"]["properties"]["object_id"]
                .as_str()
                .unwrap(),
            "Stable caller object id such as account id, payment id, order id, task id, case id, or deployment id."
        );
        assert_eq!(
            parsed["template_ids"]["billing.invoice_ready"]["attachment_required"]
                .as_str()
                .unwrap(),
            "payment-success"
        );
        assert!(parsed["consumer_checklist"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item
                .as_str()
                .unwrap()
                .contains("do not send to as a raw string")));
    }

    #[test]
    fn mail_client_ui_contract_json_is_client_protocol_source() {
        let parsed: serde_json::Value = serde_json::from_str(MAIL_CLIENT_UI_CONTRACT_JSON).unwrap();
        assert_eq!(parsed["product"].as_str().unwrap(), "MAIL");
        assert_eq!(parsed["version"].as_str().unwrap(), "1.2.0");
        assert_eq!(parsed["base_path"].as_str().unwrap(), "/mail/v1/client");

        let endpoints = parsed["endpoints"].as_array().unwrap();
        for required_path in [
            "/mail/v1/client/contract.json",
            "/mail/v1/client/accounts",
            "/mail/v1/client/accounts/{account_id}/folders",
            "/mail/v1/client/accounts/{account_id}/messages",
            "/mail/v1/client/accounts/{account_id}/messages/{message_id}",
            "/mail/v1/client/accounts/{account_id}/messages/{message_id}/state",
            "/mail/v1/client/accounts/{account_id}/messages/{message_id}/move",
            "/mail/v1/client/accounts/{account_id}/threads/{thread_id}",
            "/mail/v1/client/accounts/{account_id}/drafts",
            "/mail/v1/client/accounts/{account_id}/drafts/{draft_id}",
            "/mail/v1/client/accounts/{account_id}/drafts/{draft_id}/send",
            "/mail/v1/client/accounts/{account_id}/compose/send",
        ] {
            assert!(
                endpoints
                    .iter()
                    .any(|endpoint| endpoint["path"].as_str() == Some(required_path)),
                "missing endpoint {required_path}"
            );
        }
        assert!(endpoints.iter().any(|endpoint| {
            endpoint["method"].as_str() == Some("GET")
                && endpoint["path"].as_str() == Some("/mail/v1/client/accounts/{account_id}/drafts")
                && endpoint["response"].as_str() == Some("MailClientDraftListResponse")
        }));
    }

    #[test]
    fn mail_api_openapi_json_covers_consumer_routes() {
        let parsed: serde_json::Value = serde_json::from_str(MAIL_API_OPENAPI_JSON).unwrap();
        assert_eq!(parsed["openapi"].as_str().unwrap(), "3.1.0");
        assert_eq!(
            parsed["info"]["title"].as_str().unwrap(),
            "AgentNet MAIL API"
        );
        assert_eq!(parsed["info"]["version"].as_str().unwrap(), "1.1.0");
        assert_eq!(
            parsed["servers"][0]["url"].as_str().unwrap(),
            "https://mail.aiagentnet.cloud"
        );
        for required_path in [
            "/mail/v1/send",
            "/mail/v1/payment-success",
            "/mail/v1/messages",
            "/mail/v1/messages/{message_id}",
            "/mail/v1/messages/{message_id}/events",
            "/mail/v1/messages/{message_id}/attachments",
            "/mail/v1/events",
            "/mail/v1/inbound/messages",
            "/mail/v1/inbound/messages/{inbound_id}",
            "/mail/v1/templates",
            "/mail/v1/templates/{template_id}",
            "/mail/v1/openapi.json",
            "/mail/v1/contract.json",
            "/mail/v1/health",
            "/mail/v1/webhooks/subscriptions",
            "/mail/v1/webhooks/subscriptions/{subscription_id}",
            "/mail/v1/webhooks/deliveries",
            "/mail/v1/webhooks/deliveries/{delivery_id}",
            "/mail/v1/webhooks/deliveries/{delivery_id}/retry",
        ] {
            assert!(
                parsed["paths"]
                    .as_object()
                    .unwrap()
                    .contains_key(required_path),
                "OpenAPI missing path {required_path}"
            );
        }
        assert!(parsed["components"]["securitySchemes"]
            .as_object()
            .unwrap()
            .contains_key("BearerAuth"));
        assert!(parsed["components"]["securitySchemes"]
            .as_object()
            .unwrap()
            .contains_key("RootHmacSignature"));
        assert!(parsed["components"]["schemas"]
            .as_object()
            .unwrap()
            .contains_key("MailWebhookDeliveryRecord"));
        assert_eq!(
            parsed["components"]["schemas"]["MailSendCommand"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>(),
            vec![
                "template_id",
                "idempotency_key",
                "caller_product",
                "actor_principal_id",
                "to",
                "locale",
                "params",
                "business_context"
            ]
        );
    }

    #[test]
    fn consumer_protocol_doc_mentions_stable_mail_api_shapes() {
        let protocol = include_str!("../../../../文档/CONSUMER_PROTOCOL.md");
        for required in [
            "MAIL 是独立产品线",
            "MAIL 不负责改 WEBSITE、IM、EOS、ECC、AgentX 的业务代码",
            "不要传裸字符串邮箱",
            "`params` 必须是数组",
            "`POST /mail/v1/payment-success`",
            "PDF 发票生成失败时，MAIL 不得发送无附件支付成功邮件",
            "`GET /mail/v1/events`",
            "`GET /mail/v1/templates`",
            "成熟邮件平台对照口径",
            "x-agentnet-signature",
            "事件是事实，不是命令",
        ] {
            assert!(
                protocol.contains(required),
                "consumer protocol missing {required}"
            );
        }
    }

    #[test]
    fn template_layout_html_assets_cover_contract_sections() {
        for spec in template_specs() {
            let html = template_layout_html(spec.layout);
            assert!(html.contains("<table"), "{}", spec.layout.as_str());
            assert!(html.contains("max-width:640px"), "{}", spec.layout.as_str());
            assert!(html.contains("{{preheader}}"), "{}", spec.layout.as_str());

            for section in spec.body_sections {
                let marker = format!("data-section=\"{section}\"");
                assert!(
                    html.contains(&marker),
                    "{} missing {section}",
                    spec.layout.as_str()
                );
            }

            for forbidden in BODY_FORBIDDEN_FIELDS {
                assert!(
                    !html.contains(forbidden),
                    "{} leaks forbidden placeholder {forbidden}",
                    spec.layout.as_str()
                );
            }
        }
    }

    #[test]
    fn transactional_mail_uses_submission_port_not_mta_port() {
        assert_eq!(
            OutboundMailRequest::submission_port(),
            SMTP_SUBMISSION_STARTTLS_PORT
        );
        assert_ne!(OutboundMailRequest::submission_port(), SMTP_MTA_PORT);
    }

    #[test]
    fn noreply_sender_is_not_reply_allowed() {
        assert_eq!(
            MailTemplateId::AccountEmailVerification.sender_role(),
            MailSenderRole::NoReply
        );
        assert!(!MailTemplateId::AccountEmailVerification
            .sender_role()
            .reply_allowed());
        assert!(MailTemplateId::SupportCaseAcknowledged
            .sender_role()
            .reply_allowed());
    }

    #[test]
    fn mail_api_send_command_uses_stable_product_scoped_idempotency() {
        let command = sample_send_command();
        let key = command.stable_idempotency_key().unwrap();

        assert_eq!(key.as_str(), "WEBSITE:signup-email-verify-req-1");
        assert_eq!(
            command.template_id,
            MailTemplateId::AccountEmailVerification
        );
        assert_eq!(command.sender_role(), MailSenderRole::NoReply);
        assert!(command.validate().is_ok());
    }

    #[test]
    fn payment_success_command_requires_invoice_pdf_attachment_contract() {
        let command = PaymentSuccessCommand {
            send: MailSendCommand {
                template_id: MailTemplateId::BillingInvoiceReady,
                idempotency_key: "payment-pay-001".to_string(),
                caller_product: MailCallerProduct::Ecc,
                actor_principal_id: "human:00000000-0000-0000-0000-000000000011".to_string(),
                to: MailAddress::parse("customer@example.com").unwrap(),
                locale: MailLocale::En,
                params: vec![
                    MailTemplateParam::new("recipient_name", "Example Customer"),
                    MailTemplateParam::new("customer_email", "customer@example.com"),
                    MailTemplateParam::new("receipt_number", "RCP-2026-0001"),
                    MailTemplateParam::new("invoice_number", "INV-2026-0001"),
                    MailTemplateParam::new("issue_date", "2026-06-07"),
                    MailTemplateParam::new("payment_method_summary", "Paid online"),
                    MailTemplateParam::new("currency", "USD"),
                    MailTemplateParam::new("line_items", "AgentNet Pro monthly seat"),
                    MailTemplateParam::new("subtotal", "USD 129.00"),
                    MailTemplateParam::new("tax", "USD 8.20"),
                    MailTemplateParam::new("total", "USD 137.20"),
                    MailTemplateParam::new("view_url", "https://www.aiagentnet.cloud/billing"),
                ],
                business_context: MailBusinessContext::new("ECC", "pay_001", "req_001"),
            },
            invoice: sample_invoice_document(),
        };

        let attachment = command.invoice_attachment_summary().unwrap();

        assert_eq!(attachment.filename, "agentnet-invoice-INV-2026-0001.pdf");
        assert_eq!(attachment.content_type, "application/pdf");
        assert_eq!(attachment.disposition, "attachment");
        assert_eq!(
            command.validate().unwrap_err(),
            MailApiError::MissingRequiredField("invoice_pdf_attachment")
        );
    }

    #[test]
    fn mail_health_report_classifies_degraded_components() {
        let report = MailHealthReport {
            host: CANONICAL_MAIL_HOST.to_string(),
            checked_at: "2026-06-07T12:00:00Z".to_string(),
            components: vec![
                MailHealthComponent::ok("dns", "A/MX/SPF/DKIM/DMARC aligned"),
                MailHealthComponent::ok("ptr", "PTR matches mail.aiagentnet.cloud"),
                MailHealthComponent::degraded("reputation", "gmail spam placement observed"),
            ],
        };

        assert_eq!(report.overall_status(), MailHealthStatus::Degraded);
        assert_eq!(
            report.component("reputation").unwrap().status,
            MailHealthStatus::Degraded
        );
        assert!(report.component("smtp").is_none());
    }

    #[test]
    fn webhook_subscription_requires_signature_secret_reference_not_secret_value() {
        let subscription = MailWebhookSubscription {
            id: "whsub_001".to_string(),
            caller_product: MailCallerProduct::Website,
            target_url: "https://www.aiagentnet.cloud/api/mail/events".to_string(),
            event_kinds: vec![
                MailEventKind::OutboundAccepted,
                MailEventKind::OutboundBounced,
            ],
            signing_secret_ref: "vault://mail/webhooks/website".to_string(),
            created_at: "2026-06-07T12:00:00Z".to_string(),
        };

        assert!(subscription.validate().is_ok());

        let mut leaking = subscription.clone();
        leaking.signing_secret_ref = "super-secret-plaintext".to_string();
        assert_eq!(
            leaking.validate(),
            Err(MailApiError::SecretMustUseReference)
        );
    }

    #[test]
    fn mail_event_kind_json_uses_protocol_event_names() {
        assert_eq!(
            serde_json::to_string(&MailEventKind::OutboundAccepted).unwrap(),
            "\"mail.outbound.accepted\""
        );
        assert_eq!(
            serde_json::from_str::<MailEventKind>("\"mail.outbound.accepted\"").unwrap(),
            MailEventKind::OutboundAccepted
        );
        assert_eq!(
            serde_json::from_str::<MailEventKind>("\"outbound_accepted\"").unwrap(),
            MailEventKind::OutboundAccepted
        );

        let subscription = serde_json::from_str::<MailWebhookSubscription>(
            r#"{
              "id": "whsub_website_mail_events",
              "caller_product": "WEBSITE",
              "target_url": "https://www.aiagentnet.cloud/api/email/webhook",
              "event_kinds": ["mail.outbound.accepted", "mail.inbound.received"],
              "signing_secret_ref": "secret://agentnet-mail/webhooks/website",
              "created_at": "2026-06-07T12:00:00Z"
            }"#,
        )
        .unwrap();

        assert_eq!(
            subscription.event_kinds,
            vec![
                MailEventKind::OutboundAccepted,
                MailEventKind::InboundReceived
            ]
        );
        let encoded = serde_json::to_value(&subscription).unwrap();
        assert_eq!(
            encoded["event_kinds"],
            serde_json::json!(["mail.outbound.accepted", "mail.inbound.received"])
        );
    }

    #[test]
    fn backup_and_reputation_reports_have_event_kind_bindings() {
        let backup = MailBackupRunReceipt {
            backup_id: "backup_001".to_string(),
            source_host: CANONICAL_MAIL_HOST.to_string(),
            anchor_host: "example-server-01".to_string(),
            encrypted: true,
            storage_ref: "yu://mail/2026-06-07/backup_001".to_string(),
            bytes_written: 1024,
            completed_at: "2026-06-07T12:30:00Z".to_string(),
        };
        let reputation = MailReputationReport {
            check_id: "rep_001".to_string(),
            target: CANONICAL_MAIL_HOST.to_string(),
            score: 91,
            blacklisted: false,
            blacklist_hits: vec![],
            checked_at: "2026-06-07T12:35:00Z".to_string(),
        };

        assert_eq!(backup.event_kind(), MailEventKind::BackupCompleted);
        assert!(backup.validate().is_ok());
        assert_eq!(
            reputation.event_kind(),
            MailEventKind::ReputationCheckCompleted
        );
        assert_eq!(
            reputation.classification(),
            MailReputationClassification::Good
        );
    }

    #[test]
    fn mail_persistence_migration_defines_product_tables() {
        for table in [
            "mail_outbound_queue",
            "mail_inbound_message_index",
            "mail_webhook_subscription",
            "mail_webhook_delivery",
            "mail_backup_run",
            "mail_reputation_check",
        ] {
            assert!(
                MAIL_PRODUCT_PERSISTENCE_MIGRATION_SQL.contains(table),
                "missing table {table}"
            );
        }
        assert!(MAIL_PRODUCT_PERSISTENCE_MIGRATION_SQL.contains("caller_product"));
        assert!(MAIL_PRODUCT_PERSISTENCE_MIGRATION_SQL.contains("idempotency_key"));
        assert!(MAIL_PRODUCT_PERSISTENCE_MIGRATION_SQL
            .contains("UNIQUE (caller_product, idempotency_key)"));
    }

    fn sample_invoice_document() -> InvoiceDocument {
        InvoiceDocument {
            invoice_number: "INV-2026-0001".to_string(),
            receipt_number: "RCP-2026-0001".to_string(),
            issue_date: "2026-06-07".to_string(),
            due_date: Some("2026-06-07".to_string()),
            payment_terms: Some("Paid on receipt".to_string()),
            payment_method_summary: Some("Paid online".to_string()),
            currency: "USD".to_string(),
            from: InvoiceParty {
                display_name: "AgentNet".to_string(),
                address_lines: vec!["aiagentnet.cloud".to_string()],
                email: Some("billing@aiagentnet.cloud".to_string()),
                tax_id: None,
            },
            bill_to: InvoiceParty {
                display_name: "Example Customer".to_string(),
                address_lines: vec!["Customer workspace".to_string()],
                email: Some("customer@example.com".to_string()),
                tax_id: None,
            },
            ship_to: None,
            line_items: vec![
                InvoiceLineItem {
                    name: "AgentNet Pro monthly seat".to_string(),
                    description: Some("1 workspace".to_string()),
                    quantity: 1,
                    unit_amount_minor: 9900,
                },
                InvoiceLineItem {
                    name: "MAIL product add-on".to_string(),
                    description: None,
                    quantity: 1,
                    unit_amount_minor: 3000,
                },
            ],
            custom_fields: vec![InvoiceCustomField {
                name: "Workspace".to_string(),
                value: "agentnet-demo".to_string(),
            }],
            discount_minor: 0,
            tax_minor: 820,
            shipping_minor: 0,
            amount_paid_minor: 13720,
            notes: Some("Thank you for your payment.".to_string()),
            terms: Some("This invoice was generated by AgentNet MAIL.".to_string()),
        }
    }

    fn sample_send_command() -> MailSendCommand {
        MailSendCommand {
            template_id: MailTemplateId::AccountEmailVerification,
            idempotency_key: "signup-email-verify-req-1".to_string(),
            caller_product: MailCallerProduct::Website,
            actor_principal_id: "human:00000000-0000-0000-0000-000000000010".to_string(),
            to: MailAddress::parse("customer@example.com").unwrap(),
            locale: MailLocale::Zh,
            params: vec![
                MailTemplateParam::new("recipient_name", "Example Customer"),
                MailTemplateParam::new("account_email", "customer@example.com"),
                MailTemplateParam::new(
                    "action_url",
                    "https://www.aiagentnet.cloud/auth/email/verify?token=redacted",
                ),
                MailTemplateParam::new("expires_minutes", "15"),
                MailTemplateParam::new("request_id", "req_001"),
            ],
            business_context: MailBusinessContext::new("WEBSITE", "acct_001", "req_001"),
        }
    }
}
