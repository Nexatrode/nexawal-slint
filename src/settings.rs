//! Preferences and storage shared by the UI and the serialized wallet worker.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use url::Url;

const PICONERO: u64 = 1_000_000_000_000;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub node: String,
    pub proxy: Option<String>,
    pub terms_accepted: bool,
    pub device_auth_required: bool,
    pub hide_amounts: bool,
    pub language: String,
    pub fiat_enabled: bool,
    pub sounds_enabled: bool,
    pub explorer_enabled: bool,
    pub fiat_currency: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            node: "https://rpc.nexawal.com".into(),
            proxy: None,
            terms_accepted: false,
            device_auth_required: false,
            hide_amounts: false,
            language: "en".into(),
            fiat_enabled: false,
            sounds_enabled: false,
            explorer_enabled: false,
            fiat_currency: "USD".into(),
        }
    }
}

impl Settings {
    pub fn load() -> Result<Self, String> {
        Self::load_from(&data_dir()?.join("settings.json"))
    }

    fn load_from(path: &Path) -> Result<Self, String> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("Could not read settings: {error}")),
        };
        let settings: Self = serde_json::from_slice(&bytes)
            .map_err(|error| format!("Could not decode settings: {error}"))?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&data_dir()?.join("settings.json"))
    }

    fn save_to(&self, path: &Path) -> Result<(), String> {
        // Do not create even a directory until configuration has passed validation.
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Could not encode settings: {error}"))?;
        atomic_write(path, &bytes)
    }

    pub fn validate(&self) -> Result<(), String> {
        let node = endpoint(&self.node, "node")?;
        if !matches!(node.scheme(), "http" | "https") {
            return Err("Use an explicit HTTP or HTTPS node URL.".into());
        }
        let host = node
            .host_str()
            .ok_or("The node URL must contain a hostname.")?;
        let anonymous_host = host.trim_end_matches('.');
        if anonymous_host == "onion" || anonymous_host.ends_with(".onion") {
            return Err(
                "Tor .onion nodes require routing support that is unavailable here.".into(),
            );
        }
        if anonymous_host == "i2p" {
            return Err("Use a complete I2P node hostname ending in .i2p.".into());
        }
        let i2p = host.trim_end_matches('.').ends_with(".i2p");
        if host.ends_with('.') && i2p {
            return Err("Use an I2P hostname ending in .i2p without a trailing dot.".into());
        }
        if i2p && node.scheme() != "http" {
            return Err("I2P nodes require HTTP and an I2P HTTP proxy.".into());
        }
        match self.proxy.as_deref() {
            Some(proxy) => {
                let normalized = if proxy.contains("://") {
                    proxy.to_string()
                } else {
                    format!("http://{proxy}")
                };
                let proxy = endpoint(&normalized, "proxy")?;
                let proxy_host = proxy.host_str().unwrap_or("").trim_end_matches('.');
                if matches!(proxy_host, "i2p" | "onion")
                    || proxy_host.ends_with(".i2p")
                    || proxy_host.ends_with(".onion")
                {
                    return Err(
                        "The HTTP proxy must be directly reachable, not an I2P or Tor destination."
                            .into(),
                    );
                }
                if proxy.scheme() != "http" || proxy.path() != "/" {
                    return Err(
                        "Use an HTTP proxy such as 127.0.0.1:4444 (not SOCKS or HTTPS).".into(),
                    );
                }
                if !i2p {
                    return Err("An I2P proxy requires a node hostname ending in .i2p.".into());
                }
            }
            None if i2p => return Err("An I2P HTTP proxy is required for .i2p nodes.".into()),
            None => {}
        }
        if self.language.trim().is_empty()
            || self.language.len() > 32
            || !self
                .language
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err("Choose a valid language code.".into());
        }
        if self.fiat_currency.len() != 3
            || !self
                .fiat_currency
                .bytes()
                .all(|byte| byte.is_ascii_uppercase())
        {
            return Err("Choose a three-letter uppercase fiat currency code.".into());
        }
        Ok(())
    }
}

fn endpoint(raw: &str, label: &str) -> Result<Url, String> {
    if raw.is_empty()
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
        || raw.contains('\\')
    {
        return Err(format!(
            "The {label} URL is empty or contains whitespace/control characters."
        ));
    }
    let value = Url::parse(raw).map_err(|_| format!("Invalid {label} URL."))?;
    if value.host_str().is_none()
        || !value.username().is_empty()
        || value.password().is_some()
        || value.port() == Some(0)
        || value.query().is_some()
        || value.fragment().is_some()
    {
        return Err(format!(
            "The {label} URL must have a host and no credentials, query, fragment, or zero port."
        ));
    }
    Ok(value)
}

/// Resolve only; reading defaults must never create wallet storage.
pub fn data_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    let base = absolute_env("HOME")?.join("Library/Application Support");
    #[cfg(target_os = "windows")]
    let base = absolute_env("LOCALAPPDATA")?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let base = match std::env::var_os("XDG_DATA_HOME") {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err("XDG_DATA_HOME must be an absolute path.".into());
            }
            path
        }
        _ => absolute_env("HOME")?.join(".local/share"),
    };
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )))]
    return Err("Private application storage is unavailable on this platform.".into());
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    ))]
    Ok(base.join("nexawal-slint"))
}

fn absolute_env(name: &str) -> Result<PathBuf, String> {
    let value = std::env::var_os(name).ok_or_else(|| format!("{name} is unavailable."))?;
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err(format!("{name} must be an absolute path."));
    }
    Ok(path)
}

/// Replace a private file using a newly created file on the same filesystem.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or("A private parent directory is required.")?;
    let name = path.file_name().ok_or("A file name is required.")?;
    create_private_directory(parent)?;
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Refusing to replace a symbolic link in wallet storage.".into());
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let (temp, mut file) = loop {
        let nonce = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut filename = name.to_os_string();
        filename.push(format!(".{}.{}.tmp", std::process::id(), nonce));
        let temp = parent.join(filename);
        match options.open(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not create private temporary file: {e}")),
        }
    };
    let result = (|| {
        #[cfg(windows)]
        protect_windows_path(&temp, false)
            .map_err(|e| format!("Could not protect private file: {e}"))?;
        file.write_all(bytes)
            .map_err(|e| format!("Could not write private file: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Could not sync private file: {e}"))?;
        drop(file);
        replace_file(&temp, path).map_err(|e| format!("Could not replace private file: {e}"))?;
        #[cfg(unix)]
        fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|e| format!("Could not sync private storage: {e}"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn create_private_directory(parent: &Path) -> Result<(), String> {
    reject_symlink_ancestors(parent)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(parent)
        .map_err(|e| format!("Could not create private storage: {e}"))?;
    #[cfg(windows)]
    protect_windows_path(parent, true)
        .map_err(|e| format!("Could not protect private storage: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("Could not protect private storage: {e}"))?;
    }
    Ok(())
}

/// Retain this file until the wallet worker has stopped. The lock file is never
/// renamed or removed: every process must contend for the same inode.
pub fn acquire_instance() -> Result<fs::File, String> {
    acquire_instance_in(&data_dir()?)
}

fn acquire_instance_in(directory: &Path) -> Result<fs::File, String> {
    create_private_directory(directory)?;
    let path = directory.join(".instance.lock");
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err("The application lock is not a regular file.".into());
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        #[cfg(target_os = "macos")]
        options.custom_flags(0x100); // O_NOFOLLOW
        #[cfg(any(target_os = "linux", target_os = "android"))]
        options.custom_flags(0x20000); // O_NOFOLLOW
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options
        .open(&path)
        .map_err(|error| format!("Could not open application lock: {error}"))?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("The application lock is not a regular file.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("Could not protect application lock: {error}"))?;
    }
    #[cfg(windows)]
    protect_windows_path(&path, false)
        .map_err(|error| format!("Could not protect application lock: {error}"))?;
    file.try_lock().map_err(|error| format!("Another NexaWal Slint instance is using this wallet, or its application lock is unavailable: {error}"))?;
    Ok(file)
}

fn reject_symlink_ancestors(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("Wallet storage must not pass through symbolic links.".into());
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err("The wallet storage parent is not a directory.".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not inspect wallet storage: {e}")),
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

/// A protected DACL grants full access only to the object's owner. New children
/// inherit owner rights; this avoids relying on a customized AppData ACL.
#[cfg(windows)]
fn protect_windows_path(path: &Path, directory: bool) -> std::io::Result<()> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr};
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn SetFileSecurityW(path: *const u16, information: u32, descriptor: *mut c_void) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }
    // OW is the Windows OWNER RIGHTS SID. OI/CI propagate it to files/directories.
    let sddl = if directory {
        "D:P(A;OICI;FA;;;OW)"
    } else {
        "D:P(A;;FA;;;OW)"
    };
    let text: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut descriptor = ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    // DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION.
    let result = if unsafe { SetFileSecurityW(path.as_ptr(), 0x4 | 0x8000_0000, descriptor) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    };
    unsafe {
        LocalFree(descriptor);
    }
    result
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // REPLACE_EXISTING | WRITE_THROUGH. Unlike remove+rename, a failure retains the old file.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0x1 | 0x8) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn parse_amount(value: &str) -> Result<u64, String> {
    let value = value.trim();
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole.bytes().all(|c| c.is_ascii_digit())
        || fraction.len() > 12
        || !fraction.bytes().all(|c| c.is_ascii_digit())
    {
        return Err("Enter an XMR amount with at most 12 decimal places.".into());
    }
    let whole = whole
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(PICONERO));
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().map_err(|_| "Invalid XMR amount.")?
            * 10_u64.pow(12 - fraction.len() as u32)
    };
    whole
        .and_then(|n| n.checked_add(fraction))
        .ok_or_else(|| "The XMR amount is too large.".into())
}

pub fn format_amount(value: u64) -> String {
    let whole = value / PICONERO;
    let fraction = value % PICONERO;
    if fraction == 0 {
        return whole.to_string();
    }
    format!("{whole}.{fraction:012}")
        .trim_end_matches('0')
        .to_string()
}

pub fn payment_uri(address: &str, amount: Option<u64>) -> String {
    let address = address.trim();
    // A wallet address is ASCII alphanumeric; encode other bytes so an invalid
    // caller value cannot inject extra URI parameters.
    let address = address
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect::<String>();
    match amount {
        Some(amount) => format!("monero:{address}?tx_amount={}", format_amount(amount)),
        None => format!("monero:{address}"),
    }
}

/// Parse a destination without opening an external URL. WalletCore still checks
/// the address checksum/network before preview. Human-readable URI metadata is
/// ignored; payment IDs, keys and unknown parameters are never silently used.
pub fn parse_payment_request(input: &str) -> Result<(String, Option<u64>), String> {
    const BASE58: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let input = input.trim();
    if input.len() > 4_096 {
        return Err("The payment request is too long.".into());
    }
    let (address, query) = if input
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("monero:"))
    {
        let body = &input[7..];
        if body.contains('#') {
            return Err("Payment requests must not contain a fragment.".into());
        }
        match body.split_once('?') {
            Some((address, query)) => (address, Some(query)),
            None => (body, None),
        }
    } else {
        (input, None)
    };
    if !matches!(address.len(), 95 | 106)
        || !matches!(address.as_bytes().first(), Some(b'4' | b'8'))
        || !address
            .bytes()
            .all(|byte| BASE58.as_bytes().contains(&byte))
    {
        return Err("Enter a mainnet Monero address or monero: payment request.".into());
    }
    let mut amount = None;
    if let Some(query) = query {
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match name.as_ref() {
                "tx_amount" | "amount" => {
                    if amount.is_some() {
                        return Err("The payment request contains more than one amount.".into());
                    }
                    if value.trim() != value.as_ref() {
                        return Err("The payment request amount must not contain whitespace or a plus sign.".into());
                    }
                    amount = Some(parse_amount(&value)?);
                }
                "tx_description" | "recipient_name" | "label" | "message" => {},
                _ => return Err("The payment request contains an unsupported parameter; payment IDs and private keys are not supported.".into()),
            }
        }
    }
    Ok((address.to_string(), amount))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_path() -> PathBuf {
        std::env::temp_dir().canonicalize().unwrap().join(format!(
            "nexawal-slint-settings-test-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn amounts_are_exact_and_round_trip() {
        for amount in [
            0,
            1,
            10,
            999_999_999_999,
            PICONERO,
            12_345_678_901_234,
            u64::MAX,
        ] {
            assert_eq!(parse_amount(&format_amount(amount)).unwrap(), amount);
        }
        assert_eq!(parse_amount("1.000000000001").unwrap(), PICONERO + 1);
        assert_eq!(parse_amount(" 001.50 ").unwrap(), PICONERO + PICONERO / 2);
        for bad in [
            "",
            ".1",
            "+1",
            "-1",
            "1e3",
            "1,2",
            "1.0000000000001",
            "1..2",
            "NaN",
            "18446744.073709551616",
        ] {
            assert!(parse_amount(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn payment_requests_preserve_small_amounts() {
        assert_eq!(
            payment_uri("4abc", Some(1)),
            "monero:4abc?tx_amount=0.000000000001"
        );
        assert_eq!(payment_uri("4abc", None), "monero:4abc");
        assert_eq!(payment_uri("4abc?x=y", None), "monero:4abc%3Fx%3Dy");
    }

    #[test]
    fn payment_request_parser_is_exact_and_rejects_ambiguous_or_external_input() {
        let address = format!("4{}", "A".repeat(94));
        assert_eq!(
            parse_payment_request(&address).unwrap(),
            (address.clone(), None)
        );
        assert_eq!(
            parse_payment_request(&format!(
                "MONERO:{address}?tx_amount=0.000000000001&label=Coffee&message=Hi"
            ))
            .unwrap(),
            (address.clone(), Some(1))
        );
        assert_eq!(
            parse_payment_request(&format!("monero:{address}?amount=1.5"))
                .unwrap()
                .1,
            Some(1_500_000_000_000)
        );
        for query in [
            "tx_amount=1&tx_amount=1",
            "tx_amount=1&amount=1",
            "amount=1&amount=2",
            "tx_amount=+1",
            "tx_amount=%2B1",
            "tx_amount=1%20",
            "tx_amount=1e3",
            "tx_amount=0.0000000000001",
            "paymentid=abc",
            "tx_payment_id=abc",
            "payment_id=abc",
            "spend_key=abc",
            "view_key=abc",
            "unknown=1",
        ] {
            assert!(
                parse_payment_request(&format!("monero:{address}?{query}")).is_err(),
                "{query}"
            );
        }
        for input in [
            format!("https://example.com/{address}"),
            format!("http://{address}"),
            format!("monero://{address}"),
            format!("monero:{address}#fragment"),
            format!("monero:{address}?label=hello#fragment"),
            "4invalid".into(),
            format!("4{}0", "A".repeat(93)),
        ] {
            assert!(parse_payment_request(&input).is_err(), "{input}");
        }
    }

    #[test]
    fn privacy_configuration_fails_closed() {
        let mut settings = Settings::default();
        assert!(settings.validate().is_ok());
        for node in [
            "rpc.nexawal.com",
            "ftp://example.com",
            "https://user:secret@example.com",
            "https://example.com?q=secret",
            "https://example.com#fragment",
            "http://example.com:0",
            "http://i2p",
            "http://i2p.",
            "http://onion",
            "http://onion.",
            "http://example.onion",
        ] {
            settings.node = node.into();
            assert!(settings.validate().is_err(), "{node}");
        }
        settings.node = "http://example.b32.i2p".into();
        assert!(settings.validate().is_err());
        settings.proxy = Some("127.0.0.1:4444".into());
        assert!(settings.validate().is_ok());
        for proxy in [
            "",
            "socks5://127.0.0.1:4447",
            "https://127.0.0.1:4444",
            "http://user:secret@localhost:4444",
            "localhost:0",
            "localhost:4444/path",
            "proxy.i2p:4444",
            "http://proxy.i2p.:4444",
            "http://proxy.onion:4444",
            "http://proxy.onion.:4444",
            "i2p:4444",
            "onion:4444",
        ] {
            settings.proxy = Some(proxy.into());
            assert!(settings.validate().is_err(), "{proxy}");
        }
        settings.proxy = Some("localhost:4444".into());
        for bypass in [
            "https://rpc.nexawal.com",
            "http://127.0.0.1:18081",
            "http://example.i2p.evil.com",
        ] {
            settings.node = bypass.into();
            assert!(settings.validate().is_err());
        }
    }

    #[test]
    fn invalid_preferences_do_not_create_storage() {
        let parent = temporary_path();
        let invalid = Settings {
            node: "invalid".into(),
            ..Settings::default()
        };
        assert!(invalid.save_to(&parent.join("settings.json")).is_err());
        assert!(!parent.exists());
        assert_eq!(
            Settings::load_from(&parent.join("settings.json")).unwrap(),
            Settings::default()
        );
        assert!(!parent.exists());
    }

    #[test]
    fn atomic_replacement_and_settings_round_trip() {
        let parent = temporary_path();
        let path = parent.join("settings.json");
        let settings = Settings {
            terms_accepted: true,
            hide_amounts: true,
            language: "fr".into(),
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), settings);
        Settings::default().save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), Settings::default());
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(parent).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_followed() {
        use std::os::unix::fs::symlink;
        let parent = temporary_path();
        fs::create_dir(&parent).unwrap();
        let target = parent.join("target");
        fs::write(&target, b"untouched").unwrap();
        let link = parent.join("link");
        symlink(&target, &link).unwrap();
        assert!(atomic_write(&link, b"replace").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn application_storage_is_isolated() {
        let path = data_dir().unwrap();
        assert!(path.is_absolute());
        assert_eq!(path.file_name().unwrap(), "nexawal-slint");
    }

    #[test]
    fn optional_services_default_to_off_in_older_settings() {
        let settings: Settings = serde_json::from_str(r#"{"terms_accepted":true}"#).unwrap();
        assert!(!settings.fiat_enabled);
        assert!(!settings.sounds_enabled);
        assert!(!settings.explorer_enabled);
        assert_eq!(settings.fiat_currency, "USD");
        assert!(settings.validate().is_ok());
        let invalid = Settings {
            fiat_currency: "usd/../../".into(),
            ..settings
        };
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn instance_guard_excludes_second_owner_and_releases_on_drop() {
        let directory = temporary_path();
        let guard = acquire_instance_in(&directory).unwrap();
        assert!(acquire_instance_in(&directory).is_err());
        #[cfg(unix)]
        let original_inode = {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(guard.metadata().unwrap().mode() & 0o777, 0o600);
            guard.metadata().unwrap().ino()
        };
        drop(guard);
        let guard = acquire_instance_in(&directory).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(guard.metadata().unwrap().ino(), original_inode);
        }
        drop(guard);
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn instance_guard_rejects_symbolic_link() {
        use std::os::unix::fs::symlink;
        let directory = temporary_path();
        fs::create_dir(&directory).unwrap();
        let target = directory.join("target");
        fs::write(&target, b"untouched").unwrap();
        symlink(&target, directory.join(".instance.lock")).unwrap();
        assert!(acquire_instance_in(&directory).is_err());
        assert_eq!(fs::read(target).unwrap(), b"untouched");
        fs::remove_dir_all(directory).unwrap();
    }
}
