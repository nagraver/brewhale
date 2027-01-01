use super::*;

/// A draft is private to the dialog. Only Save changes the VPN profile.
pub(super) struct Draft {
    custom: bool,
    ids: HashSet<String>,
    interval: u64,
    filter: Entity<InputState>,
    _subscription: Subscription,
    pub(super) error: Option<String>,
}

impl Brewhale {
    pub(super) fn open_auto_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &self.snapshot else { return };
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter servers"));
        let subscription = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
        self.auto_dialog = Some(Draft {
            custom: s.auto_select.servers.is_some(),
            ids: s.auto_select.servers.iter().flatten().cloned().collect(),
            interval: s.auto_select.interval,
            filter,
            _subscription: subscription,
            error: None,
        });
        self.focus_modal = true;
        cx.notify();
    }

    fn edit_auto(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        if self.busy.is_none()
            && let Some(draft) = &mut self.auto_dialog
        {
            draft.error = None;
            change(draft);
            cx.notify();
        }
    }

    fn auto_servers(
        &self,
        draft: &Draft,
        s: &Snapshot,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let query = draft.filter.read(cx).value().trim().to_lowercase();
        let mut list = column()
            .id("auto-candidates")
            .min_h_0()
            .flex_1()
            .pr(px(SCROLL_GUTTER))
            .overflow_y_scrollbar();
        let mut any = false;
        for sub in &s.subscriptions {
            let group_matches = sub.name.to_lowercase().contains(&query);
            let nodes: Vec<_> = sub
                .nodes
                .iter()
                .filter(|node| group_matches || node.name.to_lowercase().contains(&query))
                .collect();
            if nodes.is_empty() {
                continue;
            }
            any = true;
            let ids: Vec<_> = nodes.iter().map(|n| n.id.clone()).collect();
            let count = ids.iter().filter(|id| draft.ids.contains(*id)).count();
            let all = count == ids.len();
            list = list.child(
                row()
                    .h(px(46.))
                    .gap_2()
                    .px_2()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(sub.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(colors.muted)
                            .child(format!("{count} / {}", ids.len())),
                    )
                    .child(
                        control(
                            SharedString::from(format!("pool-{}", sub.command_name())),
                            cx,
                        )
                        .label(match (all, query.is_empty()) {
                            (true, true) => "Clear all",
                            (false, true) => "Select all",
                            (true, false) => "Clear matches",
                            (false, false) => "Select matches",
                        })
                        .h(px(34.))
                        .text_size(px(14.))
                        .disabled_style(read_only, cx)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_auto(cx, |draft| {
                                for id in &ids {
                                    if all {
                                        draft.ids.remove(id);
                                    } else {
                                        draft.ids.insert(id.clone());
                                    }
                                }
                            })
                        })),
                    ),
            );
            for node in nodes {
                let id = node.id.clone();
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(8.))
                        .hover(|d| d.bg(colors.button_hover))
                        .child(
                            Checkbox::new(SharedString::from(format!(
                                "candidate-{}-{id}",
                                sub.command_name()
                            )))
                            .label(format!(
                                "{}    ·    {} / {}",
                                node.name,
                                node.protocol.to_uppercase(),
                                node.transport
                            ))
                            .w_full()
                            .min_h(px(40.))
                            .py_2()
                            .px_3()
                            .large()
                            .rounded(px(8.))
                            .checked(draft.ids.contains(&id))
                            .disabled(read_only)
                            .on_change(cx.listener(
                                move |this, checked: &bool, _, cx| {
                                    this.edit_auto(cx, |draft| {
                                        if *checked {
                                            draft.ids.insert(id.clone());
                                        } else {
                                            draft.ids.remove(&id);
                                        }
                                    })
                                },
                            )),
                        ),
                );
            }
        }
        if !any {
            list = list.child(
                div()
                    .py_4()
                    .text_color(colors.muted)
                    .child("No matching servers."),
            );
        }
        list.into_any_element()
    }

    pub(super) fn auto_settings(
        &self,
        draft: &Draft,
        s: &Snapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let busy = self.busy.is_some();
        let active = s.tun.active() && (s.displayed_selection() == "auto" || s.selected == "auto");
        let ids: Vec<_> = s
            .nodes
            .iter()
            .filter(|n| draft.ids.contains(&n.id))
            .map(|n| n.id.clone())
            .collect();
        let count = ids.len();
        let settings = AutoSelect {
            servers: draft.custom.then_some(ids),
            interval: draft.interval,
        };
        let invalid = draft.custom && count == 0;
        let mut scope = row()
            .gap_1()
            .p_1()
            .bg(colors.element)
            .rounded(px(CONTROL_RADIUS));
        for (custom, label) in [(false, "All servers"), (true, "Custom list")] {
            scope = scope.child(
                control(label, cx)
                    .label(label)
                    .w(px(136.))
                    .h(px(36.))
                    .text_size(px(15.))
                    .selected_style(draft.custom == custom, cx)
                    .disabled_style(busy || active, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_auto(cx, |draft| draft.custom = custom)
                    })),
            );
        }
        let mut intervals = row()
            .gap_1()
            .p_1()
            .bg(colors.element)
            .rounded(px(CONTROL_RADIUS));
        for (interval, label) in [
            (30, "30 sec"),
            (60, "1 min"),
            (180, "3 min"),
            (300, "5 min"),
        ] {
            intervals = intervals.child(
                control(label, cx)
                    .label(label)
                    .w(px(66.))
                    .h(px(36.))
                    .px_1()
                    .text_size(px(14.))
                    .selected_style(interval == draft.interval, cx)
                    .disabled_style(busy || active, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_auto(cx, |draft| draft.interval = interval)
                    })),
            );
        }
        let needs_update = s.tun.auto_update_required && settings != AutoSelect::default();
        let blocked = needs_update && s.selected == "auto";
        let note = if let Some(error) = &draft.error {
            Some(error.clone())
        } else if active {
            Some("Choose a manual server or disconnect to edit Auto select.".into())
        } else if blocked {
            Some("Click Update service in the status bar before saving these settings.".into())
        } else if needs_update {
            Some(
                "You can save this selection. Update the helper before switching to Auto select."
                    .into(),
            )
        } else {
            None
        };
        let mut footer = row().flex_shrink_0().justify_end().pt_2().gap_2().child(
            control("cancel-auto", cx)
                .label(if active { "Done" } else { "Cancel" })
                .disabled_style(busy, cx)
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_overlay(window, cx))),
        );
        if !active {
            footer = footer.child(
                control("save-auto", cx)
                    .label("Save")
                    .w(px(104.))
                    .map(|b| theme::primary_button(b, cx))
                    .disabled_style(busy || blocked || invalid || settings == s.auto_select, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Ok(input) = serde_json::to_string(&settings) {
                            this.work("Saving Auto select…", Work::AutoSettings(input), false, cx);
                        }
                    })),
            );
        }
        let mut dialog = card(cx)
            .id("auto-settings-dialog")
            .role(Role::Dialog)
            .aria_label("Auto select settings")
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .w(px(640.))
            .max_w_full()
            .max_h(window.viewport_size().height - px(56.))
            .p(px(24.))
            .rounded(px(DIALOG_RADIUS))
            .shadow_md()
            .gap_3()
            .child(
                column().flex_shrink_0().gap_1().pb_1()
                    .child(heading("Auto select"))
                    .child(div().text_size(px(14.)).text_color(colors.muted).whitespace_normal()
                        .child("Brewhale measures latency and chooses the fastest available server.")),
            )
            .child(row().justify_between().flex_shrink_0().child("Check latency every").child(intervals))
            .child(row().justify_between().flex_shrink_0().child("Eligible servers").child(scope));
        if draft.custom {
            let filter = row()
                .gap_3()
                .flex_shrink_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&draft.filter).cleanable(true)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(if invalid {
                            colors.warning
                        } else {
                            colors.muted
                        })
                        .child(format!("{count} of {} selected", s.nodes.len())),
                )
                .child(
                    control("clear-pool", cx)
                        .label("Clear")
                        .h(px(36.))
                        .text_size(px(14.))
                        .disabled_style(count == 0 || busy || active, cx)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edit_auto(cx, |draft| draft.ids.clear())
                        })),
                );
            dialog = dialog.h(px(700.)).child(filter).child(self.auto_servers(
                draft,
                s,
                busy || active,
                cx,
            ));
        } else {
            dialog = dialog.child(
                div()
                    .text_size(px(14.))
                    .text_color(colors.muted)
                    .child("Includes new servers added by subscription updates."),
            );
        }
        dialog
            .when_some(note, |d, note| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(14.))
                        .text_color(colors.warning)
                        .whitespace_normal()
                        .child(note),
                )
            })
            .child(footer)
            .into_any_element()
    }
}
