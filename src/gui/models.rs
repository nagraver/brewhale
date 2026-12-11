use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use brewhale::PROTOCOL_VERSION;

#[derive(Clone, Debug, Deserialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub protocol: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub security: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Subscription {
    #[serde(default)]
    pub skipped: usize,
    pub key: Option<String>,
    pub name: String,
    pub nodes: Vec<Server>,
    pub updated: f64,
    #[serde(default)]
    pub interval: u64,
    #[serde(default)]
    pub metadata: brewhale::model::SubscriptionMetadata,
}

impl Subscription {
    pub fn command_name(&self) -> &str {
        self.key.as_deref().unwrap_or(&self.name)
    }
}

// Deliberately excludes Debug: the private URL is loaded only for edit/copy.
#[derive(Clone, Deserialize, Serialize)]
pub struct SubscriptionDetails {
    pub name: String,
    pub url: String,
    pub interval: u64,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RouteRule {
    pub kind: String,
    pub value: String,
    pub action: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Preset {
    pub key: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub count: usize,
}

impl Preset {
    pub fn command_name(&self) -> &str {
        self.key.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Connection {
    pub state: String,
    pub installed: Option<bool>,
    pub error: Option<String>,
    pub applied_selected: Option<String>,
    pub connection_state: Option<String>,
    #[serde(default)]
    pub helper_update_required: bool,
}

impl Connection {
    pub fn active(&self) -> bool {
        matches!(self.state.as_str(), "on" | "starting")
            || self.connection_state.as_deref() == Some("stopping")
    }

    pub fn can_disconnect(&self) -> bool {
        self.active() || (self.state == "unknown" && self.installed == Some(true))
    }

    pub fn title(&self) -> &'static str {
        match self.connection_state.as_deref() {
            Some("stopping") => "Disconnecting",
            Some("failed") => "Connection failed",
            _ => match self.state.as_str() {
                "on" => "Connected",
                "off" => "Disconnected",
                "starting" => "Connecting",
                _ => "Status unavailable",
            },
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub url: String,
    pub interval: u64,
    pub redacted: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Snapshot {
    pub protocol: u32,
    pub version: String,
    pub home: String,
    pub selected: String,
    #[serde(rename = "serverName")]
    pub server_name: String,
    #[serde(rename = "desiredServerName")]
    pub desired_server_name: Option<String>,
    #[serde(rename = "defaultRoute")]
    pub default_route: String,
    pub nodes: Vec<Server>,
    pub subscriptions: Vec<Subscription>,
    pub rules: Vec<RouteRule>,
    pub presets: Vec<Preset>,
    pub dns: BTreeMap<String, String>,
    #[serde(rename = "dnsRedacted")]
    pub dns_redacted: Option<bool>,
    pub geodata: Option<BTreeMap<String, Asset>>,
    pub tun: Connection,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LatencyResult {
    pub id: String,
    pub milliseconds: u64,
    pub error: Option<String>,
}

#[derive(Deserialize)]
pub struct ControllerStatus {
    pub protocol: u32,
    pub ready: bool,
}
