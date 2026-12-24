use crate::{
    model::{State, SubscriptionMetadata},
    service,
    store::Store,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;

pub fn build(home: &Path) -> Result<Value> {
    let store = Store::new(home)?;
    let state = store.read()?;
    let tun = service::snapshot(&store.home)?;
    Ok(from_state(&store.home, &state, tun))
}

/// Source locations are editable, but query tokens and userinfo never cross into UI state.
pub fn display_source(source: &str) -> String {
    if let Ok(mut url) = url::Url::parse(source)
        && matches!(url.scheme(), "https" | "http")
    {
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return url.to_string();
    }
    source.to_owned()
}

fn display_subscription_metadata(metadata: &SubscriptionMetadata) -> SubscriptionMetadata {
    let mut metadata = metadata.clone();
    for link in [
        &mut metadata.support_url,
        &mut metadata.web_page_url,
        &mut metadata.announce_url,
    ] {
        *link = link.as_deref().and_then(|raw| {
            let url = url::Url::parse(raw).ok()?;
            (matches!(url.scheme(), "https" | "http") && url.host_str().is_some())
                .then(|| display_source(raw))
        });
    }
    metadata
}

/// Only fixed, nonsecret labels enter the UI; never forward stream settings.
fn connection_labels(outbound: &Value) -> (&'static str, &'static str) {
    match outbound["type"].as_str() {
        Some("shadowsocks") => {
            let cipher = match outbound["method"].as_str() {
                Some("aes-128-gcm") => "AES-128-GCM",
                Some("aes-256-gcm") => "AES-256-GCM",
                Some("chacha20-ietf-poly1305") => "ChaCha20-Poly1305",
                Some("xchacha20-ietf-poly1305") => "XChaCha20-Poly1305",
                Some("2022-blake3-aes-128-gcm") => "2022 AES-128-GCM",
                Some("2022-blake3-aes-256-gcm") => "2022 AES-256-GCM",
                Some("2022-blake3-chacha20-poly1305") => "2022 ChaCha20-Poly1305",
                _ => "Unknown",
            };
            return ("TCP/UDP", cipher);
        }
        Some("vless" | "trojan") => {}
        _ => return ("Unknown", "Unknown"),
    }
    let transport = match outbound.get("transport") {
        None => "TCP",
        Some(value) => match value["type"].as_str() {
            Some("ws") => "WebSocket",
            Some("grpc") => "gRPC",
            Some("httpupgrade") => "HTTP Upgrade",
            _ => "Unknown",
        },
    };
    let security = match outbound.get("tls") {
        None => "None",
        Some(tls) if tls["enabled"] == true => match tls.get("reality") {
            Some(reality) if reality["enabled"] == true => "REALITY",
            None => "TLS",
            _ => "Unknown",
        },
        _ => "Unknown",
    };
    let security = match (security, outbound["flow"].as_str()) {
        ("REALITY", Some("xtls-rprx-vision")) => "REALITY · Vision",
        ("TLS", Some("xtls-rprx-vision")) => "TLS · Vision",
        _ => security,
    };
    (transport, security)
}

pub fn from_state(home: &Path, state: &State, mut tun: Value) -> Value {
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    let mut subscriptions = Vec::new();
    let mut desired = "Automatic".to_owned();
    for (name, sub) in &state.subscriptions {
        let mut local = HashSet::new();
        let mut sub_nodes = Vec::new();
        for node in &sub.nodes {
            let (transport, security) = connection_labels(&node.outbound);
            let public = json!({"id":node.id,"name":crate::profiles::clean(&node.name),"subscription":crate::profiles::clean(name),"protocol":node.outbound.get("type").and_then(Value::as_str).unwrap_or(""),"transport":transport,"security":security});
            if local.insert(&node.id) {
                sub_nodes.push(public.clone());
            }
            if seen.insert(&node.id) {
                nodes.push(public);
            }
            if node.id == state.selected {
                desired = crate::profiles::clean(&node.name);
            }
        }
        subscriptions.push(json!({"key":name,"name":crate::profiles::clean(name),"count":sub_nodes.len(),"skipped":sub.skipped,"nodes":sub_nodes,"interval":sub.interval,"updated":sub.updated,"metadata":display_subscription_metadata(&sub.metadata)}));
    }
    let presets: Vec<_> = state.presets.iter().map(|(name, preset)|json!({"key":name,"name":crate::profiles::clean(name),"source":display_source(&preset.source),"enabled":preset.enabled,"count":preset.rules.len(),"interval":preset.interval})).collect();
    let geodata: serde_json::Map<_, _> = state.geodata.iter().map(|(kind, asset)|{
        let source = display_source(&asset.url);
        (kind.clone(), json!({"url":source,"redacted":source != asset.url,"sha256":asset.sha256,"updated":asset.updated,"interval":asset.interval}))
    }).collect();
    let mut dns = json!({"direct":"https://1.1.1.1/dns-query","proxy":"https://1.1.1.1/dns-query","strategy":"UseIP"});
    let mut dns_redacted = false;
    for (key, value) in &state.dns {
        if matches!(key.as_str(), "direct" | "proxy") {
            let public = display_source(value);
            dns_redacted |= public != *value;
            dns[key] = json!(public);
        } else if key == "strategy" {
            dns[key] = json!(crate::profiles::clean(value));
        }
    }
    if let Some(name) = tun["server"]["name"].as_str() {
        let name = crate::profiles::clean(name);
        tun["server"]["name"] = json!(name);
    }
    // Older controllers could briefly report the previous server alongside
    // a new applied ID. Never label that endpoint as the active selection.
    let active = matches!(tun["state"].as_str(), Some("on" | "starting"));
    let actual = tun["server"]["name"].as_str().filter(|v| !v.is_empty());
    let server_name = match tun["applied_selected"].as_str().filter(|_| active) {
        Some("auto") if tun["server"]["automatic"] == true => actual
            .map(|name| format!("Automatic — {name}"))
            .unwrap_or_else(|| "Automatic".into()),
        Some("auto") => "Automatic".into(),
        Some(id) => nodes
            .iter()
            .find(|node| node["id"] == id)
            .and_then(|node| node["name"].as_str())
            .or_else(|| actual.filter(|_| tun["server"]["id"] == id))
            .unwrap_or("Server unavailable")
            .to_owned(),
        None if tun["state"] == "on" => actual.unwrap_or("Server unavailable").to_owned(),
        None => desired.clone(),
    };
    // Keep unavailable IDs in the profile in case the subscription restores
    // them. The UI only offers currently selectable nodes, never a wider pool.
    let mut auto_select = state.auto_select.clone();
    if let Some(ids) = &mut auto_select.servers {
        ids.retain(|id| seen.contains(id));
    }
    json!({
        "protocol":crate::PROTOCOL_VERSION, "version":crate::VERSION, "home":home,
        "selected": state.selected, "autoSelect": auto_select,
        "serverName":server_name, "desiredServerName":desired, "defaultRoute":state.default_route,
        "nodes":nodes, "subscriptions":subscriptions, "rules":state.rules, "presets":presets,
        "dns":dns, "dnsRedacted":dns_redacted, "geodata":geodata, "tun":tun
    })
}
