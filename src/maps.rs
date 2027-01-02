use futures::StreamExt;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

#[path = "map_wifi.rs"]
mod wifi;

pub const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub version: String,
    pub size: u64,
    pub sha256: String,
    pub url: String,
    pub database_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub bounds: [f64; 4],
    pub package: Option<Package>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    pub attribution: String,
    pub license: String,
    pub source_url: String,
    pub regions: Vec<Region>,
}

pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn https_url(url: &str) -> Result<Url> {
    let url = Url::parse(url).map_err(|_| "Enter a valid HTTPS catalog URL")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("Map downloads require HTTPS without credentials or fragments".into());
    }
    Ok(url)
}

pub fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())
}

impl Catalog {
    fn cache_path(root: &Path, url: &str) -> std::path::PathBuf {
        root.join(format!("catalog-{:x}.json", Sha256::digest(url.as_bytes())))
    }

    pub fn cache(&self, root: &Path, url: &str) -> Result<()> {
        let path = Self::cache_path(root, url);
        let tmp = path.with_extension("tmp");
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes)
            .and_then(|_| std::fs::rename(tmp, path))
            .map_err(|e| e.to_string())
    }

    pub fn cached(root: &Path, url: &str) -> Option<Self> {
        let path = Self::cache_path(root, url);
        if path.metadata().ok()?.len() > 8 * 1024 * 1024 {
            return None;
        }
        Self::parse(&std::fs::read(path).ok()?, url).ok()
    }

    pub fn updates(&self, installed: &[Identity]) -> crate::discovery::Matches {
        self.regions
            .iter()
            .filter_map(|r| {
                let p = r.package.as_ref()?;
                let old = installed.iter().find(|i| i.region_id == r.id)?;
                (*old != Identity::new(&r.id, p))
                    .then(|| (r.id.clone(), format!("from {}", old.version)))
            })
            .collect()
    }

    pub fn parse(bytes: &[u8], base: &str) -> Result<Self> {
        let base = https_url(base)?;
        let mut value: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("Invalid map catalog: {e}"))?;
        if value.schema != 1
            || value.regions.len() > 10000
            || value.attribution != "© OpenStreetMap contributors"
            || value.license != "ODbL-1.0"
            || https_url(&value.source_url).is_err()
        {
            return Err("Unsupported catalog or missing OSM license/source".into());
        }
        let mut ids = HashSet::new();
        for region in &mut value.regions {
            let [w, s, e, n] = region.bounds;
            if !valid_id(&region.id)
                || !ids.insert(region.id.clone())
                || region.name.is_empty()
                || !region.bounds.iter().all(|x| x.is_finite())
                || w < -180.
                || e > 180.
                || s < -90.
                || n > 90.
                || w >= e
                || s >= n
            {
                return Err("Invalid or duplicate region".into());
            }
            if let Some(p) = &mut region.package {
                if !valid_id(&p.version)
                    || !valid_hash(&p.sha256)
                    || p.size < 12
                    || p.size > MAX_PACKAGE
                {
                    return Err("Invalid map package metadata".into());
                }
                let resolved = base.join(&p.url).map_err(|_| "Invalid map URL")?;
                p.url = https_url(resolved.as_str())?.to_string();
                if let Some(source) = &mut p.database_url {
                    *source = https_url(
                        base.join(source)
                            .map_err(|_| "Invalid database URL")?
                            .as_str(),
                    )?
                    .to_string();
                }
            }
        }
        for region in &value.regions {
            let mut parent = region.parent_id.as_ref();
            let mut seen = HashSet::from([region.id.as_str()]);
            while let Some(id) = parent {
                if !seen.insert(id.as_str()) {
                    return Err("Region hierarchy contains a cycle".into());
                }
                let found = value
                    .regions
                    .iter()
                    .find(|r| &r.id == id)
                    .ok_or("Region has a missing parent")?;
                parent = found.parent_id.as_ref();
            }
        }
        Ok(value)
    }

    pub async fn fetch(client: &Client, url: &str) -> Result<Self> {
        let url = https_url(url)?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Catalog download failed: {e}"))?
            .error_for_status()
            .map_err(|e| e.to_string())?;
        let base = response.url().to_string();
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| e.to_string())?;
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                return Err("Catalog is too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Self::parse(&bytes, &base)
    }
}

pub struct Progress {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    pub started: Instant,
    pub baseline: u64,
}

impl Progress {
    pub fn label(&self) -> String {
        let rate =
            (self.done - self.baseline) as f64 / self.started.elapsed().as_secs_f64().max(0.001);
        if self.done == self.baseline {
            return format!("{} / {} · estimating…", size(self.done), size(self.total));
        }
        format!(
            "{} / {} · {}/s · ~{}s left",
            size(self.done),
            size(self.total),
            size(rate as u64),
            ((self.total - self.done) as f64 / rate).ceil() as u64
        )
    }
}

pub fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn check_stop(stop: &AtomicU8) -> Result<()> {
    if stop.load(Ordering::Relaxed) != 0 {
        Err("Paused. Resume to continue with this device and map version.".into())
    } else {
        Ok(())
    }
}

async fn until_stopped<T>(
    future: impl std::future::Future<Output = T>,
    stop: &AtomicU8,
) -> Result<T> {
    tokio::pin!(future);
    loop {
        tokio::select! {
            result = &mut future => return Ok(result),
            _ = tokio::time::sleep(Duration::from_millis(100)) => check_stop(stop)?,
        }
    }
}

pub fn cache_path(root: &Path, p: &Package) -> PathBuf {
    root.join(format!("{}.mvmap", p.sha256))
}

pub fn verify(path: &Path, p: &Package) -> Result<()> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() != p.size {
        return Err("Downloaded map size does not match catalog".into());
    }
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = f.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    if format!("{:x}", hash.finalize()) != p.sha256 {
        return Err("Downloaded map checksum does not match catalog".into());
    }
    f.rewind().map_err(|e| e.to_string())?;
    let mut magic = [0; 8];
    f.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != b"MVMAP001" {
        return Err("Unsupported map package".into());
    }
    Ok(())
}

pub async fn download(
    client: &Client,
    root: &Path,
    p: &Package,
    stop: &AtomicU8,
    show: &impl Fn(Progress),
) -> Result<PathBuf> {
    let url = https_url(&p.url)?;
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let path = cache_path(root, p);
    if verify(&path, p).is_ok() {
        show(Progress {
            phase: "Downloaded to phone",
            done: p.size,
            total: p.size,
            started: Instant::now(),
            baseline: p.size,
        });
        return Ok(path);
    }
    let partial = path.with_extension("part");
    let mut offset = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
    if offset >= p.size {
        std::fs::remove_file(&partial).map_err(|e| e.to_string())?;
        offset = 0;
    }
    check_stop(stop)?;
    let mut request = client.get(url).header("Accept-Encoding", "identity");
    if offset > 0 {
        request = request.header("Range", format!("bytes={offset}-"));
    }
    let response = until_stopped(request.send(), stop)
        .await?
        .map_err(|e| format!("Download interrupted: {e}. Resume to retry."))?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        let expected = format!("bytes {offset}-{}/{}", p.size - 1, p.size);
        if response
            .headers()
            .get("Content-Range")
            .and_then(|v| v.to_str().ok())
            != Some(expected.as_str())
        {
            return Err("Server returned an unexpected download range".into());
        }
    } else if response.status() == reqwest::StatusCode::OK {
        offset = 0;
    } else {
        return Err("Unsupported download response".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(offset == 0)
        .open(&partial)
        .map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    let baseline = offset;
    let started = Instant::now();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = until_stopped(stream.next(), stop).await? {
        check_stop(stop)?;
        let chunk = chunk.map_err(|e| format!("Download interrupted: {e}. Resume to retry."))?;
        if offset + chunk.len() as u64 > p.size {
            return Err("Download exceeds catalog size".into());
        }
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        offset += chunk.len() as u64;
        show(Progress {
            phase: "Downloading to phone",
            done: offset,
            total: p.size,
            started,
            baseline,
        });
    }
    file.sync_all().map_err(|e| e.to_string())?;
    if let Err(e) = verify(&partial, p) {
        // A corrupt body must not poison every subsequent resume attempt.
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    std::fs::rename(partial, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub region_id: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
}

impl Identity {
    pub fn new(region: &str, p: &Package) -> Self {
        Self {
            region_id: region.into(),
            version: p.version.clone(),
            size: p.size,
            sha256: p.sha256.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Status {
    pub gap_e2: Option<[i32; 2]>,
    pub schema: u32,
    pub device_id: String,
    pub free_bytes: u64,
    pub state: String,
    pub offset: u64,
    pub error: Option<String>,
    #[serde(default)]
    pub data_ack: bool,
    #[serde(default)]
    pub window: u16,
    #[serde(default)]
    wifi: bool,
    #[serde(default)]
    wifi_only: bool,
    endpoint: Option<wifi::Endpoint>,
    pub transfer: Option<Identity>,
    pub installed: Option<Identity>,
}

impl Status {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > 512 {
            return Err("Device status exceeds protocol limit".into());
        }
        let value: Self = serde_json::from_slice(bytes).map_err(|_| "Invalid device status")?;
        if value.schema != 1
            || uuid::Uuid::parse_str(&value.device_id).is_err()
            || !["idle", "receiving", "installed", "error"].contains(&value.state.as_str())
        {
            return Err("Unsupported device status".into());
        }
        Ok(value)
    }

    pub fn check_device(&self, expected: &str) -> Result<()> {
        if self.device_id != expected {
            Err("Device identity changed. Pair the intended Energia again in Settings.".into())
        } else {
            Ok(())
        }
    }
}

// ATT header is three bytes. A characteristic value cannot exceed 512 bytes.
fn frame_size(mtu: u16) -> usize {
    usize::from(mtu.clamp(23, 515) - 3)
}

struct Window {
    size: u16,
    ceiling: u16,
    gaps: u8,
}

impl Window {
    fn new(limit: u16) -> Self {
        Self {
            size: limit.min(16),
            ceiling: limit.min(64),
            gaps: 0,
        }
    }
    fn gap(&mut self) {
        self.gaps += 1;
        // v1.4 latches an offset error until a write with response.
        self.size = if self.ceiling <= 16 || self.gaps >= 3 || self.size <= 2 {
            0
        } else {
            self.size / 2
        };
    }
    fn success(&mut self, elapsed: Duration) {
        if self.size <= 1 {
            return;
        }
        if elapsed > Duration::from_millis(1400) {
            self.size = (self.size * 3 / 4).max(2);
        } else if elapsed < Duration::from_millis(900) {
            self.size = (self.size + 8).min(self.ceiling);
        }
    }
}

pub trait Link {
    fn wifi_only(&self) -> bool {
        option_env!("MOVENDO_WIFI_ONLY") == Some("1")
    }

    async fn tune_connection(&self) {}
    fn supports_window(&self) -> bool {
        false
    }
    async fn window_data(&self, _bytes: &[u8]) -> Result<()> {
        Err("Windowed writes unavailable".into())
    }

    fn mtu(&self) -> u16 {
        23
    }

    async fn control(&self, bytes: &[u8]) -> Result<()>;
    async fn data(&self, bytes: &[u8]) -> Result<()>;
    async fn status(&self) -> Result<Status>;
}

pub async fn command(link: &impl Link, value: serde_json::Value) -> Result<Status> {
    let mut bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    if bytes.len() > 4096 {
        return Err("Control command exceeds protocol limit".into());
    }
    for part in bytes.chunks(frame_size(link.mtu())) {
        link.control(part).await?;
    }
    let status = link.status().await?;
    if let Some(error) = &status.error {
        return Err(format!("Energia: {error}"));
    }
    Ok(status)
}

pub async fn inventory(
    link: &impl Link,
    expected: &str,
) -> Result<(u64, Vec<Identity>, Option<[i32; 2]>)> {
    let status = command(link, json!({"op":"status"})).await?;
    status.check_device(expected)?;
    let mut installed = Vec::new();
    for index in 0..10000 {
        let s = command(link, json!({"op":"list", "index":index})).await?;
        s.check_device(expected)?;
        match s.installed {
            Some(map) => installed.push(map),
            None => return Ok((status.free_bytes, installed, s.gap_e2)),
        }
    }
    Err("Too many installed maps".into())
}

pub async fn transfer(
    link: &impl Link,
    expected: &str,
    region: &str,
    p: &Package,
    path: &Path,
    stop: &AtomicU8,
    show: &impl Fn(Progress),
) -> Result<String> {
    // Verify again before a write, including when resuming a cached download.
    verify(path, p)?;
    let identity = Identity::new(region, p);
    let before = command(link, json!({"op":"status"})).await?;
    before.check_device(expected)?;
    check_stop(stop)?;
    // Commit may have succeeded just before the phone lost its acknowledgment.
    if inventory(link, expected).await?.1.contains(&identity) {
        eprintln!("[maps] {region} already installed, skipped");
        return Ok("Already installed. No data transferred.".into());
    }
    let begin = json!({"op":"begin", "region_id":region, "version":p.version, "size":p.size, "sha256":p.sha256});
    let mut status = command(link, begin.clone()).await?;
    status.check_device(expected)?;
    if status.transfer.as_ref() != Some(&identity) || status.offset > p.size {
        return Err("Device resume identity or offset does not match this map".into());
    }
    let strict = status.wifi_only || link.wifi_only();
    let initial = status.offset;
    let transfer_started = Instant::now();
    eprintln!(
        "[maps] {region}: {initial}/{} B, Wi-Fi offered={}, Wi-Fi only={strict}",
        p.size, status.wifi
    );
    if strict && !status.wifi && initial < p.size {
        return Err("Wi-Fi only: Energia did not offer Wi-Fi. Check firmware settings.".into());
    }
    let attempted_wifi = status.wifi && initial < p.size;
    if attempted_wifi {
        // The protected begin after a LAN attempt revokes the ticket and
        // provides the only offset from which Bluetooth can safely continue.
        let prior = status.offset;
        show(Progress {
            phase: "Connecting over Wi-Fi…",
            done: prior,
            total: p.size,
            started: transfer_started,
            baseline: prior,
        });
        if let Err(e) = wifi::upload(link, expected, path, prior, p.size, stop, show).await {
            check_stop(stop)?;
            eprintln!("[maps] Wi-Fi failed: {e}");
            if strict {
                return Err(format!("Wi-Fi only: {e}"));
            }
            eprintln!("[maps] Checking durable offset for Bluetooth fallback");
        }
        // An ACK can be lost after the receiver has synced a block. Revoke
        // the old upload first, then resume at the receiver's exact prefix.
        check_stop(stop)?;
        status = command(link, begin).await?;
        status.check_device(expected)?;
        if status.transfer.as_ref() != Some(&identity) || !(prior..=p.size).contains(&status.offset)
        {
            return Err("Invalid Wi-Fi checkpoint".into());
        }
    }
    if (strict || status.wifi_only) && status.offset < p.size {
        return Err(format!(
            "Wi-Fi only: saved {} of {} bytes. Resume to retry.",
            status.offset, p.size
        ));
    }
    let baseline = status.offset;
    if baseline < p.size {
        check_stop(stop)?;
        show(Progress {
            phase: if attempted_wifi {
                "Switching to Bluetooth…"
            } else {
                "Connecting over Bluetooth…"
            },
            done: baseline,
            total: p.size,
            started: transfer_started,
            baseline,
        });
        eprintln!(
            "[maps] Bluetooth payload starting at {baseline}, MTU {}",
            link.mtu()
        );
    }
    let started = Instant::now();
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(status.offset))
        .map_err(|e| e.to_string())?;
    let mut frame = vec![0; frame_size(link.mtu())];
    // Older receivers can return GATT success even when a frame is rejected.
    let interval = if status.data_ack { 8 } else { 1 };
    let mut window = Window::new(if status.data_ack && link.supports_window() {
        status.window
    } else {
        0
    });
    let mut window_start = Instant::now();
    let mut tuned = false;
    let mut confirmed = baseline;
    let mut offset = baseline;
    let mut pending = 0;
    while offset < p.size {
        check_stop(stop)?;
        let n = (frame.len() - 4).min((p.size - offset) as usize);
        frame[..4].copy_from_slice(&(offset as u32).to_le_bytes());
        file.read_exact(&mut frame[4..4 + n])
            .map_err(|e| e.to_string())?;
        let bytes = &frame[..4 + n];
        if window.size > 1 {
            link.window_data(bytes).await?;
        } else if let Err(write_error) = link.data(bytes).await {
            // A lost response may mean the bytes are already durable. Never replay
            // blindly. A subsequent begin will return the receiver's actual offset.
            if let Ok(Ok(s)) =
                tokio::time::timeout(std::time::Duration::from_secs(2), link.status()).await
            {
                s.check_device(expected)?;
                if let Some(error) = s.error {
                    return Err(format!(
                        "Energia: {error}. Resume to recover the durable offset."
                    ));
                }
            }
            return Err(write_error);
        }
        offset += n as u64;
        pending += 1;
        let checkpoint = if window.size > 1 {
            window.size
        } else {
            interval
        };
        if pending == checkpoint || offset == p.size {
            let next = link.status().await?;
            next.check_device(expected)?;
            if next.transfer.as_ref() != Some(&identity)
                || !(confirmed..=offset).contains(&next.offset)
            {
                return Err("Unexpected transfer or offset. Resume to check Energia.".into());
            }
            // A lost command leaves a contiguous durable prefix. Never skip
            // the missing bytes or replay an already confirmed prefix.
            if window.size > 1
                && next.offset < offset
                && matches!(next.error.as_deref(), None | Some("offset"))
            {
                window.gap();
                window_start = Instant::now();
                offset = next.offset;
                confirmed = offset;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| e.to_string())?;
                pending = 0;
                continue;
            }
            if let Some(error) = next.error {
                return Err(format!(
                    "Energia: {error}. Resume to recover the durable offset."
                ));
            }
            if next.offset != offset {
                return Err(
                    "Transfer offset is uncertain. Resume to read the durable device offset."
                        .into(),
                );
            }
            confirmed = offset;
            pending = 0;
            window.success(window_start.elapsed());
            if !tuned && started.elapsed() >= Duration::from_secs(3) && offset < p.size {
                link.tune_connection().await;
                tuned = true;
            }
            window_start = Instant::now();
        } else if window.size > 1 {
            continue;
        }
        show(Progress {
            phase: if window.size > 1 {
                "Bluetooth (windowed)"
            } else {
                "Transferring over Bluetooth"
            },
            done: offset,
            total: p.size,
            started,
            baseline,
        });
    }
    check_stop(stop)?;
    let seconds = transfer_started.elapsed().as_secs_f64().max(0.000001);
    let wifi_bytes = baseline - initial;
    let ble_bytes = p.size - baseline;
    let transport = match (wifi_bytes, ble_bytes) {
        (0, 0) => "Already transferred",
        (_, 0) => "Wi-Fi",
        (0, _) => "Bluetooth",
        _ => "Wi-Fi + Bluetooth",
    };
    let summary = if p.size == initial {
        transport.to_string()
    } else {
        format!(
            "{transport} · {:.2} s · {:.1} KiB/s",
            seconds,
            (p.size - initial) as f64 / 1024.0 / seconds
        )
    };
    eprintln!(
        "[maps] {region} payload complete: Wi-Fi={wifi_bytes} B Bluetooth={ble_bytes} B, {summary}"
    );
    show(Progress {
        phase: "Verifying on Energia",
        done: p.size,
        total: p.size,
        started,
        baseline,
    });
    let committed = command(link, json!({"op":"commit"})).await?;
    committed.check_device(expected)?;
    if committed.state != "installed" {
        return Err("Energia did not confirm map activation".into());
    }
    let (_, maps, _) = inventory(link, expected).await?;
    if !maps.contains(&identity) {
        return Err("Map is missing from Energia’s installed list".into());
    }
    eprintln!("[maps] {region} installation verified");
    Ok(summary)
}

#[cfg(test)]
#[path = "maps_tests.rs"]
mod tests;
