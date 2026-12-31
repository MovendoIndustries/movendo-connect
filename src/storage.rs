use crate::maps::{Package, Region};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub peer_id: String,
    pub device_id: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub device: Device,
    pub region: Region,
    pub package: Package,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Settings {
    pub device: Option<Device>,
    pub pending: Option<Pending>,
    #[serde(default)]
    pub queued: Vec<Pending>,
    pub catalog_url: String,
}

impl Settings {
    pub fn load(root: &Path) -> Result<Self, String> {
        match std::fs::read(root.join("settings.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("Cannot read saved settings: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Cannot read saved settings: {e}")),
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let path = root.join("settings.json.new");
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        use std::io::Write;
        let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
        std::fs::rename(path, root.join("settings.json")).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        std::fs::File::open(root)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

static APP_DATA: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_app_data(path: PathBuf) {
    let _ = APP_DATA.set(path);
}

pub fn app_data() -> Result<PathBuf, String> {
    if let Some(path) = APP_DATA.get() {
        return Ok(path.clone());
    }
    dirs::data_local_dir()
        .map(|p| p.join("movendo-connect"))
        .ok_or_else(|| "Application storage is unavailable".into())
}
