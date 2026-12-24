mod auto_select;
mod backend;
mod display_options;
mod dropdown;
mod editor;
mod models;
mod preferences;
mod routing;
mod servers;
mod subscription_info;
mod theme;

use backend::Backend;
use brewhale::model::AutoSelect;
use dropdown::{SelectEvent, SelectState};
use editor::{Editor, EditorEvent, EditorKind};
use gpui_kit::assets::IconName as UiIcon;
use gpui_kit::base::FocusTrapElement;
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
    *,
};
use gpui_kit::{prelude::*, *};
use models::{LatencyResult, Snapshot, SubscriptionDetails};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use subscription_info::{DisplayPreferences, Field};
use theme::{
    ButtonStateExt, CONTROL_RADIUS, DIALOG_RADIUS, PANEL_RADIUS, SCROLL_GUTTER, ThemeCatalog,
    palette,
};

gpui_kit::actions!(
    brewhale_ui,
    [
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Refresh,
        MinimizeWindow,
        CloseWindow,
        OpenSettings,
        FindServer,
        CloseSearch,
        DismissOverlay
    ]
);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Servers,
    Routing,
    Presets,
    Dns,
    Settings,
}
impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Servers => "Servers",
            Self::Routing => "Routing",
            Self::Presets => "Presets",
            Self::Dns => "DNS",
            Self::Settings => "Settings",
        }
    }
}
#[derive(Clone)]
enum Work {
    Command(Vec<String>, Option<String>),
    AutoSettings(String),
    Select(String),
    Tunnel(String),
    Edit(String),
    Copy(String),
    Details(Vec<String>),
}
enum Reply {
    Snapshot(u64, Result<Box<Snapshot>, String>),
    Connection(u64, Result<String, String>, Result<Box<Snapshot>, String>),
    Complete(Result<String, String>, bool),
    Edit(String, Result<SubscriptionDetails, String>),
    Copy(Result<SubscriptionDetails, String>),
    Details(Result<String, String>),
    Ping(u64, LatencyResult),
    PingDone(u64, Result<(), String>),
}
struct Confirmation {
    title: String,
    message: String,
    work: Work,
}
struct Brewhale {
    backend: Backend,
    page: Page,
    snapshot: Option<Snapshot>,
    status_error: Option<String>,
    error: Option<String>,
    busy: Option<String>,
    pending_selection: Option<String>,
    search: Entity<InputState>,
    search_open: bool,
    auto_dialog: Option<auto_select::Draft>,
    collapsed: HashSet<String>,
    routing_action: Option<String>,
    latency: HashMap<String, LatencyResult>,
    pending_ping: HashSet<String>,
    ping_cancel: Option<(String, Arc<AtomicBool>)>,
    ping_generation: u64,
    generation: u64,
    refreshing: bool,
    last_refresh: Instant,
    copied: Option<(String, Instant)>,
    editor: Option<Entity<Editor>>,
    editor_cancel: Option<Arc<AtomicBool>>,
    pending_editor: Option<EditorKind>,
    confirmation: Option<Confirmation>,
    details: Option<(&'static str, String)>,
    subscription_details: Option<String>,
    subscription_display: DisplayPreferences,
    display_options_open: bool,
    display_save_error: Option<String>,
    sender: mpsc::Sender<Reply>,
    receiver: mpsc::Receiver<Reply>,
    focus: FocusHandle,
    modal_focus: FocusHandle,
    focus_modal: bool,
    themes: ThemeCatalog,
    theme_select: Entity<SelectState<Vec<SharedString>>>,
    default_route_select: Entity<SelectState<Vec<SharedString>>>,
    _events: Vec<Subscription>,
    _poll: Task<()>,
}
impl Drop for Brewhale {
    fn drop(&mut self) {
        if let Some(cancel) = &self.editor_cancel {
            cancel.store(true, Ordering::Release);
        }
        if let Some((_, cancel)) = &self.ping_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Brewhale {
    fn new(backend: Backend, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let themes = ThemeCatalog::load(&backend.home);
        let (subscription_display, display_error) = match DisplayPreferences::load(&backend.home) {
            Ok(preferences) => (preferences, None),
            Err(error) => (DisplayPreferences::default(), Some(error)),
        };
        themes.apply(cx);
        let theme_index = themes
            .choices
            .iter()
            .position(|theme| theme.id == themes.selected)
            .unwrap_or(0);
        let theme_names = themes
            .choices
            .iter()
            .map(|theme| SharedString::from(theme.name.clone()))
            .collect::<Vec<_>>();
        let theme_select = cx
            .new(|cx| SelectState::new(theme_names, Some(IndexPath::new(theme_index)), window, cx));
        let default_route_select = cx.new(|cx| {
            SelectState::new(
                vec![
                    SharedString::from("Through VPN"),
                    SharedString::from("Direct connection"),
                ],
                None,
                window,
                cx,
            )
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search servers"));
        let mut events = vec![cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.collapsed.retain(|key| !key.starts_with("search:"));
                cx.notify();
            }
        })];
        events.push(cx.subscribe_in(
            &theme_select,
            window,
            |this, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                if let SelectEvent::Confirm(Some(name)) = event {
                    let id = this
                        .themes
                        .choices
                        .iter()
                        .find(|theme| theme.name == name.as_ref())
                        .map(|theme| theme.id.clone());
                    if let Some(id) = id {
                        if let Err(error) = this.themes.select(&id, cx) {
                            this.error = Some(error);
                            this.sync_theme_select(window, cx);
                        }
                        cx.notify();
                    }
                }
            },
        ));
        events.push(cx.subscribe_in(
            &default_route_select,
            window,
            |this, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                if let SelectEvent::Confirm(Some(label)) = event {
                    let action = if label.as_ref() == "Through VPN" {
                        "proxy"
                    } else {
                        "direct"
                    };
                    if this
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.default_route != action)
                        && this.busy.is_none()
                    {
                        this.command(
                            "Applying default route…",
                            vec!["default".into(), action.into()],
                            cx,
                        );
                    }
                }
            },
        ));
        let (sender, receiver) = mpsc::channel();
        let poll = cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if view
                    .update_in(cx, |this, window, cx| this.tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut this = Self {
            backend,
            page: Page::Servers,
            snapshot: None,
            status_error: None,
            error: display_error,
            busy: None,
            pending_selection: None,
            search,
            search_open: false,
            auto_dialog: None,
            collapsed: HashSet::new(),
            routing_action: None,
            latency: HashMap::new(),
            pending_ping: HashSet::new(),
            ping_cancel: None,
            ping_generation: 0,
            generation: 0,
            refreshing: false,
            last_refresh: Instant::now(),
            copied: None,
            editor: None,
            editor_cancel: None,
            pending_editor: None,
            confirmation: None,
            details: None,
            subscription_details: None,
            subscription_display,
            display_options_open: false,
            display_save_error: None,
            sender,
            receiver,
            focus,
            modal_focus: cx.focus_handle(),
            focus_modal: false,
            themes,
            theme_select,
            default_route_select,
            _events: events,
            _poll: poll,
        };
        this.refresh();
        this
    }
    fn sync_default_route_select(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let index = usize::from(snapshot.default_route != "proxy");
        let label = if index == 0 {
            "Through VPN"
        } else {
            "Direct connection"
        };
        self.default_route_select.update(cx, |select, cx| {
            // Compare the committed value, not the keyboard cursor of an open list.
            if select.selected_value().map(|value| value.as_ref()) != Some(label) {
                select.set_selected_index(Some(IndexPath::new(index)), window, cx);
            }
        });
    }
    fn sync_theme_select(&self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self
            .themes
            .choices
            .iter()
            .map(|theme| SharedString::from(theme.name.clone()))
            .collect::<Vec<_>>();
        let index = self
            .themes
            .choices
            .iter()
            .position(|theme| theme.id == self.themes.selected)
            .unwrap_or(0);
        self.theme_select.update(cx, |select, cx| {
            select.set_items(names, window, cx);
            select.set_selected_index(Some(IndexPath::new(index)), window, cx);
        });
    }
    fn import_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Zed theme JSON".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.first()
            {
                let path = path.clone();
                let _ = this.update_in(cx, |this, window, cx| {
                    match this.themes.import(&path, cx) {
                        Ok(()) => this.sync_theme_select(window, cx),
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn refresh(&mut self) {
        if self.refreshing || self.busy.is_some() {
            return;
        }
        self.refreshing = true;
        self.last_refresh = Instant::now();
        let (backend, tx, generation) =
            (self.backend.clone(), self.sender.clone(), self.generation);
        std::thread::spawn(move || {
            let _ = tx.send(Reply::Snapshot(
                generation,
                backend.snapshot().map(Box::new).map_err(|e| e.to_string()),
            ));
        });
    }
    fn apply_snapshot(
        &mut self,
        result: Result<Box<Snapshot>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(value) = result else {
            self.status_error =
                Some("Status unavailable. Retry to refresh the connection state.".into());
            return;
        };
        // Keep a new service error readable until dismissal. Do not redisplay
        // the same error on every background poll.
        if let Some(message) = value.tun.error.as_deref().filter(|s| !s.is_empty())
            && self.snapshot.as_ref().and_then(|s| s.tun.error.as_deref()) != Some(message)
            && self.error.is_none()
        {
            self.error = Some(message.into());
        }
        self.snapshot = Some(*value);
        self.sync_default_route_select(window, cx);
        self.status_error = None;
    }
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        while let Ok(reply) = self.receiver.try_recv() {
            changed = true;
            match reply {
                Reply::Snapshot(generation, result) => {
                    self.refreshing = false;
                    if generation == self.generation {
                        self.apply_snapshot(result, window, cx);
                    } else {
                        self.refresh();
                    }
                }
                Reply::Connection(generation, result, snapshot)
                    if generation == self.generation =>
                {
                    // Finish the transition and publish the resulting snapshot
                    // in the same frame. A late reply cannot undo Disconnect.
                    self.busy = None;
                    self.pending_selection = None;
                    if let Some(dialog) = &mut self.auto_dialog {
                        match result {
                            Ok(_) => {
                                self.auto_dialog = None;
                                window.focus(&self.focus, cx);
                            }
                            Err(error) => dialog.error = Some(error),
                        }
                    } else {
                        self.error = result.err();
                    }
                    self.apply_snapshot(snapshot, window, cx);
                }
                Reply::Complete(result, close_editor) => {
                    self.busy = None;
                    // Cancellation is acknowledged only after the worker has reaped
                    // its process group. A late result must not reopen an error or
                    // affect a newly opened editor.
                    if self
                        .editor_cancel
                        .take()
                        .is_some_and(|cancel| cancel.load(Ordering::Acquire))
                    {
                        self.refresh();
                        continue;
                    }
                    match result {
                        Ok(_) => {
                            if close_editor && let Some(editor) = self.editor.take() {
                                editor.update(cx, |editor, cx| editor.clear_secrets(window, cx));
                                window.focus(&self.focus, cx);
                            }
                            self.refresh();
                        }
                        Err(error) => {
                            self.sync_default_route_select(window, cx);
                            if close_editor && let Some(editor) = &self.editor {
                                editor.update(cx, |editor, cx| {
                                    editor.set_saving(false, cx);
                                    editor.set_error(error, cx);
                                });
                            } else {
                                self.error = Some(error);
                            }
                            self.refresh();
                        }
                    }
                }
                Reply::Edit(key, result) => {
                    self.busy = None;
                    match result {
                        Ok(details) => {
                            self.pending_editor =
                                Some(EditorKind::SubscriptionEdit { key, details })
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Reply::Copy(result) => {
                    self.busy = None;
                    match result {
                        Ok(details) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(details.url));
                            self.copied = Some((details.name, Instant::now()));
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Reply::Details(result) => {
                    self.busy = None;
                    match result {
                        Ok(text) => {
                            self.details = Some(("Rules", text));
                            self.focus_modal = true;
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Reply::Ping(generation, result) if generation == self.ping_generation => {
                    self.pending_ping.remove(&result.id);
                    self.latency.insert(result.id.clone(), result);
                }
                Reply::PingDone(generation, result) if generation == self.ping_generation => {
                    self.ping_cancel = None;
                    self.pending_ping.clear();
                    if let Err(error) = result {
                        self.error = Some(error);
                    }
                }
                _ => {}
            }
        }
        if self
            .copied
            .as_ref()
            .is_some_and(|(_, time)| time.elapsed() > Duration::from_secs(3))
        {
            self.copied = None;
            changed = true;
        }
        let interval = if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.tun.state == "starting")
        {
            Duration::from_millis(400)
        } else {
            Duration::from_secs(3)
        };
        if self.last_refresh.elapsed() > interval {
            self.refresh();
        }
        if changed {
            cx.notify();
        }
    }
    fn work(&mut self, label: &str, work: Work, close_editor: bool, cx: &mut Context<Self>) {
        let interrupt =
            self.pending_selection.is_some() && matches!(&work, Work::Tunnel(a) if a == "down");
        if self.busy.is_some() && !interrupt {
            return;
        }
        self.pending_selection = None;
        self.busy = Some(
            match &work {
                Work::Select(id) => {
                    self.pending_selection = Some(id.clone());
                    if self.snapshot.as_ref().is_some_and(|s| s.tun.active()) {
                        "Reconnecting…"
                    } else {
                        "Selecting server…"
                    }
                }
                Work::Tunnel(action) => match action.as_str() {
                    "up" => "Connecting…",
                    "down" => "Disconnecting…",
                    "install" => "Installing helper…",
                    "recover" => "Restoring DNS…",
                    "uninstall" => "Removing helper…",
                    _ => label,
                },
                _ => label,
            }
            .into(),
        );
        self.error = None;
        self.generation += 1;
        let generation = self.generation;
        let backend = self.backend.clone();
        let tx = self.sender.clone();
        let cancel = if close_editor
            && matches!(&work, Work::Command(args, _) if
                args.first().is_some_and(|arg| arg == "sub") &&
                args.get(1).is_some_and(|arg| matches!(arg.as_str(), "add" | "edit")))
        {
            let cancel = Arc::new(AtomicBool::new(false));
            self.editor_cancel = Some(cancel.clone());
            Some(cancel)
        } else {
            None
        };
        std::thread::spawn(move || {
            let connection_reply = |result: anyhow::Result<String>| {
                Reply::Connection(
                    generation,
                    result.map_err(|e| e.to_string()),
                    backend.snapshot().map(Box::new).map_err(|e| e.to_string()),
                )
            };
            let reply = match work {
                Work::Command(args, input) => Reply::Complete(
                    match cancel {
                        Some(cancel) => backend.run_cancellable(&args, input, &cancel),
                        None => backend.run(&args, input),
                    }
                    .map_err(|e| e.to_string()),
                    close_editor,
                ),
                Work::Tunnel(action) => connection_reply(backend.tunnel(&action)),
                Work::Select(id) => connection_reply(backend.run(&["use".into(), id], None)),
                Work::AutoSettings(input) => {
                    connection_reply(backend.run(&["auto-select".into()], Some(input)))
                }
                Work::Edit(key) => {
                    let result = backend
                        .subscription_details(&key)
                        .map_err(|e| e.to_string());
                    Reply::Edit(key, result)
                }
                Work::Copy(key) => Reply::Copy(
                    backend
                        .subscription_details(&key)
                        .map_err(|e| e.to_string()),
                ),
                Work::Details(args) => {
                    Reply::Details(backend.run(&args, None).map_err(|e| e.to_string()))
                }
            };
            let _ = tx.send(reply);
        });
        cx.notify();
    }
    fn command(&mut self, label: &str, args: Vec<String>, cx: &mut Context<Self>) {
        self.work(label, Work::Command(args, None), false, cx);
    }
    fn open_editor(&mut self, kind: EditorKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let editor = cx.new(|cx| Editor::new(kind, window, cx));
        cx.subscribe_in(
            &editor,
            window,
            |this, editor, event, window, cx| match event {
                EditorEvent::Cancel => {
                    if let Some(cancel) = &this.editor_cancel {
                        cancel.store(true, Ordering::Release);
                        this.busy = Some("Cancelling…".into());
                    }
                    if this.busy.is_none() || this.editor_cancel.is_some() {
                        this.editor = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                }
                EditorEvent::Submit { arguments, input } => {
                    if this.busy.is_none() {
                        editor.update(cx, |editor, cx| editor.set_saving(true, cx));
                        this.work(
                            "Saving…",
                            Work::Command(arguments.clone(), input.clone()),
                            true,
                            cx,
                        );
                    }
                }
            },
        )
        .detach();
        self.editor = Some(editor);
        cx.notify();
    }
    fn confirm(&mut self, title: String, message: String, work: Work, cx: &mut Context<Self>) {
        self.focus_modal = true;
        self.confirmation = Some(Confirmation {
            title,
            message,
            work,
        });
        cx.notify();
    }
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        work: Work,
        cx: &mut Context<Self>,
    ) -> Button {
        control(id, cx)
            .label(label)
            .disabled_style(self.busy.is_some(), cx)
            .on_click(
                cx.listener(move |this, _, _, cx| this.work("Updating…", work.clone(), false, cx)),
            )
    }
    fn show_helper_update(&mut self, cx: &mut Context<Self>) {
        self.details = Some((
            "Update system helper",
            "Click Update helper in the status bar while disconnected to enable all server selection options.".into(),
        ));
        self.focus_modal = true;
        cx.notify();
    }
    fn status_bar(&self, cx: &mut Context<Self>) -> Div {
        let colors = palette(cx);
        let snapshot = self.snapshot.as_ref();
        let tun = snapshot.map(|s| &s.tun);
        let error = self.error.as_ref().or(self.status_error.as_ref());
        let connected = tun.is_some_and(|t| t.state == "on") && self.status_error.is_none();
        let helper_update = tun.is_some_and(|t| {
            t.helper_update_required || t.switch_update_required || t.auto_update_required
        });
        let mut bar = row()
            .absolute()
            .inset_0()
            .gap_2()
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(colors.muted);
        let (message, color, dot) = if let Some(busy) = &self.busy {
            let label = match (snapshot, &self.pending_selection) {
                (Some(s), Some(id)) => format!("{busy}  {}", s.server_label(id)),
                _ => busy.clone(),
            };
            (label, colors.accent, colors.accent)
        } else if let Some(error) = error {
            (
                error.split_whitespace().collect::<Vec<_>>().join(" "),
                colors.error,
                colors.error,
            )
        } else if let Some(s) = snapshot {
            let mut label = s.tun.title().to_owned();
            if self.page != Page::Servers && connected {
                label.push_str(" · ");
                label.push_str(&s.server_name);
            }
            (
                label,
                colors.muted,
                if connected {
                    colors.success
                } else {
                    colors.disabled
                },
            )
        } else {
            ("Loading…".into(), colors.muted, colors.disabled)
        };
        bar = bar
            .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(dot))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(message),
            );
        let action = |id: &'static str, label: &'static str| {
            control(id, cx)
                .label(label)
                .h(px(26.))
                .text_size(px(13.))
                .flex_shrink_0()
        };
        if self.busy.is_none() {
            if let Some(message) = self.error.clone() {
                bar = bar
                    .child(action("status-details", "Details").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.details = Some(("Error details", message.clone()));
                            this.focus_modal = true;
                            cx.notify();
                        },
                    )))
                    .child(action("dismiss-error", "Dismiss").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.error = None;
                            cx.notify();
                        },
                    )));
            } else if self.status_error.is_some() {
                bar = bar.child(
                    action("retry-status", "Retry")
                        .on_click(cx.listener(|this, _, _, _| this.refresh())),
                );
            } else if helper_update {
                let active = tun.is_some_and(|t| t.active());
                bar = bar.child(
                    action("update-helper", "Update helper")
                        .text_color(colors.warning)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if active {
                                this.show_helper_update(cx);
                            } else {
                                this.work(
                                    "Installing helper…",
                                    Work::Tunnel("install".into()),
                                    false,
                                    cx,
                                );
                            }
                        })),
                );
            }
        }
        if let Some(s) = snapshot
            && self.subscription_display.enabled(Field::ServerCount)
        {
            bar = bar.child(
                div()
                    .flex_shrink_0()
                    .child(format!("{} servers", s.nodes.len())),
            );
        }
        // The native title bar uses an intrinsic minimum width. Lay out its
        // contents inside the available space so long text cannot push the
        // action buttons or count beyond the window.
        div().relative().flex_1().min_w_0().h(px(32.)).child(bar)
    }

    fn group_toggle(
        &self,
        key: String,
        title: String,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        control(SharedString::from(format!("toggle-{key}")), cx)
            .accessibility_label(format!(
                "{} {title}",
                if expanded { "Collapse" } else { "Expand" }
            ))
            .flex_1()
            .min_w_0()
            .h(px(44.))
            .px_2()
            .justify_start()
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .child(
                        Icon::new(if expanded {
                            UiIcon::ChevronDown
                        } else {
                            UiIcon::ChevronRight
                        })
                        .size(px(18.))
                        .text_color(muted(cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(&key) {
                    this.collapsed.insert(key.clone());
                }
                cx.notify();
            }))
    }

    fn presets(&self, s: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let mut list = column()
            .gap_3()
            .id("preset-list")
            .flex_1()
            .min_h_0()
            .pr(px(SCROLL_GUTTER))
            .overflow_y_scrollbar();
        for (index, preset) in s.presets.iter().enumerate() {
            let key = preset.command_name().to_owned();
            let remove_key = key.clone();
            let name = preset.name.clone();
            list = list.child(
                card(cx).child(
                    row()
                        .gap_3()
                        .child(
                            self.button(
                                ("toggle-preset", index),
                                if preset.enabled {
                                    "Enabled"
                                } else {
                                    "Disabled"
                                },
                                Work::Command(
                                    vec![
                                        "preset".into(),
                                        if preset.enabled { "disable" } else { "enable" }.into(),
                                        "--".into(),
                                        key.clone(),
                                    ],
                                    None,
                                ),
                                cx,
                            )
                            .w(px(112.))
                            .selected_style(preset.enabled, cx)
                            .disabled_style(self.busy.is_some(), cx),
                        )
                        .child(
                            column().flex_1().gap_1().child(preset.name.clone()).child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(muted(cx))
                                    .child(format!("{} rules", preset.count)),
                            ),
                        )
                        .child(self.button(
                            ("preset-rules", index),
                            "Rules",
                            Work::Details(vec![
                                "preset".into(),
                                "show".into(),
                                "--".into(),
                                key.clone(),
                            ]),
                            cx,
                        ))
                        .child(self.button(
                            ("update-preset", index),
                            "Update",
                            Work::Command(
                                vec!["preset".into(), "update".into(), "--".into(), key],
                                None,
                            ),
                            cx,
                        ))
                        .child(
                            control(("remove-preset", index), cx)
                                .label("Remove")
                                .disabled_style(self.busy.is_some(), cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm(
                                        "Remove preset".into(),
                                        format!("Remove {name}?"),
                                        Work::Command(
                                            vec![
                                                "preset".into(),
                                                "remove".into(),
                                                "--".into(),
                                                remove_key.clone(),
                                            ],
                                            None,
                                        ),
                                        cx,
                                    )
                                })),
                        ),
                ),
            );
        }
        if s.presets.is_empty() {
            list = list.child(
                div()
                    .py_8()
                    .text_color(muted(cx))
                    .child("Presets group routing rules that you can enable together."),
            );
        }
        column()
            .gap_4()
            .size_full()
            .child(
                row()
                    .mr(px(SCROLL_GUTTER))
                    .gap_2()
                    .child(
                        control("add-preset", cx)
                            .label("Add preset")
                            .disabled_style(self.busy.is_some(), cx)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_editor(EditorKind::Preset, window, cx)
                            })),
                    )
                    .child(self.button(
                        "update-presets",
                        "Update all",
                        Work::Command(vec!["preset".into(), "update".into()], None),
                        cx,
                    )),
            )
            .child(list)
            .into_any_element()
    }
    fn dns(&self, s: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = s.clone();
        let mut info = card(cx);
        for (label, key, default) in [
            ("Direct traffic", "direct", "https://1.1.1.1/dns-query"),
            ("VPN traffic", "proxy", "https://1.1.1.1/dns-query"),
            ("Address strategy", "strategy", "UseIP"),
        ] {
            info = info.child(
                row()
                    .gap_4()
                    .child(div().w(px(150.)).text_color(muted(cx)).child(label))
                    .child(s.dns.get(key).cloned().unwrap_or_else(|| default.into())),
            );
        }
        column()
            .pr(px(SCROLL_GUTTER))
            .gap_4()
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("DNS resolvers"),
            )
            .child(info)
            .child(
                div()
                    .text_color(muted(cx))
                    .child("The system DNS is restored when the VPN disconnects."),
            )
            .child(
                row().child(
                    control("edit-dns", cx)
                        .label("Edit DNS")
                        .disabled_style(self.busy.is_some(), cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_editor(
                                EditorKind::Dns {
                                    snapshot: snapshot.clone(),
                                },
                                window,
                                cx,
                            )
                        })),
                ),
            )
            .into_any_element()
    }
    fn subscription_information(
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
        card(cx).id("subscription-information-dialog")
            .role(Role::Dialog).aria_label("Subscription details")
            .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
            .w(px(680.)).max_w_full().max_h(window.viewport_size().height - px(64.))
            .rounded(px(DIALOG_RADIUS)).p(px(24.)).gap_4().shadow_md()
            .child(column().flex_shrink_0().gap_2().child(heading("Subscription details"))
                .child(div().text_color(muted(cx)).child(subscription.map(|sub| sub.name.clone()).unwrap_or_default())))
            .child(information.id("subscription-information-scroll").min_h_0().flex_shrink_1()
                .pr(px(SCROLL_GUTTER)).overflow_y_scrollbar())
            .child(div().flex_shrink_0().text_size(px(14.)).text_color(muted(cx)).whitespace_normal()
                .child("Provider information is received when the subscription refreshes. Missing values are not treated as unlimited."))
            .child(row().flex_shrink_0().justify_between()
                .child(control("details-display-options", cx).label("Display options…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subscription_details = None;
                        this.display_options_open = true;
                        this.display_save_error = None;
                        this.focus_modal = true;
                        cx.notify();
                    })))
                .child(control("close-subscription-information", cx).label("Done")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.subscription_details = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }))))
            .into_any_element()
    }

    fn settings(&self, s: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = s.clone();
        let home = s.home.clone();
        let colors = palette(cx);
        let appearance = card(cx)
            .child(heading("Appearance"))
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(colors.muted)
                    .child("Choose a theme or import a Zed theme JSON file."),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        div().w(px(320.)).child(
                            theme::select_control(&self.theme_select, cx)
                                .accessibility_label("Theme")
                                .title_prefix("Theme: "),
                        ),
                    )
                    .child(control("import-theme", cx).label("Import theme…").on_click(
                        cx.listener(|this, _, window, cx| this.import_theme(window, cx)),
                    )),
            )
            .when_some(self.themes.warning.clone(), |d, warning| {
                d.child(
                    div()
                        .text_size(px(14.))
                        .text_color(colors.warning)
                        .child(warning),
                )
            });
        column().gap_4().id("settings-scroll").size_full().pr(px(SCROLL_GUTTER)).overflow_y_scrollbar()
            .child(appearance)
            .child(card(cx).child(heading("Subscription information"))
                .child(div().text_size(px(14.)).text_color(colors.muted)
                    .child("Choose the details shown on Servers. All available information stays in subscription details."))
                .child(row().child(control("subscription-display-settings", cx).label("Choose visible fields…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.display_options_open = true;
                        this.display_save_error = None;
                        this.focus_modal = true;
                        cx.notify();
                    })))))
            .child(card(cx).child(heading("Application")).child(format!("Brewhale {}", s.version))
                .child(div().text_size(px(14.)).text_color(colors.muted).child(s.home.clone()))
                .child(row().child(control("open-profile", cx).label("Open profile folder")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match url::Url::from_directory_path(&home) {
                            Ok(url) => cx.open_url(url.as_str()),
                            Err(()) => {
                                this.error = Some("The profile folder path is not absolute.".into());
                                cx.notify();
                            }
                        }
                    })))))
            .child(card(cx).child(heading("GeoIP / GeoSite"))
                .child(div().text_size(px(14.)).text_color(colors.muted).child(format!("GeoIP: {}    GeoSite: {}",
                    if s.geodata.as_ref().is_some_and(|g| g.contains_key("geoip")) { "Installed" } else { "Not installed" },
                    if s.geodata.as_ref().is_some_and(|g| g.contains_key("geosite")) { "Installed" } else { "Not installed" })))
                .child(row().gap_2()
                    .child(self.button("update-geodata", "Update databases", Work::Command(vec!["geodata".into(), "update".into()], None), cx))
                    .child(control("edit-geodata", cx).label("Configure sources").disabled_style(self.busy.is_some(), cx)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_editor(EditorKind::Geodata { snapshot: snapshot.clone() }, window, cx))))))
            .child(card(cx).child(heading("System service"))
                .child(div().text_size(px(14.)).text_color(colors.muted).child(if s.tun.installed.unwrap_or(false) {
                    "The VPN keeps running when this window is closed."
                } else { "The system helper will be installed when you connect." }))
                .child(row().gap_2()
                    .child(self.button("install-service", "Install helper", Work::Tunnel("install".into()), cx).disabled_style(s.tun.active() || self.busy.is_some(), cx))
                    .child(self.button("recover-dns", "Recover DNS", Work::Tunnel("recover".into()), cx).disabled_style(s.tun.active() || self.busy.is_some(), cx))
                    .child(control("uninstall", cx).label("Uninstall service").text_color(colors.error).disabled_style(self.busy.is_some(), cx)
                        .on_click(cx.listener(|this, _, _, cx| this.confirm("Uninstall service".into(), "Disconnect the VPN and remove its system service? Your profile will be kept.".into(), Work::Tunnel("uninstall".into()), cx))))))
            .into_any_element()
    }
}
fn control(id: impl Into<ElementId>, cx: &App) -> Button {
    Button::new(id)
        .large()
        .h(px(40.))
        .text_size(px(16.))
        .rounded(px(CONTROL_RADIUS))
        .map(|b| theme::quiet_button(b, cx))
}
fn updated_label(timestamp: f64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let age = (now - timestamp).max(0.0) as u64;
    if timestamp <= 0.0 || !timestamp.is_finite() {
        "never".into()
    } else if age < 60 {
        "just now".into()
    } else if age < 3600 {
        format!("{} min ago", age / 60)
    } else if age < 86400 {
        format!("{} h ago", age / 3600)
    } else {
        format!("{} d ago", age / 86400)
    }
}
fn muted(cx: &App) -> Hsla {
    palette(cx).muted
}
fn border(cx: &App) -> Hsla {
    palette(cx).border_variant
}
fn column() -> Div {
    div().flex().flex_col()
}
fn row() -> Div {
    div().flex().items_center()
}
fn card(cx: &App) -> Div {
    column()
        .flex_shrink_0()
        .p(px(20.))
        .gap_3()
        .rounded(px(PANEL_RADIUS))
        .border_1()
        .border_color(border(cx))
        .bg(palette(cx).panel)
}
fn heading(text: &'static str) -> Div {
    div()
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

impl Render for Brewhale {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(kind) = self.pending_editor.take() {
            self.open_editor(kind, window, cx);
        }
        if self.focus_modal {
            window.focus(&self.modal_focus, cx);
            self.focus_modal = false;
        } else if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let mut sidebar = column()
            .w(px(176.))
            .flex_shrink_0()
            .h_full()
            .px_3()
            .py(px(24.))
            .gap_1()
            .bg(palette(cx).background)
            .border_r_1()
            .border_color(border(cx));
        for page in [
            Page::Servers,
            Page::Routing,
            Page::Presets,
            Page::Dns,
            Page::Settings,
        ] {
            sidebar = sidebar.child(
                control(page.name(), cx)
                    .accessibility_label(page.name())
                    .child(div().w_full().text_size(px(16.)).child(page.name()))
                    .w_full()
                    .h(px(44.))
                    .justify_start()
                    .selected_style(self.page == page, cx)
                    .when(self.page == page, |b| b.font_weight(FontWeight::MEDIUM))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        cx.notify();
                    })),
            );
        }
        let content = if let Some(s) = &self.snapshot {
            match self.page {
                Page::Servers => self.servers(s, cx),
                Page::Routing => self.routing(s, cx),
                Page::Presets => self.presets(s, cx),
                Page::Dns => self.dns(s, cx),
                Page::Settings => self.settings(s, cx),
            }
        } else {
            div().into_any_element()
        };
        let main = column()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(24.))
            .pr(px(24. - SCROLL_GUTTER))
            .child(div().flex_1().min_h_0().child(content));
        let modal_open = self.editor.is_some()
            || self.auto_dialog.is_some()
            || self.confirmation.is_some()
            || self.details.is_some()
            || self.subscription_details.is_some()
            || self.display_options_open;
        let colors = palette(cx);
        let title_status = self.status_bar(cx);
        let mut root = row()
            .id("brewhale-root")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Refresh, _, _| this.refresh()))
            .on_action(cx.listener(move |this, _: &FindServer, window, cx| {
                if !modal_open {
                    this.page = Page::Servers;
                    this.set_search(true, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &CloseSearch, window, cx| this.set_search(false, window, cx)),
            )
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                // Preserve an unfinished editor rather than discarding its input.
                if this.editor.is_some()
                    || this.pending_editor.is_some()
                    || this.busy.is_some()
                    || this.auto_dialog.is_some()
                {
                    return;
                }
                this.confirmation = None;
                this.details = None;
                this.subscription_details = None;
                this.display_options_open = false;
                this.page = Page::Settings;
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                this.dismiss_overlay(window, cx);
            }))
            .relative()
            .size_full()
            .bg(palette(cx).background)
            .text_color(palette(cx).text)
            .text_size(px(16.))
            .child(
                column()
                    .size_full()
                    .when(modal_open, |d| d.occlude())
                    .child(
                        TitleBar::new()
                            .bg(colors.background)
                            .border_color(colors.border_variant)
                            .pr_4()
                            .child(title_status),
                    )
                    .child(row().flex_1().min_h_0().child(sidebar).child(main)),
            );
        if let Some(editor) = &self.editor {
            root = root.child(self.overlay(cx).child(editor.clone()));
        }
        if let Some(confirm) = &self.confirmation {
            let title = confirm.title.clone();
            let message = confirm.message.clone();
            root = root.child(
                self.overlay(cx)
                    .id("confirmation-overlay")
                    .key_context("BrewhaleModal")
                    .track_focus(&self.modal_focus)
                    .focus_trap("confirmation-trap", &self.modal_focus)
                    .child(
                        card(cx)
                            .occlude()
                            .w(px(560.))
                            .rounded(px(DIALOG_RADIUS))
                            .p(px(24.))
                            .bg(colors.elevated)
                            .gap_4()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.clone()),
                            )
                            .child(message)
                            .child(
                                row()
                                    .justify_end()
                                    .gap_2()
                                    .child(control("cancel-confirm", cx).label("Cancel").on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.confirmation = None;
                                            window.focus(&this.focus, cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        control("accept-confirm", cx)
                                            .label(title)
                                            .danger()
                                            .text_color(cx.theme().danger_foreground)
                                            .map(|b| {
                                                theme::focus_button(b, cx.theme().danger_foreground)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                if let Some(confirm) = this.confirmation.take() {
                                                    window.focus(&this.focus, cx);
                                                    this.work(
                                                        &confirm.title,
                                                        confirm.work,
                                                        false,
                                                        cx,
                                                    );
                                                }
                                            })),
                                    ),
                            ),
                    ),
            );
        }
        if let Some((title, details)) = &self.details {
            root =
                root.child(
                    self.overlay(cx)
                        .id("details-overlay")
                        .key_context("BrewhaleModal")
                        .track_focus(&self.modal_focus)
                        .focus_trap("details-trap", &self.modal_focus)
                        .child(
                            card(cx)
                                .occlude()
                                .w(px(620.))
                                .rounded(px(DIALOG_RADIUS))
                                .bg(colors.elevated)
                                .max_h(px(500.))
                                .child(heading(title))
                                .child(
                                    div()
                                        .id("details-scroll")
                                        .pr(px(SCROLL_GUTTER))
                                        .overflow_y_scrollbar()
                                        .flex_1()
                                        .min_h_0()
                                        .text_size(px(14.))
                                        .child(details.clone()),
                                )
                                .child(row().justify_end().child(
                                    control("close-details", cx).label("Done").on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.details = None;
                                            window.focus(&this.focus, cx);
                                            cx.notify();
                                        }),
                                    ),
                                )),
                        ),
                );
        }
        if let Some(key) = &self.subscription_details {
            root = root.child(
                self.overlay(cx)
                    .id("subscription-information-overlay")
                    .key_context("BrewhaleModal")
                    .track_focus(&self.modal_focus)
                    .focus_trap("subscription-information-trap", &self.modal_focus)
                    .child(
                        div()
                            .occlude()
                            .child(self.subscription_information(key, window, cx)),
                    ),
            );
        }
        if let (Some(draft), Some(s)) = (&self.auto_dialog, &self.snapshot) {
            root = root.child(
                self.overlay(cx)
                    .id("auto-settings-overlay")
                    .key_context("BrewhaleModal")
                    .track_focus(&self.modal_focus)
                    .focus_trap("auto-settings-trap", &self.modal_focus)
                    .child(
                        div()
                            .occlude()
                            .child(self.auto_settings(draft, s, window, cx)),
                    ),
            );
        }
        if self.display_options_open {
            root = root.child(
                self.overlay(cx)
                    .id("subscription-options-overlay")
                    .key_context("BrewhaleModal")
                    .track_focus(&self.modal_focus)
                    .focus_trap("subscription-options-trap", &self.modal_focus)
                    .child(
                        div()
                            .occlude()
                            .child(self.subscription_display_options(window, cx)),
                    ),
            );
        }
        root
    }
}
impl Brewhale {
    fn dismiss_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        if let Some(editor) = self.editor.clone() {
            editor.update(cx, |editor, cx| editor.dismiss(window, cx));
            return;
        }
        // Close only the uppermost layer; display options may sit over subscription details.
        if self.auto_dialog.is_some() {
            self.auto_dialog = None;
        } else if self.display_options_open {
            self.display_options_open = false;
        } else if self.subscription_details.is_some() {
            self.subscription_details = None;
        } else if self.details.is_some() {
            self.details = None;
        } else {
            self.confirmation = None;
        }
        let modal_open = self.subscription_details.is_some()
            || self.details.is_some()
            || self.confirmation.is_some();
        window.focus(
            if modal_open {
                &self.modal_focus
            } else {
                &self.focus
            },
            cx,
        );
        cx.notify();
    }

    fn overlay(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(palette(cx).overlay)
            .occlude()
            .child(
                div()
                    .id("modal-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.dismiss_overlay(window, cx);
                            cx.stop_propagation();
                        }),
                    ),
            )
    }
}
fn open_main(cx: &mut App) {
    let backend = match Backend::new() {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("Brewhale: {error}");
            cx.quit();
            return;
        }
    };
    let bounds = Bounds::centered(None, size(px(1080.), px(760.)), cx);
    if let Err(error) = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.), px(600.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Brewhale".into()),
                ..TitleBar::title_bar_options()
            }),
            ..TitleBar::window_options()
        },
        cx,
        move |window, cx| cx.new(|cx| Brewhale::new(backend, window, cx)),
    ) {
        eprintln!("Brewhale: {error}");
        cx.quit();
    }
    cx.activate(true);
}
pub fn run() {
    let application = gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::Explicit);
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main(cx);
        } else {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| window.activate_window());
            }
            cx.activate(true);
        }
    });
    application.run(|cx| {
        gpui_kit::init(cx);

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("cmd-alt-h", HideOthers, None),
            KeyBinding::new("cmd-m", MinimizeWindow, None),
            KeyBinding::new("cmd-r", Refresh, None),
            KeyBinding::new("cmd-f", FindServer, None),
            KeyBinding::new("escape", CloseSearch, Some("ServerSearch")),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("escape", DismissOverlay, Some("BrewhaleModal")),
            KeyBinding::new("escape", editor::CancelEditor, Some("BrewhaleEditor")),
            KeyBinding::new("cmd-enter", editor::SaveEditor, Some("BrewhaleEditor")),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.set_menus(vec![
            Menu {
                name: "Brewhale".into(),
                items: vec![
                    MenuItem::action("Settings…", OpenSettings),
                    MenuItem::separator(),
                    MenuItem::action("Hide Brewhale", Hide),
                    MenuItem::action("Hide Others", HideOthers),
                    MenuItem::action("Show All", ShowAll),
                    MenuItem::separator(),
                    MenuItem::action("Quit Brewhale", Quit),
                ],
                disabled: false,
            },
            Menu::new("Edit").items([
                MenuItem::action("Find server…", FindServer),
                MenuItem::separator(),
                MenuItem::action("Undo", gpui_kit::component::input::Undo),
                MenuItem::action("Redo", gpui_kit::component::input::Redo),
                MenuItem::separator(),
                MenuItem::action("Cut", gpui_kit::component::input::Cut),
                MenuItem::action("Copy", gpui_kit::component::input::Copy),
                MenuItem::action("Paste", gpui_kit::component::input::Paste),
                MenuItem::action("Select All", gpui_kit::component::input::SelectAll),
            ]),
            Menu::new("Window").items([
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::separator(),
                MenuItem::action("Refresh status", Refresh),
                MenuItem::action("Close Window", CloseWindow),
            ]),
        ]);
        open_main(cx);
    });
}
