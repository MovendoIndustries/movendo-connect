use crate::{
    AppWindow, MapRow,
    bluetooth::{self, Connection, Nearby},
    maps::{self, Catalog, Identity, Link, Result},
    storage::{self, Device, Pending, Settings},
};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
use tokio::{
    sync::mpsc::Receiver,
    time::{Duration, sleep, timeout},
};

enum DeviceLink {
    Bluetooth(Connection),
    #[cfg(feature = "simulation")]
    Simulation(crate::simulation::SimLink),
}

impl DeviceLink {
    async fn transfer_priority(&self, active: bool) {
        match self {
            #[cfg(target_os = "android")]
            Self::Bluetooth(c) => c.transfer_priority(active).await,
            #[cfg(not(target_os = "android"))]
            Self::Bluetooth(_) => {
                let _ = active;
            }
            #[cfg(feature = "simulation")]
            Self::Simulation(_) => (),
        }
    }

    fn device(&self) -> &Device {
        match self {
            Self::Bluetooth(c) => &c.device,
            #[cfg(feature = "simulation")]
            Self::Simulation(c) => &c.device,
        }
    }
    async fn disconnect(&self) {
        match self {
            Self::Bluetooth(c) => c.disconnect().await,
            #[cfg(feature = "simulation")]
            Self::Simulation(_) => (),
        }
    }
    async fn is_connected(&self) -> bool {
        match self {
            Self::Bluetooth(c) => c.is_connected().await,
            #[cfg(feature = "simulation")]
            Self::Simulation(_) => true,
        }
    }
}

impl Link for DeviceLink {
    async fn tune_connection(&self) {
        match self {
            Self::Bluetooth(c) => c.tune_connection().await,
            #[cfg(feature = "simulation")]
            Self::Simulation(_) => (),
        }
    }

    fn supports_window(&self) -> bool {
        match self {
            Self::Bluetooth(c) => c.supports_window(),
            #[cfg(feature = "simulation")]
            Self::Simulation(_) => false,
        }
    }

    async fn window_data(&self, b: &[u8]) -> Result<()> {
        match self {
            Self::Bluetooth(c) => c.window_data(b).await,
            #[cfg(feature = "simulation")]
            Self::Simulation(c) => c.window_data(b).await,
        }
    }

    fn mtu(&self) -> u16 {
        match self {
            Self::Bluetooth(c) => c.mtu(),
            #[cfg(feature = "simulation")]
            Self::Simulation(c) => c.mtu(),
        }
    }

    async fn control(&self, b: &[u8]) -> Result<()> {
        match self {
            Self::Bluetooth(c) => c.control(b).await,
            #[cfg(feature = "simulation")]
            Self::Simulation(c) => c.control(b).await,
        }
    }
    async fn data(&self, b: &[u8]) -> Result<()> {
        match self {
            Self::Bluetooth(c) => c.data(b).await,
            #[cfg(feature = "simulation")]
            Self::Simulation(c) => c.data(b).await,
        }
    }
    async fn status(&self) -> Result<maps::Status> {
        match self {
            Self::Bluetooth(c) => c.status().await,
            #[cfg(feature = "simulation")]
            Self::Simulation(c) => c.status().await,
        }
    }
}

struct Controller {
    ui: slint::Weak<AppWindow>,
    root: PathBuf,
    settings: Settings,
    client: reqwest::Client,
    connection: Option<DeviceLink>,
    nearby: Vec<Nearby>,
    results: Option<(&'static str, crate::discovery::Matches)>,
    gap: Option<[i32; 2]>,
    catalog: Option<Catalog>,
    parent: Option<String>,
    selected: HashSet<String>,
    installed: Vec<Identity>,
    free: Option<u64>,
    page: &'static str,
    message: String,
    busy: bool,
    stop: Arc<AtomicU8>,
    simulation: bool,
}

impl Controller {
    fn show(&self) {
        let mut rows = Vec::new();
        let mut trail = "World".to_string();
        let mut total = 0;
        if self.page == "pairing" {
            rows = self
                .nearby
                .iter()
                .enumerate()
                .map(|(i, p)| MapRow {
                    id: i.to_string().into(),
                    label: p.name.clone().into(),
                    detail: format!("Bluetooth ID · {}", p.peer_id).into(),
                    ..Default::default()
                })
                .collect();
            #[cfg(feature = "simulation")]
            if self.simulation {
                rows = crate::simulation::nearby_rows();
            }
        } else if let Some(catalog) = &self.catalog {
            let mut segments = Vec::new();
            let mut current = self.parent.as_ref();
            while let Some(id) = current {
                let Some(r) = catalog.regions.iter().find(|r| &r.id == id) else {
                    break;
                };
                segments.push(r.name.as_str());
                current = r.parent_id.as_ref();
            }
            segments.reverse();
            if !segments.is_empty() {
                trail = segments.join(" › ");
            }
            for r in &catalog.regions {
                if self.selected.contains(&r.id) {
                    total += r.package.as_ref().map(|p| p.size).unwrap_or(0);
                }
                let hint = self
                    .results
                    .as_ref()
                    .and_then(|(_, hits)| hits.iter().find(|(id, _)| id == &r.id));
                if self.results.is_some() && hint.is_none()
                    || self.results.is_none() && r.parent_id != self.parent
                {
                    continue;
                }
                let installed = r
                    .package
                    .as_ref()
                    .is_some_and(|p| self.installed.contains(&Identity::new(&r.id, p)));
                let mut detail = match &r.package {
                    Some(p) => format!(
                        "{} · {}{}",
                        maps::size(p.size),
                        p.version,
                        if self.free.is_none() {
                            " · Unknown"
                        } else if installed {
                            " · Installed"
                        } else if self.installed.iter().any(|i| i.region_id == r.id) {
                            " · Update"
                        } else {
                            " · Missing"
                        }
                    ),
                    None => "Browse regions".into(),
                };
                if let Some((_, why)) = hint
                    && !why.is_empty()
                {
                    detail = format!("{why} · {detail}");
                }
                rows.push(MapRow {
                    id: r.id.clone().into(),
                    label: r.name.clone().into(),
                    detail: detail.into(),
                    folder: r.package.is_none(),
                    selected: self.selected.contains(&r.id),
                    installed,
                });
            }
        }
        if self.page == "maps"
            && let Some((title, hits)) = &self.results
        {
            trail = (*title).into();
            let order: std::collections::HashMap<_, _> = hits
                .iter()
                .enumerate()
                .map(|(i, (id, _))| (id.as_str(), i))
                .collect();
            rows.sort_by_key(|r| order.get(r.id.as_str()).copied());
        }
        let updates = self
            .catalog
            .as_ref()
            .map_or(0, |c| c.updates(&self.installed).len());
        let replacing = self
            .installed
            .iter()
            .any(|i| self.selected.contains(&i.region_id));
        let has_gap = self.gap.is_some();
        let loaded = self.catalog.is_some();
        let page = self.page;
        let message = self.message.clone();
        let name = self
            .settings
            .device
            .as_ref()
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let saved = self.settings.device.is_some();
        let connected = self.connection.is_some();
        let pending = self.settings.pending.is_some();
        let busy = self.busy;
        let simulation = self.simulation;
        let url = self.settings.catalog_url.clone();
        let free = self
            .free
            .map(|b| format!("{} free on Energia", maps::size(b)))
            .unwrap_or_else(|| "Reconnect to see Energia storage".into());
        let selected = self.selected.len();
        let selection = if selected == 0 {
            "Select one or more regions".into()
        } else {
            format!("{selected} selected · {} to download", maps::size(total))
        };
        let can_install =
            selected > 0 && connected && !pending && self.free.is_some_and(|free| total <= free);
        let installed = if self.installed.is_empty() {
            "No maps installed on Energia".into()
        } else {
            self.installed
                .iter()
                .map(|i| {
                    let name = self
                        .catalog
                        .as_ref()
                        .and_then(|c| c.regions.iter().find(|r| r.id == i.region_id))
                        .map(|r| r.name.as_str())
                        .unwrap_or(&i.region_id);
                    format!("{name} · {}", i.version)
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let _ = self.ui.upgrade_in_event_loop(move |ui| {
            ui.set_page(page.into());
            ui.set_updates(updates as i32);
            ui.set_replacing(replacing);
            ui.set_has_gap(has_gap);
            ui.set_loaded(loaded);
            ui.set_heading(
                match page {
                    "pairing" => "Find your Energia",
                    "welcome" => "Ready for the ride",
                    "home" => "Your Energia",
                    "settings" => "Settings",
                    "maps" => "Offline maps",
                    "transfer" => "Bring your maps along",
                    _ => "Movendo Connect",
                }
                .into(),
            );
            ui.set_message(message.into());
            ui.set_device_name(name.into());
            ui.set_connection_label(
                if connected {
                    "Paired · Connected"
                } else {
                    "Default saved · Not connected"
                }
                .into(),
            );
            ui.set_saved_device(saved);
            ui.set_busy(busy);
            ui.set_pending(pending);
            ui.set_can_install(can_install);
            ui.set_rows(rows.as_slice().into());
            ui.set_trail(trail.into());
            ui.set_free_space(free.into());
            ui.set_selection_label(selection.into());
            ui.set_installed_label(installed.into());
            ui.set_catalog_url(url.into());
            ui.set_simulation(simulation);
        });
    }

    async fn scan(&mut self) -> Result<()> {
        self.page = "pairing";
        self.busy = true;
        self.nearby.clear();
        self.message = "Searching for nearby Movendo devices…".into();
        self.show();
        #[cfg(feature = "simulation")]
        if self.simulation {
            sleep(Duration::from_millis(300)).await;
            self.message = "Choose the Energia you want to pair. Your existing default stays saved until pairing succeeds.".into();
            self.busy = false;
            return Ok(());
        }
        let adapter = bluetooth::adapter().await?;
        self.nearby = bluetooth::scan(&adapter, None).await?;
        self.message = if self.nearby.is_empty() {
            "No Movendo devices found. Wake Energia and scan again."
        } else {
            "Choose your Energia. Confirm the number on both devices when asked."
        }
        .into();
        Ok(())
    }

    async fn pair(&mut self, index: usize) -> Result<()> {
        self.busy = true;
        self.message = "Confirm pairing on Energia and your phone. Your current default will stay saved if pairing fails.".into();
        self.show();
        #[cfg(feature = "simulation")]
        let next = if self.simulation {
            sleep(Duration::from_millis(600)).await;
            if index == 1 {
                return Err("Simulated pairing rejected. Previous default is unchanged.".into());
            }
            if index > 2 {
                return Err("Unknown simulated device".into());
            }
            DeviceLink::Simulation(crate::simulation::SimLink::new(&self.root, index == 2)?)
        } else {
            DeviceLink::Bluetooth(
                Connection::pair(
                    self.nearby
                        .get(index)
                        .ok_or("Scan again to select a device")?,
                    None,
                )
                .await?,
            )
        };
        #[cfg(not(feature = "simulation"))]
        let next = DeviceLink::Bluetooth(
            Connection::pair(
                self.nearby
                    .get(index)
                    .ok_or("Scan again to select a device")?,
                None,
            )
            .await?,
        );
        let previous = self.settings.device.replace(next.device().clone());
        if let Err(e) = self.settings.save(&self.root) {
            self.settings.device = previous;
            next.disconnect().await;
            return Err(e);
        }
        if let Some(old) = self.connection.replace(next)
            && old.device().peer_id != self.settings.device.as_ref().unwrap().peer_id
        {
            old.disconnect().await;
        }
        self.clear_inventory();
        self.selected.clear();
        self.page = "welcome";
        self.message = "Pairing confirmed. This is now your default Energia.".into();
        self.refresh().await
    }

    async fn reconnect(&mut self) -> Result<()> {
        let saved = self
            .settings
            .device
            .clone()
            .ok_or("Pair an Energia first")?;
        self.busy = true;
        self.message = format!("Reconnecting only to {}…", saved.name);
        self.show();
        if self
            .connection
            .as_ref()
            .is_some_and(|c| c.device() == &saved)
            && self.connection.as_ref().unwrap().is_connected().await
        {
            self.message.clear();
            return Ok(());
        }
        self.connection = None;
        self.clear_inventory();
        #[cfg(feature = "simulation")]
        if self.simulation {
            let link =
                crate::simulation::SimLink::new(&self.root, saved.peer_id == "simulation-veluwe")?;
            if link.device != saved {
                return Err("Simulated saved device identity changed".into());
            }
            self.connection = Some(DeviceLink::Simulation(link));
            self.message.clear();
            return self.refresh().await;
        }
        let adapter = bluetooth::adapter().await?;
        let connection = timeout(Duration::from_secs(30), async {
            loop {
                if let Some(nearby) = bluetooth::scan(&adapter, Some(&saved.peer_id)).await?.pop() {
                    return Connection::pair(&nearby, Some(&saved)).await;
                }
                sleep(Duration::from_secs(2)).await;
            }
        })
        .await
        .map_err(|_| "Default Energia is not nearby. No other device was selected.")??;
        self.connection = Some(DeviceLink::Bluetooth(connection));
        self.message.clear();
        self.refresh().await
    }

    fn clear_inventory(&mut self) {
        self.free = None;
        self.installed.clear();
        self.gap = None;
        self.results = None;
    }

    async fn refresh(&mut self) -> Result<()> {
        let c = self
            .connection
            .as_ref()
            .ok_or("Reconnect your default Energia in Settings")?;
        let (free, installed, gap) = maps::inventory(c, &c.device().device_id).await?;
        if gap != self.gap || installed != self.installed {
            self.results = None;
            if let Some(catalog) = &self.catalog {
                for region in &catalog.regions {
                    if self.selected.contains(&region.id)
                        && let Some(p) = &region.package
                        && installed.contains(&Identity::new(&region.id, p))
                    {
                        self.selected.remove(&region.id);
                    }
                }
            }
        }
        self.gap = gap;
        if gap.is_some() && self.page == "home" {
            self.message = "Recent gap in map coverage. Check Offline maps in Settings.".into();
        }
        self.free = Some(free);
        self.installed = installed;
        Ok(())
    }

    async fn load_catalog(&mut self, url: &str) -> Result<()> {
        self.busy = true;
        self.message = "Loading Movendo’s region catalog…".into();
        self.show();
        let catalog = match Catalog::fetch(&self.client, url).await {
            Ok(c) => c,
            Err(e) => {
                if self.catalog.is_none()
                    && url == self.settings.catalog_url
                    && let Some(cache) = Catalog::cached(&self.root, url)
                {
                    self.catalog = Some(cache);
                    self.message =
                        "Offline · Showing saved catalog. Refresh before updating.".into();
                    return Ok(());
                }
                return Err(e);
            }
        };
        self.settings.catalog_url = url.into();
        self.settings.save(&self.root)?;
        let cached = catalog.cache(&self.root, url);
        self.results = None;
        self.catalog = Some(catalog);
        self.parent = None;
        self.selected.clear();
        self.message.clear();
        cached?;
        Ok(())
    }

    async fn open_maps(&mut self) -> Result<()> {
        self.page = "maps";
        self.message.clear();
        if self.connection.is_some() {
            self.refresh().await?;
        }
        if self.catalog.is_none() {
            #[cfg(feature = "simulation")]
            if self.simulation {
                self.catalog = Some(crate::simulation::catalog()?);
                self.show();
                return Ok(());
            }
            if self.settings.catalog_url.is_empty() {
                self.message = "Production hosting is not configured. Enter Movendo’s HTTPS catalog URL to browse regions.".into();
            } else {
                self.load_catalog(&self.settings.catalog_url.clone())
                    .await?;
            }
        }
        Ok(())
    }

    async fn install(&mut self, resume: bool) -> Result<()> {
        if self.connection.is_none() {
            self.reconnect().await?;
        }
        let device = self.connection.as_ref().unwrap().device().clone();
        let queue = if resume {
            let pending = self
                .settings
                .pending
                .clone()
                .ok_or("No unfinished transfer")?;
            if pending.device.peer_id != device.peer_id
                || pending.device.device_id != device.device_id
            {
                return Err(format!(
                    "This transfer belongs to {}. Pair that original Energia to resume or cancel it.",
                    pending.device.name
                ));
            }
            let mut queue = vec![pending];
            queue.extend(self.settings.queued.clone());
            if queue.iter().any(|p| {
                p.device.peer_id != device.peer_id || p.device.device_id != device.device_id
            }) {
                return Err(
                    "Queued maps belong to another Energia. Nothing was transferred.".into(),
                );
            }
            queue
        } else {
            if self.settings.pending.is_some() {
                return Err("Resume or cancel your unfinished map first".into());
            }
            let catalog = self.catalog.as_ref().ok_or("Load the map catalog first")?;
            let queue: Vec<_> = catalog
                .regions
                .iter()
                .filter(|r| self.selected.contains(&r.id))
                .filter_map(|r| {
                    r.package.as_ref().map(|p| Pending {
                        device: device.clone(),
                        region: r.clone(),
                        package: p.clone(),
                    })
                })
                .collect();
            if queue.is_empty() {
                return Err("Select a region first".into());
            }
            queue
        };
        self.page = "transfer";
        self.busy = true;
        self.stop.store(0, Ordering::Relaxed);
        let mut queue: VecDeque<_> = queue.into();
        let result = async {
            let mut last_summary = String::new();
            while let Some(pending) = queue.pop_front() {
                self.settings.pending = Some(pending.clone());
                self.settings.queued = queue.iter().cloned().collect();
                self.settings.save(&self.root)?;
                self.message = pending.region.name.clone();
                self.show();
                let _ = self.ui.upgrade_in_event_loop(|ui| {
                    ui.set_download_progress(0.);
                    ui.set_transfer_progress(0.);
                    ui.set_phase("Preparing download…".into());
                    ui.set_progress_label("".into());
                });
                let map_name = pending.region.name.clone();
                let _ = self
                    .ui
                    .upgrade_in_event_loop(move |ui| ui.set_map_name(map_name.into()));
                let ui = self.ui.clone();
                let show = move |p: maps::Progress| {
                    let label = p.label();
                    let _ = ui.upgrade_in_event_loop(move |ui| {
                        ui.set_phase(p.phase.into());
                        ui.set_progress_label(label.into());
                        let progress = p.done as f32 / p.total.max(1) as f32;
                        if p.phase.contains("phone") {
                            ui.set_download_progress(progress);
                        } else {
                            ui.set_download_progress(1.);
                            ui.set_transfer_progress(progress);
                        }
                    });
                };
                #[cfg(feature = "simulation")]
                let path = if self.simulation {
                    crate::simulation::download(&self.root, &pending, &self.stop, &show).await?
                } else {
                    maps::download(
                        &self.client,
                        &self.root,
                        &pending.package,
                        &self.stop,
                        &show,
                    )
                    .await?
                };
                #[cfg(not(feature = "simulation"))]
                let path = maps::download(
                    &self.client,
                    &self.root,
                    &pending.package,
                    &self.stop,
                    &show,
                )
                .await?;
                let link = self.connection.as_ref().unwrap();
                link.transfer_priority(true).await;
                let result = maps::transfer(
                    link,
                    &device.device_id,
                    &pending.region.id,
                    &pending.package,
                    &path,
                    &self.stop,
                    &show,
                )
                .await;
                link.transfer_priority(false).await;
                last_summary = result?;
                self.settings.pending = queue.front().cloned();
                self.settings.queued = queue.iter().skip(1).cloned().collect();
                self.settings.save(&self.root)?;
                self.selected.remove(&pending.region.id);
            }
            self.refresh().await?;
            self.message =
                "Your maps are installed on Energia and ready without your phone.".into();
            let _ = self.ui.upgrade_in_event_loop(move |ui| {
                ui.set_phase("Ready to ride".into());
                ui.set_progress_label(last_summary.into());
            });
            Ok::<(), String>(())
        }
        .await;
        if let Err(ref error) = result {
            eprintln!("[maps] Transfer interrupted: {error}");
            // A failed control fragment or uncertain data ACK must not leak into
            // the next command. Disconnect drops partial framing on the receiver.
            if let Some(link) = self.connection.take() {
                link.disconnect().await;
            }
            self.clear_inventory();
            let paused = self.stop.load(Ordering::Relaxed) != 0;
            let _ = self.ui.upgrade_in_event_loop(move |ui| {
                ui.set_phase(
                    if paused {
                        "Paused"
                    } else {
                        "Transfer interrupted"
                    }
                    .into(),
                );
                ui.set_progress_label(
                    "Resume checks the saved progress on Energia before sending more bytes.".into(),
                );
            });
        }
        result
    }

    async fn cancel_transfer(&mut self) -> Result<()> {
        let pending = self
            .settings
            .pending
            .clone()
            .ok_or("No unfinished transfer")?;
        if self.connection.is_none() {
            self.reconnect().await?;
        }
        let c = self
            .connection
            .as_ref()
            .ok_or("Reconnect original Energia to cancel its staged transfer")?;
        if c.device().peer_id != pending.device.peer_id
            || c.device().device_id != pending.device.device_id
        {
            return Err("Reconnect the original Energia before cancelling. Its staged map has not been changed.".into());
        }
        let s = maps::command(c, serde_json::json!({"op":"status"})).await?;
        s.check_device(&pending.device.device_id)?;
        if s.transfer
            .as_ref()
            .is_some_and(|t| t != &Identity::new(&pending.region.id, &pending.package))
        {
            return Err("Energia is staging a different map. Nothing was cancelled.".into());
        }
        maps::command(c, serde_json::json!({"op":"cancel"}))
            .await?
            .check_device(&pending.device.device_id)?;
        self.settings.pending = None;
        self.settings.queued.clear();
        self.settings.save(&self.root)?;
        self.message = "Transfer cancelled. Installed maps are unchanged.".into();
        self.page = "maps";
        self.refresh().await
    }

    async fn find(&mut self, mode: &str, xml: Option<&str>) -> Result<()> {
        self.results = None;
        self.message.clear();
        let catalog = self.catalog.as_ref().ok_or("Load the map catalog first")?;
        let (title, hits) = match mode {
            "near" => {
                self.busy = true;
                self.message = "Checking foreground location…".into();
                self.show();
                let point = crate::location::request(self.simulation).await?;
                let hits = crate::discovery::nearby(catalog, point);
                self.message = if hits.first().is_some_and(|r| r.1 != "Inside") {
                    "Outside mapped regions. Showing nearby maps.".into()
                } else {
                    String::new()
                };
                ("Near me", hits)
            }
            "gap" => {
                let [x, y] = self.gap.ok_or("No recent coverage gap")?;
                self.message = "Approximate area of the last missing rider tile.".into();
                (
                    "Recent gap",
                    crate::discovery::nearby(catalog, [x as f64 / 100., y as f64 / 100.]),
                )
            }
            _ => {
                let xml = match xml {
                    Some(input) => input,
                    None if self.simulation => include_str!("../tests/fixtures/sparse.gpx"),
                    _ => return Err("Paste GPX track or route data".into()),
                };
                self.message =
                    "Route crosses these region bounds. Detail may vary along the way.".into();
                ("GPX route", crate::discovery::route(catalog, xml)?)
            }
        };
        if hits.is_empty() {
            self.message = "No matching regions. Browse the catalog instead.".into();
        } else {
            self.results = Some((title, hits));
        }
        Ok(())
    }

    async fn action(&mut self, action: &str) -> Result<()> {
        match action {
            "scan" | "pair-another" => self.scan().await?,
            "cancel-pair" | "skip" | "back" => {
                self.page = if self.settings.device.is_some() {
                    "home"
                } else {
                    "pairing"
                };
                self.message.clear();
            }
            "settings" => {
                self.page = "settings";
                self.message.clear();
            }
            "reconnect" => self.reconnect().await?,
            "maps" => self.open_maps().await?,
            "refresh" => {
                if self.connection.is_some() {
                    self.refresh().await?;
                }
                if self.simulation {
                    self.message = "Simulation catalog checked".into();
                } else {
                    self.load_catalog(&self.settings.catalog_url.clone())
                        .await?;
                }
            }
            "updates" => {
                let hits = self
                    .catalog
                    .as_ref()
                    .ok_or("Load the map catalog first")?
                    .updates(&self.installed);
                self.message = "Select a replacement to install the catalog version.".into();
                self.results = Some(("Updates", hits));
            }
            "near" | "gap" | "sample" => {
                self.find(action, None).await?;
            }
            _ if action.starts_with("gpx:") => self.find("route", Some(&action[4..])).await?,
            "up" if self.results.take().is_some() => self.message.clear(),
            "up" => {
                self.parent = self
                    .catalog
                    .as_ref()
                    .and_then(|c| {
                        c.regions
                            .iter()
                            .find(|r| Some(&r.id) == self.parent.as_ref())
                    })
                    .and_then(|r| r.parent_id.clone());
            }
            "install" => self.install(false).await?,
            "resume" => self.install(true).await?,
            "cancel-transfer" => self.cancel_transfer().await?,
            _ if action.starts_with("catalog:") => {
                self.load_catalog(action.trim_start_matches("catalog:"))
                    .await?
            }
            _ if action.starts_with("choose:") => {
                let id = &action[7..];
                if self.page == "pairing" {
                    self.pair(id.parse().map_err(|_| "Invalid device selection")?)
                        .await?;
                } else if self.page == "maps" {
                    let r = self
                        .catalog
                        .as_ref()
                        .and_then(|c| {
                            c.regions.iter().find(|r| {
                                r.id == id && (r.parent_id == self.parent || self.results.is_some())
                            })
                        })
                        .ok_or("Unknown map region")?;
                    if r.package.is_none() {
                        self.parent = Some(id.into());
                    } else if r
                        .package
                        .as_ref()
                        .is_some_and(|p| self.installed.contains(&Identity::new(id, p)))
                    {
                        self.message = "This version is already installed.".into();
                    } else if !self.selected.remove(id) {
                        self.selected.insert(id.into());
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }
}

pub async fn run(ui: slint::Weak<AppWindow>, mut input: Receiver<String>, stop: Arc<AtomicU8>) {
    let result = async {
        let simulation =
            cfg!(feature = "simulation") && std::env::var_os("MOVENDO_SIMULATION").is_some();
        let root = if simulation {
            PathBuf::from(
                std::env::var_os("MOVENDO_SIMULATION_DATA")
                    .ok_or("Set MOVENDO_SIMULATION_DATA to an isolated scratch directory")?,
            )
        } else {
            storage::app_data()?
        };
        let mut settings = Settings::load(&root)?;
        if settings.catalog_url.is_empty() {
            settings.catalog_url = option_env!("MOVENDO_MAP_CATALOG").unwrap_or("").into();
        }
        let mut c = Controller {
            ui: ui.clone(),
            root,
            settings,
            client: maps::client()?,
            connection: None,
            nearby: Vec::new(),
            results: None,
            gap: None,
            catalog: None,
            parent: None,
            selected: HashSet::new(),
            installed: Vec::new(),
            free: None,
            page: "pairing",
            message: String::new(),
            busy: false,
            stop,
            simulation,
        };
        let start = if c.settings.device.is_some() {
            c.page = "home";
            c.reconnect().await
        } else {
            c.scan().await
        };
        if let Err(e) = start {
            c.message = e;
        }
        c.busy = false;
        c.show();
        loop {
            let action = tokio::select! {
                action = input.recv() => match action { Some(a) => a, None => break },
                _ = sleep(Duration::from_secs(3)) => {
                    if let Some(link) = &c.connection
                        && !link.is_connected().await {
                        c.connection = None;
                        c.clear_inventory();
                        if let Err(e) = c.reconnect().await { c.message = e; }
                        c.busy = false; c.show();
                    }
                    continue;
                }
            };
            if let Err(e) = c.action(&action).await {
                c.message = e;
            }
            c.busy = false;
            c.show();
        }
        Ok::<(), String>(())
    }
    .await;
    if let Err(e) = result {
        let _ = ui.upgrade_in_event_loop(move |ui| {
            ui.set_message(e.into());
            ui.set_busy(true);
        });
    }
}

#[cfg(all(test, feature = "simulation"))]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pairing_cancellation_replacement_and_queued_resume_keep_device_boundaries() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../.amp/in/orb-backup/tests")
            .join(format!("controller-{}", std::process::id()));
        if root.exists() {
            std::fs::remove_dir_all(&root).unwrap();
        }
        let stop = Arc::new(AtomicU8::new(0));
        let mut c = Controller {
            ui: slint::Weak::default(),
            root: root.clone(),
            settings: Settings::default(),
            client: maps::client().unwrap(),
            connection: None,
            nearby: Vec::new(),
            results: None,
            gap: None,
            catalog: None,
            parent: None,
            selected: HashSet::new(),
            installed: Vec::new(),
            free: None,
            page: "pairing",
            message: String::new(),
            busy: false,
            stop: stop.clone(),
            simulation: true,
        };
        c.action("scan").await.unwrap();
        assert!(Settings::load(&root).unwrap().device.is_none());
        c.action("choose:0").await.unwrap();
        let original = Settings::load(&root).unwrap().device.unwrap();
        c.action("pair-another").await.unwrap();
        c.action("cancel-pair").await.unwrap();
        assert_eq!(
            Settings::load(&root).unwrap().device,
            Some(original.clone())
        );
        c.action("pair-another").await.unwrap();
        assert!(c.action("choose:1").await.is_err());
        assert_eq!(
            Settings::load(&root).unwrap().device,
            Some(original.clone())
        );
        c.action("cancel-pair").await.unwrap();
        c.action("skip").await.unwrap();
        c.action("maps").await.unwrap();
        c.action("gap").await.unwrap();
        assert!(c.results.as_ref().unwrap().1[0].0.ends_with("east"));
        c.action("sample").await.unwrap();
        assert_eq!(c.results.as_ref().unwrap().1.len(), 2);
        assert!(c.selected.is_empty());
        c.action("up").await.unwrap();
        for id in [
            "europe",
            "nl",
            "nl-utrecht",
            "nl-utrecht-west",
            "nl-utrecht-east",
        ] {
            c.action(&format!("choose:{id}")).await.unwrap();
        }
        let install = c.install(false);
        let pause = async {
            sleep(Duration::from_millis(1500)).await;
            stop.store(1, Ordering::Relaxed);
        };
        let (result, ()) = tokio::join!(install, pause);
        assert!(result.unwrap_err().contains("Paused"));
        let saved = Settings::load(&root).unwrap();
        assert_eq!(saved.pending.as_ref().unwrap().region.id, "nl-utrecht-west");
        assert_eq!(saved.queued[0].region.id, "nl-utrecht-east");
        c.action("pair-another").await.unwrap();
        c.action("choose:2").await.unwrap();
        assert_ne!(
            Settings::load(&root).unwrap().device,
            Some(original.clone())
        );
        assert!(c.action("resume").await.unwrap_err().contains("belongs to"));
        assert!(
            c.action("cancel-transfer")
                .await
                .unwrap_err()
                .contains("original Energia")
        );
        assert!(c.installed.is_empty());
        c.action("pair-another").await.unwrap();
        c.action("choose:0").await.unwrap();
        c.settings = Settings::load(&root).unwrap();
        c.connection = None;
        c.reconnect().await.unwrap();
        c.action("resume").await.unwrap();
        assert_eq!(c.installed.len(), 2);
        assert!(Settings::load(&root).unwrap().pending.is_none());
        assert!(Settings::load(&root).unwrap().queued.is_empty());
        c.connection = None;
        c.reconnect().await.unwrap();
        assert_eq!(c.installed.len(), 2);
        assert_eq!(Settings::load(&root).unwrap().device, Some(original));
    }
}
