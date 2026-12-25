use super::*;

pub(super) enum Panel {
    Manage(String),
    DisplayOptions(Option<String>),
    Route(String),
    Themes,
    RemoveTheme {
        id: String,
        name: String,
        count: usize,
    },
}

pub(super) fn dialog_card(
    id: &'static str,
    title: &'static str,
    width: f32,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    card(cx)
        .id(id)
        .role(Role::Dialog)
        .aria_label(title)
        .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
        .w(px(width))
        .max_w_full()
        .max_h(window.viewport_size().height - px(56.))
        .p(px(24.))
        .rounded(px(DIALOG_RADIUS))
        .gap_3()
        .shadow_md()
        .occlude()
        .child(heading(title).flex_shrink_0())
}

pub(super) fn value_button(
    id: &'static str,
    title: &'static str,
    value: String,
    cx: &App,
) -> Button {
    let colors = palette(cx);
    control(id, cx)
        .accessibility_label(format!("{title}, {value}, change"))
        .w_full()
        .h(px(44.))
        .px_3()
        .bg(colors.element)
        .border_1()
        .border_color(colors.border)
        .child(
            row()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(div().flex_1().min_w_0().truncate().child(value))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(colors.muted)
                        .child("Change"),
                ),
        )
}

pub(super) fn option_button(
    id: impl Into<ElementId>,
    title: String,
    selected: bool,
    cx: &App,
) -> Button {
    control(id, cx)
        .accessibility_label(title.clone())
        .selected_style(selected, cx)
        .w_full()
        .h(px(46.))
        .px_3()
        .flex_shrink_0()
        .child(
            row()
                .gap_3()
                .w_full()
                .min_w_0()
                .child(div().flex_1().min_w_0().truncate().child(title))
                .when(selected, |d| {
                    d.child(Icon::new(UiIcon::Check).size(px(18.)))
                }),
        )
}

impl Brewhale {
    pub(super) fn open_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.display_save_error = None;
        self.panel = Some(panel);
        self.focus_modal = true;
        cx.notify();
    }

    pub(super) fn render_panel(
        &self,
        panel: &Panel,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match panel {
            Panel::Manage(key) => self.manage_subscription(key, window, cx),
            Panel::DisplayOptions(_) => self.subscription_display_options(window, cx),
            Panel::Route(choice) => self.route_dialog(choice, window, cx),
            Panel::Themes => self.theme_dialog(window, cx),
            Panel::RemoveTheme { id, name, count } => {
                self.remove_theme_dialog(id, name, *count, window, cx)
            }
        }
    }

    fn panel_close(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        action_button("close-panel", cx)
            .min_w(px(96.))
            .label(label)
            .disabled_style(self.busy.is_some(), cx)
            .on_click(cx.listener(|this, _, window, cx| this.dismiss_overlay(window, cx)))
    }

    fn manage_subscription(
        &self,
        key: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let subscription = self
            .snapshot
            .as_ref()
            .and_then(|s| s.subscriptions.iter().find(|sub| sub.command_name() == key));
        let mut information = column().gap_3();
        if let Some(sub) = subscription {
            for field in Field::ALL.iter().copied() {
                if let Some(value) = subscription_info::value(field, sub) {
                    information = information.child(
                        row()
                            .items_start()
                            .flex_shrink_0()
                            .gap_4()
                            .child(
                                div()
                                    .w(px(172.))
                                    .flex_shrink_0()
                                    .text_size(px(14.))
                                    .text_color(muted(cx))
                                    .child(field.label()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_normal()
                                    .text_size(px(15.))
                                    .child(value),
                            ),
                    );
                }
            }
        } else {
            information = information.child("This subscription is no longer available.");
        }

        let name = subscription.map(|sub| sub.name.clone()).unwrap_or_default();
        let copied = self
            .copied
            .as_ref()
            .is_some_and(|(source, _)| source == &name);
        let display_name = name.clone();
        let disabled = self.busy.is_some() || subscription.is_none();
        let edit_key = key.to_owned();
        let copy_key = key.to_owned();
        let display_key = key.to_owned();
        let remove_key = key.to_owned();
        let actions = row()
            .flex_shrink_0()
            .gap_2()
            .child(
                action_button("edit-subscription", cx)
                    .label("Edit subscription")
                    .disabled_style(disabled, cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dismiss_overlay(window, cx);
                        this.work(
                            "Loading subscription…",
                            Work::Edit(edit_key.clone()),
                            false,
                            cx,
                        );
                    })),
            )
            .child(
                action_button("copy-subscription", cx)
                    .label(if copied { "Copied" } else { "Copy link" })
                    .accessibility_label("Copy subscription link")
                    .w(px(118.))
                    .disabled_style(disabled, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.work("Copying link…", Work::Copy(copy_key.clone()), false, cx)
                    })),
            )
            .child(
                action_button("subscription-display-options", cx)
                    .label("Display options")
                    .disabled_style(disabled, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_panel(Panel::DisplayOptions(Some(display_key.clone())), cx)
                    })),
            );
        let footer = row()
            .flex_shrink_0()
            .pt_1()
            .justify_between()
            .child(
                action_button("remove-subscription", cx)
                    .label("Remove subscription")
                    .text_color(palette(cx).error)
                    .disabled_style(disabled, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panel = None;
                        this.confirm(
                            "Remove subscription".into(),
                            format!("Remove {name} and its servers?"),
                            Work::Command(
                                vec![
                                    "sub".into(),
                                    "remove".into(),
                                    "--".into(),
                                    remove_key.clone(),
                                ],
                                None,
                            ),
                            cx,
                        )
                    })),
            )
            .child(self.panel_close("Done", cx));
        dialog_card(
            "subscription-dialog",
            "Manage subscription",
            664.,
            window,
            cx,
        )
        .child(
            div()
                .flex_shrink_0()
                .truncate()
                .text_color(muted(cx))
                .child(display_name),
        )
        .child(actions)
        .child(
            information
                .id("subscription-information-scroll")
                .min_h_0()
                .flex_shrink_1()
                .p_4()
                .rounded(px(CONTROL_RADIUS))
                .bg(palette(cx).background)
                .overflow_y_scrollbar(),
        )
        .child(footer)
        .into_any_element()
    }

    fn route_dialog(&self, choice: &str, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let changed = self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.default_route != choice);
        let mut options = column().gap_1().flex_shrink_0();
        for (route, label) in [("proxy", "Through VPN"), ("direct", "Direct connection")] {
            options = options.child(
                option_button(route, label.into(), choice == route, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.panel = Some(Panel::Route(route.into()));
                        cx.notify();
                    },
                )),
            );
        }
        let choice = choice.to_owned();
        let save = control("save-route", cx)
            .label("Save")
            .w(px(104.))
            .map(|b| theme::primary_button(b, cx))
            .disabled_style(!changed || self.busy.is_some(), cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.dismiss_overlay(window, cx);
                this.command(
                    "Applying default route…",
                    vec!["default".into(), choice.clone()],
                    cx,
                );
            }));
        dialog_card("route-dialog", "Unmatched traffic", 500., window, cx)
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(muted(cx))
                    .whitespace_normal()
                    .child("Choose how to route connections when no rule matches."),
            )
            .child(options)
            .child(
                row()
                    .justify_end()
                    .pt_2()
                    .gap_2()
                    .child(self.panel_close("Cancel", cx))
                    .child(save),
            )
            .into_any_element()
    }

    fn theme_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut themes = column()
            .gap_1()
            .id("theme-options")
            .min_h_0()
            .flex_shrink_1()
            .mr(px(-SCROLL_GUTTER))
            .pr(px(SCROLL_GUTTER))
            .overflow_y_scrollbar();
        for (index, family) in self.themes.families().enumerate() {
            let first = &family[0];
            let mut header = row()
                .gap_3()
                .min_h(px(32.))
                .flex_shrink_0()
                .when(index > 0, |d| {
                    d.mt_2().pt_3().border_t_1().border_color(border(cx))
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted(cx))
                        .child(first.family.clone()),
                );
            if let Some(count) = self.themes.removal_count(&first.id) {
                let id = first.id.clone();
                let name = first.family.clone();
                header = header.child(
                    action_button(("remove-theme", index), cx)
                        .label(if count > 1 { "Remove set" } else { "Remove" })
                        .h(px(36.))
                        .text_color(palette(cx).error)
                        .accessibility_label(format!("Remove {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_panel(
                                Panel::RemoveTheme {
                                    id: id.clone(),
                                    name: name.clone(),
                                    count,
                                },
                                cx,
                            )
                        })),
                );
            }
            themes = themes.child(header);
            for theme in family {
                let id = theme.id.clone();
                let selected = id == self.themes.selected;
                themes = themes.child(
                    option_button(
                        SharedString::from(format!("theme-{id}")),
                        theme.name.clone(),
                        selected,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dismiss_overlay(window, cx);
                        if !selected && let Err(error) = this.themes.select(&id, cx) {
                            this.error = Some(error);
                        }
                        cx.notify();
                    })),
                );
            }
        }
        dialog_card("theme-dialog", "Theme", 560., window, cx)
            .child(themes)
            .child(
                row()
                    .flex_shrink_0()
                    .justify_between()
                    .pt_4()
                    .border_t_1()
                    .border_color(border(cx))
                    .child(
                        action_button("import-theme", cx)
                            .label("Import theme")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_overlay(window, cx);
                                this.import_theme(window, cx)
                            })),
                    )
                    .child(self.panel_close("Done", cx)),
            )
            .into_any_element()
    }

    fn remove_theme_dialog(
        &self,
        id: &str,
        name: &str,
        count: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = if count == 1 {
            format!("Remove “{name}” from Brewhale?")
        } else {
            format!("Remove all {count} themes in “{name}”?")
        };
        let id = id.to_owned();
        let remove = control("confirm-remove-theme", cx)
            .label(if count > 1 { "Remove set" } else { "Remove" })
            .danger()
            .text_color(cx.theme().danger_foreground)
            .on_click(cx.listener(
                move |this, _, window, cx| match this.themes.remove(&id, cx) {
                    Ok(()) => this.open_panel(Panel::Themes, cx),
                    Err(error) => {
                        this.panel = None;
                        this.error = Some(error);
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                },
            ));
        dialog_card("remove-theme-dialog","Remove theme",500.,window,cx)
            .child(div().whitespace_normal().child(message))
            .child(div().text_size(px(14.)).text_color(muted(cx)).whitespace_normal()
                .child("The original file is kept. If the active theme is removed, Brewhale switches to Brewhale Dark."))
            .child(row().justify_end().pt_2().gap_2().child(self.panel_close("Cancel",cx)).child(remove))
            .into_any_element()
    }
}
