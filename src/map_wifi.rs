//! One-use local upload, authorized by a protected Bluetooth command.
use super::*;
use std::{io, net::SocketAddrV4, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{
        self, RootCertStore,
        pki_types::{CertificateDer, ServerName},
    },
};

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Endpoint {
    address: SocketAddrV4,
    sha256: String,
}

async fn connect(endpoint: &Endpoint, ticket: uuid::Uuid) -> io::Result<TlsStream<TcpStream>> {
    let ip = *endpoint.address.ip();
    if !(ip.is_private() || cfg!(test) && ip.is_loopback()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    eprintln!("[maps] Wi-Fi connecting to {}", endpoint.address);
    let mut socket = timeout(Duration::from_secs(3), TcpStream::connect(endpoint.address))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("TCP timeout at {}", endpoint.address),
            )
        })?
        .map_err(|e| io::Error::other(format!("TCP {}: {e}", endpoint.address)))?;
    eprintln!("[maps] Wi-Fi TCP connected, reading certificate");
    socket.set_nodelay(true)?;
    let len = socket.read_u16().await? as usize;
    if !(1..=4096).contains(&len) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut der = vec![0; len];
    socket.read_exact(&mut der).await?;
    if format!("{:x}", Sha256::digest(&der)) != endpoint.sha256 {
        return Err(io::Error::other("Wi-Fi certificate fingerprint mismatch"));
    }
    eprintln!("[maps] Certificate fingerprint verified, starting TLS");
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(der))
        .map_err(io::Error::other)?;
    // Match the ring backend already used by the Android HTTPS client.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(ServerName::IpAddress(ip.into()), socket)
        .await
        .map_err(|e| io::Error::other(format!("TLS handshake failed: {e}")))?;
    eprintln!("[maps] Wi-Fi TLS connected");
    tls.write_all(ticket.as_bytes()).await?;
    tls.flush().await?;
    Ok(tls)
}

pub(super) async fn upload(
    link: &impl Link,
    expected: &str,
    path: &Path,
    start: u64,
    size: u64,
    stop: &AtomicU8,
    show: &impl Fn(Progress),
) -> Result<()> {
    eprintln!("[maps] Requesting Wi-Fi endpoint via Bluetooth at offset {start}");
    let ticket = uuid::Uuid::new_v4();
    let response = command(link, json!({"op":"wifi","ticket":ticket.to_string()})).await?;
    response.check_device(expected)?;
    let endpoint = response.endpoint.ok_or("Missing Wi-Fi endpoint")?;
    let mut stream = until_stopped(
        timeout(Duration::from_secs(6), connect(&endpoint, ticket)),
        stop,
    )
    .await?
    .map_err(|_| "Certificate or TLS handshake timeout")?
    .map_err(|e| e.to_string())?;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    let mut offset = start;
    let mut frame = vec![0; 65540];
    while offset < size {
        check_stop(stop)?;
        let n = (size - offset).min(65536) as usize;
        frame[..4].copy_from_slice(&(offset as u32).to_le_bytes());
        file.read_exact(&mut frame[4..4 + n])
            .map_err(|e| e.to_string())?;
        let send = async {
            stream.write_u32((n + 4) as u32).await?;
            stream.write_all(&frame[..n + 4]).await?;
            stream.flush().await?;
            stream.read_u32().await
        };
        let ack = until_stopped(timeout(Duration::from_secs(5), send), stop)
            .await?
            .map_err(|_| "Wi-Fi transfer timed out")?
            .map_err(|e| e.to_string())?;
        offset += n as u64;
        if u64::from(ack) != offset {
            return Err("Unexpected Wi-Fi offset".into());
        }
        show(Progress {
            phase: "Transferring over Wi-Fi",
            done: offset,
            total: size,
            started,
            baseline: start,
        });
    }
    eprintln!(
        "[maps] Wi-Fi acknowledged {} B in {:.3}s ({:.1} KiB/s)",
        size - start,
        started.elapsed().as_secs_f64(),
        (size - start) as f64 / 1024.0 / started.elapsed().as_secs_f64().max(0.000001)
    );
    let _ = timeout(Duration::from_secs(1), async {
        stream.write_u32(0).await?;
        stream.flush().await
    })
    .await;
    Ok(())
}
