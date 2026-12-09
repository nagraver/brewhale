use super::*;

impl Brewhale {
    pub(super) fn subscription_display_options(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = palette(cx);
        let visible = Field::ALL
            .iter()
            .filter(|field| self.subscription_display.enabled(**field))
            .count();
        let mut options = column().gap(px(10.));
        for fields in Field::ALL.chunks(2) {
            let mut line = row().gap(px(10.)).flex_shrink_0();
            for field in fields.iter().copied() {
                line = line.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(CONTROL_RADIUS))
                        .bg(colors.element)
                        .hover(move |style| style.bg(colors.hover))
                        .child(
                            // The checkbox itself fills the cell, so padding and empty
                            // space activate the same accessible, keyboard-ready control.
                            Checkbox::new(SharedString::from(format!("show-{}", field.key())))
                                .label(field.label())
                                .large()
                                .w_full()
                                .min_h(px(56.))
                                .px(px(14.))
                                .py(px(16.))
                                .rounded(px(CONTROL_RADIUS))
                                .cursor_pointer()
                                .checked(self.subscription_display.enabled(field))
                                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                    this.display_save_error = this
                                        .subscription_display
                                        .set(&this.backend.home, field, *checked)
                                        .err();
                                    cx.notify();
                                })),
                        ),
                );
            }
            options = options.child(line);
        }

        card(cx)
            .id("subscription-display-dialog")
            .role(Role::Dialog)
            .aria_label("Subscription display options")
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .w(px(680.))
            .max_w_full()
            .max_h(window.viewport_size().height - px(64.))
            .rounded(px(DIALOG_RADIUS))
            .p(px(24.))
            .gap_4()
            .shadow_md()
            .child(
                column()
                    .flex_shrink_0()
                    .gap_2()
                    .child(heading("Subscription information"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(colors.muted)
                            .whitespace_normal()
                            .child("Choose what appears on Servers. These choices apply to all subscriptions and are saved immediately."),
                    ),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(14.))
                            .text_color(colors.muted)
                            .child(format!("{visible} of {} fields shown", Field::ALL.len())),
                    )
                    .child(
                        control("show-all-subscription-fields", cx)
                            .label("Show all")
                            .disabled_style(visible == Field::ALL.len(), cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.display_save_error = this
                                    .subscription_display
                                    .set_all(&this.backend.home, true)
                                    .err();
                                cx.notify();
                            })),
                    )
                    .child(
                        control("hide-all-subscription-fields", cx)
                            .label("Hide all")
                            .disabled_style(visible == 0, cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.display_save_error = this
                                    .subscription_display
                                    .set_all(&this.backend.home, false)
                                    .err();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                options
                    .id("subscription-options-scroll")
                    .min_h_0()
                    .flex_shrink_1()
                    .pr(px(SCROLL_GUTTER))
                    .overflow_y_scrollbar(),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(14.))
                    .text_color(colors.muted)
                    .whitespace_normal()
                    .child("Hidden fields remain in Subscription details. Fields the provider has not supplied stay hidden on Servers."),
            )
            .when_some(self.display_save_error.clone(), |d, error| {
                d.child(div().text_color(colors.error).child(error))
            })
            .child(
                row().flex_shrink_0().justify_end().child(
                    control("close-display-options", cx)
                        .label("Done")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.display_options_open = false;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }
}
