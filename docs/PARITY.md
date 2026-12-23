# Slint parity design and implementation plan

The existing mobile apps and GPUI define the product. Slint will use the same navy and cyan palette, balance privacy, adaptive navigation, readable addresses, explicit send review and confirmation, transaction history, receive QR, network settings, recovery warnings and keyboard-accessible controls. WalletCore remains responsible for cryptographic operations.

Keep the existing Slint OS credential identity and wallet ID. All file storage must live in a Slint-specific application directory. Never open another client's wallet. Persist wallet cache and pending signed sends atomically with owner-only permissions. Serialize native operations and prevent stale responses after lock, wipe or settings edits.

The implementation uses a Rust worker for native operations, a settings and translation module for user preferences, and Slint for presentation. This retains the prototype's working credential storage while replacing placeholder screens. Reusing GPUI's rendering layer would introduce a second UI runtime. Duplicating WalletCore is unnecessary.

## Work

1. Implement persistent settings, terms acceptance, exact amount parsing, formatting and shared translation catalog support.
2. Implement a serial wallet worker for open, cache resume, sync status, balance, history, receive address, fee preview, prepared-send journaling, explicit relay, lock and wipe.
3. Replace Slint placeholders with adaptive wallet, receive, send review, settings and setup screens using built-in keyboard controls and explicit accessible labels.
4. Integrate the worker with UI state. Require terms and backup confirmation, invalidate payment review on edits and session changes, keep mnemonic copies temporary, and prevent network requests before user consent.
5. Run Rust tests, format and lint checks, compile the desktop app and inspect the layout at desktop and compact sizes. Review source for session races, persistent signed sends and privacy failures.
6. Commit only reviewed source and documentation. Publish main after verification. Document any remaining differences honestly.

## Verification status

Core flow implementation is complete. Local verification includes offline Rust tests, desktop compilation, Clippy and desktop/compact rendered fixture review. Native keyboard navigation was exercised through the OS accessibility interface without opening a wallet. See the repository README for explicit remaining parity and release checks. Full translation completion is blocked by the translation provider returning HTTP 429.
