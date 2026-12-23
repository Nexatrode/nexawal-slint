mod app;
mod device_auth;
mod engine;
mod l10n;
#[cfg(feature = "layout-review")]
mod layout_review;
mod restore_height;
mod services;
mod settings;
mod wallet_core;
mod wallet_store;

fn main() -> Result<(), slint::PlatformError> {
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name(
                if cfg!(feature = "renderer-skia") {
                    "skia"
                } else {
                    "software"
                }
                .into(),
            )
            .select()?;
    }

    #[cfg(feature = "layout-review")]
    if let Some(dir) = std::env::var_os("NEXAWAL_LAYOUT_REVIEW") {
        return layout_review::run(std::path::PathBuf::from(dir));
    }
    app::run()
}
