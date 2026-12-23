//! Explicit opt-in UI fixtures. This path never starts the wallet worker or reads credentials.
use crate::app::{MainWindow, TransferRow};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{cell::Cell, path::PathBuf, rc::Rc};

pub fn run(directory: PathBuf) -> Result<(), slint::PlatformError> {
    std::fs::create_dir_all(&directory).map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    let w = MainWindow::new()?;
    w.set_terms_text(include_str!("../legal/terms.md").into());
    w.set_node_url("https://rpc.nexawal.com".into());
    w.set_status_message("Layout review · fictional data · no wallet or network access".into());
    if std::env::var_os("NEXAWAL_LAYOUT_INTERACTIVE").is_some() {
        w.set_terms_accepted(true);
        w.set_setup_flow("active".into());
        w.set_balance("0.000000000001".into());
        w.set_unlocked_balance("0.000000000001".into());
        let weak = w.as_weak();
        w.on_navigate(move |page| {
            if let Some(w) = weak.upgrade() {
                w.set_current_page(page);
            }
        });
        let weak = w.as_weak();
        w.on_action(move |action| {
            if let Some(w) = weak.upgrade() {
                w.set_status_message(
                    format!("Preview action · {action} · no wallet access").into(),
                );
            }
        });
        return w.run();
    }
    let steps = Rc::new(Cell::new(0usize));
    let weak = w.as_weak();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(650),
        move || {
            let Some(w) = weak.upgrade() else { return };
            let step = steps.get();
            if step % 2 == 1 {
                let snapshot = w.window().take_snapshot().expect("renderer snapshot");
                image::save_buffer(
                    directory.join(format!("layout-{:02}.png", step / 2)),
                    snapshot.as_bytes(),
                    snapshot.width(),
                    snapshot.height(),
                    image::ColorType::Rgba8,
                )
                .expect("save snapshot");
            } else {
                let scene = step / 2;
                if scene >= 16 {
                    slint::quit_event_loop().unwrap();
                    return;
                }
                let compact = scene % 2 == 1;
                w.window().set_size(slint::LogicalSize::new(
                    if compact { 420. } else { 1100. },
                    if compact { 680. } else { 820. },
                ));
                w.set_terms_accepted(scene >= 2);
                w.set_setup_flow(
                    if scene == 12 || scene == 13 {
                        "import"
                    } else if scene >= 4 {
                        "active"
                    } else {
                        "home"
                    }
                    .into(),
                );
                w.set_current_page(
                    match scene {
                        0..=3 => "Wallet",
                        4..=5 => "Wallet",
                        6..=7 => "Receive",
                        8..=9 => "Send",
                        10..=11 => "Settings",
                        _ => "Wallet",
                    }
                    .into(),
                );
                w.set_balance("12.3456789".into());
                w.set_unlocked_balance("10.123456789012".into());
                w.set_sync_status("Synced · block 3812345".into());
                w.set_wallet_address(
                    "44AFFq5kSiGBoZ...FictionalLayoutFixtureOnly...44AFFq5kSiGBoZ".into(),
                );
                w.set_history(ModelRc::new(VecModel::from(vec![TransferRow {
                    txid: "fictional-transaction-layout-example".into(),
                    amount: "+0.000000000001".into(),
                    status: "Received".into(),
                }])));
                w.set_review_visible(scene == 8 || scene == 9);
                if scene >= 14 {
                    w.set_selected_tx_id("fictional-transaction-layout-example".into());
                    w.set_selected_tx_amount("+0.000000000001".into());
                    w.set_selected_tx_status("Received".into());
                    w.set_selected_tx_height("3812340".into());
                }
                w.set_review_address(w.get_wallet_address());
                w.set_review_amount("0.000000000001".into());
                w.set_review_fee("0.00004".into());
                w.set_review_total("0.000040000001".into());
            }
            steps.set(step + 1);
        },
    );
    w.run()
}
