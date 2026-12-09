use super::dropdown::{SelectEvent, SelectState};
use super::models::{Asset, Snapshot, SubscriptionDetails};
use super::theme::{ButtonStateExt, CONTROL_RADIUS, DIALOG_RADIUS, palette, select_control};
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::{
    IndexPath, Sizable,
    button::Button,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
};
use gpui_kit::{prelude::*, *};

gpui_kit::actions!(brewhale_editor, [CancelEditor, SaveEditor]);

#[derive(Clone)]
pub enum EditorKind {
    SubscriptionAdd,
    SubscriptionEdit {
        key: String,
        details: SubscriptionDetails,
    },
    Rule {
        route: String,
    },
    Preset,
    Dns {
        snapshot: Snapshot,
    },
    Geodata {
        snapshot: Snapshot,
    },
}

pub enum EditorEvent {
    Cancel,
    Submit {
        arguments: Vec<String>,
        input: Option<String>,
    },
}

pub struct Editor {
    kind: EditorKind,
    name: Entity<InputState>,
    value: Entity<InputState>,
    second: Entity<InputState>,
    interval: Entity<InputState>,
    interval_choice: Entity<SelectState<Vec<SharedString>>>,
    rule_type: Entity<SelectState<Vec<SharedString>>>,
    route: Entity<SelectState<Vec<SharedString>>>,
    strategy: Entity<SelectState<Vec<SharedString>>>,
    focus: FocusHandle,
    saving: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    pub fn new(mut kind: EditorKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut name = String::new();
        let mut value = String::new();
        let mut second = String::new();
        let mut interval = 43200_u64;
        let mut strategy = "UseIP".to_owned();
        match &kind {
            EditorKind::SubscriptionEdit { details, .. } => {
                name = details.name.clone();
                value = details.url.clone();
                interval = details.interval;
            }
            EditorKind::Dns { snapshot } => {
                value = snapshot
                    .dns
                    .get("direct")
                    .cloned()
                    .unwrap_or_else(|| "https://1.1.1.1/dns-query".into());
                second = snapshot
                    .dns
                    .get("proxy")
                    .cloned()
                    .unwrap_or_else(|| value.clone());
                strategy = snapshot.dns.get("strategy").cloned().unwrap_or(strategy);
            }
            EditorKind::Geodata { snapshot } => {
                value = Self::asset(snapshot, "geoip").map(|asset| asset.url.clone()).unwrap_or_else(|| "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geoip.dat".into());
                second = Self::asset(snapshot, "geosite").map(|asset| asset.url.clone()).unwrap_or_else(|| "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geosite.dat".into());
                interval = Self::asset(snapshot, "geoip")
                    .or_else(|| Self::asset(snapshot, "geosite"))
                    .map(|asset| asset.interval)
                    .unwrap_or(86400);
            }
            _ => {}
        }
        let is_subscription = matches!(
            kind,
            EditorKind::SubscriptionAdd | EditorKind::SubscriptionEdit { .. }
        );
        let input = |value: String,
                     placeholder: &'static str,
                     masked: bool,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
                    .masked(masked)
            })
        };
        let name = input(name, "Name", false, window, cx);
        let value = input(
            value,
            if is_subscription {
                "https://…"
            } else {
                "Value"
            },
            is_subscription,
            window,
            cx,
        );
        let second = input(second, "https://…", false, window, cx);
        let interval_input = input(interval.to_string(), "Seconds", false, window, cx);
        let choice = [3600, 21600, 43200, 86400]
            .iter()
            .position(|seconds| *seconds == interval)
            .unwrap_or(4);
        let make_select =
            |items: &[&str], selected: usize, window: &mut Window, cx: &mut Context<Self>| {
                let items = items
                    .iter()
                    .map(|value| SharedString::from((*value).to_owned()))
                    .collect::<Vec<_>>();
                cx.new(|cx| SelectState::new(items, Some(IndexPath::new(selected)), window, cx))
            };
        let interval_choice = make_select(
            &[
                "Every hour",
                "Every 6 hours",
                "Every 12 hours",
                "Every day",
                "Custom interval…",
            ],
            choice,
            window,
            cx,
        );
        let rule_type = make_select(
            &[
                "suffix", "domain", "cidr", "geoip", "geosite", "process", "path",
            ],
            0,
            window,
            cx,
        );
        let routes = ["direct", "proxy", "block"];
        let route_index = match &kind {
            EditorKind::Rule { route } => {
                routes.iter().position(|value| *value == route).unwrap_or(0)
            }
            _ => 0,
        };
        let route = make_select(&routes, route_index, window, cx);
        let strategy_index = ["UseIP", "UseIPv4", "UseIPv6"]
            .iter()
            .position(|item| *item == strategy)
            .unwrap_or(0);
        let strategy = make_select(&["UseIP", "UseIPv4", "UseIPv6"], strategy_index, window, cx);
        let mut subscriptions = Vec::new();
        for field in [&name, &value, &second, &interval_input] {
            subscriptions.push(cx.subscribe_in(field, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                }
                if matches!(event, InputEvent::Change) {
                    this.error = None;
                    cx.notify();
                }
            }));
        }
        subscriptions.push(cx.subscribe_in(
            &interval_choice,
            window,
            |this, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                if let SelectEvent::Confirm(Some(choice)) = event {
                    let seconds = match choice.as_ref() {
                        "Every hour" => Some("3600"),
                        "Every 6 hours" => Some("21600"),
                        "Every 12 hours" => Some("43200"),
                        "Every day" => Some("86400"),
                        _ => None,
                    };
                    if let Some(seconds) = seconds {
                        this.interval
                            .update(cx, |input, cx| input.set_value(seconds, window, cx));
                    }
                    this.error = None;
                    cx.notify();
                }
            },
        ));
        for select in [&rule_type, &route, &strategy] {
            subscriptions.push(cx.subscribe(
                select,
                |this, _, _: &SelectEvent<Vec<SharedString>>, cx| {
                    this.error = None;
                    cx.notify();
                },
            ));
        }
        // Only the input entity keeps the link while the form is open.
        if let EditorKind::SubscriptionEdit { details, .. } = &mut kind {
            details.url.clear();
        }
        let first = if matches!(
            kind,
            EditorKind::Rule { .. } | EditorKind::Dns { .. } | EditorKind::Geodata { .. }
        ) {
            value.clone()
        } else {
            name.clone()
        };
        cx.defer_in(window, move |_, window, cx| {
            first.update(cx, |input, cx| input.focus(window, cx));
        });
        Self {
            kind,
            name,
            value,
            second,
            interval: interval_input,
            interval_choice,
            rule_type,
            route,
            strategy,
            focus: cx.focus_handle(),
            saving: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_saving(&mut self, saving: bool, cx: &mut Context<Self>) {
        self.saving = saving;
        if saving {
            self.error = None;
        }
        cx.notify();
    }

    pub fn set_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.saving = false;
        self.error = Some(error);
        cx.notify();
    }

    pub fn clear_secrets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.kind,
            EditorKind::SubscriptionAdd | EditorKind::SubscriptionEdit { .. }
        ) {
            self.value.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.set_masked(true, window, cx);
            });
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving && !self.can_cancel_save() {
            return;
        }
        self.clear_secrets(window, cx);
        cx.emit(EditorEvent::Cancel);
    }

    fn can_cancel_save(&self) -> bool {
        matches!(
            self.kind,
            EditorKind::SubscriptionAdd | EditorKind::SubscriptionEdit { .. }
        )
    }

    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel(window, cx);
    }

    fn asset<'a>(snapshot: &'a Snapshot, key: &str) -> Option<&'a Asset> {
        snapshot.geodata.as_ref().and_then(|assets| assets.get(key))
    }

    fn selected(select: &Entity<SelectState<Vec<SharedString>>>, cx: &App) -> String {
        select
            .read(cx)
            .selected_value()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    fn valid(&self, cx: &App) -> bool {
        let value = self.value.read(cx).value();
        let name = self.name.read(cx).value();
        if value.trim().is_empty() {
            return false;
        }
        if matches!(
            self.kind,
            EditorKind::SubscriptionEdit { .. } | EditorKind::Preset
        ) && name.trim().is_empty()
        {
            return false;
        }
        if matches!(
            self.kind,
            EditorKind::Dns { .. } | EditorKind::Geodata { .. }
        ) && self.second.read(cx).value().trim().is_empty()
        {
            return false;
        }
        if matches!(
            self.kind,
            EditorKind::SubscriptionAdd
                | EditorKind::SubscriptionEdit { .. }
                | EditorKind::Preset
                | EditorKind::Geodata { .. }
        ) && self
            .interval
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .unwrap_or(0)
            < 60
        {
            return false;
        }
        true
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.saving || !self.valid(cx) {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        let value = self.value.read(cx).value().trim().to_owned();
        let second = self.second.read(cx).value().trim().to_owned();
        let interval = self
            .interval
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .unwrap_or(43200);
        let mut input = None;
        let arguments = match &self.kind {
            EditorKind::SubscriptionAdd => {
                let mut args = vec![
                    "sub".into(),
                    "add".into(),
                    "--interval".into(),
                    interval.to_string(),
                ];
                if !name.is_empty() {
                    args.extend(["--".into(), name]);
                }
                input = Some(value + "\n");
                args
            }
            EditorKind::SubscriptionEdit { key, details } => {
                let request = SubscriptionDetails {
                    name,
                    url: value,
                    interval,
                    revision: details.revision.clone(),
                };
                match serde_json::to_string(&request) {
                    Ok(json) => input = Some(json),
                    Err(_) => {
                        self.set_error("Could not prepare subscription changes.".into(), cx);
                        return;
                    }
                }
                vec!["sub".into(), "edit".into(), "--".into(), key.clone()]
            }
            EditorKind::Rule { .. } => vec![
                "rule".into(),
                "add".into(),
                "--".into(),
                Self::selected(&self.rule_type, cx),
                value,
                Self::selected(&self.route, cx),
            ],
            EditorKind::Preset => vec![
                "preset".into(),
                "add".into(),
                "--interval".into(),
                interval.to_string(),
                "--".into(),
                name,
                value,
            ],
            EditorKind::Dns { snapshot } => {
                let mut args = vec![
                    "dns".into(),
                    "set".into(),
                    "--strategy".into(),
                    Self::selected(&self.strategy, cx),
                ];
                if snapshot.dns.get("direct") != Some(&value) {
                    args.push(format!("--direct={value}"));
                }
                if snapshot.dns.get("proxy") != Some(&second) {
                    args.push(format!("--proxy={second}"));
                }
                args
            }
            EditorKind::Geodata { snapshot } => {
                let mut args = vec!["geodata".into(), "update".into()];
                if Self::asset(snapshot, "geoip").map(|asset| asset.url.as_str())
                    != Some(value.as_str())
                {
                    args.push(format!("--geoip-url={value}"));
                }
                if Self::asset(snapshot, "geosite").map(|asset| asset.url.as_str())
                    != Some(second.as_str())
                {
                    args.push(format!("--geosite-url={second}"));
                }
                let previous = Self::asset(snapshot, "geoip")
                    .or_else(|| Self::asset(snapshot, "geosite"))
                    .map(|asset| asset.interval)
                    .unwrap_or(86400);
                if previous != interval {
                    args.extend(["--interval".into(), interval.to_string()]);
                }
                args
            }
        };
        self.saving = true;
        self.error = None;
        cx.emit(EditorEvent::Submit { arguments, input });
        cx.notify();
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let directories = matches!(self.kind, EditorKind::Rule { .. });
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories,
            multiple: false,
            prompt: Some(
                if directories {
                    "Choose application or executable"
                } else {
                    "Choose preset file"
                }
                .into(),
            ),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.first()
            {
                let value = path.to_string_lossy().into_owned();
                let _ = this.update_in(cx, |this, window, cx| {
                    if !this.saving {
                        this.value
                            .update(cx, |input, cx| input.set_value(value, window, cx));
                        this.error = None;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn label(title: &'static str, cx: &App) -> Div {
        div()
            .text_size(px(14.))
            .line_height(relative(1.3))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette(cx).muted)
            .child(title)
    }

    fn field(&self, title: &'static str, state: &Entity<InputState>, cx: &App) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .child(Self::label(title, cx))
            .child(
                Input::new(state)
                    .aria_label(title)
                    .small()
                    .min_h(px(42.))
                    .px(px(12.))
                    .text_size(px(16.))
                    .disabled(self.saving)
                    .w_full(),
            )
    }

    fn select_field(
        &self,
        title: &'static str,
        state: &Entity<SelectState<Vec<SharedString>>>,
        cx: &App,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .child(Self::label(title, cx))
            .child(
                select_control(state, cx)
                    .accessibility_label(title)
                    .disabled(self.saving)
                    .w_full(),
            )
    }

    fn hint(text: &'static str, cx: &App) -> Div {
        div()
            .text_size(px(14.))
            .line_height(relative(1.4))
            .whitespace_normal()
            .text_color(palette(cx).muted)
            .child(text)
    }

    fn button(id: &'static str, label: &'static str) -> Button {
        Button::new(id)
            .accessibility_label(label)
            .small()
            .h(px(40.))
            .px(px(16.))
            .rounded(px(CONTROL_RADIUS))
            .child(div().text_size(px(16.)).child(label))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = palette(cx);
        let title = match self.kind {
            EditorKind::SubscriptionAdd => "Add subscription",
            EditorKind::SubscriptionEdit { .. } => "Edit subscription",
            EditorKind::Rule { .. } => "Add routing rule",
            EditorKind::Preset => "Add preset",
            EditorKind::Dns { .. } => "Edit DNS",
            EditorKind::Geodata { .. } => "Geodata sources",
        };
        let mut fields = div().flex().flex_col().gap(px(16.)).w_full();
        match &self.kind {
            EditorKind::SubscriptionAdd | EditorKind::SubscriptionEdit { .. } => {
                fields = fields
                    .child(self.field(
                        if matches!(self.kind, EditorKind::SubscriptionAdd) {
                            "Name (optional)"
                        } else {
                            "Name"
                        },
                        &self.name,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .w_full()
                            .child(Self::label("Subscription link", cx))
                            .child(
                                Input::new(&self.value)
                                    .aria_label("Subscription link")
                                    .small()
                                    .min_h(px(42.))
                                    .px(px(12.))
                                    .text_size(px(16.))
                                    .mask_toggle()
                                    .disabled(self.saving)
                                    .w_full(),
                            ),
                    )
                    .child(Self::hint(
                        "The link is checked before your changes are saved.",
                        cx,
                    ));
            }
            EditorKind::Rule { .. } => {
                fields = fields
                    .child(self.select_field("Match", &self.rule_type, cx))
                    .child(self.field("Value", &self.value, cx))
                    .when(Self::selected(&self.rule_type, cx) == "path", |fields| {
                        fields.child(div().flex().child(
                            Self::button("choose-app", "Choose application…")
                                .map(|b| super::theme::quiet_button(b, cx))
                                .disabled_style(self.saving, cx)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.choose_file(window, cx)),
                                ),
                        ))
                    })
                    .child(self.select_field("Route", &self.route, cx))
                    .child(Self::hint(
                        "Suffix matches a domain and its subdomains. Process matches an executable name; path matches an application or executable path.",
                        cx,
                    ));
            }
            EditorKind::Preset => {
                fields = fields
                    .child(self.field("Name", &self.name, cx))
                    .child(self.field("Source URL, file or builtin name", &self.value, cx))
                    .child(
                        div().flex().child(
                            Self::button("choose-preset", "Choose file…")
                                .map(|b| super::theme::quiet_button(b, cx))
                                .disabled_style(self.saving, cx)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.choose_file(window, cx)),
                                ),
                        ),
                    )
                    .child(Self::hint(
                        "Use a Brewhale rules file, an HTTPS link, builtin:lan or builtin:ads.",
                        cx,
                    ));
            }
            EditorKind::Dns { snapshot } => {
                fields = fields
                    .child(self.field("Direct DNS", &self.value, cx))
                    .child(self.field("VPN DNS", &self.second, cx))
                    .child(self.select_field("Address strategy", &self.strategy, cx))
                    .child(Self::hint(
                        "Use an HTTPS URL with an IP address, such as https://1.1.1.1/dns-query.",
                        cx,
                    ));
                if snapshot.dns_redacted == Some(true) {
                    fields = fields.child(Self::hint("Saved resolver credentials are hidden. Editing an address replaces its full URL.", cx));
                }
            }
            EditorKind::Geodata { snapshot } => {
                fields = fields
                    .child(self.field("GeoIP URL", &self.value, cx))
                    .child(self.field("GeoSite URL", &self.second, cx))
                    .child(Self::hint("Saving downloads both databases.", cx));
                if snapshot
                    .geodata
                    .as_ref()
                    .is_some_and(|assets| assets.values().any(|asset| asset.redacted == Some(true)))
                {
                    fields = fields.child(Self::hint(
                        "Source credentials are hidden. Editing a source replaces its full URL.",
                        cx,
                    ));
                }
            }
        }
        if matches!(
            self.kind,
            EditorKind::SubscriptionAdd
                | EditorKind::SubscriptionEdit { .. }
                | EditorKind::Preset
                | EditorKind::Geodata { .. }
        ) {
            fields =
                fields.child(self.select_field("Automatic updates", &self.interval_choice, cx));
            if Self::selected(&self.interval_choice, cx) == "Custom interval…" {
                fields = fields
                    .child(self.field("Update interval in seconds", &self.interval, cx))
                    .child(Self::hint("Minimum 60 seconds.", cx));
            }
        }
        div()
            .id("brewhale-editor")
            .role(Role::Dialog)
            .aria_label(title)
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .key_context("BrewhaleEditor")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CancelEditor, window, cx| this.cancel(window, cx)))
            .on_action(
                cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                    this.cancel(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SaveEditor, _, cx| this.submit(cx)))
            .flex()
            .flex_col()
            .w(px(600.))
            .max_w_full()
            .max_h(window.viewport_size().height - px(64.))
            .bg(colors.panel)
            .text_color(colors.text)
            .text_size(px(16.))
            .rounded(px(DIALOG_RADIUS))
            .border_1()
            .border_color(colors.border)
            .shadow_md()
            .overflow_hidden()
            .occlude()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(24.))
                    .pt(px(24.))
                    .pb(px(16.))
                    .text_size(px(20.))
                    .line_height(relative(1.3))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .id("editor-fields")
                    .px(px(24.))
                    .pb(px(24.))
                    .flex_shrink_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(fields)
                    .when_some(self.error.clone(), |fields, error| {
                        fields.child(
                            div()
                                .mt(px(16.))
                                .p(px(12.))
                                .rounded(px(CONTROL_RADIUS))
                                .text_size(px(14.))
                                .line_height(relative(1.4))
                                .whitespace_normal()
                                .bg(colors.error_bg)
                                .text_color(colors.error)
                                .child(error),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(24.))
                    .py(px(16.))
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(div().text_size(px(14.)).text_color(colors.muted).child(
                        if self.saving && self.can_cancel_save() {
                            "Checking subscription…"
                        } else if self.saving {
                            "Saving…"
                        } else {
                            ""
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                Self::button("cancel-editor", "Cancel")
                                    .map(|b| super::theme::quiet_button(b, cx))
                                    .disabled_style(self.saving && !self.can_cancel_save(), cx)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.cancel(window, cx)),
                                    ),
                            )
                            .child(
                                Self::button("save-editor", "Save")
                                    .map(|b| super::theme::primary_button(b, cx))
                                    .min_w(px(80.))
                                    .disabled_style(self.saving || !self.valid(cx), cx)
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                            ),
                    ),
            )
            .focus_trap("brewhale-editor-focus", &self.focus)
    }
}
