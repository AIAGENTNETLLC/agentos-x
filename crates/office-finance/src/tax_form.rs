//! Printable tax declaration form export (L0).
//! Product: ledger summary → jurisdiction form layout → printable text/PDF-ready payload.
//! NOT tax-authority API / e-file.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TaxFormError {
    #[error("unsupported jurisdiction: {0} (L0 first-ship: US, DE)")]
    UnsupportedJurisdiction(String),
    #[error("validation: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaxFormExportRequest {
    /// ISO jurisdiction code: US | DE
    pub jurisdiction: String,
    /// Tax year e.g. 2025
    pub tax_year: i32,
    /// Taxpayer display name
    pub taxpayer_name: String,
    /// Optional EIN / Steuernummer
    #[serde(default)]
    pub taxpayer_id: Option<String>,
    /// Gross income / revenue from ledger
    pub gross_income: String,
    /// Deductible expenses total
    pub expenses: String,
    /// Currency code
    #[serde(default = "default_currency")]
    pub currency: String,
}

fn default_currency() -> String {
    "USD".into()
}

#[derive(Debug, Clone, Serialize)]
pub struct TaxFormExportResult {
    pub jurisdiction: String,
    pub form_id: String,
    pub form_title: String,
    pub tax_year: i32,
    pub printable_text: String,
    pub fields: serde_json::Value,
    pub disclaimer: String,
}

fn parse_amount(s: &str, field: &str) -> Result<f64, TaxFormError> {
    s.trim()
        .replace(',', "")
        .parse::<f64>()
        .map_err(|_| TaxFormError::Validation(format!("{field} invalid number")))
}

/// Export one main-path printable tax form for US or DE (L0 acceptance).
pub fn export_tax_form(req: &TaxFormExportRequest) -> Result<TaxFormExportResult, TaxFormError> {
    let j = req.jurisdiction.trim().to_ascii_uppercase();
    let income = parse_amount(&req.gross_income, "gross_income")?;
    let expenses = parse_amount(&req.expenses, "expenses")?;
    let net = income - expenses;
    if req.taxpayer_name.trim().is_empty() {
        return Err(TaxFormError::Validation("taxpayer_name required".into()));
    }
    if req.tax_year < 2000 || req.tax_year > 2100 {
        return Err(TaxFormError::Validation("tax_year out of range".into()));
    }

    match j.as_str() {
        "US" => {
            let form_id = "US-Schedule-C-main-path".to_string();
            let form_title = format!("US Schedule C (main path) — Tax Year {}", req.tax_year);
            let tid = req.taxpayer_id.clone().unwrap_or_else(|| "N/A".into());
            let printable = format!(
                r#"================================================================================
UNITED STATES — SCHEDULE C (Form 1040) MAIN PATH — PRINTABLE DRAFT
Tax Year: {year}
================================================================================
Part I — Taxpayer
  Name: {name}
  EIN/SSN (as provided): {tid}
  Currency: {cur}

Part II — Income (from AgentOS ledger export)
  Gross receipts or sales (line 1):     {income:.2}
  Returns and allowances (line 2):      0.00
  Net receipts (line 3):                {income:.2}

Part III — Expenses (aggregated)
  Total expenses (line 28):             {expenses:.2}

Part IV — Net profit (loss)
  Tentative profit (line 31):           {net:.2}

================================================================================
THIS IS A LEDGER-GENERATED PRINTABLE DRAFT FOR USER REVIEW AND MAILING.
It is NOT an IRS e-file submission and is NOT legal tax advice.
User must verify form version against current IRS publications before mailing.
================================================================================
"#,
                year = req.tax_year,
                name = req.taxpayer_name,
                tid = tid,
                cur = req.currency,
                income = income,
                expenses = expenses,
                net = net,
            );
            Ok(TaxFormExportResult {
                jurisdiction: "US".into(),
                form_id,
                form_title,
                tax_year: req.tax_year,
                printable_text: printable,
                fields: serde_json::json!({
                    "gross_receipts": income,
                    "total_expenses": expenses,
                    "net_profit": net,
                    "taxpayer_name": req.taxpayer_name,
                    "taxpayer_id": tid,
                }),
                disclaimer: "Printable draft from ledger; not IRS API e-file.".into(),
            })
        }
        "DE" => {
            let form_id = "DE-EinnahmenUeberschuss-main-path".to_string();
            let form_title = format!(
                "Deutschland Einnahmen-Überschuss-Rechnung (Hauptpfad) — {}",
                req.tax_year
            );
            let tid = req.taxpayer_id.clone().unwrap_or_else(|| "N/A".into());
            let printable = format!(
                r#"================================================================================
BUNDESREPUBLIK DEUTSCHLAND — EINNAHMEN-ÜBERSCHUSS-RECHNUNG (HAUPTPFAD)
Steuerjahr: {year}
================================================================================
Steuerpflichtiger
  Name: {name}
  Steuernummer (soweit angegeben): {tid}
  Währung: {cur}

Einnahmen (aus AgentOS-Hauptbuchexport)
  Betriebseinnahmen gesamt:             {income:.2}

Ausgaben
  Betriebsausgaben gesamt:              {expenses:.2}

Ergebnis
  Gewinn / Überschuss:                  {net:.2}

================================================================================
DRUCKFÄHIGER ENTWURF AUS DEM HAUPTBUCH — ZUR PRÜFUNG UND ZUM VERSAND AN DAS FINANZAMT.
Kein ELSTER-/Finanzamt-API-Versand. Keine Steuerberatung.
Aktuelle amtliche Formulare vor dem Versand prüfen.
================================================================================
"#,
                year = req.tax_year,
                name = req.taxpayer_name,
                tid = tid,
                cur = req.currency,
                income = income,
                expenses = expenses,
                net = net,
            );
            Ok(TaxFormExportResult {
                jurisdiction: "DE".into(),
                form_id,
                form_title,
                tax_year: req.tax_year,
                printable_text: printable,
                fields: serde_json::json!({
                    "einnahmen": income,
                    "ausgaben": expenses,
                    "gewinn": net,
                    "name": req.taxpayer_name,
                    "steuernummer": tid,
                }),
                disclaimer: "Printable draft from ledger; not ELSTER/API e-file.".into(),
            })
        }
        other => Err(TaxFormError::UnsupportedJurisdiction(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_and_de_export() {
        let us = export_tax_form(&TaxFormExportRequest {
            jurisdiction: "US".into(),
            tax_year: 2025,
            taxpayer_name: "Ada Agent".into(),
            taxpayer_id: Some("12-3456789".into()),
            gross_income: "100000".into(),
            expenses: "40000".into(),
            currency: "USD".into(),
        })
        .unwrap();
        assert!(us.printable_text.contains("SCHEDULE C"));
        assert!(us.fields["net_profit"].as_f64().unwrap() > 0.0);

        let de = export_tax_form(&TaxFormExportRequest {
            jurisdiction: "DE".into(),
            tax_year: 2025,
            taxpayer_name: "Ada Agent".into(),
            taxpayer_id: Some("DE123".into()),
            gross_income: "80000".into(),
            expenses: "20000".into(),
            currency: "EUR".into(),
        })
        .unwrap();
        assert!(de.printable_text.contains("FINANZAMT") || de.printable_text.contains("Einnahmen"));
        assert_eq!(de.jurisdiction, "DE");
    }
}
