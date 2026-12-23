//! Serialized WalletCore owner. Signed transactions reach disk before relay and
//! pending transactions are retried only by an explicit user command.

use std::{
    collections::VecDeque,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};

use monerowalletcore::api;
use zeroize::Zeroizing;

use crate::{
    settings::{self, Settings},
    wallet_core, wallet_store,
};

pub const WALLET_ID: &str = "nexawal_slint_preview_main";
const POLL: Duration = Duration::from_secs(3);
const REFRESH: Duration = Duration::from_secs(15);
const CACHE: Duration = Duration::from_secs(30);
const MAX_CACHE: u64 = 128 * 1024 * 1024;
const MAX_PENDING: u64 = 16 * 1024 * 1024;

pub enum Command {
    SuggestHeight {
        settings: Settings,
    },
    Open {
        mnemonic: Zeroizing<String>,
        restore_height: u64,
        save: bool,
        settings: Settings,
    },
    Preview {
        address: String,
        amount: u64,
        maximum: bool,
    },
    Confirm,
    CancelReview,
    /// Retry exactly the signed payment on disk; never create a replacement.
    RetryPending,
    AddSubaddress {
        index: u32,
    },
    Lock,
    Wipe,
    Rescan {
        height: u64,
    },
    Refresh,
    Shutdown,
}

pub struct Request {
    pub id: u64,
    pub command: Command,
}

pub struct Response {
    /// Zero is reserved for unsolicited polling events.
    pub id: u64,
    pub event: Event,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub txid: String,
    pub amount: u64,
    pub incoming: bool,
    pub pending: bool,
    pub height: u64,
}

#[derive(Debug)]
pub enum Event {
    /// Every command emits completion, including cancelled and failed work.
    Completed,
    Height {
        height: u64,
    },
    Opened {
        address: String,
    },
    Snapshot {
        balance: u64,
        unlocked: u64,
        height: u64,
        target: u64,
        syncing: bool,
        history: Vec<HistoryRow>,
    },
    Review {
        address: String,
        amount: u64,
        fee: u64,
        maximum: bool,
    },
    Pending {
        txid: String,
        amount: u64,
        fee: u64,
    },
    Subaddress {
        index: u32,
        address: String,
    },
    Sent {
        txid: String,
    },
    Locked,
    Wiped,
    Error(String),
}

#[derive(Clone)]
struct Review {
    address: String,
    amount: u64,
    fee: u64,
    maximum: bool,
}

struct Session {
    mnemonic: Zeroizing<String>,
    address: String,
    settings: Settings,
    review: Option<Review>,
    receive_index: u32,
    last_refresh: Instant,
    last_cache: Instant,
    last_scan_error: Option<String>,
}

struct Worker {
    session: Option<Session>,
    /// A failed close must be retried before another native wallet can open.
    native_open: bool,
    directory: Result<PathBuf, String>,
}

pub fn start() -> (Sender<Request>, Receiver<Response>) {
    let (commands, receiver) = mpsc::channel();
    let (events, output) = mpsc::channel();
    std::thread::Builder::new()
        .name("slint-wallet".into())
        .spawn(move || {
            Worker {
                session: None,
                native_open: false,
                directory: settings::data_dir(),
            }
            .run(receiver, events);
        })
        .expect("start wallet worker");
    (commands, output)
}

fn session_barrier(command: &Command) -> bool {
    matches!(
        command,
        Command::Open { .. } | Command::Lock | Command::Wipe | Command::Shutdown
    )
}

fn review_barrier(command: &Command) -> bool {
    session_barrier(command)
        || matches!(
            command,
            Command::CancelReview | Command::Preview { .. } | Command::Rescan { .. }
        )
}

fn drain(receiver: &Receiver<Request>, queue: &mut VecDeque<Request>) -> bool {
    loop {
        match receiver.try_recv() {
            Ok(command) => queue.push_back(command),
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => return false,
        }
    }
}

impl Worker {
    fn run(mut self, receiver: Receiver<Request>, events: Sender<Response>) {
        let mut queue = VecDeque::new();
        loop {
            let request = match queue.pop_front() {
                Some(command) => Some(command),
                None => match receiver.recv_timeout(POLL) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            let id = request.as_ref().map_or(0, |request| request.id);
            let shutdown = matches!(
                request.as_ref().map(|request| &request.command),
                Some(Command::Shutdown)
            );
            let result = match request {
                Some(request) => self.handle(request.command, &receiver, &mut queue),
                None => self.poll(),
            };
            drain(&receiver, &mut queue);
            // A lock arriving during native work must not resurrect wallet UI.
            let stale = queue
                .iter()
                .any(|request| session_barrier(&request.command));
            let stale_review = queue.iter().any(|request| review_barrier(&request.command));
            if stale_review && let Some(session) = self.session.as_mut() {
                session.review = None;
            }
            let outgoing = result.unwrap_or_else(|error| {
                let mut outgoing = vec![Event::Error(error)];
                if let Ok(Some((_, prepared))) = self.load_pending() {
                    outgoing.push(Event::Pending {
                        txid: prepared.txid,
                        amount: prepared.amount,
                        fee: prepared.fee,
                    });
                }
                outgoing
            });
            for event in outgoing {
                let lifecycle = matches!(event, Event::Locked | Event::Wiped);
                let review = matches!(event, Event::Review { .. });
                if (!stale || lifecycle)
                    && (!stale_review || !review)
                    && events.send(Response { id, event }).is_err()
                {
                    let _ = self.close();
                    return;
                }
            }
            if id != 0
                && events
                    .send(Response {
                        id,
                        event: Event::Completed,
                    })
                    .is_err()
            {
                let _ = self.close();
                return;
            }
            if shutdown {
                break;
            }
        }
        let _ = self.close();
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        self.directory
            .as_ref()
            .map(|directory| directory.join(name))
            .map_err(Clone::clone)
    }

    fn handle(
        &mut self,
        command: Command,
        receiver: &Receiver<Request>,
        queue: &mut VecDeque<Request>,
    ) -> Result<Vec<Event>, String> {
        match command {
            Command::SuggestHeight { settings } => {
                validate_route(&settings)?;
                let height =
                    crate::restore_height::suggested_new_wallet_height_with_settings(&settings)?;
                Ok(vec![Event::Height { height }])
            }
            Command::Open {
                mnemonic,
                restore_height,
                save,
                settings,
            } => self.open(mnemonic, restore_height, save, settings),
            Command::Preview {
                address,
                amount,
                maximum,
            } => self.preview(address, amount, maximum),
            Command::Confirm => self.confirm(receiver, queue),
            Command::CancelReview => {
                if let Some(session) = self.session.as_mut() {
                    session.review = None;
                }
                Ok(vec![])
            }
            Command::RetryPending => self.retry_pending(receiver, queue),
            Command::AddSubaddress { index } => {
                let previous = self
                    .session
                    .as_ref()
                    .ok_or("Unlock the wallet first.")?
                    .receive_index;
                let index = next_receive_index(previous, index)?;
                self.stop_refresh()?;
                let session = self.session.as_ref().ok_or("Unlock the wallet first.")?;
                let address =
                    api::derive_subaddress_from_mnemonic(&session.mnemonic, 0, index, true)
                        .map_err(core_error)?;
                // Expand coverage before handing an address to the user.
                api::set_gap_limit(WALLET_ID, index.saturating_add(20)).map_err(core_error)?;
                self.persist_cache()?;
                let wallet_address = &self.session.as_ref().unwrap().address;
                let metadata = serde_json::to_vec(
                    &serde_json::json!({"version":1,"wallet_address":wallet_address,"index":index}),
                )
                .map_err(|error| error.to_string())?;
                settings::atomic_write(&self.path("receive-index.json")?, &metadata)?;
                self.session.as_mut().unwrap().receive_index = index;
                Ok(vec![Event::Subaddress { index, address }])
            }
            Command::Lock => {
                let result = self.close();
                let mut events = vec![Event::Locked];
                if let Err(error) = result {
                    events.push(Event::Error(error));
                }
                Ok(events)
            }
            Command::Wipe => {
                let pending_policy = self
                    .path("pending-send.json")
                    .and_then(|path| read_bounded(&path, MAX_PENDING))
                    .and_then(|bytes| require_wipeable(bytes.is_some()));
                let close_result = self.close();
                let wipe_result = (|| {
                    pending_policy?;
                    close_result?;
                    // Remove credentials first; failed deletion never reports success.
                    wallet_store::delete()?;
                    for name in ["wallet.cache", "pending-send.json", "receive-index.json"] {
                        remove_durable(&self.path(name)?)?;
                    }
                    Ok::<(), String>(())
                })();
                Ok(match wipe_result {
                    Ok(()) => vec![Event::Wiped],
                    Err(error) => vec![Event::Locked, Event::Error(error)],
                })
            }
            Command::Refresh => {
                self.request_refresh()?;
                self.snapshot().map(|event| vec![event])
            }
            Command::Rescan { height } => {
                self.session
                    .as_mut()
                    .ok_or("Unlock the wallet first.")?
                    .review = None;
                self.require_no_pending()?;
                self.stop_refresh()?;
                ensure_current(receiver, queue)?;
                api::force_rescan_from_height(WALLET_ID, height).map_err(core_error)?;
                self.persist_cache()?;
                self.request_refresh()?;
                self.snapshot().map(|event| vec![event])
            }
            Command::Shutdown => {
                self.close()?;
                Ok(vec![])
            }
        }
    }

    fn open(
        &mut self,
        mnemonic: Zeroizing<String>,
        restore_height: u64,
        save: bool,
        settings: Settings,
    ) -> Result<Vec<Event>, String> {
        self.close()?;
        validate_route(&settings)?;
        // Resolve storage errors before opening or making any network request.
        let cache_path = self.path("wallet.cache")?;
        let address = wallet_core::primary_address_from_mnemonic(&mnemonic, true)?;
        let receive_index = match read_bounded(&self.path("receive-index.json")?, 4_096)? {
            Some(bytes) => decode_receive_index(&bytes, &address)?,
            None => 0,
        };
        let receive_address = if receive_index > 0 {
            Some(
                api::derive_subaddress_from_mnemonic(&mnemonic, 0, receive_index, true)
                    .map_err(core_error)?,
            )
        } else {
            None
        };
        api::set_i2p_http_proxy(settings.proxy.as_deref()).map_err(core_error)?;
        api::open_from_mnemonic(WALLET_ID, &mnemonic, restore_height, true).map_err(core_error)?;
        self.native_open = true;
        let opened = (|| {
            if let Some(cache) = read_bounded(&cache_path, MAX_CACHE)? {
                api::import_cache(WALLET_ID, &cache).map_err(|error| format!("Wallet cache could not be restored; keep your recovery phrase and use Wipe to rescan: {error}"))?;
            }
            if receive_index > 0 {
                api::set_gap_limit(WALLET_ID, receive_index.saturating_add(20))
                    .map_err(core_error)?;
            }
            if save {
                wallet_store::save(&mnemonic)?;
            }
            Ok::<(), String>(())
        })();
        if let Err(error) = opened {
            let _ = self.close();
            return Err(error);
        }
        self.session = Some(Session {
            mnemonic,
            address: address.clone(),
            settings,
            review: None,
            receive_index,
            last_refresh: Instant::now() - REFRESH,
            last_cache: Instant::now(),
            last_scan_error: None,
        });
        // Persist the restore range before the first asynchronous scan or UI
        // success, including newly created wallets that have not received funds.
        if let Err(error) = self.persist_cache() {
            let _ = self.close();
            return Err(error);
        }
        let mut events = vec![Event::Opened { address }];
        if let Some(address) = receive_address {
            events.push(Event::Subaddress {
                index: receive_index,
                address,
            });
        }
        match self.load_pending() {
            Ok(Some((_, prepared))) => events.push(Event::Pending {
                txid: prepared.txid,
                amount: prepared.amount,
                fee: prepared.fee,
            }),
            Ok(None) => (),
            Err(error) => events.push(Event::Error(error)),
        }
        if let Err(error) = self.request_refresh() {
            events.push(Event::Error(error));
        }
        if let Ok(snapshot) = self.snapshot() {
            events.push(snapshot);
        }
        Ok(events)
    }

    fn persist_cache(&mut self) -> Result<(), String> {
        if !self.native_open {
            return Ok(());
        }
        let bytes = Zeroizing::new(api::export_cache(WALLET_ID).map_err(core_error)?);
        settings::atomic_write(&self.path("wallet.cache")?, &bytes)?;
        if let Some(session) = self.session.as_mut() {
            session.last_cache = Instant::now();
        }
        Ok(())
    }

    fn close(&mut self) -> Result<(), String> {
        // Drop the mnemonic and review even when native shutdown or storage fails.
        self.session = None;
        if !self.native_open {
            return Ok(());
        }
        api::refresh_cancel(WALLET_ID).map_err(core_error)?;
        let cache_result = self.persist_cache();
        api::close(WALLET_ID, 5_000).map_err(core_error)?;
        self.native_open = false;
        cache_result
    }

    fn request_refresh(&mut self) -> Result<(), String> {
        let session = self.session.as_mut().ok_or("Unlock the wallet first.")?;
        validate_route(&session.settings)?;
        if !matches!(api::refresh_job(WALLET_ID), api::RefreshJob::Running) {
            api::refresh_async(WALLET_ID, &session.settings.node).map_err(core_error)?;
            session.last_refresh = Instant::now();
        }
        Ok(())
    }

    fn stop_refresh(&self) -> Result<(), String> {
        api::refresh_cancel(WALLET_ID).map_err(core_error)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(api::refresh_job(WALLET_ID), api::RefreshJob::Running) {
            if Instant::now() >= deadline {
                return Err(
                    "Sync is stopping. Wait a moment, then preview the payment again.".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<Event, String> {
        self.session.as_ref().ok_or("Unlock the wallet first.")?;
        let balance = api::get_balance(WALLET_ID).map_err(core_error)?;
        let status = api::sync_status(WALLET_ID).map_err(core_error)?;
        let history = api::list_transfers(WALLET_ID)
            .map_err(core_error)?
            .into_iter()
            .map(|transfer| HistoryRow {
                txid: transfer.txid,
                amount: transfer.amount,
                incoming: transfer.direction == "in",
                pending: transfer.is_pending,
                height: transfer.height.unwrap_or(0),
            })
            .collect();
        Ok(Event::Snapshot {
            balance: balance.total_piconero,
            unlocked: balance.unlocked_piconero,
            height: status.last_scanned,
            target: status.chain_height,
            syncing: matches!(api::refresh_job(WALLET_ID), api::RefreshJob::Running),
            history,
        })
    }

    fn poll(&mut self) -> Result<Vec<Event>, String> {
        let Some(session) = self.session.as_ref() else {
            // A timed-out lifecycle call can outlive presentation lock. Keep
            // retrying cleanup without ever publishing a wallet snapshot.
            if self.native_open {
                self.close()?;
            }
            return Ok(vec![]);
        };
        let refresh = session.review.is_none() && session.last_refresh.elapsed() >= REFRESH;
        let persist = session.last_cache.elapsed() >= CACHE;
        let mut events = vec![];
        if let api::RefreshJob::Failed(error) = api::refresh_job(WALLET_ID) {
            let session = self.session.as_mut().unwrap();
            if session.last_scan_error.as_ref() != Some(&error) {
                session.last_scan_error = Some(error.clone());
                events.push(Event::Error(error));
            }
        }
        if refresh {
            self.request_refresh()?;
        }
        if persist {
            self.persist_cache()?;
        }
        events.push(self.snapshot()?);
        Ok(events)
    }

    fn preview(
        &mut self,
        address: String,
        amount: u64,
        maximum: bool,
    ) -> Result<Vec<Event>, String> {
        let session = self.session.as_mut().ok_or("Unlock the wallet first.")?;
        session.review = None;
        self.require_no_pending()?;
        self.stop_refresh()?;
        let session = self.session.as_ref().unwrap();
        let address = address.trim().to_owned();
        if address.is_empty() || (!maximum && amount == 0) {
            return Err("Enter a destination and a positive amount.".into());
        }
        let (amount, fee) = if maximum {
            let preview = api::preview_sweep(WALLET_ID, &session.settings.node, &address)
                .map_err(core_error)?;
            (preview.amount, preview.fee)
        } else {
            (
                amount,
                api::preview_fee(WALLET_ID, &session.settings.node, &address, amount)
                    .map_err(core_error)?,
            )
        };
        if amount == 0 {
            return Err("No unlocked balance is available to send.".into());
        }
        self.session.as_mut().unwrap().review = Some(Review {
            address: address.clone(),
            amount,
            fee,
            maximum,
        });
        Ok(vec![Event::Review {
            address,
            amount,
            fee,
            maximum,
        }])
    }

    fn confirm(
        &mut self,
        receiver: &Receiver<Request>,
        queue: &mut VecDeque<Request>,
    ) -> Result<Vec<Event>, String> {
        let session = self.session.as_mut().ok_or("Unlock the wallet first.")?;
        let review = session
            .review
            .take()
            .ok_or("Preview and approve the payment first.")?;
        self.require_no_pending()?;
        self.stop_refresh()?;
        let session = self.session.as_ref().unwrap();
        let node = session.settings.node.clone();
        let json = Zeroizing::new(
            if review.maximum {
                api::prepare_sweep(WALLET_ID, &node, &review.address)
            } else {
                api::prepare_send(WALLET_ID, &node, &review.address, review.amount)
            }
            .map_err(core_error)?,
        );
        let prepared = api::parse_prepared(&json).map_err(core_error)?;
        approved_payment(&review, &prepared)?;
        ensure_current(receiver, queue)?;
        let path = self.path("pending-send.json")?;
        let journal = pending_bytes(&session.address, &json)?;
        persist_before_relay(
            || settings::atomic_write(&path, &journal),
            || {
                ensure_current(receiver, queue)?;
                api::relay_prepared(WALLET_ID, &node, &json).map_err(core_error)
            },
        )
        .map(|relay| self.finish_relay(relay.txid, &path))
    }

    fn require_no_pending(&self) -> Result<(), String> {
        if self.load_pending()?.is_some() {
            Err("A signed payment needs recovery. Use Retry pending payment before creating another payment.".into())
        } else {
            Ok(())
        }
    }

    fn load_pending(&self) -> Result<Option<(Zeroizing<String>, api::PreparedTx)>, String> {
        let session = self.session.as_ref().ok_or("Unlock the wallet first.")?;
        let Some(bytes) = read_bounded(&self.path("pending-send.json")?, MAX_PENDING)? else {
            return Ok(None);
        };
        decode_pending(&bytes, &session.address).map(Some)
    }

    fn retry_pending(
        &mut self,
        receiver: &Receiver<Request>,
        queue: &mut VecDeque<Request>,
    ) -> Result<Vec<Event>, String> {
        if let Some(session) = self.session.as_mut() {
            session.review = None;
        }
        let (json, _) = self
            .load_pending()?
            .ok_or("There is no pending signed payment.")?;
        self.stop_refresh()?;
        let node = self.session.as_ref().unwrap().settings.node.clone();
        ensure_current(receiver, queue)?;
        let result = api::relay_prepared(WALLET_ID, &node, &json).map_err(core_error)?;
        let path = self.path("pending-send.json")?;
        Ok(self.finish_relay(result.txid, &path))
    }

    fn finish_relay(&mut self, txid: String, path: &Path) -> Vec<Event> {
        // Successful broadcast must remain visible even if local cleanup fails;
        // otherwise a user could mistake a storage error for an unsent payment.
        let mut events = vec![Event::Sent { txid }];
        if let Err(error) = self.persist_cache().and_then(|()| remove_durable(path)) {
            events.push(Event::Error(format!(
                "Payment was submitted, but local recovery data could not be cleared: {error}"
            )));
            if let Ok(Some((_, prepared))) = self.load_pending() {
                events.push(Event::Pending {
                    txid: prepared.txid,
                    amount: prepared.amount,
                    fee: prepared.fee,
                });
            }
        }
        events
    }
}

fn ensure_current(
    receiver: &Receiver<Request>,
    queue: &mut VecDeque<Request>,
) -> Result<(), String> {
    if !drain(receiver, queue) {
        return Err("Payment cancelled because the wallet connection closed.".into());
    }
    if queue.iter().any(|request| review_barrier(&request.command)) {
        Err("Payment cancelled because the session or payment changed.".into())
    } else {
        Ok(())
    }
}

fn approved_payment(review: &Review, prepared: &api::PreparedTx) -> Result<(), String> {
    if prepared.fee > review.fee {
        return Err(
            "Network fee increased. Preview and approve the fee again; nothing was broadcast."
                .into(),
        );
    }
    if prepared.amount != review.amount {
        return Err(
            "Payment amount changed. Preview and approve it again; nothing was broadcast.".into(),
        );
    }
    Ok(())
}

fn persist_before_relay<T>(
    persist: impl FnOnce() -> Result<(), String>,
    relay: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    persist().map_err(|error| {
        format!("Could not save signed payment recovery data; nothing was broadcast: {error}")
    })?;
    relay()
}

fn pending_bytes(address: &str, prepared: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    serde_json::to_vec(
        &serde_json::json!({ "version": 1, "wallet_address": address, "prepared": prepared }),
    )
    .map(Zeroizing::new)
    .map_err(|error| error.to_string())
}

fn decode_pending(
    bytes: &[u8],
    address: &str,
) -> Result<(Zeroizing<String>, api::PreparedTx), String> {
    let wire: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| {
        "Pending payment is damaged; new payments are blocked. Preserve the recovery file."
            .to_owned()
    })?;
    if wire["version"].as_u64() != Some(1) || wire["wallet_address"].as_str() != Some(address) {
        return Err("Pending payment belongs to a different wallet or unsupported format; new payments are blocked.".into());
    }
    let json = Zeroizing::new(
        wire["prepared"]
            .as_str()
            .ok_or("Pending payment data is missing.")?
            .to_owned(),
    );
    let prepared = api::parse_prepared(&json).map_err(core_error)?;
    Ok((json, prepared))
}

fn read_bounded(path: &Path, maximum: u64) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not inspect wallet data: {error}")),
    };
    if !metadata.is_file() || metadata.len() > maximum {
        return Err("Wallet data is not a regular file or exceeds its size limit.".into());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)
        .and_then(|file| file.take(maximum + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("Could not read wallet data: {error}"))?;
    if bytes.len() as u64 > maximum {
        return Err("Wallet data exceeds its size limit.".into());
    }
    Ok(Some(bytes))
}

fn remove_durable(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Could not remove wallet data: {error}")),
    }
    #[cfg(unix)]
    File::open(
        path.parent()
            .ok_or("Wallet data has no parent directory.")?,
    )
    .and_then(|file| file.sync_all())
    .map_err(|error| format!("Could not make wallet data removal durable: {error}"))?;
    Ok(())
}

fn validate_route(settings: &Settings) -> Result<(), String> {
    if !settings.terms_accepted {
        return Err("Accept the wallet terms before connecting to a node.".into());
    }
    settings.validate()?;
    let node = url::Url::parse(&settings.node).map_err(|_| "Invalid node URL.")?;
    let host = node
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.ends_with(".onion") || host == "onion" {
        return Err("Tor node routing is not configured.".into());
    }
    Ok(())
}

fn require_wipeable(pending_exists: bool) -> Result<(), String> {
    if pending_exists {
        Err("A signed payment still needs recovery. Retry the pending payment before wiping this wallet.".into())
    } else {
        Ok(())
    }
}

fn next_receive_index(previous: u32, requested: u32) -> Result<u32, String> {
    let next = previous
        .checked_add(1)
        .ok_or("Subaddress index limit reached.")?
        .max(requested);
    if next > 10_000 {
        Err("Subaddress index limit reached (10000).".into())
    } else {
        Ok(next)
    }
}

fn decode_receive_index(bytes: &[u8], address: &str) -> Result<u32, String> {
    let wire: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| {
        "Receive address index is damaged. Preserve the file and recovery phrase.".to_owned()
    })?;
    if wire["version"].as_u64() != Some(1) || wire["wallet_address"].as_str() != Some(address) {
        return Err(
            "Receive address index belongs to a different wallet or unsupported version.".into(),
        );
    }
    let index = wire["index"]
        .as_u64()
        .filter(|index| *index <= 10_000)
        .ok_or("Receive address index is invalid.")?;
    Ok(index as u32)
}

fn core_error(error: api::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn persistence_failure_prevents_relay_and_relay_failure_keeps_journal() {
        let relayed = Cell::new(false);
        let result = persist_before_relay(
            || Err("disk full".into()),
            || {
                relayed.set(true);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(!relayed.get());
        let persisted = Cell::new(false);
        let result: Result<(), String> = persist_before_relay(
            || {
                persisted.set(true);
                Ok(())
            },
            || Err("transport timeout".into()),
        );
        assert!(result.is_err());
        assert!(persisted.get());
    }

    #[test]
    fn increased_fee_or_changed_amount_requires_new_approval() {
        let review = Review {
            address: "destination".into(),
            amount: 100,
            fee: 10,
            maximum: true,
        };
        for (amount, fee, allowed) in [
            (100, 10, true),
            (100, 9, true),
            (100, 11, false),
            (101, 10, false),
            (99, 10, false),
        ] {
            assert_eq!(
                approved_payment(
                    &review,
                    &api::PreparedTx {
                        txid: "tx".into(),
                        amount,
                        fee
                    }
                )
                .is_ok(),
                allowed
            );
        }
    }

    #[test]
    fn journal_is_bound_to_wallet_and_version_and_never_silently_ignored() {
        let bytes = pending_bytes("wallet-a", r#"{"txid":"tx","amount":100,"fee":3}"#).unwrap();
        assert_eq!(decode_pending(&bytes, "wallet-a").unwrap().1.amount, 100);
        assert!(decode_pending(&bytes, "wallet-b").is_err());
        assert!(
            decode_pending(br#"{"version":2,"wallet_address":"wallet-a"}"#, "wallet-a").is_err()
        );
        assert!(decode_pending(b"damaged", "wallet-a").is_err());
    }

    #[test]
    fn pending_lock_edit_or_replacement_cancels_before_relay() {
        for command in [
            Command::Lock,
            Command::Wipe,
            Command::Shutdown,
            Command::CancelReview,
            Command::Preview {
                address: "new".into(),
                amount: 1,
                maximum: false,
            },
        ] {
            let (sender, receiver) = mpsc::channel();
            sender.send(Request { id: 1, command }).unwrap();
            let mut queue = VecDeque::new();
            assert!(ensure_current(&receiver, &mut queue).is_err());
            assert_eq!(queue.len(), 1);
        }
        let (_sender, receiver) = mpsc::channel();
        assert!(ensure_current(&receiver, &mut VecDeque::new()).is_ok());
    }

    #[test]
    fn terms_and_validated_proxy_route_are_required_before_networking() {
        let mut settings = Settings::default();
        assert!(validate_route(&settings).is_err());
        settings.terms_accepted = true;
        assert!(validate_route(&settings).is_ok());
        settings.node = "http://example.i2p".into();
        assert!(validate_route(&settings).is_err());
        settings.proxy = Some("127.0.0.1:4444".into());
        assert!(validate_route(&settings).is_ok());
        settings.proxy = Some("socks5://127.0.0.1:9050".into());
        assert!(validate_route(&settings).is_err());
        settings.node = "http://example.onion".into();
        settings.proxy = None;
        assert!(validate_route(&settings).is_err());
    }

    #[test]
    fn unresolved_signed_payment_prevents_wipe_including_damaged_journal() {
        assert!(require_wipeable(false).is_ok());
        assert!(require_wipeable(true).is_err());
    }

    #[test]
    fn disconnected_ui_cancels_a_payment_before_relay() {
        let (sender, receiver) = mpsc::channel();
        drop(sender);
        assert!(ensure_current(&receiver, &mut VecDeque::new()).is_err());
    }

    #[test]
    fn receive_index_is_monotonic_when_ui_counter_restarts() {
        assert_eq!(next_receive_index(0, 1).unwrap(), 1);
        assert_eq!(next_receive_index(9, 1).unwrap(), 10);
        assert_eq!(next_receive_index(9, 20).unwrap(), 20);
        assert!(next_receive_index(10_000, 1).is_err());
        assert!(next_receive_index(u32::MAX, 1).is_err());
    }

    #[test]
    fn receive_index_metadata_is_wallet_bound_and_bounded() {
        let bytes = br#"{"version":1,"wallet_address":"wallet-a","index":19}"#;
        assert_eq!(decode_receive_index(bytes, "wallet-a").unwrap(), 19);
        assert!(decode_receive_index(bytes, "wallet-b").is_err());
        assert!(
            decode_receive_index(
                br#"{"version":1,"wallet_address":"wallet-a","index":10001}"#,
                "wallet-a"
            )
            .is_err()
        );
        assert!(decode_receive_index(b"damaged", "wallet-a").is_err());
    }

    #[test]
    fn command_completions_keep_request_ids_even_when_results_are_suppressed() {
        let (commands, receiver) = mpsc::channel();
        let (events, responses) = mpsc::channel();
        commands
            .send(Request {
                id: 41,
                command: Command::SuggestHeight {
                    settings: Settings::default(),
                },
            })
            .unwrap();
        commands
            .send(Request {
                id: 42,
                command: Command::Lock,
            })
            .unwrap();
        commands
            .send(Request {
                id: 43,
                command: Command::Shutdown,
            })
            .unwrap();
        let worker = Worker {
            session: None,
            native_open: false,
            directory: Err("unused".into()),
        };
        worker.run(receiver, events);
        let responses: Vec<_> = responses.try_iter().collect();
        let completions: Vec<_> = responses
            .iter()
            .filter_map(|response| {
                matches!(response.event, Event::Completed).then_some(response.id)
            })
            .collect();
        assert_eq!(completions, [41, 42, 43]);
        assert!(
            !responses
                .iter()
                .any(|response| response.id == 41 && matches!(response.event, Event::Error(_)))
        );
        assert!(
            responses
                .iter()
                .any(|response| response.id == 42 && matches!(response.event, Event::Locked))
        );
    }
}
