use std::sync::Arc;

use ardia_state::model::TabLayout;
use ardia_state::model::TabPin;
use ardia_state::{Action, BrowserState, GroupId, GroupPatch, TabId, WindowId};
use gpui::{App, Window};

use crate::host::{TextPrompt, UiHost};
use crate::msg::{Emit, Msg};

pub fn edit_pinned_url_prompt(state: &BrowserState, tab: &TabId) -> Option<TextPrompt> {
    let t = state.tab(tab.as_str())?;
    if !state.in_pinned_container(tab.as_str()) {
        return None;
    }
    Some(TextPrompt {
        title: "Edit Pinned Page".into(),
        message: String::new(),
        value: t.pin_home().to_owned(),
        placeholder: "Enter Pinned URL".into(),
        confirm: "Save".into(),
    })
}

pub fn pinned_url_from(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    Some(if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    })
}

pub fn folder_name_prompt(title: &str, value: &str) -> TextPrompt {
    TextPrompt {
        title: title.into(),
        message: String::new(),
        value: value.into(),
        placeholder: "Folder".into(),
        confirm: "Update".into(),
    }
}

fn ask(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    prompt: TextPrompt,
    answer: impl FnOnce(String) -> Option<Msg> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(reply) = host.prompt_in_window(window_id.clone(), prompt, window, cx) else {
        return;
    };
    let emit = emit.clone();
    window
        .spawn(cx, async move |cx| {
            let Ok(Some(typed)) = reply.await else {
                return;
            };
            if let Some(msg) = answer(typed) {
                let _ = cx.update(|window, cx| emit.send(msg, window, cx));
            }
        })
        .detach();
}

pub fn edit_pinned_url(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    state: &BrowserState,
    tab: &TabId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(prompt) = edit_pinned_url_prompt(state, tab) else {
        return;
    };
    let tab = tab.clone();
    ask(
        host,
        emit,
        window_id,
        prompt,
        move |typed| {
            pinned_url_from(&typed).map(|url| {
                Msg::Store(Action::SetPinnedUrl {
                    tab,
                    url: Some(url),
                })
            })
        },
        window,
        cx,
    );
}

pub fn new_folder_with_tab(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    tab: &TabId,
    window: &mut Window,
    cx: &mut App,
) {
    host.dispatch(Action::AddToTileFolder {
        tabs: Vec::new(),
        onto: tab.clone(),
        before: None,
    });
    let state = host.store().snapshot();
    let Some(folder) = state
        .tab(tab.as_str())
        .and_then(|t| t.pin.as_ref().and_then(TabPin::folder).cloned())
    else {
        return;
    };
    let window_key = window_id.clone();
    ask(
        host,
        emit,
        window_id,
        folder_name_prompt("Name Folder", &folder.name),
        move |name| {
            Some(Msg::Store(Action::RenameTileFolder {
                window: window_key,
                folder: folder.id,
                name,
            }))
        },
        window,
        cx,
    );
}

pub fn tile_folder_of(
    state: &BrowserState,
    window_id: &WindowId,
    folder: &str,
) -> Option<ardia_state::model::TileFolder> {
    state
        .view_tabs(window_id.as_str(), None)
        .into_iter()
        .find_map(|t| {
            t.pin
                .as_ref()
                .and_then(TabPin::folder)
                .filter(|f| f.id == folder)
                .cloned()
        })
}

pub fn rename_folder(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    state: &BrowserState,
    folder: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(found) = tile_folder_of(state, window_id, folder) else {
        return;
    };
    let window_key = window_id.clone();
    ask(
        host,
        emit,
        window_id,
        folder_name_prompt("Rename Folder", &found.name),
        move |name| {
            Some(Msg::Store(Action::RenameTileFolder {
                window: window_key,
                folder: found.id,
                name,
            }))
        },
        window,
        cx,
    );
}

pub fn renames_group_in_sheet(state: &BrowserState, window_id: &WindowId) -> bool {
    let id = window_id.as_str();
    let Some(window) = state.window(id) else {
        return true;
    };
    state.tab_layout(id) != TabLayout::Sidebar
        || !window.kind.shows_sidebar()
        || (state.auto_hides_tabs(id) && crate::window::caption_buttons::platform().is_mac())
}

pub fn rename_group_prompt(state: &BrowserState, group: &GroupId) -> Option<TextPrompt> {
    let g = state.group(group.as_str())?;
    let members: Vec<ardia_state::group_names::Member> = g
        .tab_ids
        .iter()
        .filter_map(|id| state.tab(id.as_str()))
        .map(|t| ardia_state::group_names::Member {
            url: &t.url,
            title: &t.title,
        })
        .collect();
    Some(TextPrompt {
        title: "Rename Group".into(),
        message: String::new(),
        value: g.name.clone(),
        placeholder: ardia_state::group_names::group_label("", &members),
        confirm: "Update".into(),
    })
}

pub fn rename_group(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    state: &BrowserState,
    group: &GroupId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(prompt) = rename_group_prompt(state, group) else {
        return;
    };
    let group = group.clone();
    let store = Arc::clone(host.store());
    ask(
        host,
        emit,
        window_id,
        prompt,
        move |name| {
            store.snapshot().group(group.as_str())?;
            Some(Msg::Store(Action::UpdateGroup {
                group,
                patch: GroupPatch {
                    name: Some(name.trim().to_owned()),
                    ..GroupPatch::default()
                },
            }))
        },
        window,
        cx,
    );
}

pub fn add_pinned_app(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    profile: ardia_state::ProfileId,
    window: &mut Window,
    cx: &mut App,
) {
    ask(
        host,
        emit,
        window_id,
        TextPrompt {
            title: "Add Pinned App".into(),
            message: "App name".into(),
            value: String::new(),
            placeholder: "Behance".into(),
            confirm: "Next".into(),
        },
        move |name| {
            Some(Msg::AddPinnedAppLink {
                profile,
                name: name.trim().to_owned(),
                category: None,
            })
        },
        window,
        cx,
    );
}

pub fn add_pinned_app_category(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    profile: ardia_state::ProfileId,
    category: String,
    window: &mut Window,
    cx: &mut App,
) {
    ask(
        host,
        emit,
        window_id,
        TextPrompt {
            title: format!("Add App to {category}"),
            message: "App name".into(),
            value: String::new(),
            placeholder: "Behance".into(),
            confirm: "Next".into(),
        },
        move |name| {
            Some(Msg::AddPinnedAppLink {
                profile,
                name: name.trim().to_owned(),
                category: Some(category),
            })
        },
        window,
        cx,
    );
}

pub fn add_pinned_app_link(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    profile: ardia_state::ProfileId,
    name: String,
    category: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    ask(
        host,
        emit,
        window_id,
        TextPrompt {
            title: "Add Pinned App".into(),
            message: "App link".into(),
            value: String::new(),
            placeholder: "behance.net".into(),
            confirm: "Add".into(),
        },
        move |typed| {
            pinned_url_from(&typed).map(|url| Msg::AddPinnedAppCreate {
                profile,
                name,
                url,
                category,
            })
        },
        window,
        cx,
    );
}

pub fn edit_pinned_app(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    state: &BrowserState,
    tab: &TabId,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(t) = state.tab(tab.as_str()) else {
        return;
    };
    let name = t
        .custom_title
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| t.title.clone());
    let tab = tab.clone();
    ask(
        host,
        emit,
        window_id,
        TextPrompt {
            title: "Edit site".into(),
            message: "App name".into(),
            value: name,
            placeholder: "Behance".into(),
            confirm: "Next".into(),
        },
        move |name| {
            Some(Msg::EditPinnedAppLink {
                tab,
                name: name.trim().to_owned(),
            })
        },
        window,
        cx,
    );
}

pub fn edit_pinned_app_link(
    host: &Arc<dyn UiHost>,
    emit: &Emit,
    window_id: &WindowId,
    state: &BrowserState,
    tab: TabId,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(t) = state.tab(tab.as_str()) else {
        return;
    };
    let link = t.pinned_url.clone().unwrap_or_else(|| t.url.clone());
    ask(
        host,
        emit,
        window_id,
        TextPrompt {
            title: "Edit site".into(),
            message: "App link".into(),
            value: link,
            placeholder: "behance.net".into(),
            confirm: "Save".into(),
        },
        move |typed| {
            pinned_url_from(&typed).map(|url| Msg::EditPinnedAppSave { tab, name, url })
        },
        window,
        cx,
    );
}

fn host_label(url: &str) -> String {
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(url)
        .trim_start_matches("www.");
    let label = host.split('.').next().unwrap_or(host);
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "App".into(),
    }
}

pub fn site_icon_url(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    let host = ardia_state::omnibox::url::host_of(url);
    if host.is_empty() {
        return None;
    }
    Some((host, format!("{scheme}://{authority}/favicon.ico")))
}

pub fn pinned_app_action(
    window: WindowId,
    profile: ardia_state::ProfileId,
    name: String,
    url: String,
    category: Option<String>,
) -> Action {
    let name = if name.trim().is_empty() {
        host_label(&url)
    } else {
        name.trim().to_owned()
    };
    let site_icon = site_icon_url(&url);
    let snapshot = ardia_state::tabs::TabSnapshot {
        url: url.clone(),
        opening_link: Default::default(),
        title: name.clone(),
        favicon: site_icon.as_ref().map(|(_, icon)| icon.clone()),
        pin: Some(TabPin::Tile { folder: None }),
        muted: false,
        zoom: 1.0,
        custom_title: Some(name),
        custom_icon: None,
        pinned_url: Some(url),
        pinned_favicon: site_icon.map(|(host, icon)| {
            Arc::new(ardia_state::tabs::PinnedFavicon {
                host,
                icon: Some(icon),
            })
        }),
        engine: None,
        tile_letters: None,
        reopen_at_pinned_url: None,
        profile_id: profile.clone(),
        container_id: None,
        last_active_at: None,
        extra: category
            .map(|category| {
                let mut extra = ardia_state::json::Fields::new();
                extra.insert(
                    "appCategory".to_owned(),
                    serde_json::Value::String(category),
                );
                extra
            })
            .unwrap_or_default(),
    };
    Action::NewTab {
        window,
        tab: ardia_state::NewTab {
            background: true,
            ..ardia_state::NewTab::restoring(snapshot)
        },
    }
}
