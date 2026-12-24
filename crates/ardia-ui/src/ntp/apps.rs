use std::collections::HashMap;
use std::sync::Arc;

use ardia_state::tabs::Tab;
use ardia_state::{ProfileId, TabId};
use gpui::{
    AnyElement, App, ElementId, Hsla, IntoElement, MouseButton, ParentElement, RenderOnce,
    SharedString, Styled, Window, canvas, div, prelude::*,
};

use crate::look::Palette;
use crate::msg::{Emit, Msg};
use crate::primitives::controls::tooltip;
use crate::primitives::favicon::{Favicon, render_favicon, render_tinted_favicon};
use crate::primitives::icons::{Icon, icon};
use crate::scale::px;
use crate::window::layout::Rect;

pub const GAP: f32 = 8.0;
pub const TILE: f32 = 44.0;
pub const PANEL_HEIGHT: f32 = 448.0;
pub const CATEGORIES: [&str; 8] = [
    "Design", "Video", "Social", "Work", "Gaming", "Study", "Music", "Tools",
];
pub const TINTS: [(&str, u32); 15] = [
    ("Ice Cyan", 0xA8D8EA),
    ("Gold", 0xD9B380),
    ("Grey", 0x9AA0A6),
    ("White", 0xF2F2F2),
    ("Cyan", 0x4DD0E1),
    ("Blue", 0x6EA8FE),
    ("Purple", 0xB39DDB),
    ("Pink", 0xF48FB1),
    ("Red", 0xEF9A9A),
    ("Orange", 0xFFB74D),
    ("Green", 0x81C784),
    ("Teal", 0x4DB6AC),
    ("Yellow", 0xFFF176),
    ("Lavender", 0xCE93D8),
    ("Mint", 0xA5D6A7),
];

pub const REAL_TINT: &str = "Real";

pub fn tint_hex(name: &str) -> u32 {
    TINTS
        .iter()
        .find(|(label, _)| *label == name)
        .map_or(TINTS[0].1, |(_, hex)| *hex)
}

pub fn category_of(tab: &Tab) -> &'static str {
    if let Some(saved) = tab
        .extra
        .get("appCategory")
        .and_then(|value| value.as_str())
        .and_then(|name| CATEGORIES.iter().find(|known| **known == name))
    {
        return saved;
    }
    let url = tab
        .pinned_url
        .as_deref()
        .unwrap_or(tab.url.as_str())
        .to_ascii_lowercase();
    let host = ardia_state::omnibox::url::host_of(&url);
    let has = |needles: &[&str]| needles.iter().any(|needle| host.contains(needle));
    if has(&[
        "behance",
        "figma",
        "pinterest",
        "dribbble",
        "canva",
        "adobe",
        "framer",
        "sketch",
    ]) {
        "Design"
    } else if has(&["youtube", "twitch", "vimeo", "netflix", "dailymotion"]) {
        "Video"
    } else if has(&[
        "instagram",
        "discord",
        "github",
        "twitter",
        "x.com",
        "facebook",
        "reddit",
        "whatsapp",
        "telegram",
        "linkedin",
    ]) {
        "Social"
    } else if has(&[
        "notion",
        "drive.google",
        "docs.google",
        "chatgpt",
        "openai",
        "claude",
        "gmail",
        "slack",
        "trello",
    ]) {
        "Work"
    } else if has(&["steam", "epicgames", "roblox", "twitch.tv", "ign", "gamespot"]) {
        "Gaming"
    } else if has(&["coursera", "udemy", "khanacademy", "wikipedia", "duolingo"]) {
        "Study"
    } else if has(&["spotify", "soundcloud", "music", "deezer"]) {
        "Music"
    } else {
        "Tools"
    }
}

fn app_name(tab: &Tab) -> String {
    tab.custom_title
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| tab.title.clone())
}

struct AppsUi {
    open: bool,
    query: String,
    focus: gpui::FocusHandle,
    menu: Option<(TabId, f32, f32)>,
    bounds: HashMap<String, (f32, f32, f32, f32)>,
}

fn measure(ui: &gpui::Entity<AppsUi>, key: String) -> impl IntoElement {
    let ui = ui.clone();
    canvas(
        move |bounds, _, cx| {
            let rect = (
                crate::scale::points(bounds.origin.x),
                crate::scale::points(bounds.origin.y),
                crate::scale::points(bounds.size.width),
                crate::scale::points(bounds.size.height),
            );
            ui.update(cx, |ui, _| {
                ui.bounds.insert(key.clone(), rect);
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

fn menu_below(
    ui: &AppsUi,
    key: &str,
    bar: Rect,
    panel: bool,
    fallback: (f32, f32),
) -> (f32, f32) {
    let menu_w = 200.0;
    let menu_h = 86.0;
    let (origin_x, origin_y) = ui
        .bounds
        .get("root")
        .map_or((0.0, 0.0), |&(x, y, _, _)| (x, y));
    let Some(&(window_x, window_y, _, h)) = ui.bounds.get(key) else {
        return (fallback.0 - origin_x, fallback.1 - origin_y);
    };
    let x = window_x - origin_x;
    let y = window_y - origin_y;
    let left = x.clamp(bar.x, (bar.x + bar.w - menu_w).max(bar.x));
    let below = y + h + 6.0;
    let limit = if panel {
        bar.y + bar.h + GAP + PANEL_HEIGHT
    } else {
        ui.bounds.get("root").map_or(f32::MAX, |&(_, _, _, h)| h)
    };
    let top = if below + menu_h > limit {
        (y - menu_h - 6.0).max(0.0)
    } else {
        below
    };
    (left, top)
}

#[derive(IntoElement)]
pub struct AppsLayer {
    pub apps: Vec<(Arc<Tab>, Favicon)>,
    pub profile: ProfileId,
    pub tint: Hsla,
    pub real: bool,
    pub p: Palette,
    pub emit: Emit,
    pub bar: Rect,
    pub window_key: String,
}

impl AppsLayer {
    fn tile(&self, ui: &gpui::Entity<AppsUi>, tab: &Arc<Tab>, favicon: &Favicon) -> AnyElement {
        let emit = self.emit.clone();
        let id = tab.id.clone();
        let menu_id = tab.id.clone();
        let menu_ui = ui.clone();
        let bar = self.bar;
        let key = format!("row:{}", tab.id.as_str());
        let menu_key = key.clone();
        let name = app_name(tab);
        div()
            .id(SharedString::from(format!("ntp-app:{}", tab.id.as_str())))
            .debug_selector({
                let id = tab.id.clone();
                move || format!("ntp-app:{}", id.as_str())
            })
            .relative()
            .flex_none()
            .size(px(TILE))
            .rounded(px(10.0))
            .bg(self.p.pinned_resting)
            .border(px(1.0))
            .border_color(self.p.pinned_resting_stroke)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(self.p.row_hover))
            .tooltip(tooltip(name.into(), &self.p))
            .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                cx.stop_propagation();
                let fallback = (
                    crate::scale::points(event.position.x),
                    crate::scale::points(event.position.y),
                );
                menu_ui.update(cx, |ui, cx| {
                    let (x, y) = menu_below(ui, &menu_key, bar, false, fallback);
                    ui.menu = Some((menu_id.clone(), x, y));
                    cx.notify();
                });
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                emit.send(
                    Msg::PickTab {
                        tab: id.clone(),
                        toggle: false,
                        range: false,
                    },
                    window,
                    cx,
                );
            })
            .child(measure(ui, key))
            .child(if self.real {
                render_favicon(favicon, 22.0, &self.p)
            } else {
                render_tinted_favicon(favicon, 22.0, &self.p, self.tint)
            })
            .into_any_element()
    }

    fn panel(&self, ui: gpui::Entity<AppsUi>, query: &str, focus: gpui::FocusHandle) -> AnyElement {
        let p = self.p;
        let query = query.trim().to_ascii_lowercase();
        let matches = |tab: &Tab| {
            query.is_empty()
                || app_name(tab).to_ascii_lowercase().contains(&query)
                || tab.url.to_ascii_lowercase().contains(&query)
        };
        let close_ui = ui.clone();
        let catcher = div()
            .id("ntp-apps-catcher")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                close_ui.update(cx, |ui, cx| {
                    ui.open = false;
                    ui.menu = None;
                    cx.notify();
                });
            });
        let key_ui = ui.clone();
        let search_focus = focus.clone();
        let shown_query = if query.is_empty() {
            SharedString::from("Search apps")
        } else {
            SharedString::from(query.clone())
        };
        let boxes: Vec<AnyElement> = self
            .apps
            .iter()
            .filter(|(tab, _)| matches(tab))
            .map(|(tab, favicon)| {
                let emit = self.emit.clone();
                let id = tab.id.clone();
                let menu_id = tab.id.clone();
                let menu_ui = ui.clone();
                let close_ui = ui.clone();
                let bar = self.bar;
                let key = format!("panel:{}", tab.id.as_str());
                let menu_key = key.clone();
                div()
                    .id(SharedString::from(format!(
                        "ntp-apps-panel:{}",
                        tab.id.as_str()
                    )))
                    .relative()
                    .flex_none()
                    .size(px(64.0))
                    .rounded(px(10.0))
                    .bg(p.group_fill)
                    .border(px(1.0))
                    .border_color(p.hairline)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(p.row_hover))
                    .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                        cx.stop_propagation();
                        let fallback = (
                            crate::scale::points(event.position.x),
                            crate::scale::points(event.position.y),
                        );
                        menu_ui.update(cx, |ui, cx| {
                            let (x, y) = menu_below(ui, &menu_key, bar, true, fallback);
                            ui.menu = Some((menu_id.clone(), x, y));
                            cx.notify();
                        });
                    })
                    .child(measure(&ui, key))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close_ui.update(cx, |ui, cx| {
                            ui.open = false;
                            ui.menu = None;
                            cx.notify();
                        });
                        emit.send(
                            Msg::PickTab {
                                tab: id.clone(),
                                toggle: false,
                                range: false,
                            },
                            window,
                            cx,
                        );
                    })
                    .child(render_favicon(favicon, 24.0, &p))
                    .child(
                        div()
                            .max_w(px(58.0))
                            .overflow_hidden()
                            .text_size(px(10.0))
                            .line_height(px(12.0))
                            .text_center()
                            .text_color(p.text)
                            .child(SharedString::from(app_name(tab))),
                    )
                    .into_any_element()
            })
            .collect();
        let add_emit = self.emit.clone();
        let add_profile = self.profile.clone();
        let add_ui = ui.clone();
        let sheet = div()
            .id("ntp-apps-panel")
            .debug_selector(|| "ntp-apps-panel".into())
            .absolute()
            .left(px(self.bar.x))
            .top(px(self.bar.y + self.bar.h + GAP))
            .w(px(self.bar.w))
            .h(px(PANEL_HEIGHT))
            .rounded(px(14.0))
            .bg(p.popover_fill)
            .border(px(1.0))
            .border_color(p.popover_border)
            .occlude()
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(move |event, _, cx| {
                let key = event.keystroke.key.as_str();
                key_ui.update(cx, |ui, cx| {
                    match key {
                        "escape" => {
                            ui.open = false;
                            ui.menu = None;
                        }
                        "backspace" => {
                            ui.query.pop();
                        }
                        "space" => ui.query.push(' '),
                        _ if key.chars().count() == 1
                            && !event.keystroke.modifiers.modified() =>
                        {
                            ui.query.push_str(key);
                        }
                        _ => return,
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            })
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(48.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .text_color(p.text)
                            .child("All Apps"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("ntp-apps-search")
                                    .w(px(220.0))
                                    .h(px(30.0))
                                    .px(px(10.0))
                                    .rounded(px(8.0))
                                    .bg(p.group_fill)
                                    .border(px(1.0))
                                    .border_color(p.hairline)
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .cursor_text()
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        window.focus(&search_focus, cx);
                                    })
                                    .child(icon(Icon::Search, 13.0, p.text_tertiary))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(if query.is_empty() {
                                                p.placeholder
                                            } else {
                                                p.text
                                            })
                                            .child(shown_query),
                                    ),
                            )
                            .child(
                                div()
                                    .id("ntp-apps-add")
                                    .size(px(30.0))
                                    .rounded(px(8.0))
                                    .bg(p.group_fill)
                                    .border(px(1.0))
                                    .border_color(p.hairline)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(p.row_hover))
                                    .tooltip(tooltip("Add app".into(), &p))
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        add_ui.update(cx, |ui, cx| {
                                            ui.open = false;
                                            ui.menu = None;
                                            cx.notify();
                                        });
                                        add_emit.send(
                                            Msg::AddPinnedApp(add_profile.clone()),
                                            window,
                                            cx,
                                        );
                                    })
                                    .child(icon(Icon::Plus, 14.0, p.text)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("ntp-apps-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(12.0))
                    .children(boxes),
            );
        div()
            .absolute()
            .inset_0()
            .child(catcher)
            .child(sheet)
            .into_any_element()
    }

    fn menu(&self, ui: &gpui::Entity<AppsUi>, tab: TabId, x: f32, y: f32) -> AnyElement {
        let p = self.p;
        let close_ui = ui.clone();
        let catcher = div()
            .id("ntp-apps-menu-catcher")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                close_ui.update(cx, |ui, cx| {
                    ui.menu = None;
                    cx.notify();
                });
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let edit_emit = self.emit.clone();
        let edit_tab = tab.clone();
        let edit_ui = ui.clone();
        let remove_emit = self.emit.clone();
        let remove_ui = ui.clone();
        let item = |id: &'static str, label: &'static str, glyph: Icon| {
            div()
                .id(id)
                .h(px(36.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .hover(|style| style.bg(p.row_hover))
                .child(icon(glyph, 15.0, p.text))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text)
                        .child(label),
                )
        };
        let sheet = div()
            .id("ntp-apps-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(200.0))
            .p(px(6.0))
            .rounded(px(12.0))
            .bg(p.popover_fill)
            .border(px(1.0))
            .border_color(p.popover_border)
            .occlude()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                item("ntp-apps-menu-edit", "Edit site", Icon::Pencil).on_click(
                    move |_, window, cx| {
                        cx.stop_propagation();
                        edit_ui.update(cx, |ui, cx| {
                            ui.menu = None;
                            ui.open = false;
                            cx.notify();
                        });
                        edit_emit.send(Msg::EditPinnedApp(edit_tab.clone()), window, cx);
                    },
                ),
            )
            .child(
                item("ntp-apps-menu-remove", "Remove", Icon::Trash).on_click(
                    move |_, window, cx| {
                        cx.stop_propagation();
                        remove_ui.update(cx, |ui, cx| {
                            ui.menu = None;
                            cx.notify();
                        });
                        remove_emit.send(Msg::CloseTab(tab.clone()), window, cx);
                    },
                ),
            );
        div()
            .absolute()
            .inset_0()
            .child(catcher)
            .child(sheet)
            .into_any_element()
    }
}
impl RenderOnce for AppsLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ui = window.use_keyed_state(
            ElementId::Name(SharedString::from(format!(
                "ntp-apps:{}",
                self.window_key
            ))),
            cx,
            |_, cx| AppsUi {
                open: false,
                query: String::new(),
                focus: cx.focus_handle(),
                menu: None,
                bounds: HashMap::new(),
            },
        );
        let open = ui.read(cx).open;
        let query = ui.read(cx).query.clone();
        let focus = ui.read(cx).focus.clone();
        let menu = ui.read(cx).menu.clone();
        let more_ui = ui.clone();
        let more_focus = focus.clone();
        let row = div()
            .id("ntp-pinned-apps")
            .debug_selector(|| "ntp-pinned-apps".into())
            .absolute()
            .left(px(self.bar.x))
            .top(px(self.bar.y + self.bar.h + GAP))
            .w(px(self.bar.w))
            .flex()
            .items_start()
            .justify_center()
            .gap(px(10.0))
            .children(
                self.apps
                    .iter()
                    .take(8)
                    .map(|(tab, favicon)| self.tile(&ui, tab, favicon)),
            )
            .child(
                div()
                    .id("ntp-apps-more")
                    .debug_selector(|| "ntp-apps-more".into())
                    .flex_none()
                    .size(px(TILE))
                    .rounded(px(10.0))
                    .bg(self.p.pinned_resting)
                    .border(px(1.0))
                    .border_color(self.p.pinned_resting_stroke)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(1.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(self.p.row_hover))
                    .tooltip(tooltip("More apps".into(), &self.p))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let mut now_open = false;
                        more_ui.update(cx, |ui, cx| {
                            ui.open = !ui.open;
                            now_open = ui.open;
                            cx.notify();
                        });
                        if now_open {
                            window.focus(&more_focus, cx);
                        }
                    })
                    .child(icon(
                        Icon::Grid,
                        16.0,
                        if self.real { self.p.text } else { self.tint },
                    ))
                    .child(
                        div()
                            .text_size(px(9.0))
                            .line_height(px(10.0))
                            .text_color(if self.real { self.p.text } else { self.tint })
                            .child("More"),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .child(measure(&ui, "root".to_owned()))
            .when(!open, |this| this.child(row))
            .when(open, |this| {
                this.child(
                    gpui::deferred(self.panel(ui.clone(), &query, focus)).with_priority(3),
                )
            })
            .when_some(menu, |this, (tab, x, y)| {
                this.child(gpui::deferred(self.menu(&ui, tab, x, y)).with_priority(4))
            })
    }
}
