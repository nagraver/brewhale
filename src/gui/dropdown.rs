//! Flat choice lists and action menus with a retained enter/exit surface.
//! GPUI's styled Select unmounts immediately on close. Keeping this small view
//! on the public Base primitives lets both directions share the same motion.
use super::theme::{self, ButtonStateExt, CONTROL_RADIUS, palette};
use gpui_kit::assets::IconName;
use gpui_kit::base::{
    Align, ElementExt, POPUP_PRIORITY, Placement, Positioner, Presence, Select as BaseSelect,
    actions::{Cancel, Confirm, SelectDown, SelectUp},
    motion::Transition,
};
use gpui_kit::component::{
    Icon, IndexPath, Sizable, Size, StyledExt, button::Button, scroll::ScrollableElement,
};
use gpui_kit::{prelude::*, *};
use std::{rc::Rc, time::Duration};

const MOTION: Duration = Duration::from_millis(150);
const ROW_HEIGHT: f32 = 42.;
type ActionHandler = Rc<dyn Fn(&mut Window, &mut App)>;

// A keyboard cursor uses an inset text-colored line, distinct from selection's fill.
fn focus_outline(radius: f32, color: Hsla) -> Div {
    div()
        .absolute()
        .top(px(4.))
        .left(px(4.))
        .right(px(4.))
        .bottom(px(4.))
        .rounded(px(radius - 4.))
        .border_1()
        .border_color(color)
}

pub trait SelectItems: 'static {
    type Value;
}
impl SelectItems for Vec<SharedString> {
    type Value = SharedString;
}
pub enum SelectEvent<D: SelectItems> {
    Confirm(Option<D::Value>),
}

#[derive(Clone, Default)]
struct Options {
    style: StyleRefinement,
    label: SharedString,
    action_label: Option<SharedString>,
    prefix: SharedString,
    disabled: bool,
}

pub struct SelectState<D: SelectItems> {
    items: D,
    selected: Option<usize>,
    cursor: usize,
    hovered: Option<usize>,
    open: bool,
    focus: FocusHandle,
    menu_focus: FocusHandle,
    bounds: Bounds<Pixels>,
    scroll: ScrollHandle,
    options: Options,
    actions: Option<Vec<ActionItem>>,
    pending_action: Option<ActionHandler>,
    _focus_events: Vec<Subscription>,
}
impl EventEmitter<SelectEvent<Vec<SharedString>>> for SelectState<Vec<SharedString>> {}
impl Focusable for SelectState<Vec<SharedString>> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl SelectState<Vec<SharedString>> {
    pub fn new(
        items: Vec<SharedString>,
        selected: Option<IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let menu_focus = cx.focus_handle();
        let focus_events = vec![
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()),
            cx.on_focus(&menu_focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus, window, |this, window, cx| this.blur(window, cx)),
            cx.on_blur(&menu_focus, window, |this, window, cx| {
                this.blur(window, cx)
            }),
        ];
        let selected = selected.map(|i| i.row).filter(|i| *i < items.len());
        Self {
            items,
            selected,
            cursor: selected.unwrap_or(0),
            hovered: None,
            open: false,
            focus,
            menu_focus,
            bounds: Bounds::default(),
            scroll: ScrollHandle::new(),
            options: Options::default(),
            actions: None,
            pending_action: None,
            _focus_events: focus_events,
        }
    }
    pub fn selected_value(&self) -> Option<&SharedString> {
        self.selected.and_then(|i| self.items.get(i))
    }
    pub fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = index.map(|i| i.row).filter(|i| *i < self.items.len());
        if !self.open {
            self.cursor = self.selected.unwrap_or(0);
        }
        cx.notify();
    }
    pub fn set_items(&mut self, items: Vec<SharedString>, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_value().cloned();
        self.selected = selected.and_then(|value| items.iter().position(|v| *v == value));
        self.items = items;
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        cx.notify();
    }
    fn blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open && !self.focus.is_focused(window) && !self.menu_focus.is_focused(window) {
            self.open = false;
        }
        cx.notify();
    }
    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && (self.options.disabled || self.pending_action.is_some() || self.items.is_empty())
        {
            return;
        }
        if self.open == open {
            return;
        }
        self.open = open;
        self.hovered = None;
        if open {
            self.cursor = self.selected.unwrap_or(0);
            self.scroll.scroll_to_item(self.cursor);
            self.menu_focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }
    fn navigate(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.set_open(true, window, cx);
            return;
        }
        if self.items.is_empty() {
            return;
        }
        self.cursor = if forward {
            (self.cursor + 1) % self.items.len()
        } else {
            (self.cursor + self.items.len() - 1) % self.items.len()
        };
        self.scroll.scroll_to_item(self.cursor);
        cx.notify();
    }
    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open || self.options.disabled || index >= self.items.len() {
            return;
        }
        self.set_open(false, window, cx);
        if let Some(items) = &self.actions {
            // Run an action only once the outgoing surface is absent. A newly
            // opened dialog then cannot appear underneath the closing menu.
            self.pending_action = Some(items[index].handler.clone());
        } else {
            self.selected = Some(index);
            cx.emit(SelectEvent::Confirm(Some(self.items[index].clone())));
        }
        cx.notify();
    }
    fn surface(&self, progress: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = palette(cx);
        let is_action = self.actions.is_some();
        let keyboard = self.menu_focus.is_focused(window) && window.last_input_was_keyboard();
        let mut list = div()
            .id("dropdown-items")
            .flex()
            .flex_col()
            .p(px(4.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        for (index, label) in self.items.iter().enumerate() {
            let item = self.actions.as_ref().and_then(|items| items.get(index));
            let current = self.cursor == index;
            let keyboard_focused = current && keyboard;
            let highlighted = if keyboard {
                current
            } else {
                self.hovered == Some(index)
            };
            let checked = !is_action && self.selected == Some(index);
            let destructive = item.is_some_and(|item| item.destructive);
            let option = div()
                .id(("option", index))
                .role(if is_action {
                    Role::MenuItem
                } else {
                    Role::ListBoxOption
                })
                .aria_label(label.clone())
                .aria_selected(checked)
                .when(current, |d| d.aria_active_descendant())
                .h(px(ROW_HEIGHT))
                .flex_shrink_0()
                .flex()
                .relative()
                .items_center()
                .gap_2()
                .px(px(10.))
                .rounded(px(8.))
                // Keep the same inset in every state, keeping labels aligned.
                .border_2()
                .border_color(colors.border.opacity(0.))
                .text_size(px(16.))
                .text_color(if destructive {
                    colors.error
                } else if checked {
                    colors.selected_text()
                } else if highlighted {
                    colors.hover_text()
                } else {
                    colors.text
                })
                .when(checked || highlighted, |d| {
                    d.bg(if destructive {
                        colors.error_bg
                    } else if checked {
                        colors.selected
                    } else {
                        colors.button_hover
                    })
                })
                .on_hover(cx.listener(move |this, hovered, window, cx| {
                    if this.open {
                        if *hovered {
                            this.hovered = Some(index);
                            // Keyboard scrolling can move rows under a stationary
                            // pointer; those hover events must not steal its cursor.
                            if !window.last_input_was_keyboard() {
                                this.cursor = index;
                            }
                        } else if this.hovered == Some(index) {
                            this.hovered = None;
                        }
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.confirm(index, window, cx)))
                .on_a11y_action(AccessibleAction::Click, {
                    let view = cx.entity();
                    move |_, window, cx| view.update(cx, |this, cx| this.confirm(index, window, cx))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .child(label.clone()),
                )
                .child(div().w(px(18.)).when(checked, |d| {
                    d.child(Icon::new(IconName::Check).size(px(16.)))
                }))
                .when(keyboard_focused, |d| {
                    d.child(focus_outline(
                        8.,
                        if checked {
                            colors.selected_text()
                        } else {
                            colors.text
                        },
                    ))
                });
            // One direct child per option keeps keyboard scrolling indexed
            // correctly even when an action has a separator above it.
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .when(item.is_some_and(|item| item.separator_before), |d| {
                        d.child(div().h(px(1.)).my(px(4.)).bg(colors.border))
                    })
                    .child(option),
            );
        }
        let list = list.vertical_scrollbar(&self.scroll);
        // Fade the shadow's ink too: GPUI doesn't composite an entire subtree,
        // so an unchanged shadow would show through a half-transparent panel.
        let strength = progress * progress * progress;
        let shadow = vec![
            BoxShadow::new(px(0.), px(0.), colors.text.opacity(0.1 * strength))
                .spread_radius(px(1.)),
            BoxShadow::new(px(0.), px(4.), hsla(0., 0., 0., 0.1 * strength))
                .blur_radius(px(3.))
                .spread_radius(px(-1.)),
            BoxShadow::new(px(0.), px(2.), hsla(0., 0., 0., 0.1 * strength))
                .blur_radius(px(2.))
                .spread_radius(px(-2.)),
        ];
        div()
            .id("dropdown-surface")
            .role(if is_action { Role::Menu } else { Role::ListBox })
            .aria_label(self.options.label.clone())
            .key_context("Select")
            .track_focus(&self.menu_focus)
            .occlude()
            .relative()
            .top(px(-8. * (1. - progress)))
            .opacity(progress)
            .w(if is_action {
                px(280.)
            } else {
                self.bounds.size.width
            })
            .rounded(px(CONTROL_RADIUS))
            .bg(colors.elevated)
            .shadow(shadow)
            .on_action(cx.listener(|this, _: &SelectDown, window, cx| {
                this.navigate(true, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &SelectUp, window, cx| {
                this.navigate(false, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.confirm(this.cursor, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.set_open(false, window, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                // A trigger pressed during exit reverses the existing motion.
                // Other outside clicks remain consumed until the surface is gone.
                if !this.open && this.bounds.contains(&event.position) {
                    return;
                }
                this.set_open(false, window, cx);
                cx.stop_propagation();
            }))
            .child(list)
            .into_any_element()
    }
}
impl Render for SelectState<Vec<SharedString>> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = palette(cx);
        let is_action = self.actions.is_some();
        let disabled = self.options.disabled || self.pending_action.is_some();
        if self.options.disabled && self.open {
            self.set_open(false, window, cx);
        }
        let motion = Presence::new(
            (ElementId::from(("dropdown", cx.entity_id())), "presence"),
            self.open,
        )
        .transition(Transition::new(MOTION))
        .sample(window, cx);
        if !motion.should_render()
            && let Some(action) = self.pending_action.take()
        {
            window.defer(cx, move |window, cx| action(window, cx));
        }
        let value = self.selected_value().cloned().unwrap_or_default();
        let label = SharedString::from(format!("{}{}", self.options.prefix, value));
        let entity = cx.entity();
        let trigger = if is_action {
            Button::new("action-menu-trigger")
                .map(|button| {
                    if let Some(label) = &self.options.action_label {
                        button.w(px(122.)).child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(label.clone())
                                .child(Icon::new(IconName::ChevronDown).size(px(16.))),
                        )
                    } else {
                        button.icon(IconName::Ellipsis).w(px(40.))
                    }
                })
                .accessibility_label(self.options.label.clone())
                .large()
                .h(px(40.))
                .text_size(px(16.))
                .rounded(px(CONTROL_RADIUS))
                .map(|b| theme::quiet_button(b, cx))
                .when(self.options.action_label.is_some(), |b| {
                    b.bg(colors.element).border_1().border_color(colors.border)
                })
                .selected_style(self.open, cx)
                .disabled_style(disabled, cx)
                .track_focus(&self.focus)
                .on_click(cx.listener(|this, _, window, cx| this.set_open(!this.open, window, cx)))
                .into_any_element()
        } else {
            div()
                .id("select-trigger")
                .h(px(44.))
                .w_full()
                .flex()
                .relative()
                .items_center()
                .gap_2()
                .px(px(14.))
                .rounded(px(CONTROL_RADIUS))
                .bg(colors.element)
                .border_2()
                .border_color(colors.border)
                .text_size(px(16.))
                .text_color(colors.text)
                .refine_style(&self.options.style)
                .when(self.open, |d| {
                    d.bg(colors.selected).text_color(colors.selected_text())
                })
                .when(disabled, |d| d.opacity(0.5))
                .when(!disabled, |d| {
                    d.when(!self.open, |d| {
                        d.hover(|d| d.bg(colors.button_hover).text_color(colors.hover_text()))
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.set_open(!this.open, window, cx)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .child(label.clone()),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(16.))
                        .text_color(colors.muted),
                )
                .when(
                    !disabled && self.focus.is_focused(window) && window.last_input_was_keyboard(),
                    |d| d.child(focus_outline(CONTROL_RADIUS, colors.text)),
                )
                .into_any_element()
        };
        let mut content = div()
            .relative()
            .w_full()
            .on_prepaint(move |bounds, _, cx| entity.update(cx, |this, _| this.bounds = bounds))
            .child(trigger);
        if motion.should_render() {
            let surface = self.surface(motion.progress, window, cx);
            content = content.child(
                deferred(
                    Positioner::side(self.bounds)
                        .placement(Placement::Bottom)
                        .align(if is_action { Align::End } else { Align::Start })
                        .offset(px(6.))
                        .margin(px(8.))
                        .child(surface),
                )
                .with_priority(POPUP_PRIORITY),
            );
        }
        if is_action {
            div()
                .key_context("Select")
                .on_action(
                    cx.listener(|this, _: &SelectDown, window, cx| this.navigate(true, window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &SelectUp, window, cx| this.navigate(false, window, cx)),
                )
                .child(content)
                .into_any_element()
        } else {
            BaseSelect::new("brewhale-select")
                .open(self.open)
                .disabled(disabled)
                .focus_handle(&self.focus)
                .content_focus_handle(&self.menu_focus)
                .accessibility_label(self.options.label.clone())
                .accessibility_value(label)
                .on_open_change({
                    let view = cx.entity();
                    move |open, window, cx| {
                        view.update(cx, |this, cx| this.set_open(open, window, cx))
                    }
                })
                .child(content)
                .into_any_element()
        }
    }
}

#[derive(IntoElement)]
pub struct Select {
    state: Entity<SelectState<Vec<SharedString>>>,
    options: Options,
}
impl Select {
    pub fn new(state: &Entity<SelectState<Vec<SharedString>>>) -> Self {
        Self {
            state: state.clone(),
            options: Options::default(),
        }
    }
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.options.label = label.into();
        self
    }
    pub fn title_prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.options.prefix = prefix.into();
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.options.disabled = disabled;
        self
    }
}
impl Styled for Select {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.options.style
    }
}
impl Sizable for Select {
    fn with_size(self, _: impl Into<Size>) -> Self {
        self
    }
}
impl RenderOnce for Select {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.state.update(cx, |this, _| this.options = self.options);
        self.state
    }
}

#[derive(Clone)]
pub struct ActionItem {
    label: SharedString,
    destructive: bool,
    separator_before: bool,
    handler: ActionHandler,
}
impl ActionItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            destructive: false,
            separator_before: false,
            handler: Rc::new(|_, _| {}),
        }
    }
    pub fn danger(mut self) -> Self {
        self.destructive = true;
        self
    }
    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.handler = Rc::new(handler);
        self
    }
}
#[derive(IntoElement)]
pub struct ActionMenu {
    id: ElementId,
    label: SharedString,
    trigger_label: Option<SharedString>,
    items: Vec<ActionItem>,
    separator_next: bool,
    disabled: bool,
}
impl ActionMenu {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            trigger_label: None,
            items: vec![],
            separator_next: false,
            disabled: false,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn trigger_label(mut self, label: impl Into<SharedString>) -> Self {
        self.trigger_label = Some(label.into());
        self
    }
    pub fn item(mut self, mut item: ActionItem) -> Self {
        item.separator_before = self.separator_next;
        self.separator_next = false;
        self.items.push(item);
        self
    }
    pub fn separator(mut self) -> Self {
        self.separator_next = true;
        self
    }
}
impl RenderOnce for ActionMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |window, cx| {
            SelectState::new(vec![], None, window, cx)
        });
        state.update(cx, |this, _| {
            this.items = self.items.iter().map(|item| item.label.clone()).collect();
            this.actions = Some(self.items);
            this.options.label = self.label;
            this.options.action_label = self.trigger_label;
            this.options.disabled = self.disabled;
        });
        state
    }
}
