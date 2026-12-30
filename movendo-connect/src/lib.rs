mod bluetooth;
use slint::ComponentHandle;

slint::include_modules!();

enum Screen {
    Scanning,
    Choose(Vec<String>),
    Connecting,
    Connected(String),
    Reconnecting,
    Retry(&'static str),
}

fn render(ui: &AppWindow, screen: Screen) {
    ui.set_connected(matches!(screen, Screen::Connected(_)));
    ui.set_can_scan(matches!(screen, Screen::Retry(_) | Screen::Choose(_)));
    ui.set_devices(Default::default());
    let title = match screen {
        Screen::Scanning => "Searching for devices…",
        Screen::Choose(names) => {
            let names: Vec<slint::SharedString> = names.into_iter().map(Into::into).collect();
            ui.set_devices(names.as_slice().into());
            "Choose a device"
        }
        Screen::Connecting => "Connecting…",
        Screen::Connected(name) => {
            ui.set_device_name(name.into());
            "Connected"
        }
        Screen::Reconnecting => "Reconnecting…",
        Screen::Retry(message) => message,
    };
    ui.set_status(title.into());
}

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let weak = ui.as_weak();
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    ui.on_select(move |index| {
        if let Some(ui) = weak.upgrade() {
            if ui.get_can_scan() && tx.try_send(index).is_ok() {
                render(
                    &ui,
                    if index < 0 {
                        Screen::Scanning
                    } else {
                        Screen::Connecting
                    },
                );
            }
        }
    });
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(bluetooth::run(weak, rx));
    });
    ui.run()
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use slint::{
        Model,
        platform::{Platform, WindowAdapter, software_renderer::MinimalSoftwareWindow},
    };
    use std::rc::Rc;
    struct Headless(Rc<MinimalSoftwareWindow>);
    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn picker_connection_and_recovery() {
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(390, 800));
        render(&ui, Screen::Choose(vec!["First".into(), "Second".into()]));
        assert_eq!(ui.get_devices().row_count(), 2);
        render(&ui, Screen::Connecting);
        assert!(!ui.get_connected());
        assert_eq!(ui.get_devices().row_count(), 0);
        render(&ui, Screen::Connected("Movendo Energia 1".into()));
        assert!(ui.get_connected());
        assert!(!ui.get_can_scan());
        let mut pixels = vec![slint::Rgb8Pixel::default(); 390 * 800];
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 390);
        }));
        if let Some(path) = std::env::var_os("MOVENDO_PREVIEW") {
            let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            std::fs::write(path, bytes).unwrap();
        }
        render(&ui, Screen::Reconnecting);
        assert!(!ui.get_connected());
        assert!(!ui.get_can_scan());
        render(&ui, Screen::Retry("Connection lost"));
        assert!(ui.get_can_scan());
    }
}
