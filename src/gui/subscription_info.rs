use super::{models::Subscription, preferences};
use std::{collections::BTreeMap, path::Path};

const SETTINGS_KEY: &str = "subscription_fields";
const MAX_TIMESTAMP: u64 = 253_402_300_799;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ServerCount,
    Traffic,
    Expiry,
    Updated,
    Message,
    ProviderName,
    RefreshInterval,
    RecommendedInterval,
    Website,
    Support,
    AnnouncementLink,
    Skipped,
}

impl Field {
    pub const ALL: [Self; 12] = [
        Self::ServerCount,
        Self::Traffic,
        Self::Expiry,
        Self::Updated,
        Self::Message,
        Self::ProviderName,
        Self::RefreshInterval,
        Self::RecommendedInterval,
        Self::Website,
        Self::Support,
        Self::AnnouncementLink,
        Self::Skipped,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::ServerCount => "server_count",
            Self::Traffic => "traffic",
            Self::Expiry => "expiry",
            Self::Updated => "updated",
            Self::Message => "message",
            Self::ProviderName => "provider_name",
            Self::RefreshInterval => "refresh_interval",
            Self::RecommendedInterval => "recommended_interval",
            Self::Website => "website",
            Self::Support => "support",
            Self::AnnouncementLink => "announcement_link",
            Self::Skipped => "skipped",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ServerCount => "Server count",
            Self::Traffic => "Traffic usage",
            Self::Expiry => "Expires",
            Self::Updated => "Last refreshed",
            Self::Message => "Provider message",
            Self::ProviderName => "Provider name",
            Self::RefreshInterval => "Refresh interval",
            Self::RecommendedInterval => "Provider refresh interval",
            Self::Website => "Website",
            Self::Support => "Support",
            Self::AnnouncementLink => "Announcement link",
            Self::Skipped => "Unsupported servers",
        }
    }

    fn default_visible(self) -> bool {
        matches!(
            self,
            Self::ServerCount | Self::Traffic | Self::Expiry | Self::Updated
        )
    }
}

/// Local presentation preferences; changing them never modifies the VPN profile.
/// Unknown field keys survive a save, so newer versions can add display options.
#[derive(Clone, Default)]
pub struct DisplayPreferences {
    fields: BTreeMap<String, bool>,
}

impl DisplayPreferences {
    pub fn load(home: &Path) -> Result<Self, String> {
        let settings = preferences::read(home)?;
        let Some(value) = settings.get(SETTINGS_KEY) else {
            return Ok(Self::default());
        };
        let fields = serde_json::from_value(value.clone())
            .map_err(|_| "Subscription display settings are invalid.".to_string())?;
        Ok(Self { fields })
    }

    pub fn enabled(&self, field: Field) -> bool {
        self.fields
            .get(field.key())
            .copied()
            .unwrap_or_else(|| field.default_visible())
    }

    pub fn set(&mut self, home: &Path, field: Field, visible: bool) -> Result<(), String> {
        self.persist(home, |fields| {
            fields.insert(field.key().into(), visible);
        })
    }

    pub fn set_all(&mut self, home: &Path, visible: bool) -> Result<(), String> {
        self.persist(home, |fields| {
            for field in Field::ALL {
                fields.insert(field.key().into(), visible);
            }
        })
    }

    fn persist(
        &mut self,
        home: &Path,
        change: impl FnOnce(&mut BTreeMap<String, bool>),
    ) -> Result<(), String> {
        self.fields = preferences::update(home, |settings| {
            // Merge into the current file, not this window's cached preferences.
            let mut fields = match settings.get(SETTINGS_KEY) {
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| "Subscription display settings are invalid.".to_string())?,
                None => BTreeMap::new(),
            };
            change(&mut fields);
            let value = serde_json::to_value(&fields)
                .map_err(|_| "Subscription display settings could not be encoded.".to_string())?;
            settings.insert(SETTINGS_KEY.into(), value);
            Ok(fields)
        })?;
        Ok(())
    }
}

/// Returns only information actually supplied by the provider or known locally.
/// Missing quotas and dates must not be presented as unlimited subscriptions.
pub fn value(field: Field, sub: &Subscription) -> Option<String> {
    let metadata = &sub.metadata;
    match field {
        Field::ServerCount => Some(format!("{} servers", sub.nodes.len())),
        Field::Traffic => traffic(metadata.upload, metadata.download, metadata.total),
        Field::Expiry => expiry(metadata.expire?),
        Field::Updated => {
            if !sub.updated.is_finite() || sub.updated <= 0. || sub.updated > MAX_TIMESTAMP as f64 {
                return None;
            }
            Some(format!(
                "{} · {}",
                local_date_time(sub.updated as u64)?,
                super::updated_label(sub.updated)
            ))
        }
        Field::Message => text(metadata.announce.as_deref()),
        Field::ProviderName => text(metadata.title.as_deref()),
        Field::RefreshInterval => interval(sub.interval),
        Field::RecommendedInterval => interval(metadata.provider_interval?),
        Field::Website => text(metadata.web_page_url.as_deref()),
        Field::Support => text(metadata.support_url.as_deref()),
        Field::AnnouncementLink => text(metadata.announce_url.as_deref()),
        Field::Skipped => Some(format!("{} skipped", sub.skipped)),
    }
}

fn text(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn traffic(upload: Option<u64>, download: Option<u64>, total: Option<u64>) -> Option<String> {
    let usage = match (upload, download) {
        (Some(upload), Some(download)) => Some(format!(
            "{} used",
            bytes(u128::from(upload) + u128::from(download))
        )),
        (Some(upload), None) => Some(format!("{} uploaded", bytes(u128::from(upload)))),
        (None, Some(download)) => Some(format!("{} downloaded", bytes(u128::from(download)))),
        (None, None) => None,
    };
    let quota = total.map(|total| {
        if total == 0 {
            "Unlimited traffic".to_string()
        } else {
            format!("{} limit", bytes(u128::from(total)))
        }
    });
    match (usage, quota) {
        (Some(usage), Some(quota)) => Some(format!("{usage} / {quota}")),
        (Some(usage), None) => Some(format!("{usage} · limit not provided")),
        (None, quota) => quota,
    }
}

fn bytes(amount: u128) -> String {
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if amount < 1024 {
        return format!("{amount} B");
    }
    let mut unit = 0;
    let mut scaled = amount as f64;
    while scaled >= 1024. && unit < UNITS.len() - 1 {
        scaled /= 1024.;
        unit += 1;
    }
    format!("{scaled:.1} {}", UNITS[unit])
}

fn interval(seconds: u64) -> Option<String> {
    if seconds == 0 {
        return None;
    }
    for (unit, label) in [
        (86_400, "day"),
        (3600, "hour"),
        (60, "minute"),
        (1, "second"),
    ] {
        if seconds.is_multiple_of(unit) {
            let count = seconds / unit;
            return Some(format!(
                "Every {count} {label}{}",
                if count == 1 { "" } else { "s" }
            ));
        }
    }
    unreachable!("every interval is divisible by one second")
}

fn expiry(timestamp: u64) -> Option<String> {
    if timestamp == 0 {
        return Some("No expiry".into());
    }
    let date = local_date_time(timestamp)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let remaining = timestamp.saturating_sub(now);
    let status = if timestamp <= now {
        "Expired".into()
    } else if remaining < 86_400 {
        "Less than 1 day left".into()
    } else {
        let days = remaining / 86_400;
        format!("{days} day{} left", if days == 1 { "" } else { "s" })
    };
    Some(format!("{date} · {status}"))
}

fn local_date_time(timestamp: u64) -> Option<String> {
    if timestamp > MAX_TIMESTAMP {
        return None;
    }
    let timestamp: libc::time_t = timestamp.try_into().ok()?;
    let mut result = std::mem::MaybeUninit::<libc::tm>::uninit();
    // localtime_r writes the caller-owned result and does not share libc's static buffer.
    if unsafe { libc::localtime_r(&timestamp, result.as_mut_ptr()) }.is_null() {
        return None;
    }
    let result = unsafe { result.assume_init() };
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        result.tm_year + 1900,
        result.tm_mon + 1,
        result.tm_mday,
        result.tm_hour,
        result.tm_min
    ))
}
