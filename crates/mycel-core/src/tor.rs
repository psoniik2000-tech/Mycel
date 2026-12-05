//! «Скрывать IP через Tor» (DESIGN.md §6.4): a local HTTP proxy that opens every connection
//! through the built-in Tor client (arti). iroh reaches the relays through it (`Net::bind` turns
//! direct UDP paths off), and `tls_client` sends mailbox, directory and link-preview requests
//! through it, so no member or server sees this device's IP. Off: no proxy, nothing changes.

use anyhow::{Context, Result, bail, ensure};
use arti_client::{BootstrapBehavior, TorClient, config::TorClientConfigBuilder};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};

/// The proxy every new connection uses, while Tor is on.
static PROXY: Mutex<Option<String>> = Mutex::new(None);
/// The proxy, started once per process (one Tor client for all spaces).
static STARTED: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

/// The proxy URL while Tor is on.
pub(crate) fn proxy() -> Option<String> {
    PROXY.lock().unwrap().clone()
}

/// Turns Tor on (its state kept in `dir`) or off; returns the proxy URL when on.
pub(crate) async fn set(dir: Option<&Path>) -> Result<Option<String>> {
    let url = match dir {
        Some(d) => Some(
            STARTED
                .get_or_try_init(|| start(d.to_owned()))
                .await?
                .clone(),
        ),
        None => None,
    };
    *PROXY.lock().unwrap() = url.clone();
    Ok(url)
}

async fn start(dir: PathBuf) -> Result<String> {
    let cfg = TorClientConfigBuilder::from_directories(dir.join("state"), dir.join("cache"))
        .build()
        .context("tor config")?;
    // Connects to the Tor network on the first request, not here: opening a space does not wait.
    let tor = TorClient::builder()
        .config(cfg)
        .bootstrap_behavior(BootstrapBehavior::OnDemand)
        .create_unbootstrapped()
        .context("tor")?;
    let l = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", l.local_addr()?);
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else {
                continue;
            };
            let tor = tor.clone();
            tokio::spawn(async move {
                if let Err(e) = serve(&tor, s).await {
                    eprintln!("mycel: tor: {e:#}");
                }
            });
        }
    });
    Ok(url)
}

/// One proxied connection: `CONNECT host:port` (iroh relays, HTTPS) or a plain-HTTP request in
/// absolute form (an anchor's `http://` mailbox).
async fn serve(tor: &TorClient<tor_rtcompat::PreferredRuntime>, mut s: TcpStream) -> Result<()> {
    let mut head = vec![];
    let mut buf = [0; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        ensure!(head.len() < 16 * 1024, "request head too long");
        let n = s.read(&mut buf).await?;
        ensure!(n > 0, "closed");
        head.extend_from_slice(&buf[..n]);
    }
    let line = head.split(|&c| c == b'\r').next().unwrap_or_default();
    let line = std::str::from_utf8(line)?;
    let mut it = line.split(' ');
    let (method, target) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    let connect = method == "CONNECT";
    let (host, port) = if connect {
        let (h, p) = target.rsplit_once(':').context("bad CONNECT target")?;
        (h.trim_matches(['[', ']']).to_string(), p.parse()?)
    } else {
        let u = reqwest::Url::parse(target)?;
        if u.scheme() != "http" {
            bail!("unsupported proxy request");
        }
        let h = u.host_str().context("no host")?;
        (
            h.trim_matches(['[', ']']).to_string(),
            u.port_or_known_default().unwrap_or(80),
        )
    };
    // A relay on this PC or in the LAN: Tor exits do not reach it, and it learns nothing new.
    let local = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| match ip {
            IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
            IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
        });
    if local {
        match TcpStream::connect((host.as_str(), port)).await {
            Ok(up) => pipe(s, up, connect, &head).await,
            Err(e) => fail(s, e.into()).await,
        }
    } else {
        match tor.connect((host.as_str(), port)).await {
            Ok(up) => pipe(s, up, connect, &head).await,
            Err(e) => fail(s, e.into()).await,
        }
    }
}

async fn pipe(
    mut s: TcpStream,
    mut up: impl AsyncRead + AsyncWrite + Unpin,
    connect: bool,
    head: &[u8],
) -> Result<()> {
    if connect {
        s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await?;
    } else {
        up.write_all(head).await?;
    }
    copy_bidirectional(&mut s, &mut up).await?;
    Ok(())
}

async fn fail(mut s: TcpStream, e: anyhow::Error) -> Result<()> {
    let _ = s.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
    Err(e)
}
