# NexaWal Slint

A native desktop NexaWal client built with Slint and the shared WalletCore Rust API. This is a development client. The shipping mobile apps and GPUI remain the comparison targets.

## Implemented

- Navy and cyan adaptive interface with a desktop sidebar, compact navigation, scrollable forms, native keyboard controls and accessibility labels.
- Terms acceptance before wallet access. Create a 25-word wallet with a written-backup challenge, import with a known restore height, or unlock through the OS credential store.
- Opt-in quick sync for new wallets. Imports default to a full scan.
- Persistent wallet cache, serialized native operations, cancellable sync, balances, amount privacy, transaction search and details.
- Receive QR codes and Monero payment URIs, optional amount, persistent subaddresses and scan coverage.
- Exact 12-decimal XMR input, payment URI input, fee preview, Send Max, amount/fee/total review and explicit confirmation.
- Signed transactions persist before relay. An uncertain response preserves the same transaction for explicit retry and blocks another payment. Wiping refuses unresolved signed payments.
- Validated clearnet or I2P HTTP-proxy settings. Anonymous node names never use direct DNS. Public fiat and explorer services are unavailable in I2P mode.
- Opt-in estimates in 30 fiat currencies, manually requested public explorer details, optional send sounds and guarded rescanning.
- Optional macOS Touch ID or login-password authentication for unlock, sending, recovery display and wipe, using GPUI's macOS implementation.
- Explicit recovery display and timed clipboard cleanup. Lock clears wallet details and UI history.
- Slint-specific private storage and a process lock prevent collisions with GPUI and simultaneous cache writers.

## Build and check

    cargo run --locked
    cargo test --locked
    cargo clippy --locked --all-targets --all-features -- -D warnings
    cargo fmt --check

Skia is the default renderer. SLINT_BACKEND=winit-software selects software rendering. Running with --no-default-features also selects software rendering.

Desktop credentials use macOS Keychain, Windows Credential Manager, or Linux Secret Service. Linux needs a functioning Secret Service session. Wallets remain isolated under a Slint-specific credential identity and application directory. Android secure storage is unavailable, so wallet access is disabled there.

Optional rates requests go to rates.nexawal.com after opt-in. Explorer lookup goes to explorer.nexawal.com only when explicitly requested for a selected transaction. Both services use bounded responses and reject redirects.

## Parity and verification limits

This implementation covers the central desktop wallet flows. It does not yet match every capability of the other clients.

- Shared catalogs provide 54 language choices. Newly introduced text without an existing translation falls back to English. See [coverage](translations/coverage.json). Translation completion was attempted, but the provider returned HTTP 429. Security copy and imported machine drafts still require language review.
- Combined Clearnet/I2P routing, QR scanning, history export and the full advanced explorer interface remain outside this implementation.
- Native accessibility roles and keyboard navigation have been inspected in an isolated preview. A complete VoiceOver/TalkBack review, OS authentication interaction, funded send/recovery testing and native Linux/Windows verification remain release checks.
- The desktop CI matrix checks macOS, Linux and Windows. Its status is separate from local macOS checks.
- Version 0.1.0 remains a development version. No store submission or release is performed by these changes.

## Layout review

A separate feature renders fictional fixtures without starting the wallet worker, reading credentials or making network requests.

    NEXAWAL_LAYOUT_REVIEW=/tmp/nexawal-layouts cargo run --locked --features layout-review

This captures desktop and compact Terms, home, wallet, receive, send review, Settings, import and history details. Add NEXAWAL_LAYOUT_INTERACTIVE=1 for an isolated interactive preview.
