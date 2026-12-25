use super::*;
use gpui_kit::component::tooltip::Tooltip;

const MATCH_WIDTH: f32 = 156.;
const PRIORITY_WIDTH: f32 = 76.;
const EDIT_WIDTH: f32 = 68.;
const REMOVE_WIDTH: f32 = 92.;
const ACTION_GAP: f32 = 4.;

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
        "geosite" => "GeoSite list",
        "cidr" => "IP range (CIDR)",
        "geoip" => "GeoIP list",
        "process" => "Process name",
        "path" => "Application path",
        other => other,
    }
}

fn rule_row(cx: &App) -> Div {
    row()
        .flex_shrink_0()
        .px(px(20.))
        .gap_3()
        .border_t_1()
        .border_color(border(cx))
}

fn rule_columns(family: &'static str, cx: &App) -> Div {
    let value = match family {
        "Domains" => "Domain or list",
        "IP addresses" => "Network or list",
        "Applications" => "Process or path",
        _ => "Value",
    };
    rule_row(cx)
        .h(px(36.))
        .text_size(px(13.))
        .text_color(muted(cx))
        .child(div().flex_1().min_w_0().child(value))
        .child(div().w(px(MATCH_WIDTH)).flex_shrink_0().child("Match type"))
        .child(
            div()
                .w(px(PRIORITY_WIDTH))
                .flex_shrink_0()
                .text_center()
                .child("Priority"),
        )
        .child(
            div()
                .w(px(EDIT_WIDTH + ACTION_GAP + REMOVE_WIDTH))
                .flex_shrink_0(),
        )
}

fn group_key(action: &str, family: &str) -> String {
    format!("routing-type:{action}:{family}")
}

impl Brewhale {
    pub(super) fn reveal_rule_group(&mut self, action: &str, kind: &str) {
        self.routing_action = Some(action.to_owned());
        self.collapsed.remove(&group_key(action, rule_family(kind)));
    }

    pub(super) fn routing(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let colors = palette(cx);
        let route = snapshot.default_route.clone();
        let label = if route == "proxy" {
            "Through VPN"
        } else {
            "Direct connection"
        };
        let default_route = settings_header("Unmatched traffic", label, cx)
            .h(px(50.))
            .child(
                settings_action("default-route", "Change route", cx)
                    .accessibility_label(format!(
                        "Change route for unmatched traffic, currently {label}"
                    ))
                    .disabled_style(self.busy.is_some(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_panel(Panel::Route(route.clone()), cx)
                    })),
            );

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
        let mut tabs = row()
            .gap_1()
            .p_1()
            .rounded(px(CONTROL_RADIUS))
            .bg(colors.element)
            .flex_1()
            .min_w_0();
        for action in &actions {
            let count = snapshot
                .rules
                .iter()
                .filter(|rule| rule.action == *action)
                .count();
            let selected = *action == active;
            let action = (*action).to_owned();
            tabs = tabs.child(
                control(SharedString::from(format!("routing-tab-{action}")), cx)
                    .accessibility_label(format!("{} rules: {count}", route_name(&action)))
                    .label(format!("{}  {count}", route_name(&action)))
                    .flex_1()
                    .min_w_0()
                    .h(px(36.))
                    .rounded(px(8.))
                    .selected_style(selected, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.routing_action = Some(action.clone());
                        cx.notify();
                    })),
            );
        }
        let add_route = active.to_owned();
        let toolbar = toolbar().child(tabs).child(
            toolbar_add("add-rule", "Add rule", cx)
                .disabled_style(self.busy.is_some(), cx)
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
            .gap_4()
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
            let collapse_key = group_key(active, family);
            let expanded = !self.collapsed.contains(&collapse_key);
            let count = matching.len();
            let unit = if count == 1 { "rule" } else { "rules" };
            let header = self.group_header(
                collapse_key,
                family.into(),
                &format!("{count} {unit}"),
                expanded,
                cx,
            );
            let mut group = card(cx).p_0().gap_0().overflow_hidden().child(header);
            if !expanded {
                list = list.child(group);
                continue;
            }
            group = group.child(rule_columns(family, cx));
            for (index, rule) in matching {
                let rule = rule.clone();
                let original = rule.clone();
                let priority = index + 1;
                let full_value = rule.value.clone();
                let message = format!("Remove {} {} → {}?", rule.kind, rule.value, rule.action);
                group = group.child(
                    rule_row(cx)
                        .h(px(56.))
                        .hover(|style| style.bg(colors.hover))
                        .child(
                            div()
                                .id(("routing-value", index))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(rule.value.clone())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(full_value.clone()).build(window, cx)
                                }),
                        )
                        .child(
                            div()
                                .w(px(MATCH_WIDTH))
                                .flex_shrink_0()
                                .text_size(px(14.))
                                .text_color(colors.muted)
                                .child(match_name(&rule.kind).to_owned()),
                        )
                        .child(
                            div()
                                .w(px(PRIORITY_WIDTH))
                                .flex_shrink_0()
                                .text_center()
                                .text_size(px(14.))
                                .text_color(colors.muted)
                                .child(priority.to_string()),
                        )
                        .child(
                            row()
                                .gap(px(ACTION_GAP))
                                .flex_shrink_0()
                                .child(
                                    control(("edit-rule", index), cx)
                                        .label("Edit")
                                        .accessibility_label(format!(
                                            "Edit rule {priority}, {}",
                                            rule.value
                                        ))
                                        .w(px(EDIT_WIDTH))
                                        .disabled_style(self.busy.is_some(), cx)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_editor(
                                                EditorKind::EditRule {
                                                    priority,
                                                    original: original.clone(),
                                                },
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    control(("remove-rule", index), cx)
                                        .label("Remove")
                                        .accessibility_label(format!(
                                            "Remove rule {priority}, {}",
                                            rule.value
                                        ))
                                        .w(px(REMOVE_WIDTH))
                                        .disabled_style(self.busy.is_some(), cx)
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
                        ),
                );
            }
            list = list.child(group);
        }
        if rules.is_empty() {
            list = list.child(
                card(cx)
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
                            .child("Choose Add rule to create the first rule for this tab."),
                    ),
            );
        }
        column()
            .size_full()
            .gap_4()
            .child(
                card(cx)
                    .mr(px(SCROLL_GUTTER))
                    .py(px(16.))
                    .child(default_route),
            )
            .child(toolbar)
            .child(list)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .text_color(colors.muted)
                    .child(
                        "Lower numbers are checked first across all tabs. The first match wins.",
                    ),
            )
            .into_any_element()
    }
}
