/// UPnP on the router: opens (or closes) the anchor's TCP `port` to this PC.
// shortcut: a 7-day lease where a permanent one is refused, renewed on each app start.
#[cfg(not(target_os = "android"))]
pub(super) async fn upnp(port: u16, open: bool) -> anyhow::Result<()> {
    use igd_next::PortMappingProtocol::TCP;
    let gw = gateway().await?;
    if open {
        // The address this PC uses towards the router.
        let s = std::net::UdpSocket::bind("0.0.0.0:0")?;
        s.connect(gw.addr)?;
        let local = std::net::SocketAddr::new(s.local_addr()?.ip(), port);
        if gw.add_port(TCP, port, local, 0, "Mycel").await.is_err() {
            gw.add_port(TCP, port, local, 7 * 86400, "Mycel").await?;
        }
    } else {
        gw.remove_port(TCP, port).await?;
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
pub(super) async fn gateway() -> anyhow::Result<igd_next::aio::Gateway<igd_next::aio::tokio::Tokio>>
{
    let mut o = igd_next::SearchOptions::default();
    o.timeout = Some(std::time::Duration::from_secs(3));
    Ok(igd_next::aio::tokio::search_gateway(o).await?)
}
