slint::include_modules!();

use crate::{
    engine::{Command, Event, Request},
    settings::{Settings, format_amount, parse_amount},
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
};
use zeroize::Zeroizing;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
thread_local! {static ACTIVE_REQUEST:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};}
#[derive(Default)]
struct Flow {
    seed: Option<Zeroizing<String>>,
    allow_open: bool,
    opened: bool,
    review: Option<(String, String)>,
    preview: Option<(String, String)>,
    receive_index: u32,
    reveal_until: Option<std::time::Instant>,
    all_history: Vec<crate::engine::HistoryRow>,
    balance: u64,
    last_rate: Option<std::time::Instant>,
    epoch: std::sync::Arc<AtomicU64>,
}

pub fn run() -> Result<(), slint::PlatformError> {
    run_window()
}
#[cfg(target_os = "android")]
pub fn run_android(_: slint::android::AndroidApp) -> Result<(), slint::PlatformError> {
    run_window()
}

fn status(w: &MainWindow, message: slint::SharedString) {
    w.set_status_message(crate::l10n::translate(&w.get_language(), message.as_str()).into());
}
fn request_rate(w: &MainWindow, f: &Flow, s: &Settings) {
    if !s.fiat_enabled || s.proxy.is_some() {
        return;
    }
    w.set_fiat_rate(0.);
    w.set_fiat_balance("".into());
    w.set_fiat_expires("".into());
    let weak = w.as_weak();
    let epoch = f.epoch.clone();
    let token = epoch.load(Ordering::Relaxed);
    let currency = s.fiat_currency.clone();
    std::thread::spawn(move || {
        let result = crate::services::fetch_rate(&currency);
        let _ = weak.upgrade_in_event_loop(move |w| {
            if epoch.load(Ordering::Relaxed) != token
                || !w.get_fiat_enabled()
                || w.get_setup_flow() != "active"
            {
                return;
            }
            match result {
                Ok(rate) => {
                    w.set_fiat_rate(rate.price as f32);
                    w.set_fiat_expires(rate.expires.to_string().into());
                }
                Err(_) => {
                    w.set_fiat_rate(0.);
                    w.set_fiat_balance("Fiat estimate unavailable".into());
                }
            }
        });
    });
}
fn clear_sensitive(w: &MainWindow) {
    w.set_seed_phrase("".into());
    w.set_import_phrase("".into());
    w.set_backup_word_one("".into());
    w.set_backup_word_two("".into());
    w.set_receive_index("0".into());
    w.set_wallet_address("".into());
    w.set_receive_qr(slint::Image::default());
    w.set_balance("—".into());
    w.set_unlocked_balance("—".into());
    w.set_history(ModelRc::new(VecModel::<TransferRow>::default()));
    w.set_review_visible(false);
    w.set_review_address("".into());
    w.set_review_amount("".into());
    w.set_review_fee("".into());
    w.set_recovery_revealed(false);
    w.set_fiat_balance("".into());
    w.set_fiat_rate(0.);
    w.set_explorer_result("".into());
    w.set_receive_amount("".into());
    w.set_receive_uri("".into());
    w.set_selected_tx_id("".into());
    w.set_selected_tx_amount("".into());
    w.set_selected_tx_status("".into());
    w.set_selected_tx_height("".into());
    w.set_history_filter("".into());
    w.set_send_address("".into());
    w.set_send_amount("".into());
    w.set_sent_txid("".into());
    w.set_pending_visible(false);
    w.set_pending_txid("".into());
    w.set_pending_amount("".into());
    w.set_pending_fee("".into());
}
fn qr(uri: &str) -> slint::Image {
    let Ok(code) = qrcode::QrCode::new(uri) else {
        return slint::Image::default();
    };
    let scale = 4;
    let quiet = 4;
    let size = (code.width() + quiet * 2) * scale;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size as u32, size as u32);
    for (i, p) in buf.make_mut_slice().iter_mut().enumerate() {
        let x = i % size / scale;
        let y = i / size / scale;
        let black = x >= quiet
            && y >= quiet
            && x < quiet + code.width()
            && y < quiet + code.width()
            && code[(x - quiet, y - quiet)] == qrcode::Color::Dark;
        *p = if black {
            slint::Rgb8Pixel::new(0, 0, 0)
        } else {
            slint::Rgb8Pixel::new(255, 255, 255)
        };
    }
    slint::Image::from_rgb8(buf)
}
fn update_request(w: &MainWindow) -> Result<(), String> {
    let amount = if w.get_receive_amount().trim().is_empty() {
        None
    } else {
        Some(parse_amount(&w.get_receive_amount())?)
    };
    let uri = crate::settings::payment_uri(&w.get_wallet_address(), amount);
    w.set_receive_uri(uri.clone().into());
    w.set_receive_qr(qr(&uri));
    Ok(())
}
fn update_history(w: &MainWindow, rows: &[crate::engine::HistoryRow], settings: &Settings) {
    let filter = w.get_history_filter().to_lowercase();
    let items = rows
        .iter()
        .filter(|r| {
            r.txid.to_lowercase().contains(&filter)
                || (if r.incoming { "received" } else { "sent" }).contains(&filter)
        })
        .map(|r| TransferRow {
            txid: r.txid.clone().into(),
            amount: if settings.hide_amounts {
                "••••••".into()
            } else {
                format!(
                    "{}{}",
                    if r.incoming { "+" } else { "−" },
                    format_amount(r.amount)
                )
                .into()
            },
            status: crate::l10n::translate(
                &settings.language,
                if r.pending {
                    "Pending"
                } else if r.incoming {
                    "Received"
                } else {
                    "Sent"
                },
            )
            .into(),
        })
        .collect::<Vec<_>>();
    w.set_history(ModelRc::new(VecModel::from(items)));
}
fn copy(text: &str) -> Result<(), String> {
    #[cfg(not(target_os = "android"))]
    {
        arboard::Clipboard::new()
            .and_then(|mut c| c.set_text(text.to_owned()))
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "android")]
    {
        let _ = text;
        Err("Clipboard unavailable on this platform.".into())
    }
}
fn send(tx: &Sender<Request>, command: Command, w: &MainWindow) {
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    if matches!(
        &command,
        Command::Open { .. }
            | Command::Preview { .. }
            | Command::Confirm
            | Command::Lock
            | Command::Wipe
            | Command::SuggestHeight { .. }
            | Command::RetryPending
            | Command::AddSubaddress { .. }
            | Command::Rescan { .. }
    ) {
        ACTIVE_REQUEST.with(|active| active.set(id));
    }
    if tx.send(Request { id, command }).is_err() {
        w.set_busy(false);
        status(w, "Wallet worker stopped. Restart the app.".into());
    }
}
fn run_window() -> Result<(), slint::PlatformError> {
    let _instance = crate::settings::acquire_instance().map_err(slint::PlatformError::Other)?;
    let w = MainWindow::new()?;
    w.set_core_version(crate::wallet_core::version().into());
    w.set_device_auth_available(crate::device_auth::is_available());
    let loaded = Settings::load();
    let settings = Rc::new(RefCell::new(loaded.as_ref().cloned().unwrap_or_default()));
    let config_error = loaded.err();
    let config_valid = Rc::new(std::cell::Cell::new(config_error.is_none()));
    {
        let s = settings.borrow();
        w.set_node_url(s.node.clone().into());
        w.set_proxy_address(s.proxy.clone().unwrap_or_default().into());
        w.set_network_mode(if s.proxy.is_some() { 1 } else { 0 });
        w.set_terms_accepted(s.terms_accepted);
        w.set_device_auth_required(s.device_auth_required);
        w.set_amounts_hidden(s.hide_amounts);
        w.set_language(crate::l10n::canonical_language(&s.language).into());
        w.set_fiat_currency(s.fiat_currency.clone().into());
        w.set_fiat_enabled(s.fiat_enabled);
        w.set_sounds_enabled(s.sounds_enabled);
        w.set_explorer_enabled(s.explorer_enabled);
        let _ = slint::select_bundled_translation(&crate::l10n::canonical_language(&s.language));
    }
    w.set_terms_text(include_str!("../legal/terms.md").into());
    w.set_privacy_text(include_str!("../legal/privacy.md").into());
    status(
        &w,
        config_error
            .unwrap_or_else(|| "Create a wallet or unlock your saved wallet.".into())
            .into(),
    );
    let flow = Rc::new(RefCell::new(Flow::default()));
    let (tx, rx) = crate::engine::start();
    let rx = Rc::new(rx);
    let exit_rx = Rc::clone(&rx);
    let weak = w.as_weak();
    w.on_navigate(move |page| {
        if let Some(w) = weak.upgrade() {
            if w.get_setup_flow() == "backup" || w.get_setup_flow() == "import" {
                return;
            }
            w.set_seed_phrase("".into());
            w.set_recovery_revealed(false);
            w.set_current_page(page);
        }
    });
    let weak = w.as_weak();
    let state = flow.clone();
    let sender = tx.clone();
    w.on_invalidate_review(move || {
        {
            let mut f = state.borrow_mut();
            f.review = None;
            f.preview = None;
        }
        if let Some(w) = weak.upgrade() {
            w.set_review_visible(false);
            send(&sender, Command::CancelReview, &w);
        }
    });
    let weak = w.as_weak();
    let state = flow.clone();
    let cfg = settings.clone();
    let sender = tx.clone();
    let valid_config = config_valid.clone();
    w.on_action(move|action|{
        let Some(w)=weak.upgrade() else{return};
        let mut f=state.borrow_mut();
        let action=action.as_str();
        if !valid_config.get() && !matches!(action,"request-wipe"|"cancel-wipe"|"confirm-wipe"){
            status(&w,"Wallet settings could not be read. Wallet access is blocked to preserve your security preferences. Restore a valid settings file, or wipe this wallet using your recovery backup.".into());return
        }
        if w.get_busy() && !matches!(action,"lock-wallet"|"cancel-review"){return}
        if matches!(action,"create"|"import"|"unlock") && !crate::wallet_store::secure_storage_supported(){status(&w,"Secure wallet storage is unavailable on this platform.".into());return}
        if matches!(action,"create"|"import"|"unlock") && !cfg.borrow().terms_accepted {
            w.set_current_page("Settings".into());status(&w,"Read and accept the Terms of Use first.".into());return
        }
        if matches!(action,"unlock"|"confirm-send"|"retry-pending"|"reveal-seed"|"confirm-wipe") && cfg.borrow().device_auth_required && let Err(e)=crate::device_auth::authenticate("Authenticate to access your NexaWal wallet"){status(&w,e.into());return}
        match action{
            "toggle-device-auth"=>{
                let mut s=cfg.borrow().clone();
                if let Err(e)=crate::device_auth::authenticate("Authenticate to change wallet security"){
                    w.set_device_auth_required(s.device_auth_required);status(&w,e.into());return
                }
                s.device_auth_required=w.get_device_auth_required();
                if let Err(e)=s.save(){w.set_device_auth_required(cfg.borrow().device_auth_required);status(&w,e.into());return}
                *cfg.borrow_mut()=s;
            },
            "accept-terms"=>{
                if !w.get_terms_checked(){status(&w,"Check the box to agree to the Terms of Use.".into());return}
                let mut s=cfg.borrow().clone();s.terms_accepted=true;
                match s.save(){Ok(())=>{*cfg.borrow_mut()=s;w.set_terms_accepted(true);status(&w,"Terms accepted.".into());},Err(e)=>status(&w,e.into())}
            },
            "create"=>{
                if f.opened{return}
                match crate::wallet_core::generate_english_mnemonic(){
                    Ok(seed)=>{w.set_seed_phrase(seed.as_str().into());f.seed=Some(seed);w.set_setup_flow("backup".into());w.set_restore_height_ready(false);w.set_restore_height_probe_started(false);w.set_current_page("Wallet".into());w.set_backup_acknowledged(false);},
                    Err(e)=>status(&w,e.into())
                }
            },
            "import"=>{if !f.opened{f.seed=None;w.set_import_phrase("".into());w.set_setup_flow("import".into());w.set_current_page("Wallet".into());}},
            "acknowledge-seed"=>{w.set_backup_acknowledged(true);},
            "confirm-create"|"confirm-import"|"unlock"=>{
                if f.opened{return}
                let phrase=if action=="confirm-create"{
                    let Some(seed)=f.seed.as_ref() else{return};
                    let words=seed.split_whitespace().collect::<Vec<_>>();
                    if !w.get_backup_acknowledged() || w.get_backup_word_one().trim()!=words[2] || w.get_backup_word_two().trim()!=words[16]{
                        status(&w,"Confirm your backup by entering words 3 and 17.".into());return
                    }
                    Zeroizing::new(seed.to_string())
                }else if action=="confirm-import"{Zeroizing::new(w.get_import_phrase().to_string())}
                else{match crate::wallet_store::load(){Ok(p)=>p,Err(e)=>{status(&w,e.into());return}}};
                if let Err(e)=crate::wallet_core::primary_address_from_mnemonic(&phrase,true){status(&w,e.into());return}
                if let Err(e)=cfg.borrow().validate(){status(&w,e.into());return}
                if action=="confirm-create" && w.get_quick_sync_enabled() && !w.get_restore_height_ready(){
                    w.set_busy(true);w.set_restore_height_probe_started(true);
                    send(&sender,Command::SuggestHeight{settings:cfg.borrow().clone()},&w);return
                }
                let restore_height=if action=="confirm-import"{match w.get_import_height().trim().parse::<u64>(){Ok(h)=>h,Err(_)=>{status(&w,"Enter a valid restore height.".into());return}}}else if action=="confirm-create" && w.get_quick_sync_enabled(){w.get_suggested_restore_height().parse().unwrap_or(0)}else{0};
                f.epoch.fetch_add(1,Ordering::Relaxed);f.allow_open=true;w.set_busy(true);status(&w,"Opening wallet…".into());
                send(&sender,Command::Open{mnemonic:phrase,restore_height,save:action!="unlock",settings:cfg.borrow().clone()},&w);
            },
            "cancel-setup"=>{f.seed=None;clear_sensitive(&w);w.set_setup_flow("home".into());},
            "copy-seed"=>{
                let phrase=if let Some(seed)=f.seed.as_ref(){Zeroizing::new(seed.to_string())}else if w.get_recovery_revealed(){match crate::wallet_store::load(){Ok(p)=>p,Err(e)=>{status(&w,e.into());return}}}else{return};
                match copy(&phrase){Ok(())=>{
                    w.set_seed_copied(true);status(&w,"Recovery phrase copied. Clipboard clears after 60 seconds if unchanged.".into());
                    std::thread::spawn(move||{
                        std::thread::sleep(std::time::Duration::from_secs(60));
                        #[cfg(not(target_os="android"))]
                        if let Ok(mut c)=arboard::Clipboard::new() && c.get_text().ok().as_deref()==Some(phrase.as_str()){let _=c.set_text(String::new());}
                    });
                },Err(e)=>status(&w,e.into())}
            },
            "lock-wallet"=>{
                f.epoch.fetch_add(1,Ordering::Relaxed);f.allow_open=false;f.balance=0;f.last_rate=None;f.all_history.clear();f.opened=false;f.seed=None;f.review=None;
                clear_sensitive(&w);w.set_setup_flow("home".into());w.set_busy(true);
                send(&sender,Command::Lock,&w);
            },
            "refresh"=>{if f.opened{send(&sender,Command::Refresh,&w);}},
            "toggle-privacy"=>{
                let mut s=cfg.borrow().clone();s.hide_amounts = !s.hide_amounts;
                match s.save(){Ok(())=>{w.set_amounts_hidden(s.hide_amounts);*cfg.borrow_mut()=s;send(&sender,Command::Refresh,&w);},Err(e)=>status(&w,e.into())}
            },
            "rescan-wallet"=>{
                if !f.opened{return}
                let height=match w.get_rescan_height().trim().parse::<u64>(){Ok(h)=>h,Err(_)=>{status(&w,"Enter a valid restore height.".into());return}};
                f.review=None;f.preview=None;w.set_review_visible(false);w.set_busy(true);
                send(&sender,Command::Rescan{height},&w);
            },
            "toggle-fiat"|"toggle-sounds"|"toggle-explorer"=>{
                f.epoch.fetch_add(1,Ordering::Relaxed);
                let mut s=cfg.borrow().clone();
                s.fiat_enabled=w.get_fiat_enabled();s.sounds_enabled=w.get_sounds_enabled();s.explorer_enabled=w.get_explorer_enabled();
                if s.proxy.is_some() && (s.fiat_enabled || s.explorer_enabled){
                    w.set_fiat_enabled(false);w.set_explorer_enabled(false);cfg.borrow_mut().fiat_enabled=false;cfg.borrow_mut().explorer_enabled=false;status(&w,"Fiat and explorer requests are unavailable in I2P mode.".into());return
                }
                match s.save(){Ok(())=>{
                    *cfg.borrow_mut()=s.clone();
                    if action=="toggle-fiat" && s.fiat_enabled{
                        request_rate(&w,&f,&s);f.last_rate=Some(std::time::Instant::now());
                    }else if !s.fiat_enabled{w.set_fiat_balance("".into());w.set_fiat_rate(0.);}
                },Err(e)=>{
                    let mut safe=cfg.borrow().clone();safe.fiat_enabled &= s.fiat_enabled;safe.explorer_enabled &= s.explorer_enabled;safe.sounds_enabled &= s.sounds_enabled;
                    w.set_fiat_enabled(safe.fiat_enabled);w.set_explorer_enabled(safe.explorer_enabled);w.set_sounds_enabled(safe.sounds_enabled);
                    *cfg.borrow_mut()=safe;status(&w,e.into());
                }}
            },
            "lookup-transaction"=>{
                if !f.opened || !cfg.borrow().explorer_enabled || cfg.borrow().proxy.is_some(){return}
                let txid=w.get_selected_tx_id().to_string();let expected=txid.clone();let weak=w.as_weak();let epoch=f.epoch.clone();let token=epoch.load(Ordering::Relaxed);w.set_explorer_result("Looking up transaction…".into());
                std::thread::spawn(move||{
                    let result=crate::services::explorer(&txid);
                    let _=weak.upgrade_in_event_loop(move|w|{if epoch.load(Ordering::Relaxed)==token&&w.get_explorer_enabled()&&w.get_setup_flow()=="active"&&w.get_selected_tx_id()==expected{
                        w.set_explorer_result(result.unwrap_or_else(|e|e).into());
                    }});
                });
            },
            "save-currency"=>{
                let mut s=cfg.borrow().clone();s.fiat_currency=w.get_fiat_currency().to_string();
                if let Err(e)=s.save(){status(&w,e.into());return}
                f.epoch.fetch_add(1,Ordering::Relaxed);w.set_fiat_rate(0.);*cfg.borrow_mut()=s.clone();request_rate(&w,&f,&s);f.last_rate=Some(std::time::Instant::now());
            },
            "filter-history"=>{update_history(&w,&f.all_history,&cfg.borrow());},
            "select-history"=>{if let Some(row)=f.all_history.iter().find(|r|r.txid==w.get_selected_tx_id().as_str()){w.set_selected_tx_height(row.height.to_string().into());}},
            "update-request"=>{if let Err(e)=update_request(&w){w.set_receive_uri("".into());w.set_receive_qr(slint::Image::default());status(&w,e.into());}},
            "copy-address"|"copy-txid"|"copy-history-txid"|"copy-payment-request"=>{
                let text=match action{"copy-address"=>w.get_wallet_address(),"copy-history-txid"=>w.get_selected_tx_id(),"copy-payment-request"=>w.get_receive_uri(),_=>w.get_sent_txid()};
                if !text.is_empty(){status(&w,match copy(&text){Ok(())=>"Copied.".to_string(),Err(e)=>e}.into());}
            },
            "new-address"=>{if f.opened{f.receive_index=f.receive_index.saturating_add(1);w.set_busy(true);send(&sender,Command::AddSubaddress{index:f.receive_index},&w);}},
            "preview-send"=>{
                if !f.opened{return}
                let (destination,requested)=match crate::settings::parse_payment_request(&w.get_send_address()){Ok(p)=>p,Err(e)=>{status(&w,e.into());return}};
                if let Some(amount)=requested{
                    if w.get_send_amount().trim().is_empty(){w.set_send_amount(format_amount(amount).into());}
                    else if parse_amount(&w.get_send_amount()).ok()!=Some(amount){status(&w,"Payment request amount differs from the form. Check it before continuing.".into());return}
                }
                w.set_send_address(destination.into());
                let maximum=w.get_send_amount().trim().eq_ignore_ascii_case("max");
                let amount=if maximum{0}else{match parse_amount(&w.get_send_amount()){Ok(a)=>a,Err(e)=>{status(&w,e.into());return}}};
                f.review=None;f.preview=Some((w.get_send_address().trim().into(),w.get_send_amount().trim().into()));w.set_review_visible(false);w.set_busy(true);
                send(&sender,Command::Preview{address:w.get_send_address().trim().to_string(),amount,maximum},&w);
            },
            "confirm-send"=>{
                if !f.opened || f.review.as_ref()!=Some(&(w.get_send_address().trim().to_owned(),w.get_send_amount().trim().to_owned())) {
                    w.set_review_visible(false);status(&w,"Payment changed. Review it again.".into());send(&sender,Command::CancelReview,&w);return
                }
                f.review=None;f.preview=Some((w.get_send_address().trim().into(),w.get_send_amount().trim().into()));w.set_review_visible(false);w.set_busy(true);status(&w,"Sending payment…".into());send(&sender,Command::Confirm,&w);
            },
            "cancel-review"=>{f.review=None;f.preview=None;w.set_review_visible(false);send(&sender,Command::CancelReview,&w);},
            "retry-pending"=>{if f.opened{w.set_busy(true);send(&sender,Command::RetryPending,&w);}},
            "save-settings"=>{
                f.epoch.fetch_add(1,Ordering::Relaxed);
                if f.opened {status(&w,"Lock your wallet before changing the connection.".into());return}
                let mut s=cfg.borrow().clone();s.node=w.get_node_url().trim().into();
                s.proxy=if w.get_network_mode()==0 {None}else if w.get_proxy_address().trim().is_empty(){
                    status(&w,"Enter an I2P HTTP proxy before saving.".into());return
                }else{Some(w.get_proxy_address().trim().into())};
                s.language=w.get_language().trim().into();
                if s.proxy.is_some(){s.fiat_enabled=false;s.explorer_enabled=false;w.set_fiat_enabled(false);w.set_explorer_enabled(false);}
                match s.save(){Ok(())=>{let _=slint::select_bundled_translation(&crate::l10n::canonical_language(&s.language));*cfg.borrow_mut()=s;status(&w,"Settings saved.".into());},Err(e)=>status(&w,e.into())}
            },
            "reveal-seed"=>{if f.opened{match crate::wallet_store::load(){Ok(p)=>{w.set_seed_phrase(p.as_str().into());w.set_recovery_revealed(true);f.reveal_until=Some(std::time::Instant::now()+std::time::Duration::from_secs(60));},Err(e)=>status(&w,e.into())}}},
            "hide-seed"=>{w.set_seed_phrase("".into());w.set_recovery_revealed(false);},
            "request-wipe"=>{w.set_wipe_confirmation(true);},
            "cancel-wipe"=>{w.set_wipe_confirmation(false);},
            "confirm-wipe"=>{f.epoch.fetch_add(1,Ordering::Relaxed);f.allow_open=false;f.balance=0;f.last_rate=None;f.all_history.clear();f.opened=false;f.seed=None;f.review=None;clear_sensitive(&w);w.set_setup_flow("home".into());w.set_busy(true);send(&sender,Command::Wipe,&w);},
            _=>{}
        }
    });
    let weak = w.as_weak();
    let state = flow.clone();
    let cfg = settings.clone();
    let valid_config = config_valid.clone();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated,std::time::Duration::from_millis(150),move||{
        let Some(w)=weak.upgrade()else{return};
        {let mut f=state.borrow_mut();if f.opened&&cfg.borrow().fiat_enabled&&f.last_rate.is_none_or(|t|t.elapsed()>std::time::Duration::from_secs(300)){
            request_rate(&w,&f,&cfg.borrow());f.last_rate=Some(std::time::Instant::now());
        }}
        {let mut f=state.borrow_mut();if f.reveal_until.is_some_and(|t|std::time::Instant::now()>=t){w.set_seed_phrase("".into());w.set_recovery_revealed(false);f.reveal_until=None;}}
        for response in rx.try_iter(){
            let current=ACTIVE_REQUEST.with(|active|active.get()==response.id);
            let mut f=state.borrow_mut();
            let e=response.event;
            if matches!(&e,Event::Opened{..}|Event::Locked|Event::Wiped|Event::Review{..}|Event::Height{..}) && !current{continue}
            match e{
                Event::Opened{address}=>{if !f.allow_open{continue}f.opened=true;f.balance=0;f.last_rate=None;f.seed=None;clear_sensitive(&w);w.set_wallet_address(address.clone().into());let _=update_request(&w);w.set_setup_flow("active".into());w.set_current_page("Wallet".into());w.set_busy(false);status(&w,"Wallet opened. Synchronizing…".into());},
                Event::Snapshot{balance,unlocked,height,target,syncing,history}=>{
                    if !f.opened{continue}
                    let hidden=cfg.borrow().hide_amounts;f.balance=balance;
                    w.set_fiat_balance("".into());
                    if w.get_fiat_enabled() && w.get_fiat_rate()>0. && w.get_fiat_expires().parse::<u128>().ok().is_some_and(|expires|std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).is_ok_and(|now|now.as_millis()<expires)){
                        w.set_fiat_balance(if hidden{"••••••".into()}else{format!("≈ {} {:.2}",cfg.borrow().fiat_currency,balance as f64/1e12*w.get_fiat_rate() as f64).into()});
                    }
                    w.set_balance(if hidden{"••••••".into()}else{format_amount(balance).into()});
                    w.set_unlocked_balance(if hidden{"••••••".into()}else{format_amount(unlocked).into()});
                    w.set_sync_status(if syncing{crate::l10n::interpolate(&w.get_language(),"Syncing · {0} / {1}",&[height.to_string(),target.to_string()])}else if target>0 && height>=target{format!("Synced · block {height}")}else{format!("Sync paused · {height} / {target}")}.into());
                    f.all_history=history;update_history(&w,&f.all_history,&cfg.borrow());
                },
                Event::Review{address,amount,fee,maximum}=>{if maximum!=w.get_send_amount().trim().eq_ignore_ascii_case("max"){continue}
                if !f.opened || f.preview.as_ref()!=Some(&(address.clone(),w.get_send_amount().trim().into())) || address!=w.get_send_address().trim(){continue}w.set_busy(false);w.set_review_address(address.clone().into());w.set_review_amount(format_amount(amount).into());w.set_review_fee(format_amount(fee).into());w.set_review_total(amount.checked_add(fee).map(format_amount).unwrap_or_else(||"Unavailable".into()).into());f.review=Some((w.get_send_address().trim().into(),w.get_send_amount().trim().into()));w.set_review_visible(true);},
                Event::Sent{txid}=>{if !f.opened{continue}crate::services::send_sound(cfg.borrow().sounds_enabled,true);w.set_busy(false);w.set_sent_txid(txid.into());w.set_pending_visible(false);w.set_send_amount("".into());status(&w,"Payment submitted. Awaiting confirmation.".into());},
                Event::Pending{txid,amount,fee}=>{if f.opened{w.set_pending_amount(format_amount(amount).into());w.set_pending_fee(format_amount(fee).into());w.set_pending_visible(true);w.set_pending_txid(txid.into());w.set_busy(false);status(&w,"A signed payment may already be submitted. Retry reuses the same transaction. Resolve it before creating another payment.".into());}},
                Event::Subaddress{index,address}=>{if f.opened{f.receive_index=index;w.set_wallet_address(address.clone().into());let _=update_request(&w);w.set_receive_index(index.to_string().into());}},
                Event::Locked=>{clear_sensitive(&w);f.all_history.clear();f.opened=false;f.balance=0;f.last_rate=None;f.allow_open=false;w.set_busy(false);w.set_setup_flow("home".into());status(&w,"Wallet locked.".into());},
                Event::Wiped=>{if !valid_config.get(){let fresh=Settings::default();match fresh.save(){Ok(())=>{*cfg.borrow_mut()=fresh;valid_config.set(true);w.set_terms_accepted(false);w.set_device_auth_required(false);},Err(e)=>{status(&w,e.into());continue}}}f.opened=false;f.balance=0;f.last_rate=None;f.allow_open=false;f.receive_index=0;w.set_busy(false);w.set_wipe_confirmation(false);w.set_setup_flow("home".into());w.set_current_page("Wallet".into());status(&w,"Wallet data removed. Restore using your recovery phrase.".into());},
                Event::Height{height}=>{if w.get_setup_flow()=="backup"{w.set_busy(false);w.set_restore_height_ready(true);w.set_suggested_restore_height(height.to_string().into());status(&w,"Scan height ready. Confirm again to create your wallet.".into());}},
                Event::Completed=>{if current{w.set_busy(false);ACTIVE_REQUEST.with(|active|active.set(0));}},
                Event::Error(e)=>{if current{w.set_busy(false);}
                if w.get_setup_flow()=="backup"{w.set_restore_height_probe_started(false);}status(&w,e.into());},
            }
        }
    });
    let result = w.run();
    timer.stop();
    clear_sensitive(&w);
    flow.borrow_mut().seed = None;
    let shutdown = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let _ = tx.send(Request {
        id: shutdown,
        command: Command::Shutdown,
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
        match exit_rx.recv_timeout(remaining) {
            Ok(response)
                if response.id == shutdown && matches!(response.event, Event::Completed) =>
            {
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    result
}
