use crate::{AppWindow, Screen, render};
use btleplug::{
    api::{
        Central, CentralEvent, CentralState, Manager as _, Peripheral as _, ScanFilter, WriteType,
    },
    platform::{Adapter, Manager, Peripheral, PeripheralId},
};
use futures::StreamExt;
use tokio::{
    sync::mpsc::Receiver,
    time::{Duration, sleep, timeout},
};
use uuid::{Uuid, uuid};

const SERVICE: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c01");
const HELLO: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c02");
const RECOVERY: Duration = Duration::from_secs(30);
const UNAVAILABLE: &str = "Turn on Bluetooth and allow access in Settings.";
const LOST: &str = "Connection lost";
type Result<T> = std::result::Result<T, &'static str>;

fn matches_device<T: PartialEq>(services: &[Uuid], id: &T, target: Option<&T>) -> bool {
    services.contains(&SERVICE) && target.is_none_or(|wanted| wanted == id)
}

// Only consider fresh advertisements. The OS may retain old peripherals after a scan.
async fn scan(adapter: &Adapter, target: Option<&PeripheralId>) -> Result<Vec<Peripheral>> {
    let state = adapter.adapter_state().await.map_err(|_| UNAVAILABLE)?;
    // Android reports Unknown even when enabled. CoreBluetooth also uses it
    // when the user has denied access.
    if state == CentralState::PoweredOff
        || (cfg!(target_os = "ios") && state != CentralState::PoweredOn)
    {
        return Err(UNAVAILABLE);
    }
    let mut events = adapter.events().await.map_err(|_| UNAVAILABLE)?;
    adapter
        .start_scan(ScanFilter {
            services: vec![SERVICE],
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
    let mut found = Vec::<Peripheral>::new();
    let _ = timeout(Duration::from_secs(4), async {
        while let Some(event) = events.next().await {
            if let CentralEvent::ServicesAdvertisement { id, services } = event {
                if !matches_device(&services, &id, target) || found.iter().any(|p| p.id() == id) {
                    continue;
                }
                if let Ok(device) = adapter.peripheral(&id).await {
                    found.push(device);
                    if target.is_some() {
                        break;
                    }
                }
            }
        }
    })
    .await;
    adapter.stop_scan().await.map_err(|_| UNAVAILABLE)?;
    Ok(found)
}

async fn name(device: &Peripheral) -> String {
    device
        .properties()
        .await
        .ok()
        .flatten()
        .and_then(|p| p.advertisement_name.or(p.local_name))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Movendo Energia 1".into())
}

async fn greet(device: &Peripheral) -> btleplug::Result<()> {
    device.connect().await?;
    device.discover_services().await?;
    let hello = device
        .characteristics()
        .into_iter()
        .find(|c| c.service_uuid == SERVICE && c.uuid == HELLO)
        .ok_or(btleplug::Error::DeviceNotFound)?;
    device
        .write(&hello, b"MOVENDO/1", WriteType::WithResponse)
        .await
}

async fn connect(device: &Peripheral) -> bool {
    if matches!(
        timeout(Duration::from_secs(10), greet(device)).await,
        Ok(Ok(()))
    ) {
        return true;
    }
    let _ = timeout(Duration::from_secs(1), device.disconnect()).await;
    false
}

async fn retry<T>(mut attempt: impl AsyncFnMut() -> Option<T>) -> Result<T> {
    timeout(RECOVERY, async {
        loop {
            if let Some(value) = attempt().await {
                return value;
            }
            sleep(Duration::from_secs(2)).await;
        }
    })
    .await
    .map_err(|_| LOST)
}

async fn recover(adapter: &Adapter, previous: &PeripheralId) -> Result<Peripheral> {
    retry(async || {
        let device = scan(adapter, Some(previous)).await.ok()?.pop()?;
        connect(&device).await.then_some(device)
    })
    .await
}

enum Selection {
    Empty,
    Auto,
    Pick,
}
fn selection(count: usize) -> Selection {
    match count {
        0 => Selection::Empty,
        1 => Selection::Auto,
        _ => Selection::Pick,
    }
}

async fn session(show: &impl Fn(Screen), input: &mut Receiver<i32>) -> Result<()> {
    show(Screen::Scanning);
    let manager = Manager::new().await.map_err(|_| UNAVAILABLE)?;
    let adapter = manager
        .adapters()
        .await
        .map_err(|_| UNAVAILABLE)?
        .into_iter()
        .next()
        .ok_or(UNAVAILABLE)?;
    let mut devices = scan(&adapter, None).await?;
    let mut device = match selection(devices.len()) {
        Selection::Empty => return Err("No Movendo devices found"),
        Selection::Auto => devices.remove(0),
        Selection::Pick => {
            let mut labels = vec![];
            for d in &devices {
                let id = d.id().to_string();
                labels.push(format!(
                    "{} · {}",
                    name(d).await,
                    &id[id.len().saturating_sub(5)..]
                ));
            }
            show(Screen::Choose(labels));
            let Some(i) = input.recv().await else {
                return Ok(());
            };
            if i < 0 || i as usize >= devices.len() {
                return Ok(());
            }
            devices.remove(i as usize)
        }
    };
    show(Screen::Connecting);
    if !connect(&device).await {
        return Err("Couldn’t connect to the device");
    }
    loop {
        show(Screen::Connected(name(&device).await));
        loop {
            tokio::select! {
                _ = input.recv() => {
                    let _ = device.disconnect().await;
                    return Ok(());
                }
                _ = sleep(Duration::from_secs(1)) => {
                    if !matches!(timeout(Duration::from_secs(2), device.is_connected()).await, Ok(Ok(true))) { break; }
                }
            }
        }
        show(Screen::Reconnecting);
        device = match recover(&adapter, &device.id()).await {
            Ok(next) => next,
            Err(_) => {
                let _ = timeout(Duration::from_secs(1), adapter.stop_scan()).await;
                let _ = timeout(Duration::from_secs(1), device.disconnect()).await;
                return Err(LOST);
            }
        };
    }
}

pub async fn run(ui: slint::Weak<AppWindow>, mut input: Receiver<i32>) {
    let show = |screen| {
        let _ = ui.upgrade_in_event_loop(move |ui| render(&ui, screen));
    };
    while !input.is_closed() {
        if let Err(message) = session(&show, &mut input).await {
            show(Screen::Retry(message));
            if input.recv().await.is_none() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_ignores_other_devices_and_services() {
        assert!(matches_device(&[SERVICE], &1, None));
        assert!(matches_device(&[SERVICE], &1, Some(&1)));
        assert!(!matches_device(&[SERVICE], &2, Some(&1)));
        assert!(!matches_device(&[HELLO], &1, Some(&1)));
    }

    #[tokio::test(start_paused = true)]
    async fn recovery_bounds_even_a_stalled_connection() {
        let start = tokio::time::Instant::now();
        assert_eq!(
            retry(async || std::future::pending::<Option<()>>().await).await,
            Err(LOST)
        );
        assert_eq!(start.elapsed(), Duration::from_secs(30));
    }

    #[tokio::test(start_paused = true)]
    async fn recovery_stops_after_success() {
        let mut attempts = 0;
        let result = retry(async || {
            attempts += 1;
            (attempts == 3).then_some("ready")
        })
        .await;
        assert_eq!(result, Ok("ready"));
        assert_eq!(attempts, 3);
    }

    #[test]
    fn only_a_single_match_connects_without_input() {
        assert!(matches!(selection(0), Selection::Empty));
        assert!(matches!(selection(1), Selection::Auto));
        assert!(matches!(selection(2), Selection::Pick));
    }
}
