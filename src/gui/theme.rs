use super::preferences;
use gpui_kit::component::{
    Disableable, FocusableExt, Selectable, Theme, ThemeMode,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    scroll::ScrollbarMode,
};
use gpui_kit::{App, BoxShadow, Global, Hsla, Rgba, prelude::*, px, rgb, rgba};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_FAMILY_THEMES: usize = 64;
const MAX_LOCAL_FILES: usize = 128;
const DARK_ID: &str = "brewhale-dark";
const LIGHT_ID: &str = "brewhale-light";

pub const CONTROL_RADIUS: f32 = 10.;
pub const PANEL_RADIUS: f32 = 14.;
pub const DIALOG_RADIUS: f32 = 18.;
pub const SCROLL_GUTTER: f32 = 16.;

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub panel: Hsla,
    pub surface: Hsla,
    pub elevated: Hsla,
    pub element: Hsla,
    pub hover: Hsla,
    pub button_hover: Hsla,
    pub selected: Hsla,
    pub border: Hsla,
    pub border_variant: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub disabled: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub success: Hsla,
    pub success_bg: Hsla,
    pub error: Hsla,
    pub error_bg: Hsla,
    pub warning: Hsla,
    pub overlay: Hsla,
}

impl Global for Palette {}

impl Palette {
    pub fn selected_text(self) -> Hsla {
        contrast_text(self.element.blend(self.selected))
    }

    pub fn hover_text(self) -> Hsla {
        contrast_text(self.element.blend(self.button_hover))
    }

    fn dark() -> Self {
        Self {
            background: rgb(0x1e222a).into(),
            panel: rgb(0x252a33).into(),
            surface: rgb(0x2d333e).into(),
            elevated: rgb(0x303743).into(),
            element: rgb(0x2b313c).into(),
            hover: rgb(0x292f37).into(),
            button_hover: rgb(0x343940).into(),
            selected: rgb(0x3f444c).into(),
            border: rgb(0x3a4351).into(),
            border_variant: rgb(0x2c333e).into(),
            text: rgb(0xd9dfe8).into(),
            muted: rgb(0xa1aab8).into(),
            disabled: rgb(0x737d8c).into(),
            accent: rgb(0xaeb4be).into(),
            accent_text: rgb(0x101820).into(),
            success: rgb(0x79d7c5).into(),
            success_bg: rgb(0x304e49).into(),
            error: rgb(0xf18b91).into(),
            error_bg: rgb(0x462a33).into(),
            warning: rgb(0xe5c282).into(),
            overlay: rgba(0x10131899).into(),
        }
    }

    fn light() -> Self {
        Self {
            background: rgb(0xf5f6f8).into(),
            panel: rgb(0xeceff3).into(),
            surface: rgb(0xffffff).into(),
            elevated: rgb(0xffffff).into(),
            element: rgb(0xedf0f4).into(),
            hover: rgb(0xe7ecef).into(),
            button_hover: rgb(0xe4e7eb).into(),
            selected: rgb(0xd9dde2).into(),
            border: rgb(0xc2cad5).into(),
            border_variant: rgb(0xdbe1e9).into(),
            text: rgb(0x242b36).into(),
            muted: rgb(0x596574).into(),
            disabled: rgb(0x8a949f).into(),
            accent: rgb(0x626a76).into(),
            accent_text: rgb(0xffffff).into(),
            success: rgb(0x167466).into(),
            success_bg: rgb(0xd3eae4).into(),
            error: rgb(0xb33a46).into(),
            error_bg: rgb(0xf9e3e5).into(),
            warning: rgb(0x946700).into(),
            overlay: rgba(0x131b2848).into(),
        }
    }
}

pub fn palette(cx: &App) -> Palette {
    cx.try_global::<Palette>()
        .copied()
        .unwrap_or_else(Palette::dark)
}

/// Keep actionable controls distinct from the subtle hover of a whole list row.
pub fn quiet_button(button: Button, cx: &App) -> Button {
    let p = palette(cx);
    focus_button(button, p.text)
        // Keep the same inset in every state so content never shifts.
        .border_2()
        .border_color(p.accent.opacity(0.))
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(p.text)
                .hover_foreground(p.hover_text())
                .hover(p.button_hover)
                .active(p.accent.opacity(0.14)),
        )
}

/// A thin keyboard-focus contour, independent of the selected fill.
pub fn focus_button(button: Button, foreground: Hsla) -> Button {
    button.focus_ring(false).focus_visible(move |style| {
        style.shadow(vec![
            BoxShadow::new(px(0.), px(0.), foreground.opacity(0.7))
                .spread_radius(px(2.))
                .inset(),
        ])
    })
}

pub fn primary_button(button: Button, cx: &App) -> Button {
    let p = palette(cx);
    focus_button(button.primary(), p.accent_text)
        .border_2()
        .border_color(p.accent.opacity(0.))
}

pub trait ButtonStateExt {
    fn selected_style(self, selected: bool, cx: &App) -> Self;
    fn disabled_style(self, disabled: bool, cx: &App) -> Self;
}

impl ButtonStateExt for Button {
    fn selected_style(self, selected: bool, cx: &App) -> Self {
        let p = palette(cx);
        self.selected(selected).when(selected, |button| {
            focus_button(button, p.selected_text())
                .bg(p.selected)
                .text_color(p.selected_text())
        })
    }

    fn disabled_style(self, disabled: bool, cx: &App) -> Self {
        let selected = self.is_selected();
        // Explicit resting/selected text overrides the component's disabled
        // foreground too, so apply this after the button's other colors.
        self.disabled(disabled).when(disabled, |button| {
            button
                .text_color(palette(cx).disabled)
                .when(selected, |button| button.bg(palette(cx).element))
                .focus_visible(|style| style.shadow_none())
        })
    }
}

#[derive(Clone)]
pub struct ThemeChoice {
    pub family: String,
    pub id: String,
    pub name: String,
}

struct Entry {
    choice: ThemeChoice,
    colors: Palette,
    mode: ThemeMode,
}

pub struct ThemeCatalog {
    pub choices: Vec<ThemeChoice>,
    pub selected: String,
    pub warning: Option<String>,
    home: PathBuf,
    entries: Vec<Entry>,
    // Only the content-addressed copies created by Import are removable.
    // Each variant belongs to the same immutable JSON family.
    imported: HashMap<String, usize>,
}

impl ThemeCatalog {
    pub fn load(home: &Path) -> Self {
        let mut catalog = Self {
            choices: Vec::new(),
            selected: DARK_ID.into(),
            warning: None,
            home: home.into(),
            imported: HashMap::new(),
            entries: vec![
                Entry {
                    choice: ThemeChoice {
                        family: "Built-in".into(),
                        id: DARK_ID.into(),
                        name: "Brewhale Dark".into(),
                    },
                    colors: Palette::dark(),
                    mode: ThemeMode::Dark,
                },
                Entry {
                    choice: ThemeChoice {
                        family: "Built-in".into(),
                        id: LIGHT_ID.into(),
                        name: "Brewhale Light".into(),
                    },
                    colors: Palette::light(),
                    mode: ThemeMode::Light,
                },
            ],
        };
        let directory = home.join("themes");
        match theme_files(&directory) {
            Ok(files) => {
                for path in files {
                    match read_bounded(&path, MAX_FILE_BYTES).and_then(|bytes| parse_family(&bytes))
                    {
                        Ok(entries) => catalog.merge(&path, entries),
                        Err(_) => {
                            catalog.warning = Some("Some local themes could not be loaded.".into())
                        }
                    }
                }
            }
            Err(message) => catalog.warning = Some(message),
        }
        match preferences::read(home) {
            Ok(settings) => {
                if let Some(selected) = settings.get("theme") {
                    if let Some(id) = selected
                        .as_str()
                        // Keep existing theme choices without rewriting preferences on launch.
                        .map(|id| match id {
                            "whale-dark" => DARK_ID,
                            "whale-light" => LIGHT_ID,
                            id => id,
                        })
                        .filter(|id| catalog.entries.iter().any(|e| e.choice.id == *id))
                    {
                        catalog.selected = id.into();
                    } else {
                        catalog.warning =
                            Some("The saved theme is unavailable. Using Brewhale Dark.".into());
                    }
                }
            }
            Err(_) => {
                catalog.warning =
                    Some("Appearance settings could not be read. Using Brewhale Dark.".into())
            }
        }
        catalog.refresh_choices();
        catalog
    }

    pub fn apply(&self, cx: &mut App) {
        let entry = self
            .entries
            .iter()
            .find(|e| e.choice.id == self.selected)
            .unwrap_or(&self.entries[0]);
        Theme::change(entry.mode, None, cx);
        cx.set_global(entry.colors);
        Theme::update(cx, |theme| apply_component_theme(theme, entry.colors));
    }

    pub fn select(&mut self, id: &str, cx: &mut App) -> Result<(), String> {
        if !self.entries.iter().any(|e| e.choice.id == id) {
            return Err("That theme is no longer available.".into());
        }
        persist_selection(&self.home, id)?;
        self.selected = id.into();
        self.warning = None;
        self.apply(cx);
        Ok(())
    }

    pub fn import(&mut self, path: &Path, cx: &mut App) -> Result<(), String> {
        let bytes = read_bounded(path, MAX_FILE_BYTES)?;
        let entries = parse_family(&bytes)?;
        let selected = entries[0].choice.id.clone();
        let directory = self.home.join("themes");
        ensure_directory(&directory)?;
        let destination = directory.join(format!("{}.json", hex::encode(Sha256::digest(&bytes))));
        let existing = match fs::symlink_metadata(&destination) {
            Ok(_) => {
                if read_bounded(&destination, MAX_FILE_BYTES)? != bytes {
                    return Err("A different file already occupies this theme's location.".into());
                }
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => return Err("The local theme folder could not be read.".into()),
        };
        if !existing {
            if theme_files(&directory)?.len() >= MAX_LOCAL_FILES {
                return Err(
                    "The local theme folder is full (128 files). Remove an unused theme first."
                        .into(),
                );
            }
            save_copy(&destination, &bytes)?;
        }
        // The family is immutable and another window may already be using it.
        // A failed preference save must not delete its shared theme file.
        persist_selection(&self.home, &selected)?;
        self.merge(&destination, entries);
        self.refresh_choices();
        self.selected = selected;
        self.warning = None;
        self.apply(cx);
        Ok(())
    }

    pub fn families(&self) -> impl Iterator<Item = &[ThemeChoice]> {
        // Choices are inserted in file order. Equal display names may refer to different files.
        self.choices
            .chunk_by(|a, b| family_hash(&a.id) == family_hash(&b.id))
    }

    pub fn removal_count(&self, id: &str) -> Option<usize> {
        self.imported.get(id).copied()
    }

    pub fn remove(&mut self, id: &str, cx: &mut App) -> Result<(), String> {
        self.remove_copy(id)?;
        *self = Self::load(&self.home);
        self.apply(cx);
        Ok(())
    }

    fn remove_copy(&self, id: &str) -> Result<(), String> {
        let hash = family_hash(id)
            .filter(|_| self.imported.contains_key(id))
            .ok_or("Only imported themes can be removed.")?;
        let directory = self.home.join("themes");
        let path = directory.join(format!("{hash}.json"));
        let mut removed = None;
        let result = preferences::update(&self.home, |settings| {
            if !fs::symlink_metadata(&directory).is_ok_and(|m| m.is_dir()) {
                return Err("The local theme path must be a regular folder.".into());
            }
            let bytes = read_bounded(&path, MAX_FILE_BYTES)?;
            if hex::encode(Sha256::digest(&bytes)) != hash {
                return Err("The local theme file has changed. Import it again.".into());
            }
            fs::remove_file(&path).map_err(|_| "The local theme could not be removed.")?;
            removed = Some(bytes);
            if settings
                .get("theme")
                .and_then(Value::as_str)
                .and_then(family_hash)
                == Some(hash)
            {
                settings.insert("theme".into(), Value::String(DARK_ID.into()));
            }
            Ok(())
        });
        // A failed preference write must leave the previous selection usable.
        // Never overwrite another instance's newly imported copy.
        if result.is_err()
            && let Some(bytes) = removed
        {
            save_copy(&path, &bytes)?;
        }
        result
    }

    fn merge(&mut self, path: &Path, entries: Vec<Entry>) {
        let count = entries.len();
        let imported = family_hash(&entries[0].choice.id).is_some_and(|hash| {
            path.file_name()
                .is_some_and(|name| name == format!("{hash}.json").as_str())
        });
        for entry in entries {
            if imported {
                self.imported.insert(entry.choice.id.clone(), count);
            }
            if !self
                .entries
                .iter()
                .any(|current| current.choice.id == entry.choice.id)
            {
                self.entries.push(entry);
            }
        }
    }

    fn refresh_choices(&mut self) {
        let mut used = HashSet::new();
        self.choices = self
            .entries
            .iter()
            .map(|entry| {
                let mut choice = entry.choice.clone();
                let mut suffix = 2;
                while !used.insert(choice.name.clone()) {
                    choice.name = format!("{} ({suffix})", entry.choice.name);
                    suffix += 1;
                }
                choice
            })
            .collect();
    }
}

fn family_hash(id: &str) -> Option<&str> {
    Some(id.strip_prefix("local:")?.split_once(':')?.0)
}

fn save_copy(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut temporary =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("Invalid theme path.")?)
            .map_err(|_| "The theme file could not be created.".to_string())?;
    temporary
        .write_all(bytes)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|_| "The theme file could not be saved.".to_string())?;
    temporary
        .persist_noclobber(path)
        .map_err(|_| "The theme file could not be saved.".to_string())?;
    Ok(())
}

#[derive(Deserialize)]
struct FamilyFile {
    name: String,
    author: String,
    themes: Vec<ThemeFile>,
}

#[derive(Deserialize)]
struct ThemeFile {
    name: String,
    appearance: String,
    style: HashMap<String, Value>,
}

fn valid_name(name: &str, limit: usize) -> bool {
    !name.trim().is_empty() && name.chars().count() <= limit && !name.chars().any(char::is_control)
}

fn parse_family(bytes: &[u8]) -> Result<Vec<Entry>, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("Theme files must be no larger than 1 MB.".into());
    }
    let family: FamilyFile = serde_json::from_slice(bytes).map_err(|_| {
        "Choose a Zed theme family JSON file with name, author and themes fields.".to_string()
    })?;
    if !valid_name(&family.name, 128) || !valid_name(&family.author, 256) {
        return Err("The theme family name or author is missing or too long.".into());
    }
    if family.themes.is_empty() || family.themes.len() > MAX_FAMILY_THEMES {
        return Err("A theme family must contain between 1 and 64 themes.".into());
    }
    let hash = hex::encode(Sha256::digest(bytes));
    family
        .themes
        .into_iter()
        .enumerate()
        .map(|(index, theme)| {
            if !valid_name(&theme.name, 128) {
                return Err("A theme name is missing or too long.".into());
            }
            let (mode, mut colors) = match theme.appearance.as_str() {
                "dark" => (ThemeMode::Dark, Palette::dark()),
                "light" => (ThemeMode::Light, Palette::light()),
                _ => return Err("Theme appearance must be light or dark.".into()),
            };
            let mut recognized = 0;
            macro_rules! import_color {
            ($field:ident, $($key:literal),+) => {
                if let Some(color) = read_color(&theme.style, &[$($key),+], &mut recognized)? {
                    colors.$field = color;
                }
            };
        }
            import_color!(background, "background");
            import_color!(panel, "panel.background");
            import_color!(surface, "surface.background");
            import_color!(elevated, "elevated_surface.background");
            import_color!(element, "element.background", "ghost_element.background");
            import_color!(button_hover, "element.hover", "ghost_element.hover");
            import_color!(
                selected,
                "element.selected",
                "element.active",
                "ghost_element.selected"
            );
            import_color!(border, "border");
            import_color!(border_variant, "border.variant");
            import_color!(text, "text");
            import_color!(muted, "text.muted");
            import_color!(disabled, "text.disabled");
            import_color!(
                accent,
                "text.accent",
                "icon.accent",
                "border.focused",
                "border.selected"
            );
            import_color!(success, "success");
            import_color!(success_bg, "success.background");
            import_color!(error, "error");
            import_color!(error_bg, "error.background");
            import_color!(warning, "warning");
            if let Some(value) = theme.style.get("accents").filter(|value| !value.is_null()) {
                let accents = value
                    .as_array()
                    .filter(|values| values.len() <= 64)
                    .ok_or_else(|| {
                        "Theme accents must contain no more than 64 colors.".to_string()
                    })?;
                let mut first_accent = None;
                for value in accents.iter().filter(|value| !value.is_null()) {
                    let color = parse_color(value, "accents")?;
                    first_accent.get_or_insert(color);
                    recognized += 1;
                }
                if ![
                    "text.accent",
                    "icon.accent",
                    "border.focused",
                    "border.selected",
                ]
                .iter()
                .any(|key| theme.style.get(*key).is_some_and(|value| !value.is_null()))
                    && let Some(accent) = first_accent
                {
                    colors.accent = accent;
                }
            }
            if recognized == 0 {
                return Err("The theme contains no supported interface colors.".into());
            }
            colors.accent_text = contrast_text(colors.surface.blend(colors.accent));
            // Row hover is intentionally quieter than buttons, including in imported themes.
            colors.hover = colors.panel.blend(colors.button_hover.opacity(0.28));
            Ok(Entry {
                choice: ThemeChoice {
                    family: family.name.trim().to_owned(),
                    id: format!("local:{hash}:{index}"),
                    name: theme.name.trim().into(),
                },
                colors,
                mode,
            })
        })
        .collect()
}

fn read_color(
    style: &HashMap<String, Value>,
    keys: &[&str],
    recognized: &mut usize,
) -> Result<Option<Hsla>, String> {
    let mut first = None;
    for key in keys {
        let Some(value) = style.get(*key).filter(|v| !v.is_null()) else {
            continue;
        };
        let color = parse_color(value, key)?;
        *recognized += 1;
        if first.is_none() {
            first = Some(color);
        }
    }
    Ok(first)
}

fn parse_color(value: &Value, key: &str) -> Result<Hsla, String> {
    let text = value
        .as_str()
        .filter(|v| v.len() <= 9 && v.starts_with('#'))
        .ok_or_else(|| format!("Invalid color for {key}; use a hexadecimal color."))?;
    Rgba::try_from(text)
        .map(Into::into)
        .map_err(|_| format!("Invalid color for {key}; use a hexadecimal color."))
}

// Pick text by luminance, so imported light accents do not receive white labels.
fn contrast_text(background: Hsla) -> Hsla {
    fn luminance(color: Rgba) -> f32 {
        fn linear(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }
    let light = rgb(0xffffff);
    let dark = rgb(0x101820);
    let background = luminance(background.into());
    if (background + 0.05) / (luminance(dark) + 0.05) > (1.05 / (background + 0.05)) {
        dark.into()
    } else {
        light.into()
    }
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "The theme or appearance file could not be opened.".to_string())?;
    if !file
        .metadata()
        .map_err(|_| "The file could not be inspected.".to_string())?
        .is_file()
    {
        return Err("Choose a regular JSON file.".into());
    }
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "The file could not be read.".to_string())?;
    if bytes.len() > limit {
        return Err("The theme or appearance file is too large (theme limit: 1 MB).".into());
    }
    Ok(bytes)
}

fn ensure_directory(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err("The local theme path must be a regular folder.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::create_dir_all(path)
            .map_err(|_| "The local theme folder could not be created.".into()),
        Err(_) => Err("The local theme folder could not be read.".into()),
    }
}

fn theme_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(metadata) if metadata.is_dir() => (),
        _ => return Err("The local theme path must be a regular folder.".into()),
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)
        .map_err(|_| "The local theme folder could not be read.".to_string())?
    {
        let entry = entry.map_err(|_| "A local theme file could not be read.".to_string())?;
        if entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            files.push(entry.path());
            if files.len() > MAX_LOCAL_FILES {
                return Err("The local theme folder contains more than 128 theme files.".into());
            }
        }
    }
    files.sort();
    Ok(files)
}

fn persist_selection(home: &Path, id: &str) -> Result<(), String> {
    preferences::update(home, |settings| {
        settings.insert("theme".into(), Value::String(id.into()));
        Ok(())
    })
}

fn apply_component_theme(theme: &mut Theme, p: Palette) {
    theme.font_family = ".SystemUIFont".into();
    theme.font_size = px(16.);
    theme.mono_font_size = px(14.);
    theme.radius = px(CONTROL_RADIUS);
    theme.radius_lg = px(PANEL_RADIUS);
    theme.window_radius = px(PANEL_RADIUS);
    theme.scrollbar_mode = ScrollbarMode::Always;
    theme.focus_ring = true;
    macro_rules! set {
        ($color:expr; $($field:ident),+ $(,)?) => { $(theme.colors.$field = $color;)+ };
    }
    set!(p.background; background, table, list, tab, status_bar);
    set!(p.panel; sidebar, tab_bar, tab_bar_segmented, table_head, table_foot, title_bar, list_head);
    set!(p.surface; group_box, accordion, table_even, list_even, tab_active);
    set!(p.elevated; popover);
    set!(p.element; button, button_secondary, secondary, muted, skeleton, switch);
    set!(p.button_hover; button_hover, button_secondary_hover, secondary_hover);
    set!(p.hover; list_hover, table_hover);
    set!(p.accent.opacity(0.14); button_active, button_secondary_active, secondary_active);
    set!(p.selected; accent,
        list_active, table_active, sidebar_accent, sidebar_primary, drop_target);
    set!(p.accent.opacity(0.28); selection);
    set!(p.border; border, input, window_border);
    set!(p.muted.opacity(0.55); scrollbar_thumb);
    set!(p.border_variant; sidebar_border, title_bar_border, status_bar_border, table_row_border, chart_grid);
    set!(p.text; foreground, button_foreground, button_secondary_foreground, secondary_foreground,
        popover_foreground, group_box_foreground, sidebar_foreground,
        tab_active_foreground, table_head_foreground,
        table_foot_foreground, switch_thumb);
    set!(p.muted; muted_foreground, tab_foreground, description_list_label_foreground, scrollbar_thumb_hover);
    set!(p.panel; description_list_label);
    set!(p.selected_text(); accent_foreground, sidebar_accent_foreground, sidebar_primary_foreground);
    set!(p.accent; primary, button_primary, info, button_info, caret, ring, link, link_hover,
        link_active, drag_border, list_active_border, table_active_border, list_highlight_foreground,
        progress_bar, slider_bar, slider_thumb);
    set!(p.accent_text; primary_foreground, button_primary_foreground, info_foreground, button_info_foreground);
    let accent_hover = p.accent.blend(p.text.opacity(0.10));
    let accent_active = p.accent.blend(p.text.opacity(0.18));
    set!(accent_hover; primary_hover, button_primary_hover, info_hover, button_info_hover);
    set!(accent_active; primary_active, button_primary_active, info_active, button_info_active);
    set!(p.success; success, button_success, chart_bullish, green);
    set!(p.success_bg; green_light);
    set!(contrast_text(p.surface.blend(p.success)); success_foreground, button_success_foreground);
    set!(p.success.blend(p.text.opacity(0.10)); success_hover, button_success_hover);
    set!(p.success.blend(p.text.opacity(0.18)); success_active, button_success_active);
    set!(p.error; danger, button_danger, chart_bearish, red);
    set!(p.error_bg; red_light);
    set!(contrast_text(p.surface.blend(p.error)); danger_foreground, button_danger_foreground);
    set!(p.error.blend(p.text.opacity(0.10)); danger_hover, button_danger_hover);
    set!(p.error.blend(p.text.opacity(0.18)); danger_active, button_danger_active);
    set!(p.warning; warning, button_warning, yellow);
    set!(contrast_text(p.surface.blend(p.warning)); warning_foreground, button_warning_foreground);
    set!(p.warning.blend(p.text.opacity(0.10)); warning_hover, button_warning_hover);
    set!(p.warning.blend(p.text.opacity(0.18)); warning_active, button_warning_active);
    set!(p.overlay; overlay);
    set!(p.background.opacity(0.); scrollbar);
}
