use crate::{
    config, latency,
    model::{AutoSelect, RuleEdit, State, Subscription},
    runtime, service, snapshot, sources,
    store::Store,
};
use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, Parser, Subcommand};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn default_home() -> PathBuf {
    if let Some(path) = std::env::var_os("BREWHALE_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(path);
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/brewhale")
}
#[derive(Parser)]
#[command(name="brewhale", version=crate::VERSION, about="Brewhale VPN — manage settings in the macOS application")]
struct PublicArgs {
    #[arg(long, global=true, default_value_os_t=default_home())]
    home: PathBuf,
    #[command(subcommand)]
    command: Option<PublicCommand>,
}
#[derive(Subcommand)]
enum PublicCommand {
    Up,
    Down,
    Status,
}
#[derive(Parser)]
#[command(name="brewhale-helper", version=crate::VERSION, about="Brewhale internal application helper")]
struct HelperArgs {
    #[arg(long, global=true, default_value_os_t=default_home())]
    home: PathBuf,
    #[arg(long, global = true)]
    core: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<HelperCommand>,
}
#[derive(Subcommand)]
enum HelperCommand {
    Snapshot,
    Nodes,
    Use {
        id: String,
    },
    AutoSelect,
    Default {
        route: String,
    },
    #[command(subcommand)]
    Sub(SubscriptionCommand),
    #[command(subcommand)]
    Rule(RuleCommand),
    RuleRemoveMatch {
        kind: String,
        value: String,
        action: String,
    },
    #[command(subcommand)]
    Preset(PresetCommand),
    #[command(subcommand)]
    Dns(DnsCommand),
    #[command(subcommand)]
    Geodata(GeodataCommand),
    Latency {
        #[arg(long)]
        subscription: Option<String>,
        #[arg(long)]
        server: Option<String>,
    },
    ControllerStatus,
    Control {
        action: String,
    },
    #[command(name = "tun", subcommand)]
    Tun(TunnelCommand),
    #[command(name = "_tun", hide = true, subcommand)]
    InternalTun(TunnelCommand),
    #[command(name = "_controller-install", hide = true)]
    ControllerInstall,
    #[command(name = "_controller", hide = true)]
    Controller {
        #[arg(long)]
        owner: u32,
    },
    #[command(name = "_runtime", hide = true)]
    Runtime {
        #[arg(long)]
        owner: u32,
        #[arg(long)]
        runtime: PathBuf,
    },
    #[command(name = "_refresh", hide = true)]
    Refresh {
        #[arg(long)]
        owner: u32,
    },
    #[command(name = "_engine", hide = true)]
    Engine {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        assets: PathBuf,
    },
}
#[derive(Subcommand)]
enum SubscriptionCommand {
    List,
    Show {
        name: String,
    },
    Edit {
        name: String,
    },
    Add {
        name: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long, default_value_t = 43200)]
        interval: u64,
    },
    Update {
        name: Option<String>,
    },
    Remove {
        name: String,
    },
}
#[derive(Subcommand)]
enum RuleCommand {
    List,
    Add {
        kind: String,
        value: String,
        action: String,
    },
    Edit {
        index: usize,
    },
    Remove {
        index: usize,
    },
}
#[derive(Subcommand)]
enum PresetCommand {
    List,
    Add {
        name: String,
        source: String,
        #[arg(long, default_value_t = 43200)]
        interval: u64,
    },
    Show {
        name: String,
    },
    Update {
        name: Option<String>,
    },
    Remove {
        name: String,
    },
    Enable {
        name: String,
    },
    Disable {
        name: String,
    },
}
#[derive(Subcommand)]
enum DnsCommand {
    Show,
    Set(DnsOptions),
}
#[derive(Args)]
struct DnsOptions {
    #[arg(long)]
    direct: Option<String>,
    #[arg(long)]
    proxy: Option<String>,
    #[arg(long)]
    strategy: Option<String>,
}
#[derive(Subcommand)]
enum GeodataCommand {
    Status,
    Update {
        #[arg(long)]
        geoip_url: Option<String>,
        #[arg(long)]
        geosite_url: Option<String>,
        #[arg(long)]
        interval: Option<u64>,
    },
}
#[derive(Subcommand)]
enum TunnelCommand {
    Up,
    Down,
    Restart,
    Status,
    Install,
    Uninstall,
    Recover,
}
impl TunnelCommand {
    fn action(&self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Restart => "restart",
            Self::Status => "status",
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Recover => "recover",
        }
    }
}

fn output(value: &impl serde::Serialize) -> Result<()> {
    let stdout = io::stdout();
    let mut writer = stdout.lock();
    serde_json::to_writer_pretty(&mut writer, value)?;
    writeln!(writer)?;
    Ok(())
}
fn helper_path() -> Result<PathBuf> {
    let executable = std::env::current_exe()?.canonicalize()?;
    let directory = executable
        .parent()
        .context("Application directory unavailable")?;
    for path in [
        directory.join("brewhale-helper"),
        directory.join("../MacOS/brewhale-helper"),
    ] {
        if path.is_file() {
            return Ok(path.canonicalize()?);
        }
    }
    bail!("Brewhale helper is missing; reinstall the application")
}
pub fn public_main() -> Result<()> {
    let args = PublicArgs::parse();
    let Some(command) = args.command else {
        PublicArgs::command().print_help()?;
        println!();
        return Ok(());
    };
    crate::store::validate_profile_location(&args.home)?;
    let action = match command {
        PublicCommand::Up => Some("up"),
        PublicCommand::Down => Some("down"),
        PublicCommand::Status => None,
    };
    if let Some(action) = action {
        let status = Command::new(helper_path()?)
            .arg("--home")
            .arg(&args.home)
            .args(["tun", action])
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .status()?;
        if !status.success() {
            bail!("Could not {action} VPN; see the message above");
        }
    }
    let snapshot = snapshot::build(&args.home)?;
    println!(
        "VPN: {}\nServer: {}",
        snapshot["tun"]["state"].as_str().unwrap_or("unknown"),
        snapshot["serverName"].as_str().unwrap_or("Unavailable")
    );
    if let Some(version) = snapshot["tun"]["helper_version"].as_str() {
        let note = if snapshot["tun"]["helper_update_required"] == true {
            " (update on next connection)"
        } else {
            ""
        };
        println!("System service: {version}{note}");
    }
    if let Some(error) = snapshot["tun"]["error"]
        .as_str()
        .filter(|error| !error.is_empty())
    {
        println!("Details: {error}");
    }
    Ok(())
}
fn controller_action(
    home: &Path,
    core: Option<&Path>,
    action: &str,
    bootstrap: bool,
) -> Result<Value> {
    if bootstrap && service::installation_required(home, action)? {
        let mut command = Command::new("/usr/bin/sudo");
        command
            .arg(std::env::current_exe()?)
            .arg("--home")
            .arg(home);
        if let Some(core) = core {
            command.arg("--core").arg(core);
        }
        if !command
            .arg("_controller-install")
            .status()
            .context("Could not request system helper authorization")?
            .success()
        {
            bail!("System helper installation or upgrade was not approved");
        }
    }
    service::controller_call(
        home,
        if bootstrap && action == "install" {
            "status"
        } else {
            action
        },
    )
}
fn validate_candidate(
    store: &Store,
    core: Option<&Path>,
    before: &State,
    candidate: &State,
) -> Result<()> {
    config::validate_state(candidate)?;
    if candidate.auto_select != before.auto_select || candidate.custom_auto() {
        let status = service::snapshot(&store.home)?;
        validate_auto_change(before, candidate, &status)?;
    }
    if !before.nodes().is_empty()
        && candidate.nodes().is_empty()
        && service::snapshot(&store.home)?["state"].as_str() != Some("off")
    {
        bail!("Disconnect the VPN before removing the last subscription");
    }
    let mut validation = candidate.clone();
    if validation.nodes().is_empty() {
        let node =
            crate::profiles::parse_uri("trojan://validation@127.0.0.1:1?security=tls#Validation")?;
        validation.selected = node.id.clone();
        validation.subscriptions.insert(
            "validation".into(),
            Subscription {
                nodes: vec![node],
                interval: 43200,
                ..Default::default()
            },
        );
    }
    runtime::validate_config(
        &service::core_path(core)?,
        &store.home,
        &validation,
        "proxy",
        2080,
    )
}
fn validate_auto_change(before: &State, candidate: &State, status: &Value) -> Result<()> {
    // A previous helper can start while this change is being validated. It
    // watches the profile directly and would silently use every server.
    let uninstalled = status["state"] == "off" && status["installed"] == false;
    if candidate.custom_auto() && !uninstalled && status["auto_update_required"] != false {
        bail!(service::AUTO_UPDATE_MESSAGE);
    }
    if status["state"] == "off" {
        return Ok(());
    }
    if candidate.auto_select != before.auto_select
        && (status["state"] != "on"
            || before.selected == "auto"
            || status["applied_selected"]
                .as_str()
                .is_none_or(|id| id == "auto"))
    {
        bail!("Choose a manual server or disconnect before changing Auto select settings.");
    }
    Ok(())
}

fn read_auto_select(input: impl Read, state: &State) -> Result<AutoSelect> {
    // Up to 20,000 compact 16-character IDs plus JSON framing.
    const LIMIT: u64 = 512 * 1024;
    let mut bytes = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        bail!("Auto select settings are too large");
    }
    let settings: AutoSelect = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Invalid Auto select settings"))?;
    if let Some(ids) = &settings.servers {
        let available: std::collections::HashSet<_> = state
            .subscriptions
            .values()
            .flat_map(|sub| sub.nodes.iter().map(|node| node.id.as_str()))
            .collect();
        if ids.iter().any(|id| !available.contains(id.as_str())) {
            bail!("A server is no longer available. Refresh Auto select and try again.");
        }
    }
    Ok(settings)
}

fn commit(store: &Store, core: Option<&Path>, before: State, candidate: State) -> Result<()> {
    save_candidate(store, core, before, candidate)?;
    println!("Saved. The running service applies changes automatically.");
    Ok(())
}
fn save_candidate(
    store: &Store,
    core: Option<&Path>,
    before: State,
    candidate: State,
) -> Result<()> {
    validate_candidate(store, core, &before, &candidate)?;
    let revision = serde_json::to_vec(&before)?;
    store.update(|current| {
        if serde_json::to_vec(current)? != revision {
            bail!("Profile changed during this operation; refresh and try again");
        }
        *current = candidate;
        Ok(())
    })
}

fn select_server(store: &Store, core: Option<&Path>, before: State, id: String) -> Result<()> {
    if id != "auto" && !before.nodes().iter().any(|node| node.id == id) {
        bail!("Unknown node ID");
    }
    let status = service::snapshot(&store.home)?;
    let connected = match status["state"].as_str() {
        Some("off") => false,
        Some("on") => true,
        Some("starting") => bail!("Wait for the current connection change to finish."),
        _ => bail!("Unable to verify the VPN state. Refresh and try again."),
    };
    if before.selected == id && (!connected || status["applied_selected"] == id) {
        return Ok(());
    }
    if connected && status["switch_update_required"] == true {
        bail!(
            "To switch servers while connected, disconnect once and choose Settings > Update service."
        );
    }
    let mut candidate = before.clone();
    let revision = before.selection_revision.wrapping_add(1);
    candidate.selection_revision = revision;
    candidate.selected = id.clone();
    save_candidate(store, core, before, candidate)?;
    if connected {
        // The worker is the sole owner of the tunnel. Never issue an up/restart
        // here: a concurrent Disconnect must win, including during preflight.
        await_selection(store, &id, revision, || service::snapshot(&store.home))?;
    }
    Ok(())
}

fn await_selection(
    store: &Store,
    id: &str,
    revision: u64,
    mut status: impl FnMut() -> Result<Value>,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let tun = status()?;
        match tun["connection_state"].as_str() {
            Some("stopped" | "failed") => {
                if let Some(message) = tun["error"].as_str() {
                    bail!("{message}")
                }
                if tun["connection_state"] == "failed" {
                    bail!("Could not confirm the server switch. Check the VPN status.")
                }
                return Ok(());
            }
            Some("connected") if tun["selection_revision"] == revision => {
                let active = tun["applied_selected"]
                    .as_str()
                    .context("Missing active server")?;
                if active == id {
                    return Ok(());
                }
                // Roll back only our own choice, as the profile owner. A newer
                // click or subscription refresh must never be overwritten.
                store.update(|current| {
                    if current.selection_revision != revision || current.selected != id {
                        bail!("The server selection has changed.");
                    }
                    if active != "auto" && !current.nodes().iter().any(|node| node.id == active) {
                        bail!("The active server is no longer in the subscription.");
                    }
                    current.selected = active.to_owned();
                    current.selection_revision = revision.wrapping_add(1);
                    Ok(())
                })?;
                bail!(
                    "Server switch failed. The previous connection is active. Select a server to try again."
                );
            }
            Some("connected" | "starting" | "stopping") => (),
            _ => bail!("Could not confirm the server switch. Check the VPN status."),
        }
        if tun["selection_revision"]
            .as_u64()
            .is_some_and(|seen| seen > revision)
        {
            bail!("The server selection has changed.");
        }
        if Instant::now() >= deadline {
            bail!("The VPN has not confirmed the server switch. Check the connection status.");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}
fn read_private_url() -> Result<String> {
    let mut input = String::new();
    io::stdin().lock().take(16_385).read_line(&mut input)?;
    if input.len() > 16_384 {
        bail!("Subscription URL is too long");
    }
    let input = input.trim().to_owned();
    if input.is_empty() {
        bail!("Subscription URL is required");
    }
    Ok(input)
}
fn valid_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
        bail!("Enter a nonempty name without control characters");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubscriptionEdit {
    name: String,
    url: String,
    interval: u64,
    revision: String,
}

fn subscription_revision(name: &str, subscription: &Subscription) -> Result<String> {
    // Include metadata only: automatic refresh must not invalidate an open form.
    let bytes = serde_json::to_vec(&(name, &subscription.url, subscription.interval))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn subscription_details(state: &State, name: &str) -> Result<Value> {
    let subscription = state
        .subscriptions
        .get(name)
        .context("Unknown subscription")?;
    Ok(json!({
        "name": name,
        "url": subscription.url,
        "interval": subscription.interval,
        "revision": subscription_revision(name, subscription)?
    }))
}

fn read_subscription_edit(input: impl Read) -> Result<SubscriptionEdit> {
    let mut bytes = Vec::new();
    input
        .take(32_769)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Could not read subscription editor data"))?;
    if bytes.len() > 32_768 {
        bail!("Subscription editor data is too large");
    }
    // JSON parser diagnostics can quote field values. Keep the error private.
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid subscription editor data"))
}

fn subscription_url(raw: &str) -> Result<url::Url> {
    if raw.len() > 16_384 || raw.trim() != raw || raw.chars().any(char::is_control) {
        bail!("Subscription URL must use HTTPS without userinfo or fragments");
    }
    let url =
        url::Url::parse(raw).map_err(|_| anyhow::anyhow!("Subscription URL must use HTTPS"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        bail!("Subscription URL must use HTTPS without userinfo or fragments");
    }
    Ok(url)
}

fn subscription_edit_candidate(
    before: &State,
    key: &str,
    edit: &SubscriptionEdit,
    mut fetch: impl FnMut(&str, u64) -> Result<Subscription>,
) -> Result<State> {
    let (position, _, old) = before
        .subscriptions
        .get_full(key)
        .context("Unknown subscription")?;
    if edit.revision.len() != 64
        || !edit
            .revision
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        || edit.revision != subscription_revision(key, old)?
    {
        bail!("Subscription changed; reopen the editor and try again");
    }
    valid_name(&edit.name)?;
    if edit.interval < 60 {
        bail!("Minimum interval is 60 seconds");
    }
    let address = subscription_url(&edit.url)?;
    for (name, subscription) in &before.subscriptions {
        if name == key {
            continue;
        }
        if name == &edit.name {
            bail!("Subscription name already exists");
        }
        if edit.url != old.url
            && url::Url::parse(&subscription.url).is_ok_and(|existing| existing == address)
        {
            bail!("Subscription URL already exists");
        }
    }
    let mut replacement = if edit.url == old.url {
        old.clone()
    } else {
        let mut fetched = fetch(&edit.url, edit.interval).map_err(|_| {
            anyhow::anyhow!("Could not load the new subscription; previous settings preserved")
        })?;
        if fetched.nodes.is_empty() {
            bail!("New subscription contains no supported servers; previous settings preserved");
        }
        fetched.extra = old.extra.clone();
        fetched
    };
    replacement.url = edit.url.clone();
    replacement.interval = edit.interval;
    let mut candidate = before.clone();
    candidate.subscriptions.shift_remove(key);
    candidate
        .subscriptions
        .shift_insert(position, edit.name.clone(), replacement);
    if candidate.selected != "auto"
        && !candidate
            .nodes()
            .iter()
            .any(|node| node.id == candidate.selected)
    {
        bail!(
            "The new subscription does not contain the selected server; choose Automatic or another server before editing"
        );
    }
    Ok(candidate)
}

fn edit_subscription(
    store: &Store,
    core: Option<&Path>,
    key: &str,
    edit: &SubscriptionEdit,
    fetch: impl FnMut(&str, u64) -> Result<Subscription>,
) -> Result<()> {
    let before = store.read()?;
    let candidate = subscription_edit_candidate(&before, key, edit, fetch)?;
    commit(store, core, before, candidate)
}

fn validate_dns(key: &str, value: &str) -> Result<()> {
    if key == "strategy" {
        if !matches!(value, "UseIP" | "UseIPv4" | "UseIPv6") {
            bail!("Invalid DNS strategy");
        }
    } else {
        config::validate_dns_resolver(value)?;
    }
    Ok(())
}
pub fn helper_main() -> Result<()> {
    let args = HelperArgs::parse();
    let core = args.core.as_deref();
    let Some(command) = args.command else {
        HelperArgs::command().print_help()?;
        println!();
        return Ok(());
    };
    crate::store::validate_profile_location(&args.home)?;
    match command {
        HelperCommand::Snapshot => output(&snapshot::build(&args.home)?),
        HelperCommand::ControllerStatus => output(&service::controller_call(&args.home, "status")?),
        HelperCommand::Control { action } => {
            output(&controller_action(&args.home, core, &action, false)?)
        }
        HelperCommand::Tun(action) | HelperCommand::InternalTun(action) => {
            output(&controller_action(
                &args.home,
                core,
                action.action(),
                !matches!(action, TunnelCommand::Status),
            )?)
        }
        HelperCommand::ControllerInstall => {
            service::install_controller(&args.home, &service::core_path(core)?)
        }
        HelperCommand::Controller { owner } => {
            service::serve_controller(&args.home, &service::core_path(core)?, owner)
        }
        HelperCommand::Runtime { owner, runtime } => {
            runtime::serve(&args.home, &service::core_path(core)?, &runtime, owner)
        }
        HelperCommand::Refresh { owner } => service::refresh_as_user(&args.home, owner),
        HelperCommand::Engine { config, assets } => {
            runtime::engine_entry(core.context("Engine path is required")?, &config, &assets)
        }
        other => run_operation(&Store::new(&args.home)?, core, other),
    }
}
fn run_operation(store: &Store, core: Option<&Path>, command: HelperCommand) -> Result<()> {
    let before = store.read()?;
    let mut candidate = before.clone();
    match command {
        HelperCommand::Nodes => {
            return output(
                &snapshot::from_state(&store.home, &before, json!({"state":"off"}))["nodes"],
            );
        }
        HelperCommand::Use { id } => return select_server(store, core, before, id),
        HelperCommand::AutoSelect => {
            candidate.auto_select = read_auto_select(io::stdin().lock(), &before)?;
        }
        HelperCommand::Default { route } => {
            if !matches!(route.as_str(), "proxy" | "direct") {
                bail!("Choose proxy or direct");
            }
            candidate.default_route = route;
        }
        HelperCommand::Sub(command) => match command {
            SubscriptionCommand::List => {
                return output(
                    &snapshot::from_state(&store.home, &before, json!({"state":"off"}))["subscriptions"],
                );
            }
            SubscriptionCommand::Show { name } => {
                return output(&subscription_details(&before, &name)?);
            }
            SubscriptionCommand::Edit { name } => {
                let edit = read_subscription_edit(io::stdin().lock())?;
                return edit_subscription(store, core, &name, &edit, sources::fetch_subscription);
            }
            SubscriptionCommand::Add {
                name,
                url,
                interval,
            } => {
                let url = match url {
                    Some(url) => url,
                    None => read_private_url()?,
                };
                let address = subscription_url(&url)?;
                if before
                    .subscriptions
                    .values()
                    .any(|sub| url::Url::parse(&sub.url).is_ok_and(|existing| existing == address))
                {
                    bail!("Subscription already exists");
                }
                if let Some(name) = &name {
                    valid_name(name)?;
                    if before.subscriptions.contains_key(name) {
                        bail!("Subscription name already exists");
                    }
                }
                let sub = sources::fetch_subscription(&url, interval)?;
                let name = match name {
                    Some(name) => name,
                    None => {
                        let base = if sub.title.trim().is_empty() {
                            "Subscription"
                        } else {
                            &sub.title
                        };
                        let mut name = base.to_owned();
                        let mut i = 2;
                        while before.subscriptions.contains_key(&name) {
                            name = format!("{base} ({i})");
                            i += 1;
                        }
                        valid_name(&name)?;
                        name
                    }
                };
                candidate.subscriptions.insert(name, sub);
            }
            SubscriptionCommand::Update { name } => {
                let names: Vec<_> = name
                    .map(|name| vec![name])
                    .unwrap_or_else(|| before.subscriptions.keys().cloned().collect());
                for name in names {
                    let old = before
                        .subscriptions
                        .get(&name)
                        .context("Unknown subscription")?;
                    let mut new = sources::fetch_subscription(&old.url, old.interval)?;
                    new.extra = old.extra.clone();
                    candidate.subscriptions.insert(name, new);
                }
            }
            SubscriptionCommand::Remove { name } => {
                if candidate.subscriptions.shift_remove(&name).is_none() {
                    bail!("Unknown subscription");
                }
                if candidate.selected != "auto"
                    && !candidate
                        .nodes()
                        .iter()
                        .any(|node| node.id == candidate.selected)
                {
                    candidate.selected = "auto".into();
                }
            }
        },
        HelperCommand::Rule(command) => match command {
            RuleCommand::List => return output(&before.rules),
            RuleCommand::Add {
                kind,
                value,
                action,
            } => {
                let rule = config::make_rule(&kind, &value, &action)?;
                if !candidate.rules.contains(&rule) {
                    candidate.rules.push(rule);
                }
            }
            RuleCommand::Edit { index } => {
                let edit: RuleEdit = serde_json::from_reader(io::stdin().lock().take(64 * 1024))
                    .context("Invalid rule editor data")?;
                // The visible priority is global and one-based, even in a filtered group.
                let pos = index.checked_sub(1).context("Invalid rule index")?;
                if before.rules.get(pos) != Some(&edit.original) {
                    bail!("Rule changed or moved. Reopen the editor and try again.");
                }
                let replacement = edit.replacement;
                let rule =
                    config::make_rule(&replacement.kind, &replacement.value, &replacement.action)?;
                if candidate
                    .rules
                    .iter()
                    .enumerate()
                    .any(|(i, other)| i != pos && other == &rule)
                {
                    bail!("This rule already exists.");
                }
                candidate.rules[pos] = rule;
            }
            RuleCommand::Remove { index } => {
                if index == 0 || index > candidate.rules.len() {
                    bail!("Invalid rule index");
                }
                candidate.rules.remove(index - 1);
            }
        },
        HelperCommand::RuleRemoveMatch {
            kind,
            value,
            action,
        } => {
            let index = candidate
                .rules
                .iter()
                .position(|rule| rule.kind == kind && rule.value == value && rule.action == action)
                .context("Rule no longer exists; refresh and try again")?;
            candidate.rules.remove(index);
        }
        HelperCommand::Preset(command) => match command {
            PresetCommand::List => {
                return output(
                    &snapshot::from_state(&store.home, &before, json!({"state":"off"}))["presets"],
                );
            }
            PresetCommand::Add {
                name,
                source,
                interval,
            } => {
                valid_name(&name)?;
                if before.presets.contains_key(&name) {
                    bail!("Preset already exists");
                }
                candidate
                    .presets
                    .insert(name, sources::load_preset(&source, interval)?);
            }
            PresetCommand::Show { name } => {
                let preset = before.presets.get(&name).context("Unknown preset")?;
                return output(
                    &json!({"rules":preset.rules,"enabled":preset.enabled,"interval":preset.interval}),
                );
            }
            PresetCommand::Update { name } => {
                let names: Vec<_> = name
                    .map(|name| vec![name])
                    .unwrap_or_else(|| before.presets.keys().cloned().collect());
                for name in names {
                    let old = before.presets.get(&name).context("Unknown preset")?;
                    let mut new = sources::load_preset(&old.source, old.interval)?;
                    new.enabled = old.enabled;
                    new.extra = old.extra.clone();
                    candidate.presets.insert(name, new);
                }
            }
            PresetCommand::Remove { name } => {
                if candidate.presets.shift_remove(&name).is_none() {
                    bail!("Unknown preset");
                }
            }
            PresetCommand::Enable { name } => {
                candidate
                    .presets
                    .get_mut(&name)
                    .context("Unknown preset")?
                    .enabled = true
            }
            PresetCommand::Disable { name } => {
                candidate
                    .presets
                    .get_mut(&name)
                    .context("Unknown preset")?
                    .enabled = false
            }
        },
        HelperCommand::Dns(command) => match command {
            DnsCommand::Show => {
                return output(
                    &snapshot::from_state(&store.home, &before, json!({"state":"off"}))["dns"],
                );
            }
            DnsCommand::Set(options) => {
                for (key, value) in [
                    ("direct", options.direct),
                    ("proxy", options.proxy),
                    ("strategy", options.strategy),
                ] {
                    if let Some(value) = value.filter(|value| !value.is_empty()) {
                        validate_dns(key, &value)?;
                        candidate.dns.insert(key.into(), value);
                    }
                }
            }
        },
        HelperCommand::Geodata(command) => match command {
            GeodataCommand::Status => {
                return output(
                    &snapshot::from_state(&store.home, &before, json!({"state":"off"}))["geodata"],
                );
            }
            GeodataCommand::Update {
                geoip_url,
                geosite_url,
                interval,
            } => {
                for (kind, url) in [("geoip", geoip_url), ("geosite", geosite_url)] {
                    let old = before.geodata.get(kind);
                    let url = url
                        .filter(|url| !url.is_empty())
                        .or_else(|| old.map(|asset| asset.url.clone()))
                        .unwrap_or_else(|| {
                            format!(
                                "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/{kind}.dat"
                            )
                        });
                    let interval = interval
                        .filter(|value| *value != 0)
                        .or_else(|| old.map(|asset| asset.interval))
                        .filter(|value| *value != 0)
                        .unwrap_or(86400);
                    let mut asset =
                        sources::fetch_asset_with_core(&store.home, kind, &url, interval, core)?;
                    if let Some(old) = old {
                        asset.extra = old.extra.clone();
                    }
                    candidate.geodata.insert(kind.into(), asset);
                }
            }
        },
        HelperCommand::Latency {
            subscription,
            server,
        } => {
            return latency::run(
                &latency::nodes(&before, subscription.as_deref(), server.as_deref())?,
                &mut io::stdout().lock(),
            );
        }
        _ => unreachable!("early command dispatch"),
    }
    commit(store, core, before, candidate)
}
