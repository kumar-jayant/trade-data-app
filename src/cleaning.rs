//! Turning raw scraped cells into clean, typed records.
//!
//! Rules (agreed in the plan):
//! * blank number  -> stored as 0, blank text -> "N/A";
//! * a number counts as *reported* only when it is greater than 0 (the site itself prints
//!   `0.00` for missing values), so a blank or zero weight never triggers the low-weight
//!   sample rule and a price is never computed from zero;
//! * "sample" = reported amount below threshold, OR reported weight below threshold,
//!   OR a text clue (SAMPLE, DHL, COURIER, FEDEX ...), OR tagged manually.

use crate::settings::Settings;
use regex::Regex;
use serde_json::{Map, Value};

pub const NA: &str = "N/A";

pub fn clean_text(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t == "-" || t == "--" {
        NA.to_string()
    } else {
        t.to_string()
    }
}

/// Returns (value, reported). Blank / unparsable -> (0, false). Zero -> (0, false).
pub fn parse_num(s: &str) -> (f64, bool) {
    let cleaned: String = s
        .chars()
        .filter(|c| !matches!(c, ',' | '$' | ' ' | '\u{a0}'))
        .collect();
    match cleaned.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => (v, true),
        _ => (0.0, false),
    }
}

/// Quantity text like "1,014PACKAGES" or "244 CARTONS": the leading number counts, the unit text is ignored.
pub fn parse_qty(s: &str) -> (f64, bool) {
    let num: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
        .filter(|c| *c != ',')
        .collect();
    match num.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => (v, true),
        _ => (0.0, false),
    }
}

/// HS code written inside the product text, e.g. "... H.S.CODE: 8437.80.00 ...".
pub fn hs_from_text(t: &str) -> Option<String> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)H\.?\s?S\.?\s*(?:CODES?)?\s*[:#-]?\s*(\d{4}[\d\.]{0,10})").unwrap());
    let digits: String = re.captures(t)?.get(1)?.as_str().chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 4 { Some(digits) } else { None }
}

/// Bit flags describing which values were really reported.
pub const REP_QTY: i64 = 1;
pub const REP_GROSS: i64 = 2;
pub const REP_NET: i64 = 4;
pub const REP_AMOUNT: i64 = 8;
pub const REP_HS: i64 = 16;

/// Full = amount, weight, quantity and HS code all present; Minimal = at most one of them.
pub fn completeness(mask: i64) -> &'static str {
    let amount = mask & REP_AMOUNT != 0;
    let weight = mask & (REP_GROSS | REP_NET) != 0;
    let qty = mask & REP_QTY != 0;
    let hs = mask & REP_HS != 0;
    let n = [amount, weight, qty, hs].iter().filter(|b| **b).count();
    match n {
        4 => "Full",
        2 | 3 => "Partial",
        _ => "Minimal",
    }
}

/// Matches the configured text clues at the start of a word.
pub struct KeywordMatcher(Option<Regex>);

impl KeywordMatcher {
    pub fn new(keywords: &[String]) -> Self {
        let parts: Vec<String> = keywords
            .iter()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())
            .map(regex::escape)
            .collect();
        if parts.is_empty() {
            return KeywordMatcher(None);
        }
        KeywordMatcher(Regex::new(&format!(r"(?i)\b(?:{})", parts.join("|"))).ok())
    }

    pub fn find(&self, text: &str) -> Option<String> {
        self.0
            .as_ref()
            .and_then(|r| r.find(text))
            .map(|m| m.as_str().to_uppercase())
    }
}

/// Everything extracted from one table row.
#[derive(Debug, Clone, Default)]
pub struct Parsed {
    pub trade_date: String,
    pub trade_type: String,
    pub hs_code: String,
    pub exporter: String,
    pub importer: String,
    pub detail: String,
    pub qty: f64,
    pub gross_weight: f64,
    pub net_weight: f64,
    pub amount: f64,
    pub unit_price: f64,
    pub price_kg: f64,
    pub exporter_country: String,
    pub importer_country: String,
    pub local_port: String,
    pub foreign_port: String,
    pub transaction_mode: String,
    pub db_name: String,
    pub rep_mask: i64,
    pub completeness: String,
    pub auto_sample: bool,
    /// Small shipment (low weight). Only a tag, never a sample by itself.
    pub small: bool,
    pub sample_reason: String,
    pub raw_json: String,
}

fn lookup<'a>(headers: &[String], cells: &'a [String], name: &str) -> &'a str {
    headers
        .iter()
        .position(|h| h.trim().eq_ignore_ascii_case(name))
        .and_then(|i| cells.get(i))
        .map(|s| s.as_str())
        .unwrap_or("")
}

/// `headers` are the table's column names (data-field), `cells` the matching texts.
pub fn parse_row(
    headers: &[String],
    cells: &[String],
    trade_type: &str,
    settings: &Settings,
    kw: &KeywordMatcher,
) -> Parsed {
    let get = |n: &str| lookup(headers, cells, n);
    let (qty, q_rep) = parse_qty(get("Qty."));
    let (gross, g_rep) = parse_num(get("Gross Weight"));
    let (net, n_rep) = parse_num(get("Net Weight"));
    let (amount, a_rep) = parse_num(get("Amount($)"));
    let (site_price, _) = parse_num(get("Unit Price($) by Qty."));
    let mut hs = clean_text(get("HS Code"));
    if hs == NA {
        if let Some(h) = hs_from_text(get("Detailed")) {
            hs = h;
        }
    }

    let mut mask = 0;
    if q_rep {
        mask |= REP_QTY;
    }
    if g_rep {
        mask |= REP_GROSS;
    }
    if n_rep {
        mask |= REP_NET;
    }
    if a_rep {
        mask |= REP_AMOUNT;
    }
    if hs != NA {
        mask |= REP_HS;
    }

    let unit_price = if site_price > 0.0 {
        site_price
    } else if a_rep && q_rep {
        amount / qty
    } else {
        0.0
    };
    let weight_for_price = if g_rep { gross } else { net };
    let price_kg = if a_rep && weight_for_price > 0.0 {
        amount / weight_for_price
    } else {
        0.0
    };

    let mut p = Parsed {
        trade_date: clean_text(get("Date")),
        trade_type: trade_type.to_string(),
        hs_code: hs,
        exporter: clean_text(get("Exporter")),
        importer: clean_text(get("Importer")),
        detail: clean_text(get("Detailed")),
        qty,
        gross_weight: gross,
        net_weight: net,
        amount,
        unit_price,
        price_kg,
        exporter_country: clean_text(get("Exporter Location")),
        importer_country: clean_text(get("Importer Location")),
        local_port: clean_text(get("Local Port")),
        foreign_port: clean_text(get("Foreign Port")),
        transaction_mode: clean_text(get("Transaction Mode")),
        db_name: clean_text(get("Database")),
        rep_mask: mask,
        completeness: completeness(mask).to_string(),
        ..Default::default()
    };

    // sample rules
    let mut reasons: Vec<String> = Vec::new();
    if a_rep && amount < settings.amount_threshold {
        reasons.push(format!("amount ${:.2} < ${:.0}", amount, settings.amount_threshold));
    }
    p.small = weight_for_price > 0.0 && weight_for_price < settings.weight_threshold;
    for (label, text) in [("exporter", &p.exporter), ("importer", &p.importer), ("detail", &p.detail)] {
        if let Some(word) = kw.find(text) {
            reasons.push(format!("{label} text '{word}'"));
            break;
        }
    }
    p.auto_sample = !reasons.is_empty();
    p.sample_reason = reasons.join("; ");

    // keep every column (including the ~84 hidden ones) in one JSON object
    let mut map = Map::new();
    for (h, c) in headers.iter().zip(cells.iter()) {
        map.insert(h.clone(), Value::String(c.clone()));
    }
    p.raw_json = Value::Object(map).to_string();
    p
}

// ---------------------------------------------------------------- company names

const SUFFIXES: &[&str] = &[
    "LTD", "LIMITED", "PVT", "PRIVATE", "LLC", "INC", "INCORPORATED", "CO", "COMPANY", "CORP",
    "CORPORATION", "GMBH", "LLP", "FZE", "FZCO", "SDN", "BHD", "PTE", "PLC", "SA", "SRL", "BV",
    "AG", "OOO", "TRADING",
];

/// Normalised key used to suggest duplicates: upper-case, letters and digits only,
/// legal suffixes removed. "AB C Pvt. Ltd" and "ABC PRIVATE LIMITED" give the same key.
pub fn norm_key(name: &str) -> String {
    let upper = name.to_uppercase();
    let words: Vec<String> = upper
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect();
    let mut kept: Vec<&String> = words.iter().collect();
    while kept.len() > 1 && SUFFIXES.contains(&kept.last().unwrap().as_str()) {
        kept.pop();
    }
    kept.iter().map(|s| s.as_str()).collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_num("25,560.00"), (25560.0, true));
        assert_eq!(parse_num("0.00"), (0.0, false));
        assert_eq!(parse_num(""), (0.0, false));
        assert_eq!(parse_num("$12.5"), (12.5, true));
    }

    #[test]
    fn text_blank_is_na() {
        assert_eq!(clean_text("  "), "N/A");
        assert_eq!(clean_text("-"), "N/A");
        assert_eq!(clean_text(" ABC "), "ABC");
    }

    #[test]
    fn blank_weight_is_not_a_sample() {
        let s = Settings::default();
        let kw = KeywordMatcher::new(&s.keywords);
        let headers = h(&["Date", "Exporter", "Importer", "Detailed", "Gross Weight", "Amount($)", "Qty."]);
        // real shipment, weight and amount not reported (site prints 0.00)
        let cells = h(&["2026-09-29", "UGRAIN TRADE LLC", "NARAYANI", "CEREALS", "0.00", "0.00", "0"]);
        let p = parse_row(&headers, &cells, "Import", &s, &kw);
        assert!(!p.auto_sample, "{:?}", p.sample_reason);
        assert_eq!(p.completeness, "Minimal");
        assert_eq!(p.hs_code, "N/A");
    }

    #[test]
    fn low_value_and_clues_are_samples() {
        let s = Settings::default();
        let kw = KeywordMatcher::new(&s.keywords);
        let headers = h(&["Exporter", "Importer", "Detailed", "Gross Weight", "Amount($)"]);
        let p = parse_row(&headers, &h(&["A CO", "B CO", "TEXTILES", "1.0", "900"]), "Import", &s, &kw);
        assert!(p.small && !p.auto_sample, "low weight alone is only a small shipment");
        let p = parse_row(&headers, &h(&["A CO", "B CO", "TEXTILES", "100", "5"]), "Import", &s, &kw);
        assert!(p.auto_sample && p.sample_reason.contains("amount"));
        let p = parse_row(&headers, &h(&["DHL EXPRESS", "B CO", "TEXTILES", "100", "900"]), "Import", &s, &kw);
        assert!(p.auto_sample && p.sample_reason.contains("DHL"));
        let p = parse_row(&headers, &h(&["A CO", "B CO", "SAMPLES OF YARN", "100", "900"]), "Import", &s, &kw);
        assert!(p.auto_sample);
        let p = parse_row(&headers, &h(&["A CO", "B CO", "TEXTILES", "100", "900"]), "Import", &s, &kw);
        assert!(!p.auto_sample);
    }

    #[test]
    fn price_computation() {
        let s = Settings::default();
        let kw = KeywordMatcher::new(&s.keywords);
        let headers = h(&["Qty.", "Gross Weight", "Amount($)", "Unit Price($) by Qty."]);
        let p = parse_row(&headers, &h(&["10", "200", "1000", "0.00"]), "Import", &s, &kw);
        assert_eq!(p.unit_price, 100.0);
        assert_eq!(p.price_kg, 5.0);
        let p = parse_row(&headers, &h(&["0", "200", "1000", "0.00"]), "Import", &s, &kw);
        assert_eq!(p.unit_price, 0.0);
    }

    #[test]
    fn qty_and_hs_text() {
        assert_eq!(parse_qty("1,014PACKAGES"), (1014.0, true));
        assert_eq!(parse_qty("1BULK"), (1.0, true));
        assert_eq!(parse_qty("0"), (0.0, false));
        assert_eq!(hs_from_text("1) COMBINE MILL HS CODE: 8437.80.00 QTY: 1").as_deref(), Some("84378000"));
        assert_eq!(hs_from_text("NO CODE HERE"), None);
    }

    #[test]
    fn company_keys() {
        assert_eq!(norm_key("ABC"), norm_key("AB C"));
        assert_eq!(norm_key("Acme Pvt. Ltd."), norm_key("ACME PRIVATE LIMITED"));
        assert_ne!(norm_key("ACME"), norm_key("ACME FOODS"));
        assert_eq!(norm_key("LTD"), "LTD");
    }

    #[test]
    fn completeness_levels() {
        assert_eq!(completeness(REP_AMOUNT | REP_GROSS | REP_QTY | REP_HS), "Full");
        assert_eq!(completeness(REP_AMOUNT | REP_GROSS), "Partial");
        assert_eq!(completeness(REP_AMOUNT), "Minimal");
        assert_eq!(completeness(0), "Minimal");
    }
}
