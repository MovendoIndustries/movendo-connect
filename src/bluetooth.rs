use crate::{
    maps::{Link, Result, Status},
    storage::Device,
};
use btleplug::{
    api::{
        Central, CentralEvent, CentralState, Characteristic, Manager as _, Peripheral as _,
        ScanFilter, WriteType,
    },
    platform::{Adapter, Manager, Peripheral},
};
use futures::StreamExt;
use tokio::time::{Duration, timeout};
use uuid::{Uuid, uuid};

const SERVICE: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c01");
const HELLO: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c02");
const WINDOW_DATA: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c06");
const CONTROL: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c03");
const DATA: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c04");
const STATUS: Uuid = uuid!("84a4c380-0a88-47ad-85a5-da02ce0b1c05");
const UNAVAILABLE: &str = "Turn on Bluetooth and allow access in Settings.";

pub struct Nearby {
    pub peripheral: Peripheral,
    pub name: String,
    pub peer_id: String,
}

pub struct Connection {
    peripheral: Peripheral,
    control: Characteristic,
    data: Characteristic,
    window_data: Option<Characteristic>,
    status: Characteristic,
    pub device: Device,
}

fn matches_device(services: &[Uuid], id: &str, target: Option<&str>) -> bool {
    services.contains(&SERVICE) && target.is_none_or(|wanted| wanted == id)
}

pub async fn adapter() -> Result<Adapter> {
    Manager::new()
        .await
        .map_err(|_| UNAVAILABLE)?
        .adapters()
        .await
        .map_err(|_| UNAVAILABLE)?
        .into_iter()
        .next()
        .ok_or_else(|| UNAVAILABLE.into())
}

// The OS retains stale peripherals. Only fresh advertisements are candidates.
pub async fn scan(adapter: &Adapter, target: Option<&str>) -> Result<Vec<Nearby>> {
    let state = adapter.adapter_state().await.map_err(|_| UNAVAILABLE)?;
    if state == CentralState::PoweredOff
        || (cfg!(target_os = "ios") && state != CentralState::PoweredOn)
    {
        return Err(UNAVAILABLE.into());
    }
    let mut events = adapter.events().await.map_err(|_| UNAVAILABLE)?;
    adapter
        .start_scan(ScanFilter {
            services: vec![SERVICE],
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
    let mut found = Vec::<Nearby>::new();
    let _ = timeout(Duration::from_secs(4), async {
        while let Some(event) = events.next().await {
            if let CentralEvent::ServicesAdvertisement { id, services } = event {
                let peer_id = id.to_string();
                if !matches_device(&services, &peer_id, target)
                    || found.iter().any(|p| p.peer_id == peer_id)
                {
                    continue;
                }
                if let Ok(peripheral) = adapter.peripheral(&id).await {
                    let name = peripheral
                        .properties()
                        .await
                        .ok()
                        .flatten()
                        .and_then(|p| p.advertisement_name.or(p.local_name))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Movendo Energia".into());
                    found.push(Nearby {
                        peripheral,
                        name,
                        peer_id,
                    });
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

impl Connection {
    pub async fn pair(nearby: &Nearby, expected: Option<&Device>) -> Result<Self> {
        let attempt = async {
            nearby
                .peripheral
                .connect()
                .await
                .map_err(|e| format!("Connection failed: {e}"))?;
            nearby
                .peripheral
                .discover_services()
                .await
                .map_err(|e| e.to_string())?;
            let find = |id| {
                nearby
                    .peripheral
                    .characteristics()
                    .into_iter()
                    .find(|c| c.service_uuid == SERVICE && c.uuid == id)
                    .ok_or_else(|| {
                        "Update Energia firmware to use confirmed pairing and offline maps"
                            .to_string()
                    })
            };
            nearby
                .peripheral
                .write(&find(HELLO)?, b"MOVENDO/1", WriteType::WithResponse)
                .await
                .map_err(|e| e.to_string())?;
            let mut connection = Self {
                peripheral: nearby.peripheral.clone(),
                control: find(CONTROL)?,
                data: find(DATA)?,
                window_data: find(WINDOW_DATA).ok().filter(|c| {
                    c.properties
                        .contains(btleplug::api::CharPropFlags::WRITE_WITHOUT_RESPONSE)
                }),
                status: find(STATUS)?,
                device: Device {
                    peer_id: nearby.peer_id.clone(),
                    name: nearby.name.clone(),
                    device_id: String::new(),
                },
            };
            // Authenticated read invokes OS bonding/numeric comparison. The greeting
            // never authorizes maps. The receiver enforces encryption and pairing.
            let status = connection.status().await?;
            if let Some(expected) = expected {
                if expected.peer_id != nearby.peer_id {
                    return Err("Unexpected Bluetooth peer".into());
                }
                status.check_device(&expected.device_id)?;
            }
            connection.device.device_id = status.device_id;
            Ok(connection)
        };
        let result = timeout(Duration::from_secs(90), attempt)
            .await
            .map_err(|_| {
                "Pairing timed out. Confirm the same number on your phone and Energia.".to_string()
            })
            .and_then(|v| v);
        if result.is_err() {
            let _ = timeout(Duration::from_secs(2), nearby.peripheral.disconnect()).await;
        }
        result
    }

    #[cfg(target_os = "android")]
    pub async fn transfer_priority(&self, active: bool) {
        use btleplug::api::ConnectionParameterPreset::{Balanced, ThroughputOptimized};
        let preset = if active {
            ThroughputOptimized
        } else {
            Balanced
        };
        // Android may decline the hint. The connection is still usable.
        let _ = self.peripheral.request_connection_parameters(preset).await;
    }

    pub async fn disconnect(&self) {
        let _ = timeout(Duration::from_secs(2), self.peripheral.disconnect()).await;
    }

    pub async fn is_connected(&self) -> bool {
        matches!(
            timeout(Duration::from_secs(2), self.peripheral.is_connected()).await,
            Ok(Ok(true))
        )
    }
}

impl Link for Connection {
    #[cfg(target_os = "android")]
    async fn tune_connection(&self) {
        // Check the actual link after Android has had time to apply our first
        // request. Only retry once, and only on a slow or sleeping link.
        if let Ok(Some(params)) = self.peripheral.connection_parameters().await
            && (params.interval_us > 20_000 || params.latency > 0)
        {
            self.transfer_priority(true).await;
        }
    }

    fn mtu(&self) -> u16 {
        self.peripheral.mtu()
    }

    async fn control(&self, bytes: &[u8]) -> Result<()> {
        timeout(
            Duration::from_secs(15),
            self.peripheral
                .write(&self.control, bytes, WriteType::WithResponse),
        )
        .await
        .map_err(|_| "Bluetooth write timed out; resume to recover")?
        .map_err(|e| format!("Bluetooth write failed: {e}"))
    }

    fn supports_window(&self) -> bool {
        self.window_data.is_some()
    }

    async fn window_data(&self, bytes: &[u8]) -> Result<()> {
        let c = self
            .window_data
            .as_ref()
            .ok_or("Missing window data characteristic")?;
        // Respect local stack backpressure. This completion is not a peer ACK.
        timeout(
            Duration::from_secs(15),
            self.peripheral.write(c, bytes, WriteType::WithoutResponse),
        )
        .await
        .map_err(|_| "Window write timed out; resume to recover")?
        .map_err(|e| format!("Bluetooth window write failed: {e}"))
    }

    async fn data(&self, bytes: &[u8]) -> Result<()> {
        timeout(
            Duration::from_secs(15),
            self.peripheral
                .write(&self.data, bytes, WriteType::WithResponse),
        )
        .await
        .map_err(|_| "Bluetooth write timed out; resume to recover")?
        .map_err(|e| format!("Bluetooth write failed: {e}"))
    }

    async fn status(&self) -> Result<Status> {
        let bytes = timeout(Duration::from_secs(90), self.peripheral.read(&self.status))
            .await
            .map_err(|_| "Secure device read timed out")?
            .map_err(|e| {
                format!("Confirm pairing on Energia and your phone. Secure access failed: {e}")
            })?;
        Status::parse(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_default_ignores_other_devices_and_services() {
        assert!(matches_device(&[SERVICE], "a", None));
        assert!(matches_device(&[SERVICE], "a", Some("a")));
        assert!(!matches_device(&[SERVICE], "b", Some("a")));
        assert!(!matches_device(&[HELLO], "a", Some("a")));
    }
}
