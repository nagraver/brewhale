//! Persisted compatibility model. Secret-bearing fields never enter UI DTOs.
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub outbound: Value,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Subscription {
    pub url: String,
    pub interval: u64,
    pub updated: f64,
    pub nodes: Vec<Node>,
    pub title: String,
    pub skipped: usize,
    pub metadata: SubscriptionMetadata,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Optional provider facts, kept separately from local refresh settings.
/// A missing numeric field is unknown; an explicit zero is retained.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SubscriptionMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// Unix seconds. Some providers use zero for an unlimited subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire: Option<u64>,
    /// The provider's recommended refresh interval, converted to seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_interval: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announce: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub support_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_page_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announce_url: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub kind: String,
    pub value: String,
    pub action: String,
}

#[derive(Serialize, Deserialize)]
pub struct RuleEdit {
    pub original: Rule,
    pub replacement: Rule,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Preset {
    pub source: String,
    pub interval: u64,
    pub updated: f64,
    pub enabled: bool,
    pub rules: Vec<Rule>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            source: String::new(),
            interval: 43200,
            updated: 0.0,
            enabled: true,
            rules: Vec::new(),
            extra: Map::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
    pub updated: f64,
    pub interval: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoSelect {
    /// Only an explicit null includes future subscription nodes. A missing
    /// field, an empty list or stale IDs must never widen a restricted pool.
    #[serde(deserialize_with = "Option::deserialize")]
    pub servers: Option<Vec<String>>,
    pub interval: u64,
}

impl Default for AutoSelect {
    fn default() -> Self {
        Self {
            servers: None,
            interval: 60,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub subscriptions: IndexMap<String, Subscription>,
    pub rules: Vec<Rule>,
    pub selected: String,
    pub auto_select: AutoSelect,
    /// Distinguishes two explicit attempts to switch to the same server.
    pub selection_revision: u64,
    #[serde(rename = "default")]
    pub default_route: String,
    pub test_url: String,
    pub presets: IndexMap<String, Preset>,
    pub geodata: IndexMap<String, Asset>,
    pub dns: IndexMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            subscriptions: IndexMap::new(),
            rules: Vec::new(),
            selected: "auto".into(),
            auto_select: AutoSelect::default(),
            selection_revision: 0,
            default_route: "proxy".into(),
            test_url: "https://www.gstatic.com/generate_204".into(),
            presets: IndexMap::new(),
            geodata: IndexMap::new(),
            dns: IndexMap::new(),
            extra: Map::new(),
        }
    }
}

impl State {
    pub(crate) fn custom_auto(&self) -> bool {
        self.selected == "auto" && self.auto_select != AutoSelect::default()
    }

    /// Use the same candidate set before hostname resolution and for Xray.
    /// Manual selection is independent of the automatic allow-list.
    pub(crate) fn candidate_filter(&self) -> impl Fn(&Node) -> bool {
        let allowed = self
            .auto_select
            .servers
            .as_ref()
            .map(|ids| ids.iter().map(String::as_str).collect::<HashSet<_>>());
        move |node| {
            if self.selected == "auto" {
                allowed
                    .as_ref()
                    .is_none_or(|ids| ids.contains(node.id.as_str()))
            } else {
                node.id == self.selected
            }
        }
    }

    pub fn nodes(&self) -> Vec<Node> {
        let mut seen = HashSet::new();
        self.subscriptions
            .values()
            .flat_map(|s| &s.nodes)
            .filter(|n| seen.insert(n.id.clone()))
            .cloned()
            .collect()
    }
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
