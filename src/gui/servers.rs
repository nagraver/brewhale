use super::*;
use dropdown::{ActionItem, ActionMenu};
use gpui_kit::component::button::ButtonCustomVariant;

const SERVER_PADDING: f32 = 20.;
const SERVER_GAP: f32 = 12.;
const PROTOCOL_WIDTH: f32 = 100.;
const TRANSPORT_WIDTH: f32 = 104.;
const SECURITY_WIDTH: f32 = 156.;
const PING_WIDTH: f32 = 92.;

fn server_field(value: impl Into<SharedString>, width: f32) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .overflow_hidden()
        .text_ellipsis()
        .child(value.into())
}

impl Brewhale {
    fn ping(&mut self, sub: String, server: Option<String>, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.ping_cancel.is_some() {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let Some(subscription) = snapshot
            .subscriptions
            .iter()
            .find(|item| item.command_name() == sub)
        else {
            return;
        };
        self.pending_ping = subscription
            .nodes
            .iter()
            .filter(|n| server.as_ref().is_none_or(|id| &n.id == id))
            .map(|n| n.id.clone())
            .collect();
        for id in &self.pending_ping {
            self.latency.remove(id);
        }
        self.ping_generation += 1;
        let generation = self.ping_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.ping_cancel = Some((sub.clone(), cancel.clone()));
        let backend = self.backend.clone();
        let tx = self.sender.clone();
        std::thread::spawn(move || {
            let result = backend
                .ping(Some(&sub), server.as_deref(), &cancel, |value| {
                    let _ = tx.send(Reply::Ping(generation, value));
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(Reply::PingDone(generation, result));
        });
        cx.notify();
    }
    fn stop_ping(&mut self, cx: &mut Context<Self>) {
        if let Some((_, cancel)) = self.ping_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.ping_generation += 1;
        self.pending_ping.clear();
        cx.notify();
    }

    fn select_server(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.pending_selection.is_some() {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if (snapshot.selected == id && snapshot.displayed_selection() == id)
            || snapshot.tun.state == "starting"
            || self.status_error.is_some()
            || (id != "auto" && !snapshot.nodes.iter().any(|node| node.id == id))
        {
            return;
        }
        if (snapshot.tun.active() && snapshot.tun.switch_update_required)
            || (id == "auto"
                && snapshot.tun.auto_update_required
                && snapshot.auto_select != AutoSelect::default())
        {
            self.show_helper_update(cx);
            return;
        }
        self.work("Selecting server…", Work::Select(id.into()), false, cx);
    }

    pub(super) fn set_search(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = open;
        if open {
            self.search.update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn subscription_menu(&self, key: String, name: String, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let info_view = view.clone();
        let info_key = key.clone();
        let mut menu = ActionMenu::new(
            SharedString::from(format!("subscription-menu-{key}")),
            "Manage subscription",
        )
        .trigger_label(if self.copied.as_ref().is_some_and(|(n, _)| n == &name) {
            "Copied"
        } else {
            "Manage"
        })
        .disabled(self.busy.is_some())
        .item(
            ActionItem::new("Subscription details").on_click(move |_, cx| {
                let _ = info_view.update(cx, |this, cx| {
                    this.subscription_details = Some(info_key.clone());
                    this.focus_modal = true;
                    cx.notify();
                });
            }),
        );
        let display_view = view.clone();
        menu = menu
            .item(ActionItem::new("Display options…").on_click(move |_, cx| {
                let _ = display_view.update(cx, |this, cx| {
                    this.display_options_open = true;
                    this.display_save_error = None;
                    this.focus_modal = true;
                    cx.notify();
                });
            }))
            .separator();
        for (label, work) in [
            ("Edit subscription", Work::Edit(key.clone())),
            ("Copy subscription link", Work::Copy(key.clone())),
        ] {
            let view = view.clone();
            menu = menu.item(ActionItem::new(label).on_click(move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.work("Loading…", work.clone(), false, cx)
                });
            }));
        }
        menu.separator()
            .item(
                ActionItem::new("Remove subscription")
                    .danger()
                    .on_click(move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.confirm(
                                "Remove subscription".into(),
                                format!("Remove {name} and its servers?"),
                                Work::Command(
                                    vec!["sub".into(), "remove".into(), "--".into(), key.clone()],
                                    None,
                                ),
                                cx,
                            );
                        });
                    }),
            )
            .into_any_element()
    }

    fn connection_card(
        &self,
        s: &Snapshot,
        selection_disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let can_disconnect = s.tun.can_disconnect();
        let stopping = s.tun.connection_state.as_deref() == Some("stopping");
        let colors = palette(cx);
        let choice = s.displayed_selection();
        let disable_connection = stopping
            || (self.busy.is_some() && !(can_disconnect && self.pending_selection.is_some()))
            || (!can_disconnect
                && (s.nodes.is_empty()
                    || self.status_error.is_some()
                    || (s.tun.auto_update_required
                        && s.selected == "auto"
                        && s.auto_select != AutoSelect::default())
                    || s.tun.helper_update_required));
        let subtitle = if choice == "auto" {
            s.auto_select.servers.as_ref().map_or_else(
                || "All servers".to_string(),
                |ids| format!("{} eligible servers", ids.len()),
            )
        } else {
            s.subscriptions
                .iter()
                .find(|sub| sub.nodes.iter().any(|node| node.id == choice))
                .map(|sub| sub.name.clone())
                .unwrap_or_default()
        };
        row()
            .gap_4()
            .h(px(50.))
            .flex_shrink_0()
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(if s.nodes.is_empty() {
                                "No server selected".into()
                            } else {
                                s.server_name.clone()
                            }),
                    )
                    .when(!s.nodes.is_empty() && !subtitle.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(14.))
                                .text_color(colors.muted)
                                .truncate()
                                .child(subtitle),
                        )
                    }),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .gap_3()
                    .child(
                        row()
                            .h(px(48.))
                            .p(px(3.))
                            .rounded(px(CONTROL_RADIUS))
                            .bg(colors.element)
                            .gap(px(2.))
                            .child(
                                control("select-auto", cx)
                                    .label("Auto select")
                                    .selected_style(choice == "auto", cx)
                                    .w(px(118.))
                                    .h(px(42.))
                                    .rounded(px(8.))
                                    .disabled_style(selection_disabled || s.nodes.is_empty(), cx)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.select_server("auto", cx)
                                        }),
                                    ),
                            )
                            .child(div().w(px(1.)).h(px(20.)).bg(colors.border))
                            .child(
                                control("auto-settings", cx)
                                    .icon(UiIcon::Settings2)
                                    .accessibility_label("Auto select settings")
                                    .tooltip("Auto select settings")
                                    .w(px(42.))
                                    .h(px(42.))
                                    .rounded(px(8.))
                                    .disabled_style(self.busy.is_some(), cx)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_auto_settings(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        control("connect", cx)
                            .label(if can_disconnect {
                                "Disconnect"
                            } else {
                                "Connect"
                            })
                            .w(px(152.))
                            .h(px(48.))
                            .map(|b| theme::primary_button(b, cx))
                            .disabled_style(disable_connection, cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let action = if can_disconnect { "down" } else { "up" };
                                this.work("Updating…", Work::Tunnel(action.into()), false, cx);
                            })),
                    ),
            )
    }

    fn server_toolbar(&self, cx: &mut Context<Self>) -> Div {
        row()
            .mr(px(SCROLL_GUTTER))
            .h(px(40.))
            .flex_shrink_0()
            .gap_2()
            .child(heading("Subscriptions"))
            .child(div().flex_1())
            .when(self.search_open, |bar| {
                bar.child(
                    div()
                        .key_context("ServerSearch")
                        .w(px(234.))
                        .min_w_0()
                        .child(Input::new(&self.search).text_size(px(15.)).h(px(38.))),
                )
            })
            .child(
                control("find-server", cx)
                    .w(px(40.))
                    .icon(if self.search_open {
                        UiIcon::Close
                    } else {
                        UiIcon::Search
                    })
                    .accessibility_label(if self.search_open {
                        "Close search"
                    } else {
                        "Search servers"
                    })
                    .tooltip(if self.search_open {
                        "Close search"
                    } else {
                        "Search servers  ⌘F"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_search(!this.search_open, window, cx);
                    })),
            )
            .child(
                control("add-sub", cx)
                    .label("Add subscription")
                    .icon(UiIcon::Plus)
                    .disabled_style(self.busy.is_some(), cx)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_editor(EditorKind::SubscriptionAdd, window, cx)
                    })),
            )
    }

    fn subscription_header(
        &self,
        sub: &models::Subscription,
        collapse_key: String,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let colors = palette(cx);
        let key = sub.command_name().to_owned();
        let ping_key = key.clone();
        let checking = self
            .ping_cancel
            .as_ref()
            .is_some_and(|(active, _)| active == &key);
        let header = row()
            .h(px(60.))
            .flex_shrink_0()
            .px(px(12.))
            .gap_2()
            .child(self.group_toggle(collapse_key, sub.name.clone(), expanded, cx))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(SERVER_GAP))
                    .pr(px(SERVER_PADDING - 12.))
                    .child(self.subscription_menu(key.clone(), sub.name.clone(), cx))
                    .child(
                        self.button(
                            SharedString::from(format!("update-sub-{key}")),
                            "Update",
                            Work::Command(
                                vec!["sub".into(), "update".into(), "--".into(), key.clone()],
                                None,
                            ),
                            cx,
                        )
                        .w(px(94.)),
                    )
                    .child(
                        control(SharedString::from(format!("ping-sub-{key}")), cx)
                            .label(if checking { "Stop" } else { "Ping" })
                            .accessibility_label(format!(
                                "{} subscription {}",
                                if checking { "Stop testing" } else { "Ping" },
                                sub.name
                            ))
                            .w(px(PING_WIDTH))
                            .disabled_style(
                                !checking
                                    && (self.busy.is_some()
                                        || self.ping_cancel.is_some()
                                        || sub.nodes.is_empty()),
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if checking {
                                    this.stop_ping(cx)
                                } else {
                                    this.ping(ping_key.clone(), None, cx)
                                }
                            })),
                    ),
            );
        let mut group = card(cx)
            .id(SharedString::from(format!("subscription-{key}")))
            .flex_shrink_0()
            .p_0()
            .gap_0()
            .overflow_hidden()
            .child(header);
        let visible: Vec<_> = Field::ALL
            .iter()
            .copied()
            .filter(|field| self.subscription_display.enabled(*field))
            .filter_map(|field| subscription_info::value(field, sub).map(|value| (field, value)))
            .collect();
        for fields in visible.chunks(4) {
            let mut info = row().px(px(SERVER_PADDING)).gap_4().pb_3().flex_shrink_0();
            for (field, value) in fields {
                let text = match field {
                    Field::Updated => updated_label(sub.updated),
                    Field::ServerCount => sub.nodes.len().to_string(),
                    _ => value.chars().take(180).collect(),
                };
                let label = match field {
                    Field::ServerCount => "Servers",
                    Field::Updated => "Updated",
                    _ => field.label(),
                };
                info = info.child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .when(*field == Field::Traffic, |d| d.flex_basis(px(120.)))
                        .when(*field == Field::Expiry, |d| d.flex_basis(px(134.)))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(colors.muted)
                                .truncate()
                                .child(label),
                        )
                        .child(div().text_size(px(14.)).truncate().child(text)),
                );
            }
            group = group.child(info);
        }
        group
    }

    fn server_row(
        &self,
        key: &str,
        node: &models::Server,
        selected: bool,
        selection_disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let colors = palette(cx);
        let id = node.id.clone();
        let secondary = if selection_disabled {
            colors.disabled
        } else if selected {
            colors.selected_text()
        } else {
            colors.muted
        };
        let ping_id = id.clone();
        let ping_key = key.to_owned();
        let protocol = match node.protocol.as_str() {
            "shadowsocks" => "Shadowsocks".into(),
            "" => "Unknown".into(),
            other => other.to_ascii_uppercase(),
        };
        let transport = if node.transport.is_empty() {
            "Unknown"
        } else {
            &node.transport
        };
        let security = if node.security.is_empty() {
            "Unknown"
        } else {
            &node.security
        };
        let description = format!("{} · {protocol} · {transport} · {security}", node.name);
        let (ping_label, ping_tooltip) = match self.latency.get(&id) {
            Some(result) => match &result.error {
                Some(error) => (
                    "Failed".into(),
                    format!("{error}\nClick to check latency again"),
                ),
                None => (
                    format!("{} ms", result.milliseconds),
                    "Click to check latency again".into(),
                ),
            },
            None if self.pending_ping.contains(&id) => {
                ("Testing…".into(), "Checking server latency".into())
            }
            None => ("Ping".into(), "Check server latency".into()),
        };
        div()
            .relative()
            .h(px(64.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(border(cx))
            .child(
                control(SharedString::from(format!("server-{key}-{id}")), cx)
                    .accessibility_label(format!(
                        "{}{}",
                        description,
                        if selected {
                            ", selected"
                        } else {
                            ", select server"
                        }
                    ))
                    .w_full()
                    .h_full()
                    .min_w_0()
                    .rounded(px(0.))
                    .border_0()
                    .pl(px(SERVER_PADDING))
                    .pr(px(SERVER_PADDING + PING_WIDTH + SERVER_GAP))
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .foreground(colors.text)
                            .hover(colors.hover)
                            .hover_foreground(colors.text)
                            .active(colors.hover),
                    )
                    .selected_style(selected, cx)
                    .disabled_style(selection_disabled, cx)
                    .child(
                        row()
                            .w_full()
                            .min_w_0()
                            .gap(px(SERVER_GAP))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .line_clamp(2)
                                    .child(node.name.clone()),
                            )
                            .child(
                                server_field(protocol, PROTOCOL_WIDTH)
                                    .text_size(px(14.))
                                    .text_color(secondary),
                            )
                            .child(
                                server_field(transport.to_owned(), TRANSPORT_WIDTH)
                                    .text_size(px(14.))
                                    .text_color(secondary),
                            )
                            .child(
                                server_field(security.to_owned(), SECURITY_WIDTH)
                                    .text_size(px(14.))
                                    .text_color(secondary),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select_server(&id, cx))),
            )
            .child(
                // A sibling, never a button inside the selection
                // button: even a disabled Ping cannot select a row.
                control(SharedString::from(format!("ping-{key}-{}", node.id)), cx)
                    .absolute()
                    .right(px(SERVER_PADDING))
                    .top(px(11.))
                    .label(ping_label.clone())
                    .accessibility_label(format!("Ping {}: {ping_label}", node.name))
                    .tooltip(ping_tooltip)
                    .w(px(PING_WIDTH))
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .foreground(if selected {
                                colors.selected_text()
                            } else {
                                colors.text
                            })
                            .hover_foreground(colors.hover_text())
                            .hover(colors.button_hover)
                            .active(colors.hover),
                    )
                    .map(|button| {
                        theme::focus_button(
                            button,
                            if selected {
                                colors.selected_text()
                            } else {
                                colors.text
                            },
                        )
                    })
                    .disabled_style(self.busy.is_some() || self.ping_cancel.is_some(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ping(ping_key.clone(), Some(ping_id.clone()), cx)
                    })),
            )
    }

    pub(super) fn servers(&self, s: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let colors = palette(cx);
        let choice = s.displayed_selection();
        let selection_disabled =
            self.busy.is_some() || s.tun.state == "starting" || self.status_error.is_some();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut has_results = false;
        let mut list = column()
            .gap_4()
            .id("server-list")
            .flex_1()
            .min_h_0()
            .pr(px(SCROLL_GUTTER))
            .overflow_y_scrollbar();
        for sub in &s.subscriptions {
            let group_matches = query.is_empty() || sub.name.to_lowercase().contains(&query);
            let matching: Vec<_> = sub
                .nodes
                .iter()
                .filter(|n| group_matches || n.name.to_lowercase().contains(&query))
                .collect();
            if !query.is_empty() && matching.is_empty() {
                continue;
            }
            has_results = true;
            let key = sub.command_name().to_owned();
            let collapse_key = if query.is_empty() {
                format!("subscription:{key}")
            } else {
                format!("search:{key}")
            };
            let expanded = !self.collapsed.contains(&collapse_key);
            let mut group = self.subscription_header(sub, collapse_key, expanded, cx);
            if expanded {
                group = group.child(
                    row()
                        .px(px(SERVER_PADDING))
                        .py_2()
                        .gap(px(SERVER_GAP))
                        .border_t_1()
                        .border_color(border(cx))
                        .text_size(px(13.))
                        .text_color(colors.muted)
                        .child(div().flex_1().min_w_0().child("Server"))
                        .child(server_field("Protocol", PROTOCOL_WIDTH))
                        .child(server_field("Transport", TRANSPORT_WIDTH))
                        .child(server_field("Security", SECURITY_WIDTH))
                        .child(server_field("Latency", PING_WIDTH).text_center()),
                );
                for node in matching {
                    group = group.child(self.server_row(
                        &key,
                        node,
                        node.id == choice,
                        selection_disabled,
                        cx,
                    ));
                }
            }
            list = list.child(group);
        }
        if s.subscriptions.is_empty() && query.is_empty() {
            list = list.child(
                div()
                    .py_8()
                    .text_color(muted(cx))
                    .child("Add a subscription to see your servers."),
            );
        }
        if !query.is_empty() && !has_results {
            list = list.child(
                div()
                    .py_6()
                    .text_color(colors.muted)
                    .child("No matching servers."),
            );
        }
        column()
            .gap_4()
            .size_full()
            .child(
                card(cx)
                    .mr(px(SCROLL_GUTTER))
                    .py(px(16.))
                    .child(self.connection_card(s, selection_disabled, cx)),
            )
            .child(self.server_toolbar(cx))
            .child(list)
            .into_any_element()
    }
}
