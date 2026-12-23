use crate::settings::Settings;
use std::{io::Read, time::Duration};

/// This request occurs only after explicit quick-sync consent during new-wallet setup.
pub fn suggested_new_wallet_height_with_settings(settings: &Settings) -> Result<u64, String> {
    settings.validate()?;
    if !settings.terms_accepted {
        return Err("Accept the Terms of Use first.".into());
    }
    let mut builder = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .redirects(0)
        .try_proxy_from_env(false);
    if let Some(proxy) = &settings.proxy {
        let proxy = if proxy.contains("://") {
            proxy.clone()
        } else {
            format!("http://{proxy}")
        };
        builder = builder.proxy(ureq::Proxy::new(proxy).map_err(|e| e.to_string())?);
    }
    let response = builder
        .build()
        .get(&format!("{}/get_info", settings.node.trim_end_matches('/')))
        .call()
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 65536 {
        return Err("Node height response exceeds its size limit.".into());
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let height = value["height"]
        .as_u64()
        .filter(|h| *h > 0)
        .ok_or("Node did not provide a valid height.")?;
    // Trust only the node's available chain height, not an unverified target hint.
    Ok(height.saturating_sub(10))
}
#[cfg(test)]
mod tests {
    #[test]
    fn no_probe_before_terms_or_without_i2p_proxy() {
        let settings = crate::settings::Settings::default();
        assert!(super::suggested_new_wallet_height_with_settings(&settings).is_err());
        let settings = crate::settings::Settings {
            terms_accepted: true,
            node: "http://example.i2p".into(),
            ..settings
        };
        assert!(super::suggested_new_wallet_height_with_settings(&settings).is_err());
    }
}
