use super::*;
use std::{
    cell::{Cell, RefCell},
    io::{BufRead, BufReader},
    net::TcpListener,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::Arc,
};

fn fixture() -> Catalog {
    Catalog::parse(
        include_bytes!("../tests/fixtures/utrecht/catalog.json"),
        "https://maps.movendo.test/regions/catalog.json",
    )
    .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.amp/in/orb-backup/tests")
        .join(format!("{name}-{}", std::process::id()));
    if path.exists() {
        std::fs::remove_dir_all(&path).unwrap();
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn catalog_resolves_packages_and_rejects_unsafe_or_broken_hierarchies() {
    let catalog = fixture();
    assert_eq!(catalog.regions.len(), 5);
    assert_eq!(
        catalog.regions[3].package.as_ref().unwrap().url,
        "https://maps.movendo.test/regions/nl-utrecht-west-fixture-1.mvmap"
    );
    assert_eq!(
        catalog.regions[3]
            .package
            .as_ref()
            .unwrap()
            .database_url
            .as_deref(),
        Some("https://maps.movendo.test/regions/nl-utrecht-west-fixture-1.source.osm")
    );
    let original: serde_json::Value =
        serde_json::from_slice(include_bytes!("../tests/fixtures/utrecht/catalog.json")).unwrap();
    for mutation in [
        "insecure",
        "database",
        "cycle",
        "missing",
        "duplicate",
        "size",
        "hash",
    ] {
        let mut value = original.clone();
        match mutation {
            "insecure" => value["regions"][3]["package"]["url"] = json!("http://maps.test/a"),
            "database" => {
                value["regions"][3]["package"]["database_url"] =
                    json!("http://maps.test/source.osm")
            }
            "cycle" => value["regions"][0]["parent_id"] = json!("nl-utrecht"),
            "missing" => value["regions"][0]["parent_id"] = json!("absent"),
            "duplicate" => value["regions"][3]["id"] = json!("nl"),
            "size" => value["regions"][3]["package"]["size"] = json!(MAX_PACKAGE + 1),
            "hash" => value["regions"][3]["package"]["sha256"] = json!("bad"),
            _ => unreachable!(),
        }
        assert!(
            Catalog::parse(
                &serde_json::to_vec(&value).unwrap(),
                "https://maps.test/catalog.json"
            )
            .is_err(),
            "{mutation}"
        );
    }
    assert!(
        Catalog::parse(
            &serde_json::to_vec(&original).unwrap(),
            "http://maps.test/catalog.json"
        )
        .is_err()
    );
}

// Real TLS and HTTP responses exercise the production reqwest download path.
fn https_server(
    responses: Vec<(String, Vec<u8>)>,
) -> (Client, String, std::thread::JoinHandle<()>) {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.cert.der().clone()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
    )
    .unwrap();
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_der(cert.cert.der()).unwrap())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "https://localhost:{}/map.mvmap",
        listener.local_addr().unwrap().port()
    );
    let thread = std::thread::spawn(move || {
        for (expected_range, response) in responses {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let conn = rustls::ServerConnection::new(Arc::new(config.clone())).unwrap();
            let mut tls = rustls::StreamOwned::new(conn, socket);
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                tls.read_exact(&mut b).unwrap();
                request.push(b[0]);
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            if expected_range.is_empty() {
                assert!(!request.contains("range:"));
            } else {
                assert!(
                    request.contains(&format!("range: bytes={expected_range}-")),
                    "{request}"
                );
            }
            tls.write_all(&response).unwrap();
            tls.flush().unwrap();
        }
    });
    (client, url, thread)
}

fn response(status: &str, declared: usize, range: &str, bytes: &[u8]) -> Vec<u8> {
    let mut value = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {declared}\r\nConnection: close\r\n{range}\r\n"
    )
    .into_bytes();
    value.extend_from_slice(bytes);
    value
}

#[tokio::test]
async fn https_download_resumes_then_reuses_verified_cache_offline() {
    let root = scratch("https-resume");
    let bytes = include_bytes!("../tests/fixtures/utrecht/nl-utrecht-west-fixture-1.mvmap");
    let split = 731;
    let (client, url, server) = https_server(vec![
        (
            "".into(),
            response("200 OK", bytes.len(), "", &bytes[..split]),
        ),
        (
            split.to_string(),
            response(
                "206 Partial Content",
                bytes.len() - split,
                &format!(
                    "Content-Range: bytes {split}-{}/{}\r\n",
                    bytes.len() - 1,
                    bytes.len()
                ),
                &bytes[split..],
            ),
        ),
    ]);
    let mut p = fixture().regions[3].package.clone().unwrap();
    p.url = url;
    let stop = AtomicU8::new(0);
    assert!(download(&client, &root, &p, &stop, &|_| {}).await.is_err());
    assert_eq!(
        std::fs::metadata(cache_path(&root, &p).with_extension("part"))
            .unwrap()
            .len(),
        split as u64
    );
    let resumed = Cell::new(false);
    let path = download(&client, &root, &p, &stop, &|progress| {
        if progress.baseline == split as u64 {
            resumed.set(true);
        }
    })
    .await
    .unwrap();
    assert!(resumed.get());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    server.join().unwrap();
    assert_eq!(
        download(&client, &root, &p, &stop, &|_| {}).await.unwrap(),
        path
    );
}

#[tokio::test]
async fn https_range_fallback_and_corrupt_download_are_safe() {
    let root = scratch("https-corrupt");
    let bytes = include_bytes!("../tests/fixtures/utrecht/nl-utrecht-west-fixture-1.mvmap");
    let mut corrupt = bytes.to_vec();
    corrupt[1000] ^= 1;
    let (client, url, server) = https_server(vec![
        ("113".into(), response("200 OK", bytes.len(), "", bytes)),
        ("".into(), response("200 OK", bytes.len(), "", &corrupt)),
    ]);
    let mut p = fixture().regions[3].package.clone().unwrap();
    p.url = url;
    std::fs::write(cache_path(&root, &p).with_extension("part"), &bytes[..113]).unwrap();
    let path = download(&client, &root, &p, &AtomicU8::new(0), &|_| {})
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    std::fs::remove_file(&path).unwrap();
    let error = download(&client, &root, &p, &AtomicU8::new(0), &|_| {})
        .await
        .unwrap_err();
    assert!(error.contains("checksum"));
    assert!(!path.exists());
    assert!(!path.with_extension("part").exists());
    server.join().unwrap();
}

#[tokio::test(start_paused = true)]
async fn pause_interrupts_a_stalled_network_request() {
    let stop = AtomicU8::new(0);
    let pause = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        stop.store(1, Ordering::Relaxed);
    };
    let (result, ()) = tokio::join!(until_stopped(std::future::pending::<()>(), &stop), pause);
    assert!(result.unwrap_err().contains("Paused"));
}

struct Host {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    last: serde_json::Value,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct FirmwareLink {
    host: RefCell<Host>,
    fail_after: Cell<Option<u64>>,
    peer: RefCell<String>,
    authorized: Cell<bool>,
}

impl FirmwareLink {
    fn new(root: &Path) -> Self {
        let mut process = Command::new(
            std::env::var_os("MOVENDO_RECEIVER")
                .expect("Set MOVENDO_RECEIVER to firmware map-receiver binary"),
        )
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
        let input = process.stdin.take().unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        Self {
            host: RefCell::new(Host {
                process,
                input,
                output,
                last: serde_json::Value::Null,
            }),
            fail_after: Cell::new(None),
            peer: RefCell::new("phone-a".into()),
            authorized: Cell::new(true),
        }
    }

    fn exchange(&self, mut value: serde_json::Value) -> Result<()> {
        value["peer"] = json!(*self.peer.borrow());
        value["authorized"] = json!(self.authorized.get());
        let mut host = self.host.borrow_mut();
        writeln!(host.input, "{value}").map_err(|e| e.to_string())?;
        host.input.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        host.output
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        host.last =
            serde_json::from_str(&line).map_err(|e| format!("Receiver failed: {e}: {line}"))?;
        Ok(())
    }
}

impl Link for FirmwareLink {
    async fn control(&self, b: &[u8]) -> Result<()> {
        assert!(b.len() <= 20);
        self.exchange(json!({"control":std::str::from_utf8(b).unwrap()}))
    }
    async fn data(&self, b: &[u8]) -> Result<()> {
        assert!((5..=20).contains(&b.len()));
        self.exchange(json!({"data":b}))?;
        if self
            .fail_after
            .get()
            .is_some_and(|n| self.host.borrow().last["offset"].as_u64().unwrap() >= n)
        {
            self.fail_after.set(None);
            return Err("Injected lost Bluetooth acknowledgment".into());
        }
        Ok(())
    }
    async fn status(&self) -> Result<Status> {
        Status::parse(&serde_json::to_vec(&self.host.borrow().last).unwrap())
    }
}

#[tokio::test]
#[ignore = "Requires MOVENDO_RECEIVER built from the firmware repository"]
async fn actual_firmware_interoperability_restart_corruption_and_device_binding() {
    let root = scratch("firmware-interop");
    let mut link = FirmwareLink::new(&root);
    let initial = command(&link, json!({"op":"status"})).await.unwrap();
    let device = initial.device_id;
    let c = fixture();
    let west = &c.regions[3];
    let p = west.package.as_ref().unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/utrecht/nl-utrecht-west-fixture-1.mvmap");
    let stop = AtomicU8::new(0);
    link.authorized.set(false);
    assert!(
        transfer(&link, &device, &west.id, p, &path, &stop, &|_| {})
            .await
            .unwrap_err()
            .contains("unauthorized")
    );
    assert!(!root.join("staged.json").exists());
    link.authorized.set(true);
    assert!(
        transfer(&link, "another-device", &west.id, p, &path, &stop, &|_| {})
            .await
            .unwrap_err()
            .contains("identity")
    );
    assert!(!root.join("staged.json").exists());
    link.fail_after.set(Some(3072));
    assert!(
        transfer(&link, &device, &west.id, p, &path, &stop, &|_| {})
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::metadata(root.join("staged.part")).unwrap().len(),
        3072
    );
    *link.peer.borrow_mut() = "phone-b".into();
    assert!(
        transfer(&link, &device, &west.id, p, &path, &stop, &|_| {})
            .await
            .unwrap_err()
            .contains("busy")
    );
    drop(link); // Actual receiver process restart, with SD journal left intact.
    link = FirmwareLink::new(&root);
    assert_eq!(
        command(&link, json!({"op":"status"}))
            .await
            .unwrap()
            .device_id,
        device
    );
    let baseline = Cell::new(0);
    transfer(&link, &device, &west.id, p, &path, &stop, &|p| {
        baseline.set(p.baseline);
    })
    .await
    .unwrap();
    assert_eq!(baseline.get(), 3072);
    assert_eq!(
        std::fs::read(root.join("installed/nl-utrecht-west.mvmap")).unwrap(),
        std::fs::read(&path).unwrap()
    );
    // A lost commit response must not restart an already installed map.
    transfer(&link, &device, &west.id, p, &path, &stop, &|_| {})
        .await
        .unwrap();
    assert!(!root.join("staged.json").exists());
    let east = &c.regions[4];
    let east_p = east.package.as_ref().unwrap();
    let east_path = path.with_file_name("nl-utrecht-east-fixture-1.mvmap");
    transfer(&link, &device, &east.id, east_p, &east_path, &stop, &|_| {})
        .await
        .unwrap();
    assert_eq!(inventory(&link, &device).await.unwrap().1.len(), 2);
    // Catalog hash matches this corrupt body, so the real firmware must validate tiles.
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    let corrupt_path = root.join("corrupt.mvmap");
    std::fs::write(&corrupt_path, &bytes).unwrap();
    let mut corrupt_p = p.clone();
    corrupt_p.sha256 = format!("{:x}", Sha256::digest(&bytes));
    assert!(
        transfer(
            &link,
            &device,
            &west.id,
            &corrupt_p,
            &corrupt_path,
            &stop,
            &|_| {}
        )
        .await
        .unwrap_err()
        .contains("invalid_package")
    );
    assert_eq!(inventory(&link, &device).await.unwrap().1.len(), 2);
    command(&link, json!({"op":"cancel"})).await.unwrap();
    drop(link);
    let restarted = FirmwareLink::new(&root);
    assert_eq!(inventory(&restarted, &device).await.unwrap().1.len(), 2);
    println!(
        "Actual firmware: unauthorized denied; wrong device denied; 3072-byte durable resume after receiver restart; wrong peer denied; two exact Utrecht packages installed; corrupt replacement rejected; installed maps survive cancellation and restart."
    );
}

#[tokio::test]
#[ignore = "Requires MOVENDO_RECEIVER and MOVENDO_LOW_SPACE_ROOT on a filesystem with <1 MiB free"]
async fn actual_firmware_low_storage_preserves_installed_map() {
    let root = PathBuf::from(
        std::env::var_os("MOVENDO_LOW_SPACE_ROOT")
            .expect("Set a dedicated <1MiB filesystem for the receiver"),
    )
    .join(format!("connect-{}", std::process::id()));
    std::fs::create_dir_all(root.join("installed")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/utrecht");
    std::fs::copy(
        fixtures.join("nl-utrecht-west-fixture-1.mvmap"),
        root.join("installed/nl-utrecht-west.mvmap"),
    )
    .unwrap();
    let link = FirmwareLink::new(&root);
    let s = command(&link, json!({"op":"status"})).await.unwrap();
    assert!(s.free_bytes < 1024 * 1024);
    let catalog = fixture();
    let east = &catalog.regions[4];
    let error = transfer(
        &link,
        &s.device_id,
        &east.id,
        east.package.as_ref().unwrap(),
        &fixtures.join("nl-utrecht-east-fixture-1.mvmap"),
        &AtomicU8::new(0),
        &|_| {},
    )
    .await
    .unwrap_err();
    assert!(error.contains("no_space"), "{error}");
    assert_eq!(inventory(&link, &s.device_id).await.unwrap().1.len(), 1);
    assert!(!root.join("staged.json").exists());
    println!(
        "Actual firmware on a 512KiB tmpfs: no_space surfaced to app; existing Utrecht West stayed installed; no new staged transfer."
    );
}
