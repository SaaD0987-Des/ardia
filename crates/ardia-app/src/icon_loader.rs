use std::sync::Arc;
use std::time::Instant;

use ardia_state::tabs::Tab;
use ardia_state::{ProfileId, TabId, WindowId};
use ardia_theme::IconTheme;
use ardia_ui::primitives::favicon::{Favicon, PinnedFace, tab_favicon_of};
use gpui::RenderImage;

use crate::coordinator::AppCoordinator;
use crate::favicons::{self, DiskJob, DiskResult, IconEntry, IconRequest};

fn pinned_logo_from_html(page: &str, html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut best: Option<(u8, String)> = None;
    let mut at = 0;
    while let Some(found) = lower[at..].find("<link") {
        let start = at + found;
        let Some(end) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + end];
        let tag_lower = &lower[start..start + end];
        at = start + end + 1;
        let Some(rel) = attr_value(tag, tag_lower, "rel") else {
            continue;
        };
        let rel = rel.to_ascii_lowercase();
        let rank = if rel.contains("apple-touch-icon") {
            3
        } else if rel.split_whitespace().any(|part| part == "icon") {
            2
        } else if rel.contains("shortcut") {
            1
        } else {
            continue;
        };
        let Some(href) = attr_value(tag, tag_lower, "href") else {
            continue;
        };
        let href = href.trim().replace("&amp;", "&");
        if href.is_empty() || href.starts_with("data:") {
            continue;
        }
        if best.as_ref().is_none_or(|(known, _)| rank > *known) {
            best = Some((rank, href));
        }
    }
    let href = best?.1;
    resolve_icon_url(page, &href)
}

fn attr_value<'a>(tag: &'a str, tag_lower: &str, name: &str) -> Option<&'a str> {
    let mut at = 0;
    while let Some(found) = tag_lower[at..].find(name) {
        let start = at + found;
        let before_ok = start == 0
            || !tag_lower.as_bytes()[start - 1].is_ascii_alphanumeric()
                && tag_lower.as_bytes()[start - 1] != b'-';
        let rest = &tag[start + name.len()..];
        let rest = rest.trim_start();
        if before_ok && let Some(rest) = rest.strip_prefix('=') {
            let rest = rest.trim_start();
            if let Some(quoted) = rest.strip_prefix('"') {
                return quoted.split('"').next();
            }
            if let Some(quoted) = rest.strip_prefix('\'') {
                return quoted.split('\'').next();
            }
            return rest.split([' ', '>']).next();
        }
        at = start + name.len();
    }
    None
}

fn resolve_icon_url(page: &str, href: &str) -> Option<String> {
    if href.starts_with("https://") || href.starts_with("http://") {
        return Some(href.to_owned());
    }
    let (scheme, rest) = page.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if let Some(path) = href.strip_prefix("//") {
        return Some(format!("{scheme}://{path}"));
    }
    if href.starts_with('/') {
        return Some(format!("{scheme}://{authority}{href}"));
    }
    let base = page.split(['?', '#']).next().unwrap_or(page);
    let dir = base.rsplit_once('/').map(|(dir, _)| dir)?;
    Some(format!("{dir}/{href}"))
}


/// Fast Lens upload: large photos are downscaled to 1600px max side and
/// re-encoded JPEG q85 before upload, so results load directly and quickly.
/// Small images upload as-is. Returns (filename, mime, bytes).
fn lens_prepare(path: &str, bytes: Vec<u8>) -> (String, &'static str, Vec<u8>) {
    let stem = std::path::Path::new(path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().replace(['"', '\\'], "_"))
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "image".to_owned());
    if bytes.len() > 600 * 1024 {
        let decoded = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
            .and_then(|mut reader| {
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8000);
                limits.max_image_height = Some(8000);
                limits.max_alloc = Some(128 * 1024 * 1024);
                reader.limits(limits);
                reader.decode().ok()
            });
        if let Some(decoded) = decoded {
            let shrunk = decoded.thumbnail(1600, 1600).to_rgb8();
            let mut out = Vec::new();
            let encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
            if shrunk.write_with_encoder(encoder).is_ok() && out.len() < bytes.len() {
                return (format!("{stem}.jpg"), "image/jpeg", out);
            }
        }
    }
    let name = std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().replace(['"', '\\'], "_"))
        .unwrap_or_else(|| "image.jpg".to_owned());
    let mime = match name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => "image/jpeg",
    };
    (name, mime, bytes)
}

fn lens_upload(path: &str, bytes: Vec<u8>) -> Option<String> {
    use crate::net::Transport as _;
    let (name, mime, bytes) = lens_prepare(path, bytes);
    let boundary = "ardia-lens-boundary-7f3a9c";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"encoded_image\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let reply = crate::net::SharedTransport
        .send(
            "POST",
            &format!(
                "https://lens.google.com/upload?ep=ccm&s=&stcs={}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or_default()
            ),
            &[
                (
                    "user-agent",
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36".to_owned(),
                ),
                (
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                ),
            ],
            Some(body),
        )
        .ok()?;
    reply
        .header("location")
        .map(|location| {
            if location.starts_with("http") {
                location.to_owned()
            } else {
                format!("https://lens.google.com{location}")
            }
        })
        .filter(|location| location.contains("lens.google.com"))
}

impl AppCoordinator {
    pub fn favicon_image(&self, profile: &ProfileId, url: &str) -> Option<Arc<RenderImage>> {
        if !favicons::is_remote(url) {
            return None;
        }
        {
            let bridge = self.bridge.lock();
            if let Some(entry) = bridge.icons.get(url) {
                return Some(Arc::clone(&entry.image));
            }
            if profile.is_incognito() || bridge.icons.status(url, Instant::now()).is_some() {
                return None;
            }
        }
        let (profile, url) = (profile.clone(), url.to_owned());
        self.post(move |coordinator| {
            coordinator.request_icon(&profile, &url);
        });
        None
    }

    pub fn favicon_revision(&self) -> u64 {
        let bridge = self.bridge.lock();
        bridge
            .icons
            .revision()
            .wrapping_add(bridge.page_icons_revision)
    }

    pub fn favicon_inker(&self, url: &str) -> Option<ardia_ui::primitives::favicon::FaviconInker> {
        let bridge = self.bridge.lock();
        let entry = bridge.icons.get(url)?;
        if let Some(image) = &entry.dark_contrast {
            return Some(ardia_ui::primitives::favicon::FaviconInker::DarkClassic(
                Arc::clone(image),
            ));
        }
        entry.template.as_ref()?;
        drop(bridge);
        let me = self.weak();
        let url = url.to_owned();
        Some(ardia_ui::primitives::favicon::FaviconInker::new(
            move |color| me.upgrade()?.bridge.lock().icons.inked(&url, color),
        ))
    }

    pub(crate) fn cached_icon_theme(&self, url: &str) -> Option<IconTheme> {
        self.bridge.lock().icons.get(url).map(|entry| entry.theme)
    }

    pub(crate) fn data_icon_ready(&self, uri: &str, theme: IconTheme) {
        let tabs: Vec<_> = self
            .bridge
            .lock()
            .tab_icons
            .iter()
            .filter(|(_, icon)| icon.url.as_deref() == Some(uri))
            .map(|(tab, _)| tab.clone())
            .collect();
        for tab in tabs {
            self.set_icon_theme(&tab, Some(theme));
        }
    }

    pub(crate) fn data_icon_theme(&self, url: &str) -> IconTheme {
        let key = favicons::DataIconThemes::key(url);
        if let Some(theme) = self.bridge.lock().data_icon_themes.get(key) {
            return theme;
        }
        let Some(theme) = ardia_ui::primitives::favicon::cached_data_theme(url) else {
            return IconTheme::Default;
        };
        self.bridge.lock().data_icon_themes.remember(key, theme);
        theme
    }

    pub(crate) fn custom_icon_theme(&self, tab: &Tab) -> Option<IconTheme> {
        let custom = tab
            .custom_icon
            .as_deref()
            .map(str::trim)
            .filter(|icon| !icon.is_empty())?;
        match ardia_ui::primitives::favicon::favicon_of("", None, Some(custom), "") {
            ardia_ui::primitives::favicon::Favicon::Symbol(_)
            | ardia_ui::primitives::favicon::Favicon::Emoji(_) => Some(IconTheme::Default),
            ardia_ui::primitives::favicon::Favicon::Image(_) => Some(self.data_icon_theme(custom)),
            _ => None,
        }
    }

    pub(crate) fn resting_icon_theme(
        &self,
        tab: &Tab,
        face: Option<&PinnedFace>,
    ) -> Option<IconTheme> {
        if let Some(theme) = self.custom_icon_theme(tab) {
            return Some(theme);
        }
        if face.map_or_else(|| tab.favicon_cleared(), |face| face.icon.is_none()) {
            return None;
        }
        let (favicon, icon, page, live) = match face {
            Some(face) => (
                face.favicon.clone(),
                face.icon.as_deref(),
                face.page.as_str(),
                true,
            ),
            None => (
                tab_favicon_of(tab),
                tab.favicon.as_deref(),
                tab.url.as_str(),
                tab.has_live_favicon(),
            ),
        };
        match favicon {
            Favicon::Symbol(_) | Favicon::Emoji(_) | Favicon::NewTab | Favicon::Template { .. } => {
                None
            }
            Favicon::Image(_) => icon
                .map(str::trim)
                .filter(|url| url.starts_with("data:"))
                .map(|url| self.data_icon_theme(url)),
            Favicon::Remote { url, .. } => {
                let downloaded = || self.cached_icon_theme(url.as_ref());
                if live && let Some(theme) = downloaded() {
                    return Some(theme);
                }
                self.page_icon_theme(&tab.profile_id, page)
                    .or_else(downloaded)
            }
            Favicon::Site(_) | Favicon::Letter(_) | Favicon::Glyph(_) => {
                self.page_icon_theme(&tab.profile_id, page)
            }
        }
    }

    pub fn fetch_pinned_logo(&self, profile: &ProfileId, url: &str) {
        if profile.is_incognito() || !favicons::is_remote(url) {
            return;
        }
        let me = self.weak();
        let profile = profile.clone();
        let url = url.to_owned();
        std::thread::spawn(move || {
            use crate::net::Transport as _;
            let reply = crate::net::SharedTransport.send(
                "GET",
                &url,
                &[
                    (
                        "user-agent",
                        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36".to_owned(),
                    ),
                    ("accept", "text/html".to_owned()),
                ],
                None,
            );
            let reply = match reply {
                Ok(reply) if reply.ok() => reply,
                _ => return,
            };
            let html = String::from_utf8_lossy(&reply.body[..reply.body.len().min(512 * 1024)]);
            let Some(icon) = pinned_logo_from_html(&url, &html) else {
                return;
            };
            if let Some(me) = me.upgrade() {
                me.post(move |app| app.apply_pinned_logo(&profile, &url, &icon));
            }
        });
    }

    pub fn lens_search(&self, window: &WindowId, path: &str) {
        let me = self.weak();
        let window = window.clone();
        let path = path.to_owned();
        std::thread::spawn(move || {
            let fallback = "https://lens.google.com/upload".to_owned();
            let target = std::fs::metadata(&path)
                .ok()
                .filter(|meta| meta.len() <= 64 * 1024 * 1024)
                .and_then(|_| std::fs::read(&path).ok())
                .and_then(|bytes| lens_upload(&path, bytes))
                .unwrap_or(fallback);
            if let Some(me) = me.upgrade() {
                me.post(move |app| {
                    app.dispatch_quietly(ardia_state::Action::NewTab {
                        window,
                        tab: ardia_state::NewTab {
                            url: Some(target),
                            ..ardia_state::NewTab::default()
                        },
                    });
                });
            }
        });
    }

    fn apply_pinned_logo(&self, profile: &ProfileId, url: &str, icon: &str) {
        let tabs: Vec<TabId> = self
            .store
            .snapshot()
            .tabs
            .values()
            .filter(|tab| {
                &tab.profile_id == profile
                    && tab.pin.as_ref().is_some_and(|pin| pin.is_tile())
                    && tab.pinned_url.as_deref() == Some(url)
            })
            .map(|tab| tab.id.clone())
            .collect();
        for tab in tabs {
            self.dispatch_quietly(ardia_state::Action::UpdatePage {
                tab,
                update: ardia_state::actions::PageUpdate {
                    favicon: Some(Some(icon.to_owned())),
                    ..ardia_state::actions::PageUpdate::default()
                },
            });
        }
        self.request_icon(profile, icon);
    }

    pub(crate) fn request_icon(&self, profile: &ProfileId, url: &str) -> IconRequest {
        if profile.is_incognito() || !favicons::is_remote(url) {
            return IconRequest::FailedRecently;
        }
        let request = self.bridge.lock().icons.begin(url, Instant::now());
        if request != IconRequest::Started {
            return request;
        }
        self.load_stored_icon(profile, url);
        IconRequest::Started
    }

    pub(crate) fn refresh_icon(&self, profile: &ProfileId, url: &str) -> IconRequest {
        if profile.is_incognito() || !favicons::is_remote(url) {
            return IconRequest::FailedRecently;
        }
        let request = self
            .bridge
            .lock()
            .icons
            .begin_refresh(profile, url, Instant::now());
        if request == IconRequest::Started {
            self.fetch_remote_icon(profile, url);
        }
        request
    }

    fn load_stored_icon(&self, profile: &ProfileId, url: &str) {
        let queued = self.icon_disk.as_ref().is_some_and(|disk| {
            disk.send(DiskJob::Load {
                url: url.to_owned(),
                profile: profile.as_str().to_owned(),
            })
        });
        if !queued {
            self.fetch_remote_icon(profile, url);
        }
    }

    fn fetch_remote_icon(&self, profile: &ProfileId, url: &str) {
        let claimed = self
            .bridge
            .lock()
            .icons
            .claim_fetch(profile.as_str().to_owned(), url.to_owned());
        if claimed {
            self.run_icon_fetch(profile, url);
        }
    }

    fn run_icon_fetch(&self, profile: &ProfileId, url: &str) {
        let (Some(engine), Some(engine_profile)) = (self.engine(), self.engine_profile(profile))
        else {
            self.bridge.lock().icons.abandon(url);
            self.next_icon_fetch();
            return;
        };
        let reply = engine.fetch_icon(engine_profile, url, favicons::MAX_ICON_BYTES);
        let me = self.weak();
        let url = url.to_owned();
        self.spawn(async move {
            let bytes = reply.await.ok().flatten();
            if let Some(me) = me.upgrade() {
                me.icon_bytes_arrived(url, bytes);
                me.next_icon_fetch();
            }
        });
    }

    fn next_icon_fetch(&self) {
        let next = self.bridge.lock().icons.release_fetch();
        if let Some(next) = next {
            next.run(|(profile, url)| self.run_icon_fetch(&ProfileId::new(profile), &url));
        }
    }

    fn icon_bytes_arrived(&self, url: String, bytes: Option<Vec<u8>>) {
        ardia_telemetry::counts::count("page_favicon_downloads");
        let Some(bytes) = bytes.filter(|bytes| !bytes.is_empty()) else {
            ardia_telemetry::counts::count("page_favicon_downloads_empty");
            self.icon_settled(&url, None);
            return;
        };
        match self.icon_disk.as_ref() {
            Some(disk) => {
                if !disk.send(DiskJob::Store {
                    url: url.clone(),
                    bytes,
                }) {
                    self.icon_settled(&url, None);
                }
            }
            None => self.icon_settled(&url, favicons::prepare(&bytes)),
        }
    }

    pub(crate) fn disk_icon_result(&self, result: DiskResult) {
        match result {
            DiskResult::Hit { url, entry } => self.icon_settled(&url, Some(entry)),
            DiskResult::Miss { url, profile } => {
                self.fetch_remote_icon(&ProfileId::new(profile), &url)
            }
            DiskResult::Stored { url, entry } => self.icon_settled(&url, entry),
        }
    }

    pub(crate) fn apply_settled_icon_theme(&self, tab: &TabId, downloaded: Option<IconTheme>) {
        let theme = downloaded.unwrap_or_else(|| {
            self.store
                .snapshot()
                .tab(tab.as_str())
                .and_then(|listed| self.page_icon_theme(&listed.profile_id, &listed.url))
                .unwrap_or(IconTheme::Default)
        });
        self.set_icon_theme(tab, Some(theme));
    }

    fn icon_settled(&self, url: &str, entry: Option<IconEntry>) {
        let (settled, refresh, tabs) = {
            let mut bridge = self.bridge.lock();
            let refresh = bridge.icons.settle(url, entry, Instant::now());
            let settled = bridge.icons.get(url).map(|entry| entry.theme);
            let tabs: Vec<TabId> = bridge
                .tab_icons
                .iter()
                .filter(|(_, icon)| icon.url.as_deref() == Some(url))
                .map(|(tab, _)| tab.clone())
                .collect();
            (settled, refresh, tabs)
        };
        for tab in &tabs {
            self.recheck_missing_page_icon(tab, None);
            self.apply_settled_icon_theme(tab, settled);
        }
        if let Some(profile) = refresh
            && !tabs.is_empty()
        {
            self.refresh_icon(&profile, url);
        }
        self.refresh_favicon_windows();
    }

    pub(crate) fn refresh_favicon_windows(&self) {
        self.touch(ardia_state::WindowId::new(
            ardia_ui::little_search::WINDOW_ID,
        ));
        for window in self.store.snapshot().window_order.iter() {
            self.touch(window.clone());
        }
        self.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::favicons::tests::{data_url, png};
    use ardia_state::actions::{Action, NewTab};
    use ardia_ui::host::UiHost;

    #[test]
    fn pinned_logo_prefers_apple_touch_icon_and_resolves_relative() {
        let html = r#"<link rel="icon" href="/favicon.ico"><link rel="apple-touch-icon" href="/touch.png">"#;
        assert_eq!(
            pinned_logo_from_html("https://www.behance.net/", html).as_deref(),
            Some("https://www.behance.net/touch.png")
        );
        assert_eq!(
            pinned_logo_from_html(
                "https://example.com/app/page",
                r#"<link href='icons/logo.svg' rel='shortcut icon'>"#
            )
            .as_deref(),
            Some("https://example.com/app/icons/logo.svg")
        );
        assert_eq!(pinned_logo_from_html("https://example.com/", "<p>none</p>"), None);
    }

    fn coordinator_with_tab(url: &str) -> (Arc<AppCoordinator>, TabId) {
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_ui::mock::fresh_state(),
            ardia_state::ids::IdGen::with_launch("icon-loader"),
        ));
        let window = store
            .dispatch(Action::OpenWindow {
                kind: ardia_state::windows::WindowKind::Main,
                profile: None,
                url: None,
                frame: None,
            })
            .unwrap()
            .window
            .unwrap();
        let tab = store
            .dispatch(Action::NewTab {
                window,
                tab: NewTab {
                    url: Some(url.to_owned()),
                    ..NewTab::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        let coordinator = AppCoordinator::new(
            store,
            Arc::new(ardia_engine::MockBrowserEngine::started()),
            crate::coordinator::CoordinatorConfig::default(),
        );
        (coordinator, tab)
    }

    fn entry(paint: impl Fn(u32) -> [u8; 4]) -> favicons::IconEntry {
        favicons::prepare(&png(32, 32, |x, _| paint(x))).unwrap()
    }

    fn colourful(x: u32) -> [u8; 4] {
        if x < 16 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        }
    }

    fn set_favicon(app: &AppCoordinator, tab: &TabId, url: &str) {
        app.store
            .dispatch(Action::UpdatePage {
                tab: tab.clone(),
                update: ardia_state::actions::PageUpdate {
                    favicon: Some(Some(url.to_owned())),
                    ..ardia_state::actions::PageUpdate::default()
                },
            })
            .unwrap();
    }

    #[test]
    fn downloaded_icons_repaint_both_browser_and_little_search_once_per_batch() {
        let (app, _) = coordinator_with_tab("https://mail.example/");
        let little = ardia_state::WindowId::new(ardia_ui::little_search::WINDOW_ID);
        let state = app.store.snapshot();
        assert!(!state.window_order.contains(&little));
        for name in ["a", "b"] {
            app.icon_settled(
                &format!("https://{name}.example/icon.png"),
                Some(entry(colourful)),
            );
        }
        let repaint = app.pump().repaint;
        assert_eq!(repaint.len(), state.window_order.len() + 1);
        assert!(repaint.contains(&little));
        assert!(state.window_order.iter().all(|id| repaint.contains(id)));
        assert!(app.pump().repaint.is_empty());
    }

    #[test]
    fn a_resting_tab_takes_the_theme_of_the_icon_it_already_shows() {
        let page = "https://mail.example/";
        let icon = "https://mail.example/favicon.png";
        let (app, tab) = coordinator_with_tab(page);
        assert_eq!(app.icon_theme_for(tab.clone()), None);
        set_favicon(&app, &tab, icon);
        assert_eq!(app.icon_theme_for(tab.clone()), None);
        app.bridge
            .lock()
            .icons
            .settle(icon, Some(entry(colourful)), Instant::now());
        assert!(
            matches!(
                app.icon_theme_for(tab.clone()),
                Some(IconTheme::Blur { .. })
            ),
            "the cached download's theme shows before the page loads"
        );
        let profile = app
            .store
            .snapshot()
            .tab(tab.as_str())
            .unwrap()
            .profile_id
            .clone();
        app.bridge.lock().remember_page_icon(
            crate::page_icons::page_icon_key(&profile, page),
            Some(entry(|_| [20, 20, 20, 255])),
        );
        assert!(
            matches!(app.icon_theme_for(tab), Some(IconTheme::Template { .. })),
            "an unloaded tab draws its page icon, so it takes that icon's theme"
        );
    }

    #[test]
    fn a_top_app_on_a_sign_in_host_keeps_its_pinned_sites_theme() {
        let calendar_icon = "https://calendar.google.com/favicon.ico";
        let sign_in_icon = "https://accounts.google.com/favicon.ico";
        let (app, tab) = coordinator_with_tab("https://calendar.google.com/");
        app.store
            .dispatch(Action::SetPin {
                tab: tab.clone(),
                pin: Some(ardia_state::model::TabPin::TILE),
            })
            .unwrap();
        app.bridge
            .lock()
            .icons
            .settle(calendar_icon, Some(entry(colourful)), Instant::now());
        app.bridge.lock().icons.settle(
            sign_in_icon,
            Some(entry(|_| [20, 20, 20, 255])),
            Instant::now(),
        );
        set_favicon(&app, &tab, calendar_icon);
        assert!(matches!(
            app.icon_theme_for(tab.clone()),
            Some(IconTheme::Blur { .. })
        ));
        app.store
            .dispatch(Action::UpdatePage {
                tab: tab.clone(),
                update: ardia_state::actions::PageUpdate {
                    url: Some("https://accounts.google.com/v3/signin/identifier".into()),
                    ..ardia_state::actions::PageUpdate::default()
                },
            })
            .unwrap();
        set_favicon(&app, &tab, sign_in_icon);
        assert!(
            matches!(app.icon_theme_for(tab), Some(IconTheme::Blur { .. })),
            "the tile draws the pinned site's icon, so its ring keeps that icon's theme"
        );
    }

    #[gpui::test]
    fn inline_theme_completion_only_updates_tabs_still_showing_the_icon(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, tab) = coordinator_with_tab("https://inline.example/");
        let owner = Arc::clone(&app);
        cx.update(|cx| {
            ardia_ui::primitives::favicon::start_data_uri_decoder(cx, move |uri, theme| {
                owner.data_icon_ready(uri, theme);
            });
        });
        let first = data_url(&png(16, 16, |_, _| [212, 20, 20, 255]));
        app.favicon_for_tab(tab.clone(), Some(first));
        assert_eq!(app.bridge.lock().tab_icon_theme(&tab), None);
        app.favicon_for_tab(tab.clone(), None);
        cx.run_until_parked();
        assert_eq!(app.bridge.lock().tab_icon_theme(&tab), None);
        let second = data_url(&png(32, 32, |x, _| colourful(x)));
        app.favicon_for_tab(tab.clone(), Some(second));
        cx.run_until_parked();
        assert!(matches!(
            app.bridge.lock().tab_icon_theme(&tab),
            Some(IconTheme::Blur { .. })
        ));
    }

    #[test]
    fn a_data_url_icon_is_classified_once() {
        let (app, tab) = coordinator_with_tab("https://inline.example/");
        let icon = data_url(&png(32, 32, |x, _| colourful(x)));
        ardia_ui::primitives::favicon::prime_data_uri(&icon);
        set_favicon(&app, &tab, &icon);
        for _ in 0..3 {
            assert!(matches!(
                app.icon_theme_for(tab.clone()),
                Some(IconTheme::Blur { .. })
            ));
        }
        assert_eq!(app.bridge.lock().data_icon_themes.len(), 1);
        let key = favicons::DataIconThemes::key(&icon);
        app.bridge
            .lock()
            .data_icon_themes
            .remember(key, IconTheme::Default);
        assert_eq!(
            app.icon_theme_for(tab),
            Some(IconTheme::Default),
            "later frames read the remembered theme instead of decoding again"
        );
    }

    #[test]
    fn a_live_tile_replaces_a_cached_page_badge_with_the_downloaded_ico() {
        use ardia_ui::primitives::favicon::{prime_data_uri, resolve_tab_favicon};
        use image::codecs::ico::{IcoEncoder, IcoFrame};

        let page = "https://mail.example/thread";
        let icon = "https://mail.example/favicon.ico";
        let (app, tab) = coordinator_with_tab(page);
        app.store
            .dispatch(Action::SetPin {
                tab: tab.clone(),
                pin: Some(ardia_state::model::TabPin::TILE),
            })
            .unwrap();
        app.store
            .dispatch(Action::UpdatePage {
                tab: tab.clone(),
                update: ardia_state::actions::PageUpdate {
                    engine_tab_id: Some(Some("1".into())),
                    ..ardia_state::actions::PageUpdate::default()
                },
            })
            .unwrap();
        let profile = ProfileId::default_profile();
        let shown = || {
            let state = app.store.snapshot();
            let listed = state.tab(tab.as_str()).unwrap();
            resolve_tab_favicon(
                tab_favicon_of(listed),
                &listed.url,
                listed.live.engine_tab_id.is_some(),
                app.as_ref(),
                &listed.profile_id,
            )
        };
        let badge = png(16, 16, |_, _| [220, 20, 20, 255]);
        let inline = data_url(&badge);
        prime_data_uri(&inline);
        app.favicon_for_tab(tab.clone(), Some(inline));
        assert!(matches!(shown(), Favicon::Image(_)));
        assert!(matches!(
            app.icon_theme_for(tab.clone()),
            Some(IconTheme::Template { .. })
        ));

        let cached = favicons::prepare(&badge).unwrap();
        let stale = Favicon::Image(Arc::clone(&cached.image));
        app.bridge.lock().remember_page_icon(
            crate::page_icons::page_icon_key(&profile, page),
            Some(cached),
        );
        app.bridge.lock().icons.begin(icon, Instant::now());
        app.favicon_for_tab(tab.clone(), Some(icon.into()));
        assert_eq!(shown(), stale);

        let frames = [16, 32, 256].map(|side| {
            let bytes = png(side, side, |x, _| colourful(x * 32 / side));
            IcoFrame::with_encoded(bytes, side, side, image::ExtendedColorType::Rgba8).unwrap()
        });
        let mut ico = Vec::new();
        IcoEncoder::new(&mut ico).encode_images(&frames).unwrap();
        app.icon_bytes_arrived(icon.into(), Some(ico));
        let downloaded = app.favicon_image(&profile, icon).expect("decoded ICO");
        assert_eq!(shown(), Favicon::Image(downloaded));
        assert!(matches!(
            app.icon_theme_for(tab),
            Some(IconTheme::Blur { .. })
        ));
    }

    #[test]
    fn a_new_icon_still_loading_drops_the_old_theme() {
        let (app, tab) = coordinator_with_tab("https://swap.example/");
        let flat = data_url(&png(16, 16, |_, _| [220, 20, 20, 255]));
        ardia_ui::primitives::favicon::prime_data_uri(&flat);
        app.favicon_for_tab(tab.clone(), Some(flat));
        assert!(matches!(
            app.icon_theme_for(tab.clone()),
            Some(IconTheme::Template { .. })
        ));
        app.favicon_for_tab(
            tab.clone(),
            Some("https://swap.example/new-icon.png".into()),
        );
        assert_eq!(
            app.icon_theme_for(tab.clone()),
            None,
            "the old icon's theme is gone while the new icon loads"
        );
        assert_eq!(
            app.store
                .snapshot()
                .tab(tab.as_str())
                .unwrap()
                .live
                .icon_theme,
            None
        );
    }

    #[test]
    fn custom_and_invalid_data_icons_match_the_drawn_icon() {
        let page = "https://custom.example/";
        let (app, tab) = coordinator_with_tab(page);
        let profile = app
            .store
            .snapshot()
            .tab(tab.as_str())
            .unwrap()
            .profile_id
            .clone();
        app.bridge.lock().remember_page_icon(
            crate::page_icons::page_icon_key(&profile, page),
            Some(entry(colourful)),
        );
        set_favicon(&app, &tab, "data:image/png;base64,not-valid-base64!!!");
        assert!(
            matches!(
                app.icon_theme_for(tab.clone()),
                Some(IconTheme::Blur { .. })
            ),
            "a broken data favicon falls back to the page icon and takes its theme"
        );
        app.store
            .dispatch(Action::SetTabIcon {
                tab: tab.clone(),
                icon: Some("🚀".into()),
            })
            .unwrap();
        assert_eq!(
            app.icon_theme_for(tab.clone()),
            Some(IconTheme::Default),
            "a custom emoji icon does not borrow the page icon's ring"
        );
        let custom_flat = data_url(&png(16, 16, |_, _| [220, 20, 20, 255]));
        ardia_ui::primitives::favicon::prime_data_uri(&custom_flat);
        app.store
            .dispatch(Action::SetTabIcon {
                tab: tab.clone(),
                icon: Some(custom_flat),
            })
            .unwrap();
        assert!(
            matches!(app.icon_theme_for(tab), Some(IconTheme::Template { .. })),
            "a custom data icon takes its own theme"
        );
    }
}
