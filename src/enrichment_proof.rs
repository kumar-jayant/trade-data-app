//! Checks AI proposals against public pages fetched by Trade Data.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};

pub(crate) fn verified_proposal(
    proposal: Value,
    excerpts: &[Value],
    company: i64,
) -> Result<Value> {
    let Value::Object(mut object) = proposal else {
        bail!("INVALID_RESULT")
    };
    object.insert("company_id".into(), json!(company));
    let folded = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let name = folded(object.get("name").and_then(Value::as_str).unwrap_or(""));
    let country = folded(object.get("country").and_then(Value::as_str).unwrap_or(""));
    let evidence = folded(object.get("evidence").and_then(Value::as_str).unwrap_or(""));
    let identity_observed = !name.is_empty()
        && !country.is_empty()
        && !evidence.is_empty()
        && excerpts.iter().any(|page| {
            let text = folded(page["untrusted_text"].as_str().unwrap_or_default());
            let source = folded(page["source_url"].as_str().unwrap_or_default());
            text.contains(&name)
                && text.contains(&country)
                && (text.contains(&evidence) || source.contains(&evidence))
        });
    if !identity_observed {
        object.insert("match_by".into(), json!("unknown"));
        object.insert("evidence".into(), json!(""));
    }
    let values = object
        .get_mut("values")
        .and_then(Value::as_array_mut)
        .context("INVALID_RESULT")?;
    ensure!(values.len() <= 64, "INVALID_RESULT");
    for value in values {
        let kind = value["kind"].as_str().context("INVALID_RESULT")?;
        let found = value["value"].as_str().context("INVALID_RESULT")?;
        let page = excerpts
            .iter()
            .find(|page| page["source_url"] == value["source_url"])
            .context("INVALID_RESULT")?;
        let text = page["untrusted_text"].as_str().unwrap_or_default();
        let supported = if kind == "website" {
            let source = page["source_url"].as_str().unwrap_or_default();
            let normalized = crate::contacts::normalize("website", found)?;
            crate::contacts::normalize("website", source)
                .is_ok_and(|site| site == normalized || site.starts_with(&format!("{normalized}/")))
        } else if kind == "phone" {
            static PHONE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                regex::Regex::new(r"\+?[\d(][0-9() .-]{5,26}[0-9]").unwrap()
            });
            let expected = crate::contacts::normalize("phone", found)?;
            PHONE.find_iter(text).any(|part| {
                crate::contacts::normalize("phone", part.as_str())
                    .is_ok_and(|number| number == expected)
            })
        } else {
            !found.trim().is_empty() && folded(text).contains(&folded(found))
        };
        ensure!(supported, "INVALID_RESULT");
        let text = folded(text);
        for field in ["person", "designation"] {
            if !text.contains(&folded(value[field].as_str().unwrap_or_default())) {
                value[field] = json!("");
            }
        }
    }
    Ok(Value::Object(object))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_fetched_sources_and_keeps_uncorroborated_identities_in_review() {
        let page = json!({"source_url":"https://example.com/contact","untrusted_text":"Example Buyer · purchasing@example.com"});
        let proposal = json!({"name":"Example Buyer","country":"India","match_by":"domain","evidence":"example.com",
            "values":[{"kind":"email","value":"purchasing@example.com","source_url":"https://example.com/contact",
                "source_type":"official","person":"Invented Person","designation":""}]});
        let checked = verified_proposal(proposal.clone(), &[page.clone()], 17).unwrap();
        assert_eq!(checked["company_id"], 17);
        assert_eq!(checked["match_by"], "unknown");
        assert_eq!(checked["values"][0]["person"], "");
        assert!(verified_proposal(proposal.clone(), &[], 17).is_err());
        let mut unsupported = proposal;
        unsupported["values"][0]["value"] = json!("invented@example.com");
        assert!(verified_proposal(unsupported, &[page], 17).is_err());
    }
}
