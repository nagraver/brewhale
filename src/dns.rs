//! Read macOS resolver addresses. Only Xray owns the temporary utun routes.
use crate::runtime::{Diagnostic, command_output};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Resolvers(BTreeSet<IpAddr>);

impl Resolvers {
    pub fn read() -> Result<Self> {
        let result = command_output(
            Command::new("/usr/sbin/scutil").arg("--dns"),
            Duration::from_secs(2),
            256 * 1024,
        )?;
        ensure!(result.success, "Cannot read DNS configuration");
        Self::parse(std::str::from_utf8(&result.stdout)?)
    }

    fn parse(output: &str) -> Result<Self> {
        let mut servers = BTreeSet::new();
        for line in output.lines() {
            let Some(entry) = line.trim_start().strip_prefix("nameserver[") else {
                continue;
            };
            let (_, value) = entry.split_once(':').context("Invalid resolver entry")?;
            let address: IpAddr = value.trim().split('%').next().unwrap_or_default().parse()?;
            let address = address.to_canonical();
            if address == Ipv4Addr::new(198, 19, 255, 53) {
                bail!(Diagnostic(
                    "The old Brewhale DNS address is still configured. Disconnect the previous service and check your network settings."
                ))
            }
            if address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || matches!(address, IpAddr::V6(v6) if v6.is_unicast_link_local())
                || matches!(address, IpAddr::V4(v4) if v4.is_broadcast() || v4.octets()[0] == 0)
            {
                bail!(Diagnostic(
                    "A local or interface-scoped DNS server cannot be routed safely through this tunnel. System DNS was left unchanged."
                ))
            }
            servers.insert(address);
            ensure!(servers.len() <= 16, "Too many DNS servers");
        }
        if servers.is_empty() {
            bail!(Diagnostic(
                "macOS reports no DNS servers. Check the network connection."
            ))
        }
        Ok(Self(servers))
    }

    // Public resolvers already use the full tunnel. A connected LAN prefix is
    // more specific, so only its DNS hosts need routes of their own.
    fn local_hosts(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|ip| match ip {
                IpAddr::V4(v4) => {
                    v4.is_private()
                        || v4.is_link_local()
                        || matches!(v4.octets(), [100, 64..=127, _, _])
                }
                IpAddr::V6(v6) => v6.is_unique_local(),
            })
            .map(|ip| ipnet::IpNet::from(*ip).to_string())
            .collect()
    }

    pub fn configure(&self, config: &mut Value) -> Result<()> {
        let hosts = self.local_hosts();
        if hosts.is_empty() {
            return Ok(());
        }
        let tun = config["inbounds"]
            .as_array_mut()
            .context("Missing inbounds")?
            .iter_mut()
            .find(|item| item["tag"] == "tun-in")
            .context("Missing TUN")?;
        tun["settings"]["autoSystemRoutingTable"]
            .as_array_mut()
            .context("Missing TUN routes")?
            .extend(hosts.iter().map(|host| json!(host)));
        // A host route covers every port. Only DNS goes to the DNS handler.
        // Reach the router itself through Xray's physical-interface-bound direct outbound.
        let rules = config["routing"]["rules"]
            .as_array_mut()
            .context("Missing rules")?;
        let dns = rules
            .iter()
            .position(|rule| rule["outboundTag"] == "dns-out")
            .context("Missing DNS interception rule")?;
        rules.insert(
            dns + 1,
            json!({"type":"field","inboundTag":["tun-in"],"ip":hosts,"outboundTag":"direct"}),
        );
        Ok(())
    }

    pub fn verify_routes(&self, interface: &str) -> Result<()> {
        for address in &self.0 {
            let route = route_to(*address)?;
            if field(&route, "interface:") != Some(interface) {
                bail!(Diagnostic(
                    "A DNS server is outside the VPN route. Check local network routes and other VPNs. System DNS was left unchanged."
                ))
            }
        }
        Ok(())
    }

    // Send an ordinary address query through the actual resolver route, not SOCKS.
    // Use the preflight host so this adds no third-party test destination.
    pub fn probe(&self, url: &url::Url, ipv6: bool) -> Result<()> {
        let host = url.domain().unwrap_or("example.com").trim_end_matches('.');
        let mut packet = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let id = (unsafe { libc::arc4random() } as u16).to_be_bytes();
        packet[..2].copy_from_slice(&id);
        for part in host.split('.') {
            ensure!((1..=63).contains(&part.len()), "Invalid DNS label");
            packet.push(part.len() as u8);
            packet.extend_from_slice(part.as_bytes());
        }
        ensure!(packet.len() <= 266, "Invalid DNS name");
        packet.extend_from_slice(&[0, 0, if ipv6 { 28 } else { 1 }, 0, 1]);
        let address = self.0.first().context("Missing resolver")?;
        let socket = UdpSocket::bind(if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.connect((*address, 53))?;
        socket.send(&packet)?;
        let mut response = [0; 4096];
        let n = socket.recv(&mut response)?;
        ensure!(
            n > packet.len()
                && response[..2] == id
                && response[2] & 0xfa == 0x80
                && response[3] & 15 == 0
                && response[4..6] == [0, 1]
                && response[6..8] != [0, 0]
                && response[12..packet.len()].eq_ignore_ascii_case(&packet[12..]),
            "DNS probe received no usable address"
        );
        Ok(())
    }
}

fn route_to(address: IpAddr) -> Result<String> {
    let family = if address.is_ipv4() { "-inet" } else { "-inet6" };
    let result = command_output(
        Command::new("/sbin/route").args(["-n", "get", family, &address.to_string()]),
        Duration::from_secs(2),
        8192,
    )?;
    ensure!(result.success, "Cannot inspect route");
    Ok(String::from_utf8(result.stdout)?)
}

fn field<'a>(output: &'a str, key: &str) -> Option<&'a str> {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix(key).map(str::trim))
}

pub(crate) fn tunnel_interface() -> Result<Option<String>> {
    // Read-only routing lookup, no packets sent. Independent of system DNS.
    let route = route_to(Ipv4Addr::new(192, 0, 2, 1).into())?;
    let name = field(&route, "interface:").context("Missing route interface")?;
    Ok((field(&route, "gateway:") == Some("172.28.0.1")
        && name
            .strip_prefix("utun")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
    .then(|| name.to_owned()))
}
