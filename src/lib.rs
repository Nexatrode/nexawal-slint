#[cfg(target_os = "android")]
mod app;
#[cfg(target_os = "android")]
mod device_auth;
#[cfg(target_os = "android")]
mod engine;
#[cfg(target_os = "android")]
mod l10n;
#[cfg(target_os = "android")]
mod restore_height;
#[cfg(target_os = "android")]
mod services;
#[cfg(target_os = "android")]
mod settings;
#[cfg(target_os = "android")]
mod wallet_core;
#[cfg(target_os = "android")]
mod wallet_store;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(android_app: slint::android::AndroidApp) {
    // The backend and copy handler each retain an AndroidApp handle.
    slint::android::init(android_app.clone()).expect("initialize Slint Android backend");
    app::run_android(android_app).expect("run NexaWal Slint preview");
}
