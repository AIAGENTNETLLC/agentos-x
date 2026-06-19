use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[cfg(feature = "schema")]
use schemars::JsonSchema;

/// RFC 5322 mail address with optional display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct MailAddress {
    pub local: String,
    pub domain: String,
    pub display_name: Option<String>,
}

impl MailAddress {
    pub fn new(local: impl Into<String>, domain: impl Into<String>) -> Self {
        Self {
            local: local.into(),
            domain: domain.into(),
            display_name: None,
        }
    }

    pub fn with_display_name(
        local: impl Into<String>,
        domain: impl Into<String>,
        display_name: impl Into<String>,
    ) -> Self {
        Self {
            local: local.into(),
            domain: domain.into(),
            display_name: Some(display_name.into()),
        }
    }

    pub fn address(&self) -> String {
        format!("{}@{}", self.local, self.domain)
    }
}

impl fmt::Display for MailAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.display_name {
            Some(name) => write!(f, "{} <{}@{}>", name, self.local, self.domain),
            None => write!(f, "{}@{}", self.local, self.domain),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MailAddressParseError(String);

impl fmt::Display for MailAddressParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid mail address: {}", self.0)
    }
}

impl std::error::Error for MailAddressParseError {}

impl FromStr for MailAddress {
    type Err = MailAddressParseError;

    /// Parses "Display Name <local@domain>" or "local@domain".
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if let Some(lt) = s.find('<') {
            // "Display Name <local@domain>"
            let display_name = s[..lt].trim().trim_matches('"').to_string();
            let rest = &s[lt + 1..];
            let gt = rest
                .find('>')
                .ok_or_else(|| MailAddressParseError(s.to_string()))?;
            let addr = rest[..gt].trim();
            let (local, domain) = split_addr(addr, s)?;
            Ok(MailAddress {
                local,
                domain,
                display_name: if display_name.is_empty() {
                    None
                } else {
                    Some(display_name)
                },
            })
        } else {
            let (local, domain) = split_addr(s, s)?;
            Ok(MailAddress {
                local,
                domain,
                display_name: None,
            })
        }
    }
}

fn split_addr(addr: &str, original: &str) -> Result<(String, String), MailAddressParseError> {
    let at = addr
        .rfind('@')
        .ok_or_else(|| MailAddressParseError(original.to_string()))?;
    let local = addr[..at].to_string();
    let domain = addr[at + 1..].to_string();
    if local.is_empty() || domain.is_empty() {
        return Err(MailAddressParseError(original.to_string()));
    }
    Ok((local, domain))
}
