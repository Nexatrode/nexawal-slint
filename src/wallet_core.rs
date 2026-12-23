//! Narrow Rust-side adapter to the shared WalletCore API.
//!
//! Keep mnemonic buffers short-lived and zeroized where the Rust layer owns
//! them. The UI only receives the phrase during its explicit backup screen.

use zeroize::Zeroizing;

pub fn version() -> String {
    monerowalletcore::api::version()
}

pub fn generate_english_mnemonic() -> Result<Zeroizing<String>, String> {
    monerowalletcore::api::generate_mnemonic_english()
        .map(Zeroizing::new)
        .map_err(|error| error.to_string())
}

pub fn primary_address_from_mnemonic(mnemonic: &str, mainnet: bool) -> Result<String, String> {
    let normalized = Zeroizing::new(mnemonic.split_whitespace().collect::<Vec<_>>().join(" "));
    if normalized.split_whitespace().count() != 25 {
        return Err("Enter a 25-word Monero recovery phrase.".into());
    }

    monerowalletcore::api::primary_address_from_mnemonic(&normalized, mainnet)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walletcore_generates_a_valid_phrase_and_derives_mainnet_address_offline() {
        let mnemonic = generate_english_mnemonic().expect("generate mnemonic");
        assert_eq!(mnemonic.split_whitespace().count(), 25);

        let address = primary_address_from_mnemonic(&mnemonic, true).expect("derive address");
        assert_eq!(address.len(), 95);
        assert!(address.starts_with('4'));
    }

    #[test]
    fn restore_phrase_word_count_is_checked_before_core_call() {
        let error = primary_address_from_mnemonic("one two three", true).unwrap_err();
        assert_eq!(error, "Enter a 25-word Monero recovery phrase.");
    }
}
