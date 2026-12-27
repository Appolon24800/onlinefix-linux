mod discovery;
mod fix;
mod logging;
mod metadata;
mod model;
mod proton;
mod runner;
mod storage;
mod ui;

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_platform::application;

use crate::storage::Storage;
use crate::ui::LauncherView;

fn main() {
    env_logger::init();
    let storage = Storage::standard();
    let config = storage.load().unwrap_or_else(|error| {
        log::warn!("cannot load launcher configuration: {error:#}");
        crate::storage::default_config()
    });
    let mut selected_game = None;
    let mut add_path = None;
    for argument in std::env::args().skip(1) {
        if let Some(value) = argument.strip_prefix("--game-id=") {
            selected_game = Some(value.to_owned());
        } else if let Some(value) = argument.strip_prefix("--add-path=") {
            add_path = Some(std::path::PathBuf::from(value));
        }
    }
    let storage_for_window = storage.clone();

    application().run(move |cx: &mut App| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1200.), px(760.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("OnlineFix Linux".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                app_id: Some("onlinefix-linux".into()),
                ..Default::default()
            },
            move |_, cx| {
                let should_scan = config.games.is_empty();
                let view = cx.new(|_| {
                    LauncherView::new_with_selection(
                        config.clone(),
                        storage_for_window.clone(),
                        selected_game.clone(),
                    )
                });
                if let Some(path) = add_path.clone() {
                    view.update(cx, |view, cx| view.add_path_on_start(path, cx));
                } else if should_scan {
                    view.update(cx, |view, cx| view.scan_configured(cx));
                } else {
                    view.update(cx, |view, cx| view.fetch_missing_covers(cx));
                }
                view
            },
        )
        .expect("failed to open OnlineFix Linux window");
        cx.activate(true);
    });
}
