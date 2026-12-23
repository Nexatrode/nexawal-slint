//! Secure mnemonic storage scoped to the Slint prototype.
//!
//! The Slint app deliberately uses a different Keychain/Credential Manager
//! service from the GPUI app while the two implementations are compared.

use zeroize::Zeroizing;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const SERVICE: &str = "com.nexatrode.nexawal.slint.preview";
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const ACCOUNT: &str = "wallet.mnemonic";

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub const fn secure_storage_supported() -> bool {
    true
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ACCOUNT).map_err(|error| error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub fn save(mnemonic: &str) -> Result<(), String> {
    let phrase = Zeroizing::new(mnemonic.split_whitespace().collect::<Vec<_>>().join(" "));
    if phrase.split_whitespace().count() != 25 {
        return Err("A valid 25-word recovery phrase is required.".into());
    }
    let entry = entry()?;
    match entry.get_password() {
        Ok(existing) => {
            drop(Zeroizing::new(existing));
            return Err(
                "A Slint wallet is already saved. Use Settings → Wipe wallet and start over before replacing it."
                    .into(),
            );
        }
        Err(keyring::Error::NoEntry) => {}
        Err(error) => {
            return Err(format!("Could not check secure wallet storage: {error}"));
        }
    }
    entry
        .set_password(&phrase)
        .map_err(|error| format!("Secure wallet storage failed: {error}"))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub fn load() -> Result<Zeroizing<String>, String> {
    let stored = Zeroizing::new(
        entry()?
            .get_password()
            .map_err(|error| format!("Could not unlock the saved Slint wallet: {error}"))?,
    );
    let phrase = Zeroizing::new(stored.split_whitespace().collect::<Vec<_>>().join(" "));
    if phrase.split_whitespace().count() != 25 {
        return Err("The saved recovery phrase is invalid.".into());
    }
    Ok(phrase)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub fn delete() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!("Could not remove the saved Slint wallet: {error}")),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub const fn secure_storage_supported() -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn save(_mnemonic: &str) -> Result<(), String> {
    Err("Secure wallet storage is not implemented for this platform yet.".into())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn load() -> Result<Zeroizing<String>, String> {
    Err("Secure wallet storage is not implemented for this platform yet.".into())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn delete() -> Result<(), String> {
    Err("Secure wallet storage is not implemented for this platform yet.".into())
}
