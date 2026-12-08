use super::*;
use gpui_kit::component::tooltip::Tooltip;

fn route_name(action: &str) -> &str {
    match action {
        "direct" => "Direct",
        "proxy" => "Proxy",
        "block" => "Block",
        other => other,
    }
}

fn rule_family(kind: &str) -> &'static str {
    match kind {
        "domain" | "suffix" | "geosite" => "Domains",
        "cidr" | "geoip" => "IP addresses",
        "process" | "path" => "Applications",
        _ => "Other",
    }
}

fn match_name(kind: &str) -> &str {
    match kind {
        "domain" => "Exact domain",
        "suffix" => "With subdomains",
        "geosite" => "Domain list",
        "cidr" => "IP range",
        "geoip" => "IP list",
        "process" => "Process name",
        "path" => "Application path",
        other => other,
    }
}

impl Whale {
    pub(super) fn routing(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let colors = palette(cx);
        let current_default = snapshot.default_route.clone();
        let default_label = if current_default == "proxy" {
            "Through VPN"
        } else {
            "Direct connection"
        };
        let view = cx.entity().downgrade();
        let default_selector = control("default-route")
            .accessibility_label(format!("Default route: {default_label}"))
            .w(px(208.))
            .child(
                row()
                    .w_full()
                    .gap_2()
                    .child(div().flex_1().child(default_label))
                    .child(Icon::new(UiIcon::ChevronDown).size(px(16.))),
            )
            .disabled(self.busy.is_some())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (action, label) in [("proxy", "Through VPN"), ("direct", "Direct connection")] {
                    let view = view.clone();
                    let selected = current_default == action;
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(selected)
                            .disabled(selected)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.command(
                                        "Applying default route…",
                                        vec!["default".into(), action.into()],
                                        cx,
                                    );
                                });
                            }),
                    );
                }
                menu
            });

        let mut actions = vec!["direct", "proxy", "block"];
        for rule in &snapshot.rules {
            if !actions.contains(&rule.action.as_str()) {
                actions.push(&rule.action);
            }
        }
        let active = self
            .routing_action
            .as_deref()
            .filter(|action| actions.contains(action))
            .unwrap_or_else(|| {
                actions
                    .iter()
                    .copied()
                    .find(|action| snapshot.rules.iter().any(|rule| rule.action == *action))
                    .unwrap_or("direct")
            });
        let mut tabs = row().gap_1().flex_shrink_0();
        for action in &actions {
            let count = snapshot
                .rules
                .iter()
                .filter(|rule| rule.action == *action)
                .count();
            let selected = *action == active;
            let action = (*action).to_owned();
            tabs = tabs.child(
                control(SharedString::from(format!("routing-tab-{action}")))
                    .accessibility_label(format!("{} rules: {count}", route_name(&action)))
                    .label(format!("{}  {count}", route_name(&action)))
                    .w(px(112.))
                    .custom(theme::quiet_button(cx))
                    .selected(selected)
                    .when(selected, |b| {
                        b.bg(colors.selected).text_color(colors.accent)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.routing_action = Some(action.clone());
                        cx.notify();
                    })),
            );
        }
        let add_route = active.to_owned();
        let toolbar = row()
            .px(px(16.))
            .py_3()
            .gap_3()
            .child(tabs)
            .child(div().flex_1())
            .child(
                control("add-rule")
                    .label("Add rule")
                    .w(px(120.))
                    .disabled(self.busy.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_editor(
                            EditorKind::Rule {
                                route: add_route.clone(),
                            },
                            window,
                            cx,
                        );
                    })),
            );
        let description = match active {
            "direct" => "Connections that bypass the VPN",
            "proxy" => "Connections that use the VPN",
            "block" => "Connections that are blocked",
            _ => "Connections using this route",
        };
        let rules: Vec<_> = snapshot
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.action == active)
            .collect();
        let mut list = column()
            .id(SharedString::from(format!("routing-list-{active}")))
            .flex_1()
            .min_h_0()
            .pr(px(SCROLL_GUTTER))
            .overflow_y_scrollbar();
        // Presentation groups never alter the source order or the global rule priority.
        for family in ["Domains", "IP addresses", "Applications", "Other"] {
            let matching: Vec<_> = rules
                .iter()
                .copied()
                .filter(|(_, rule)| rule_family(&rule.kind) == family)
                .collect();
            if matching.is_empty() {
                continue;
            }
            let collapse_key = format!("routing-type:{active}:{family}");
            let expanded = !self.collapsed.contains(&collapse_key);
            list = list.child(
                control(SharedString::from(format!("collapse-{collapse_key}")))
                    .accessibility_label(format!(
                        "{} {family}",
                        if expanded { "Collapse" } else { "Expand" }
                    ))
                    .w_full()
                    .h(px(44.))
                    .rounded(px(0.))
                    .px(px(20.))
                    .custom(theme::quiet_button(cx))
                    .child(
                        row()
                            .w_full()
                            .gap_2()
                            .child(
                                Icon::new(if expanded {
                                    UiIcon::ChevronDown
                                } else {
                                    UiIcon::ChevronRight
                                })
                                .size(px(14.)),
                            )
                            .child(div().font_weight(FontWeight::MEDIUM).child(family))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(colors.muted)
                                    .child(matching.len().to_string()),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&collapse_key) {
                            this.collapsed.insert(collapse_key.clone());
                        }
                        cx.notify();
                    })),
            );
            if !expanded {
                continue;
            }
            for (index, rule) in matching {
                let rule = rule.clone();
                let full_value = rule.value.clone();
                let message = format!("Remove {} {} → {}?", rule.kind, rule.value, rule.action);
                list = list.child(
                    row()
                        .min_h(px(48.))
                        .flex_shrink_0()
                        .px(px(20.))
                        .py_1()
                        .gap_3()
                        .border_t_1()
                        .border_color(colors.border_variant)
                        .hover(|style| style.bg(colors.hover))
                        .child(
                            div()
                                .id(("routing-value", index))
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(rule.value.clone())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(full_value.clone()).build(window, cx)
                                }),
                        )
                        .child(
                            div()
                                .w(px(148.))
                                .flex_shrink_0()
                                .text_size(px(14.))
                                .text_color(colors.muted)
                                .child(match_name(&rule.kind).to_owned()),
                        )
                        .child(
                            div()
                                .w(px(62.))
                                .flex_shrink_0()
                                .text_right()
                                .text_size(px(14.))
                                .text_color(colors.muted)
                                .child((index + 1).to_string()),
                        )
                        .child(
                            control(("remove-rule", index))
                                .label("Remove")
                                .w(px(104.))
                                .custom(theme::quiet_button(cx))
                                .disabled(self.busy.is_some())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm(
                                        "Remove rule".into(),
                                        message.clone(),
                                        Work::Command(
                                            vec![
                                                "rule-remove-match".into(),
                                                "--".into(),
                                                rule.kind.clone(),
                                                rule.value.clone(),
                                                rule.action.clone(),
                                            ],
                                            None,
                                        ),
                                        cx,
                                    );
                                })),
                        ),
                );
            }
        }
        if rules.is_empty() {
            list = list.child(
                column()
                    .px(px(20.))
                    .py(px(32.))
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("No {} rules", route_name(active))),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(colors.muted)
                            .child("Add a rule to send matching connections here."),
                    ),
            );
        }
        let columns = row()
            .px(px(20.))
            .pr(px(20. + SCROLL_GUTTER))
            .py_2()
            .gap_3()
            .border_y_1()
            .border_color(colors.border_variant)
            .text_size(px(13.))
            .text_color(colors.muted)
            .child(div().flex_1().min_w_0().child("Value"))
            .child(div().w(px(148.)).flex_shrink_0().child("Match"))
            .child(
                div()
                    .w(px(62.))
                    .flex_shrink_0()
                    .text_right()
                    .child("Priority"),
            )
            .child(div().w(px(104.)).flex_shrink_0());
        column()
            .size_full()
            .gap_4()
            .child(
                card(cx).mr(px(SCROLL_GUTTER)).py(px(16.)).child(
                    row()
                        .gap_4()
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("Unmatched traffic"),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .text_color(colors.muted)
                                        .child("Where connections go when no rule matches."),
                                ),
                        )
                        .child(default_selector),
                ),
            )
            .child(
                card(cx)
                    .mr(px(SCROLL_GUTTER))
                    .p_0()
                    .gap_0()
                    .flex_1()
                    .min_h_0()
                    .flex_shrink_1()
                    .overflow_hidden()
                    .child(toolbar)
                    .child(
                        div()
                            .px(px(20.))
                            .pb_3()
                            .text_size(px(14.))
                            .text_color(colors.muted)
                            .child(description),
                    )
                    .child(columns)
                    .child(list)
                    .child(
                        div()
                            .px(px(20.))
                            .py_3()
                            .border_t_1()
                            .border_color(colors.border_variant)
                            .text_size(px(13.))
                            .text_color(colors.muted)
                            .child("Lower priority numbers are checked first, across all groups."),
                    ),
            )
            .into_any_element()
    }
}
