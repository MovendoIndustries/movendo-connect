//! Explicit opt-in desktop test transport. It does not emulate Bluetooth security.
use crate::{
    MapRow,
    maps::{self, Catalog, Identity, Link, Progress, Result, Status},
    storage::{Device, Pending},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
    time::Instant,
};
use tokio::time::{Duration, sleep};

pub fn catalog() -> Result<Catalog> {
    Catalog::parse(
        include_bytes!("../tests/fixtures/utrecht/catalog.json"),
        "https://maps.example.test/catalog.json",
    )
}

pub fn nearby_rows() -> Vec<MapRow> {
    [
        "Energia · Utrecht",
        "Energia · Reject pairing",
        "Energia · Veluwe",
    ]
    .iter()
    .enumerate()
    .map(|(i, name)| MapRow {
        id: i.to_string().into(),
        label: (*name).into(),
        detail: "Simulated device · no Bluetooth radio".into(),
        ..Default::default()
    })
    .collect()
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    transfer: Option<Identity>,
    bytes: Vec<u8>,
    installed: Vec<Identity>,
    committed: bool,
    #[serde(skip)]
    buffer: Vec<u8>,
    #[serde(skip)]
    list: Option<usize>,
}

pub struct SimLink {
    pub device: Device,
    path: PathBuf,
    state: RefCell<State>,
}

impl SimLink {
    pub fn new(root: &Path, second: bool) -> Result<Self> {
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let path = root.join(if second {
            "simulated-energia-b.json"
        } else {
            "simulated-energia.json"
        });
        let state = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self {
            device: Device {
                peer_id: if second {
                    "simulation-veluwe"
                } else {
                    "simulation-utrecht"
                }
                .into(),
                device_id: if second {
                    "bac8e90f-2a04-40fe-82c4-2b8934f21226"
                } else {
                    "4c70d8ac-83e6-4e08-b345-c14cbe394f06"
                }
                .into(),
                name: if second {
                    "Energia · Veluwe"
                } else {
                    "Energia · Utrecht"
                }
                .into(),
            },
            path,
            state: RefCell::new(state),
        })
    }

    fn save(&self, state: &State) -> Result<()> {
        std::fs::write(
            &self.path,
            serde_json::to_vec(state).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    }
}

impl Link for SimLink {
    async fn control(&self, b: &[u8]) -> Result<()> {
        let mut state = self.state.borrow_mut();
        if b.len() > 20 {
            return Err("Invalid control frame".into());
        }
        state.buffer.extend_from_slice(b);
        if state.buffer.len() > 4096 {
            return Err("Oversized control".into());
        }
        if !state.buffer.ends_with(b"\n") {
            return Ok(());
        }
        let v: serde_json::Value =
            serde_json::from_slice(&state.buffer).map_err(|e| e.to_string())?;
        state.buffer.clear();
        state.list = None;
        match v["op"].as_str() {
            Some("status") => (),
            Some("list") => {
                state.list = Some(v["index"].as_u64().ok_or("Invalid index")? as usize);
            }
            Some("begin") => {
                let identity: Identity = serde_json::from_value(v).map_err(|e| e.to_string())?;
                if state.transfer.as_ref().is_some_and(|i| i != &identity) {
                    return Err("Energia: busy".into());
                }
                if identity.size > 64 * 1024 * 1024 {
                    return Err("Energia: no_space".into());
                }
                if state.transfer.is_none() {
                    state.bytes.clear();
                }
                state.transfer = Some(identity);
                state.committed = false;
            }
            Some("commit") => {
                let identity = state.transfer.clone().ok_or("No staged transfer")?;
                if state.bytes.len() as u64 != identity.size {
                    return Err("Energia: incomplete".into());
                }
                if format!("{:x}", Sha256::digest(&state.bytes)) != identity.sha256 {
                    return Err("Energia: checksum".into());
                }
                state
                    .installed
                    .retain(|i| i.region_id != identity.region_id);
                state.installed.push(identity);
                state.transfer = None;
                state.bytes.clear();
                state.committed = true;
            }
            Some("cancel") => {
                state.transfer = None;
                state.bytes.clear();
                state.committed = false;
            }
            _ => return Err("Unknown command".into()),
        }
        self.save(&state)
    }

    async fn data(&self, b: &[u8]) -> Result<()> {
        sleep(Duration::from_millis(12)).await;
        let mut state = self.state.borrow_mut();
        if b.len() < 5 || b.len() > 20 || state.transfer.is_none() {
            return Err("Invalid data frame".into());
        }
        let offset = u32::from_le_bytes(b[..4].try_into().unwrap()) as usize;
        if offset != state.bytes.len() {
            return Err("Energia: offset".into());
        }
        state.bytes.extend_from_slice(&b[4..]);
        self.save(&state)
    }

    async fn status(&self) -> Result<Status> {
        let state = self.state.borrow();
        let mut value = json!({ "schema":1, "device_id":self.device.device_id, "free_bytes":64*1024*1024, "state":if state.committed { "installed" } else if state.transfer.is_some() { "receiving" } else { "idle" }, "offset":state.bytes.len(), "error":null });
        if let Some(index) = state.list {
            if index >= state.installed.len() {
                value["gap_e2"] = json!([513, 5209]);
            }
            value["installed"] = state
                .installed
                .get(index)
                .map(|i| serde_json::to_value(i).unwrap())
                .unwrap_or(serde_json::Value::Null);
        } else if let Some(identity) = &state.transfer {
            value["transfer"] = serde_json::to_value(identity).unwrap();
        }
        Status::parse(&serde_json::to_vec(&value).unwrap())
    }
}

pub async fn download(
    root: &Path,
    pending: &Pending,
    stop: &AtomicU8,
    show: &impl Fn(Progress),
) -> Result<PathBuf> {
    let source: &[u8] = match pending.region.id.as_str() {
        "nl-utrecht-west" => {
            include_bytes!("../tests/fixtures/utrecht/nl-utrecht-west-fixture-1.mvmap")
        }
        "nl-utrecht-east" => {
            include_bytes!("../tests/fixtures/utrecht/nl-utrecht-east-fixture-1.mvmap")
        }
        _ => return Err("Unknown simulated region".into()),
    };
    let target = maps::cache_path(root, &pending.package);
    let started = Instant::now();
    for step in 0..=10 {
        if stop.load(Ordering::Relaxed) != 0 {
            return Err("Simulated download paused. Resume to continue.".into());
        }
        sleep(Duration::from_millis(90)).await;
        show(Progress {
            phase: "Downloading to phone (simulation)",
            done: pending.package.size * step / 10,
            total: pending.package.size,
            started,
            baseline: 0,
        });
    }
    std::fs::write(&target, source).map_err(|e| e.to_string())?;
    maps::verify(&target, &pending.package)?;
    Ok(target)
}
