//! Optional public services. Call only after opt-in and an explicit user action.
//! No wallet dependency, background requests, or persistent HTTP state.

use serde_json::Value;
use std::{
    io::Read,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const SUPPORTED: [&str; 30] = [
    "USD", "EUR", "GBP", "JPY", "CNY", "AUD", "CAD", "CHF", "HKD", "SGD", "NZD", "SEK", "NOK",
    "DKK", "PLN", "CZK", "HUF", "RON", "TRY", "BRL", "MXN", "INR", "KRW", "IDR", "THB", "PHP",
    "MYR", "ZAR", "ILS", "ISK",
];
const MAX_BODY: u64 = 65_536;
const MAX_RATE_AGE_MS: u64 = 30 * 60 * 1_000;

#[derive(Debug, PartialEq)]
pub struct Rate {
    pub price: f64,
    pub expires: u64,
}

pub fn fetch_rate(currency: &str) -> Result<Rate, String> {
    let code = currency.trim().to_ascii_uppercase();
    if !SUPPORTED.contains(&code.as_str()) {
        return Err("Choose a supported fiat currency.".into());
    }
    let (status, bytes) = http_get(&format!("https://rates.nexawal.com/v1/rates/XMR/{code}"))?;
    if status != 200 {
        return Err("Fiat rate service is unavailable.".into());
    }
    parse_rate(&bytes, &code, now_ms()?)
}

pub fn explorer(txid: &str) -> Result<String, String> {
    if !valid_txid(txid) {
        return Err("Transaction ID must contain exactly 64 hexadecimal characters.".into());
    }
    let txid = txid.to_ascii_lowercase();
    let (status, bytes) = http_get(&format!(
        "https://explorer.nexawal.com/api/v1/transactions/{txid}"
    ))?;
    if status == 404 {
        let wire: Value =
            serde_json::from_slice(&bytes).map_err(|_| "Explorer returned an invalid response.")?;
        if wire["api_version"].as_u64() == Some(1) && wire["error"]["code"] == "not_found" {
            return Err("Not found on this node. This does not prove a payment is missing.".into());
        }
    }
    if status != 200 {
        return Err("Explorer unavailable. Your wallet is unaffected. Try again.".into());
    }
    parse_observation(&bytes, &txid, now_ms()? / 1_000)
}

fn now_ms() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .ok_or_else(|| "System clock is unavailable.".into())
}

fn http_get(url: &str) -> Result<(u16, Vec<u8>), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .redirects(0)
        .try_proxy_from_env(false)
        .build();
    let response = match agent.get(url).set("Accept", "application/json").call() {
        Ok(response) => response,
        Err(ureq::Error::Status(404, response)) => response,
        Err(_) => return Err("Public service is unavailable. Try again.".into()),
    };
    let status = response.status();
    if ![200, 404].contains(&status)
        || response
            .header("Content-Type")
            .and_then(|value| value.split(';').next())
            .map(str::trim)
            != Some("application/json")
        || response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|length| length > MAX_BODY)
    {
        return Err("Public service returned an unsupported response.".into());
    }
    Ok((status, bounded_body(response.into_reader())?))
}

fn bounded_body(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Public service response could not be read.")?;
    if bytes.len() as u64 > MAX_BODY {
        return Err("Public service response exceeds its size limit.".into());
    }
    Ok(bytes)
}

fn valid_decimal(value: &str) -> bool {
    let mut pieces = value.split('.');
    let whole = pieces.next().unwrap_or("");
    !whole.is_empty()
        && whole.len() <= 12
        && whole.bytes().all(|byte| byte.is_ascii_digit())
        && pieces.next().is_none_or(|fraction| {
            !fraction.is_empty()
                && fraction.len() <= 24
                && fraction.bytes().all(|byte| byte.is_ascii_digit())
        })
        && pieces.next().is_none()
}

fn parse_rate(bytes: &[u8], code: &str, now: u64) -> Result<Rate, String> {
    let invalid = || {
        "Fiat rate response is invalid, stale, or does not match the requested currency.".to_owned()
    };
    if bytes.len() as u64 > MAX_BODY || !SUPPORTED.contains(&code) {
        return Err(invalid());
    }
    let wire: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let price = wire["fiat_per_xmr"]
        .as_str()
        .filter(|value| valid_decimal(value))
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|price| price.is_finite() && *price > 0.0)
        .ok_or_else(invalid)?;
    let checked = wire["checked_at_ms"].as_u64().ok_or_else(invalid)?;
    let expires = wire["expires_at_ms"].as_u64().ok_or_else(invalid)?;
    if wire["base"] != "XMR"
        || wire["quote"] != code
        || checked == 0
        || checked > now
        || expires <= now
        || now.saturating_sub(checked) >= MAX_RATE_AGE_MS
        || expires.saturating_sub(checked) > MAX_RATE_AGE_MS
    {
        return Err(invalid());
    }
    Ok(Rate { price, expires })
}

fn valid_txid(txid: &str) -> bool {
    txid.len() == 64 && txid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_observation(bytes: &[u8], txid: &str, now: u64) -> Result<String, String> {
    let invalid =
        || "Explorer returned invalid, stale, or inconsistent transaction data.".to_owned();
    if bytes.len() as u64 > MAX_BODY || !valid_txid(txid) {
        return Err(invalid());
    }
    let wire: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let integer = |key: &str| wire[key].as_u64().ok_or_else(invalid);
    if integer("api_version")? != 1
        || wire["network"] != "mainnet"
        || wire["txid"] != txid
        || !wire["tip_hash"].as_str().is_some_and(valid_txid)
    {
        return Err(invalid());
    }
    let observed = integer("observed_at")?;
    let chain = integer("chain_height")?;
    if chain == 0
        || observed == 0
        || observed > now.saturating_add(120)
        || now > observed.saturating_add(300)
    {
        return Err(invalid());
    }
    let confirmations = integer("confirmations")?;
    let nullable_integer = |key: &str| match wire.get(key) {
        Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(invalid),
        None => Err(invalid()),
    };
    let height = nullable_integer("block_height")?;
    let timestamp = nullable_integer("block_timestamp")?;
    match wire.get("fee_piconero") {
        Some(Value::Null) => (),
        Some(Value::String(value))
            if !value.is_empty()
                && value.len() <= 20
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && value.parse::<u64>().is_ok() => {}
        _ => return Err(invalid()),
    }
    let mut summary = match wire["status"].as_str() {
        Some("pending")
            if height.is_none()
                && timestamp.is_none()
                && wire.get("block_hash").is_some_and(Value::is_null)
                && confirmations == 0 =>
        {
            "Pending · 0 confirmations".to_owned()
        }
        Some("confirmed")
            if height.is_some_and(|height| height < chain && confirmations == chain - height)
                && timestamp.is_some_and(|timestamp| {
                    timestamp > 0 && timestamp <= now.saturating_add(600)
                })
                && wire["block_hash"].as_str().is_some_and(valid_txid) =>
        {
            format!(
                "Confirmed · block {} · {confirmations} confirmations",
                height.unwrap()
            )
        }
        _ => return Err(invalid()),
    };
    let ready = wire["node_ready"].as_bool().ok_or_else(invalid)?;
    let double_spend = match wire.get("double_spend_seen") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(invalid)?,
    };
    if double_spend {
        summary.push_str("\nWarning: the node reported a conflicting spend.");
    }
    if !ready {
        summary.push_str("\nNode data may be stale or incomplete.");
    }
    summary.push_str(&format!("\nObserved at Unix time {observed}. Public explorer data only; your wallet verifies payments."));
    Ok(summary)
}

/// Best-effort send-result cue matching GPUI. Disabled cues do no work.
pub fn send_sound(enabled: bool, success: bool) {
    if enabled {
        let _ = std::thread::Builder::new()
            .name("slint-send-sound".into())
            .spawn(move || native_sound(success));
    }
}

#[cfg(target_os = "macos")]
fn native_sound(success: bool) {
    let sound = if success {
        "/System/Library/Sounds/Glass.aiff"
    } else {
        "/System/Library/Sounds/Basso.aiff"
    };
    let _ = std::process::Command::new("/usr/bin/afplay")
        .args(["-v", "0.22", sound])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(target_os = "windows")]
fn native_sound(success: bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBeep(kind: u32) -> i32;
    }
    unsafe {
        let _ = MessageBeep(if success { 0 } else { 0x10 });
    }
}

#[cfg(target_os = "linux")]
fn native_sound(success: bool) {
    let (event, file) = if success {
        (
            "complete",
            "/usr/share/sounds/freedesktop/stereo/complete.oga",
        )
    } else {
        (
            "dialog-error",
            "/usr/share/sounds/freedesktop/stereo/dialog-error.oga",
        )
    };
    for (program, args) in [
        ("/usr/bin/canberra-gtk-play", vec!["--id", event]),
        ("/usr/bin/pw-play", vec![file]),
        ("/usr/bin/paplay", vec![file]),
    ] {
        if std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
        {
            break;
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn native_sound(_: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn rate() -> Value {
        serde_json::json!({"base":"XMR","quote":"USD","fiat_per_xmr":"547.38","checked_at_ms":990_000,"expires_at_ms":1_010_000})
    }
    fn observation() -> Value {
        serde_json::json!({"api_version":1,"network":"mainnet","txid":"a".repeat(64),"status":"confirmed","fee_piconero":"44540000","block_height":8,"block_hash":"b".repeat(64),"block_timestamp":900,"confirmations":2,"chain_height":10,"tip_hash":"c".repeat(64),"node_ready":true,"observed_at":1000,"double_spend_seen":false})
    }

    #[test]
    fn rate_requires_identity_positive_decimal_and_fresh_server_timestamps() {
        let bytes = serde_json::to_vec(&rate()).unwrap();
        assert_eq!(parse_rate(&bytes, "USD", 1_000_000).unwrap().price, 547.38);
        assert!(parse_rate(&bytes, "EUR", 1_000_000).is_err());
        for (key, value) in [
            ("fiat_per_xmr", Value::from("NaN")),
            ("fiat_per_xmr", Value::from("1e100")),
            ("fiat_per_xmr", Value::from("0")),
            ("checked_at_ms", Value::from(1_000_001)),
            ("expires_at_ms", Value::from(1_000_000)),
            ("base", Value::from("BTC")),
        ] {
            let mut wire = rate();
            wire[key] = value;
            assert!(parse_rate(&serde_json::to_vec(&wire).unwrap(), "USD", 1_000_000).is_err());
        }
        assert!(!valid_decimal(&"9".repeat(1000)));
        assert!(!valid_decimal(&format!("1.{}", "1".repeat(1000))));
    }

    #[test]
    fn explorer_checks_identity_confirmations_age_and_warning_flags() {
        let mut wire = observation();
        let summary =
            parse_observation(&serde_json::to_vec(&wire).unwrap(), &"a".repeat(64), 1000).unwrap();
        assert!(summary.starts_with("Confirmed · block 8 · 2 confirmations"));
        wire["double_spend_seen"] = true.into();
        wire["node_ready"] = false.into();
        let summary =
            parse_observation(&serde_json::to_vec(&wire).unwrap(), &"a".repeat(64), 1000).unwrap();
        assert!(summary.contains("conflicting spend"));
        assert!(summary.contains("stale or incomplete"));
        for (key, value) in [
            ("network", Value::from("testnet")),
            ("txid", Value::from("b".repeat(64))),
            ("confirmations", Value::from(3)),
            ("observed_at", Value::from(699)),
            ("api_version", Value::from(2)),
            ("status", Value::from("<b>confirmed</b>")),
        ] {
            let mut wire = observation();
            wire[key] = value;
            assert!(
                parse_observation(&serde_json::to_vec(&wire).unwrap(), &"a".repeat(64), 1000)
                    .is_err()
            );
        }
    }

    #[test]
    fn pending_observation_cannot_claim_a_confirmed_block() {
        let mut wire = observation();
        wire["status"] = "pending".into();
        wire["confirmations"] = 0.into();
        assert!(
            parse_observation(&serde_json::to_vec(&wire).unwrap(), &"a".repeat(64), 1000).is_err()
        );
        for key in ["block_height", "block_hash", "block_timestamp"] {
            wire[key] = Value::Null;
        }
        assert!(
            parse_observation(&serde_json::to_vec(&wire).unwrap(), &"a".repeat(64), 1000)
                .unwrap()
                .starts_with("Pending")
        );
    }

    #[test]
    fn bounded_body_and_id_validation_prevent_unbounded_or_injected_requests() {
        assert!(bounded_body(std::io::repeat(b'x')).is_err());
        assert_eq!(bounded_body(&b"{}"[..]).unwrap(), b"{}");
        assert!(valid_txid(&"a".repeat(64)));
        assert!(valid_txid(&"A".repeat(64)));
        for value in [
            "a".repeat(63),
            "g".repeat(64),
            format!("{}?url=http://other", "a".repeat(64)),
            format!("{}\n", "a".repeat(64)),
        ] {
            assert!(!valid_txid(&value));
        }
        assert!(fetch_rate("../USD").is_err());
        assert!(explorer("bad").is_err());
        send_sound(false, true);
        send_sound(false, false);
    }
}
