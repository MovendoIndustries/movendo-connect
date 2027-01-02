mod bluetooth;
mod controller;
mod discovery;
mod location;
mod maps;
#[cfg(feature = "simulation")]
mod simulation;
mod storage;
use slint::ComponentHandle;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

slint::include_modules!();

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    let stop = Arc::new(AtomicU8::new(0));
    let stop_ui = stop.clone();
    let actions = tx.clone();
    ui.on_action(move |action| match action.as_str() {
        "pause" => {
            stop_ui.store(1, Ordering::Relaxed);
        }
        "cancel-transfer" => {
            stop_ui.store(2, Ordering::Relaxed);
            let _ = actions.try_send(action.to_string());
        }
        _ => {
            let _ = actions.try_send(action.to_string());
        }
    });
    ui.on_choose(move |id| {
        let _ = tx.try_send(format!("choose:{id}"));
    });
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(controller::run(weak, rx, stop));
    });
    ui.run()
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    if let Some(path) = app.internal_data_path() {
        storage::set_app_data(path);
    }
    slint::android::init(app).unwrap();
    run().unwrap();
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_movendo_connect_Launcher_initBluetooth<'a>(
    mut env: jni::EnvUnowned<'a>,
    _: jni::objects::JClass<'a>,
) {
    env.with_env(|env| btleplug::platform::init(env))
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}
