use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, ObjectFit, PathPromptOptions, Render, SharedString,
    Window, div, img, prelude::*, px, rgb, rgba, uniform_list,
};

use crate::discovery::{candidate_to_game, scan_paths};
use crate::fix::detect_and_prepare;
use crate::logging::{new_log_path, run_and_capture};
use crate::model::{AppConfig, Game, safe_file_name};
use crate::runner::{self, build_launch_spec, start, unix_now};
use crate::storage::Storage;

const BG: u32 = 0x111113;
const PANEL: u32 = 0x1a1a1f;
const PANEL_LIGHT: u32 = 0x232329;
const TEXT: u32 = 0xf3f3f5;
const MUTED: u32 = 0xa2a2ad;
const RED: u32 = 0xe5484d;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Screen {
    Library,
    Settings,
    Logs,
    GameSettings,
}

pub struct LauncherView {
    pub config: AppConfig,
    pub storage: Storage,
    selected_game: Option<String>,
    screen: Screen,
    status: String,
    busy: bool,
}

impl LauncherView {
    pub fn new_with_selection(
        config: AppConfig,
        storage: Storage,
        selected_game: Option<String>,
    ) -> Self {
        let selected_game =
            selected_game.or_else(|| config.games.first().map(|game| game.id.clone()));
        Self {
            config,
            storage,
            selected_game,
            screen: Screen::Library,
            status: "Ready".to_owned(),
            busy: false,
        }
    }

    fn selected(&self) -> Option<&Game> {
        self.selected_game
            .as_deref()
            .and_then(|id| self.config.games.iter().find(|game| game.id == id))
    }

    fn save(&mut self) {
        if let Err(error) = self.storage.save(&self.config) {
            self.status = format!("Could not save settings: {error:#}");
            log::error!("{error:#}");
        }
    }

    fn select_game(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected_game = Some(id);
        self.screen = Screen::Library;
        cx.notify();
    }

    pub(crate) fn add_path_on_start(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path.is_file() {
            match self.game_from_executable(path) {
                Ok(game) => {
                    self.add_game(game);
                    self.save();
                    self.status = "Game added from the command line".to_owned();
                    self.fetch_missing_covers(cx);
                }
                Err(error) => self.status = format!("Could not add game: {error:#}"),
            }
            cx.notify();
            return;
        }
        if path.is_dir() {
            self.config.launcher.scan_paths.push(path);
            self.scan_configured(cx);
        } else {
            self.status = "The command-line path does not exist".to_owned();
            cx.notify();
        }
    }

    pub(crate) fn scan_configured(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut paths = self.config.launcher.scan_paths.clone();
        if paths.is_empty() {
            paths = crate::storage::default_scan_paths();
        }
        if paths.is_empty() {
            self.status = "Choose a game folder to scan".to_owned();
            cx.notify();
            return;
        }
        self.busy = true;
        self.status = format!(
            "Scanning {} folder{}...",
            paths.len(),
            if paths.len() == 1 { "" } else { "s" }
        );
        cx.notify();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx.background_spawn(async move { scan_paths(&paths) }).await;
            entity.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok(candidates) => {
                        let count = candidates.len();
                        for candidate in candidates {
                            view.add_game(candidate_to_game(candidate));
                        }
                        view.save();
                        view.status = format!(
                            "Found {count} fix game{}",
                            if count == 1 { "" } else { "s" }
                        );
                        view.fetch_missing_covers(cx);
                    }
                    Err(error) => {
                        view.status = format!("Scan failed: {error:#}");
                        log::error!("game scan failed: {error:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from("Choose a game folder")),
        });
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    log::warn!("cannot open game folder picker: {error:#}");
                    None
                }
                _ => None,
            };
            let Some(path) = path else {
                return;
            };
            entity.update(cx, |view, cx| {
                if !view.config.launcher.scan_paths.contains(&path) {
                    view.config.launcher.scan_paths.push(path);
                    view.save();
                }
                view.scan_configured(cx);
            });
        })
        .detach();
    }

    fn choose_prefix_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from(
                "Choose an existing Proton prefix or game folder",
            )),
        });
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = path else { return };
            entity.update(cx, |view, cx| {
                view.config.launcher.scan_paths.push(path);
                view.scan_configured(cx);
            });
        })
        .detach();
    }

    fn choose_executable(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from("Choose a game executable")),
        });
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    log::warn!("cannot open executable picker: {error:#}");
                    None
                }
                _ => None,
            };
            let Some(path) = path else {
                return;
            };
            entity.update(cx, |view, cx| {
                match view.game_from_executable(path) {
                    Ok(game) => {
                        let name = game.name.clone();
                        view.add_game(game);
                        view.save();
                        view.status = format!("Added {name}");
                        view.fetch_missing_covers(cx);
                    }
                    Err(error) => {
                        view.status = format!("Could not add game: {error:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn fetch_missing_covers(&mut self, cx: &mut Context<Self>) {
        let cache_dir = self
            .storage
            .config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("covers");
        let games = self
            .config
            .games
            .iter()
            .filter(|game| game.banner.as_ref().is_none_or(|path| !path.is_file()))
            .map(|game| {
                (
                    game.id.clone(),
                    game.name.clone(),
                    game.root.clone(),
                    game.steam_app_id.or(game.fake_steam_id),
                )
            })
            .collect::<Vec<_>>();
        if games.is_empty() {
            return;
        }
        self.status = format!(
            "Looking up artwork for {} game{}...",
            games.len(),
            if games.len() == 1 { "" } else { "s" }
        );
        cx.notify();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let results = cx
                .background_spawn(async move {
                    games
                        .into_iter()
                        .map(|(id, name, root, app_id)| {
                            let result = crate::metadata::fetch_cover_for_game(
                                &name, &root, app_id, &cache_dir,
                            );
                            (id, result)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            entity.update(cx, |view, cx| {
                let mut found = 0;
                for (id, result) in results {
                    match result {
                        Ok((app_id, path)) => {
                            if let Some(game) =
                                view.config.games.iter_mut().find(|game| game.id == id)
                            {
                                game.banner = Some(path);
                                game.steam_app_id.get_or_insert(app_id);
                                found += 1;
                            }
                        }
                        Err(error) => log::debug!("artwork lookup failed for {id}: {error:#}"),
                    }
                }
                if found > 0 {
                    view.save();
                    view.status = format!(
                        "Loaded artwork for {found} game{}",
                        if found == 1 { "" } else { "s" }
                    );
                } else {
                    view.status = "No matching Steam artwork found".to_owned();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn game_from_executable(&self, executable: PathBuf) -> anyhow::Result<Game> {
        let root = executable
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let detection = detect_and_prepare(&root)?;
        let name = root
            .file_name()
            .or_else(|| executable.file_stem())
            .and_then(|value| value.to_str())
            .unwrap_or("Game")
            .to_owned();
        let mut game = Game::new(name, executable, root);
        game.overrides = detection.overrides;
        game.fake_steam_id = detection
            .fake_app_id
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok());
        game.steam_app_id = detection
            .real_app_id
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .or(game.fake_steam_id);
        Ok(game)
    }

    fn add_game(&mut self, game: Game) {
        let canonical = game
            .executable
            .canonicalize()
            .unwrap_or_else(|_| game.executable.clone());
        if let Some(existing) = self.config.games.iter().find(|existing| {
            existing
                .executable
                .canonicalize()
                .unwrap_or_else(|_| existing.executable.clone())
                == canonical
        }) {
            self.selected_game = Some(existing.id.clone());
            return;
        }
        self.selected_game = Some(game.id.clone());
        self.config.games.push(game);
    }

    fn run_selected(&mut self, debug: bool, cx: &mut Context<Self>) {
        let Some(game) = self.selected().cloned() else {
            self.status = "Choose a game first".to_owned();
            cx.notify();
            return;
        };
        let mut spec = match build_launch_spec(&game, &self.config.launcher) {
            Ok(spec) => spec,
            Err(error) => {
                self.status = format!("Cannot launch {}: {error:#}", game.name);
                cx.notify();
                return;
            }
        };
        if debug {
            spec.environment
                .insert("WINEDEBUG".to_owned(), "+err,+warn,+seh".to_owned());
        }
        let log_path = match new_log_path(&self.storage.config_path, &game.name, unix_now()) {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("Cannot create log: {error:#}");
                cx.notify();
                return;
            }
        };
        if let Some(game) = self
            .config
            .games
            .iter_mut()
            .find(|candidate| candidate.id == game.id)
        {
            game.launch_count = game.launch_count.saturating_add(1);
            game.last_played_unix = Some(unix_now());
        }
        self.save();
        self.status = format!("Launching {}", game.name);
        cx.notify();

        let request_steam = self.config.launcher.request_steam;
        let started_at = unix_now();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move {
                    if request_steam && !steam_is_running() {
                        runner::start_steam()?;
                    }
                    let child = start(&spec)?;
                    let status = run_and_capture(child, &spec, &log_path)?;
                    Ok::<_, anyhow::Error>(status)
                })
                .await;
            entity.update(cx, |view, cx| {
                let elapsed = unix_now().saturating_sub(started_at);
                if let Some(id) = view.selected_game.clone()
                    && let Some(game) = view.config.games.iter_mut().find(|game| game.id == id)
                {
                    game.time_spent_seconds = game.time_spent_seconds.saturating_add(elapsed);
                    view.save();
                }
                view.status = match result {
                    Ok(status) => format!("Game exited with {status}"),
                    Err(error) => format!("Launch failed: {error:#}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn fetch_cover(&mut self, cx: &mut Context<Self>) {
        let Some(game) = self.selected().cloned() else {
            self.status = "Choose a game first".to_owned();
            cx.notify();
            return;
        };
        let Some(app_id) = game.steam_app_id.or(game.fake_steam_id) else {
            self.status = "This game has no Steam app ID".to_owned();
            cx.notify();
            return;
        };
        let cache_dir = self
            .storage
            .config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("covers");
        self.status = format!("Fetching Steam artwork for {app_id}");
        cx.notify();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move { crate::metadata::fetch_cover(app_id, &cache_dir) })
                .await;
            entity.update(cx, |view, cx| {
                match result {
                    Ok(path) => {
                        if let Some(id) = view.selected_game.clone()
                            && let Some(game) =
                                view.config.games.iter_mut().find(|game| game.id == id)
                        {
                            game.banner = Some(path.clone());
                            view.save();
                            view.status = format!("Artwork saved to {}", path.display());
                        }
                    }
                    Err(error) => view.status = format!("Artwork lookup failed: {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_game.clone() else {
            return;
        };
        self.config.games.retain(|game| game.id != id);
        self.selected_game = self.config.games.first().map(|game| game.id.clone());
        self.save();
        self.status = "Game removed from the library".to_owned();
        cx.notify();
    }

    fn run_utility(&mut self, utility: &str, cx: &mut Context<Self>) {
        let utility_name = utility.to_owned();
        let Some(game) = self.selected().cloned() else {
            self.status = "Choose a game first".to_owned();
            cx.notify();
            return;
        };
        let spec = match runner::utility_spec(&game, &self.config.launcher, &utility_name) {
            Ok(spec) => spec,
            Err(error) => {
                self.status = format!("Cannot run {utility}: {error:#}");
                cx.notify();
                return;
            }
        };
        let log_path = match new_log_path(
            &self.storage.config_path,
            &format!("{}-{utility_name}", game.name),
            unix_now(),
        ) {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("Cannot create utility log: {error:#}");
                cx.notify();
                return;
            }
        };
        self.status = format!("Running {utility_name}");
        cx.notify();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move {
                    let child = start(&spec)?;
                    run_and_capture(child, &spec, &log_path)
                })
                .await;
            entity.update(cx, |view, cx| {
                view.status = match result {
                    Ok(status) => format!("{utility_name} exited with {status}"),
                    Err(error) => format!("{utility_name} failed: {error:#}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_selected(&mut self, cx: &mut Context<Self>) {
        let Some(game) = self.selected().cloned() else {
            self.status = "Choose a game first".to_owned();
            cx.notify();
            return;
        };
        match runner::stop_game(&game, &self.config.launcher) {
            Ok(()) => self.status = format!("Stopped {}", game.name),
            Err(error) => self.status = format!("Could not stop {}: {error:#}", game.name),
        }
        cx.notify();
    }

    fn install_latest_proton(&mut self, cx: &mut Context<Self>) {
        let directory = self.config.launcher.protons_path.clone();
        self.status = "Downloading the latest GE-Proton".to_owned();
        cx.notify();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move { crate::proton::install_latest(&directory) })
                .await;
            entity.update(cx, |view, cx| {
                view.status = match result {
                    Ok(path) => format!("Installed {}", path.display()),
                    Err(error) => format!("Proton download failed: {error:#}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn set_default_proton(&mut self, proton: String, cx: &mut Context<Self>) {
        self.config.launcher.default_proton = proton.clone();
        self.save();
        self.status = format!("Default Proton set to {proton}");
        cx.notify();
    }

    fn toggle_wined3d(&mut self, cx: &mut Context<Self>) {
        self.config.launcher.use_wined3d = !self.config.launcher.use_wined3d;
        self.save();
        cx.notify();
    }

    fn toggle_steam_request(&mut self, cx: &mut Context<Self>) {
        self.config.launcher.request_steam = !self.config.launcher.request_steam;
        self.save();
        cx.notify();
    }

    fn add_shortcut(&mut self, app_menu: bool) {
        let Some(game) = self.selected().cloned() else {
            self.status = "Choose a game first".to_owned();
            return;
        };
        let directory = if app_menu {
            dirs::data_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("applications")
        } else {
            dirs::desktop_dir().unwrap_or_else(|| PathBuf::from("."))
        };
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.status = format!("Cannot create shortcut folder: {error}");
            return;
        }
        let executable =
            std::env::current_exe().unwrap_or_else(|_| PathBuf::from("onlinefix-linux"));
        let path = directory.join(format!("{}.desktop", safe_file_name(&game.name)));
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName={}\nComment=Play {} with OnlineFix Linux\nExec=\"{}\" --game-id {}\nPath={}\nTerminal=false\nCategories=Game;\n",
            game.name,
            game.name,
            executable.display(),
            game.id,
            game.root.display()
        );
        match std::fs::write(&path, entry) {
            Ok(()) => self.status = format!("Shortcut written to {}", path.display()),
            Err(error) => self.status = format!("Cannot write shortcut: {error}"),
        }
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let viewport_width = f32::from(window.viewport_size().width);
        let entity = cx.entity();
        let screen = match self.screen {
            Screen::Library => self
                .library(entity.clone(), viewport_width)
                .into_any_element(),
            Screen::Settings => self.settings(entity.clone()).into_any_element(),
            Screen::Logs => self.logs(entity.clone()).into_any_element(),
            Screen::GameSettings => self.game_settings(entity.clone()).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Inter")
            .child(self.top_bar(entity.clone(), viewport_width))
            .child(screen)
            .child(
                div()
                    .min_h(px(28.))
                    .flex()
                    .items_center()
                    .px_5()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(self.status.clone()),
            )
    }
}

impl LauncherView {
    fn top_bar(&self, entity: Entity<Self>, viewport_width: f32) -> impl gpui::IntoElement {
        let scan = entity.clone();
        let folder = entity.clone();
        let executable = entity.clone();
        let settings = entity.clone();
        let logs = entity.clone();
        let wide = viewport_width >= 1_100.;
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_5()
            .py_2()
            .min_h(px(68.))
            .overflow_hidden()
            .border_b_1()
            .border_color(rgba(0xffffff12))
            .bg(rgba(0x171719cc));
        bar = bar.child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .w(px(if wide { 250. } else { 180. }))
                .child(
                    div()
                        .text_size(px(if wide { 20. } else { 17. }))
                        .child("OnlineFix Linux"),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child("Game launcher"),
                ),
        );
        if wide {
            bar = bar.child(div().flex_1());
        }
        bar.child(action_button("Scan", false, move |_, _, cx| {
            scan.update(cx, |view, cx| view.scan_configured(cx));
        }))
        .child(action_button("Add folder", false, move |_, _, cx| {
            folder.update(cx, |view, cx| view.choose_folder(cx));
        }))
        .child(action_button("Import prefix", false, {
            let prefix = entity.clone();
            move |_, _, cx| prefix.update(cx, |view, cx| view.choose_prefix_folder(cx))
        }))
        .child(action_button("Add executable", false, move |_, _, cx| {
            executable.update(cx, |view, cx| view.choose_executable(cx));
        }))
        .child(action_button("Logs", false, move |_, _, cx| {
            logs.update(cx, |view, cx| {
                view.screen = Screen::Logs;
                cx.notify();
            });
        }))
        .child(action_button("Settings", true, move |_, _, cx| {
            settings.update(cx, |view, cx| {
                view.screen = Screen::Settings;
                cx.notify();
            });
        }))
    }

    fn library(&self, entity: Entity<Self>, viewport_width: f32) -> impl gpui::IntoElement {
        let layout = responsive_grid_layout(viewport_width);
        if self.config.games.is_empty() {
            let empty = div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .size_full()
                .gap_2()
                .child(div().text_size(px(25.)).child("Your library is empty"))
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Add a game folder or choose an executable to get started"),
                );
            return div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(empty)
                .child(self.detail(entity, layout.detail_width));
        }

        let games = self.config.games.clone();
        let selected = self.selected_game.clone();
        let row_count = games.len().div_ceil(layout.columns);
        let list_entity = entity.clone();
        let list = uniform_list("games", row_count, move |range, _window, _cx| {
            range
                .map(|row| {
                    let start = row * layout.columns;
                    let mut row_element = div()
                        .w_full()
                        .flex()
                        .gap_4()
                        .pb_4()
                        .h(px(layout.row_height));
                    for game in games.iter().skip(start).take(layout.columns) {
                        let id = game.id.clone();
                        let is_selected = selected.as_deref() == Some(game.id.as_str());
                        let view = list_entity.clone();
                        row_element = row_element.child(game_card(
                            game,
                            is_selected,
                            layout.card_width,
                            layout.cover_height,
                            move |_, _, cx| {
                                view.update(cx, |view, cx| view.select_game(id.clone(), cx));
                            },
                        ));
                    }
                    row_element.into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0();
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .p_5()
            .child(list)
            .child(self.detail(entity, layout.detail_width))
    }

    fn detail(&self, entity: Entity<Self>, width: f32) -> impl gpui::IntoElement {
        let Some(game) = self.selected() else {
            return div()
                .w(px(width))
                .flex_none()
                .h_full()
                .min_h_0()
                .id("detail-panel")
                .overflow_y_scroll()
                .border_l_1()
                .border_color(rgba(0xffffff12))
                .bg(rgb(PANEL))
                .into_any_element();
        };
        let game_id = game.id.clone();
        let play = entity.clone();
        let shortcut = entity.clone();
        let menu_shortcut = entity.clone();
        let settings = entity.clone();
        let runtime = if game.steam_runtime { "On" } else { "Off" };
        div()
            .w(px(width))
            .flex_none()
            .h_full()
            .min_h_0()
            .id("detail-panel")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .border_l_1()
            .border_color(rgba(0xffffff12))
            .bg(rgba(0x1a1a1fcc))
            .child(div().text_size(px(24.)).child(game.name.clone()))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(game.executable.display().to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .bg(rgba(0xffffff08))
                    .child(detail_row(
                        "Proton",
                        game.proton_name(&self.config.launcher),
                    ))
                    .child(detail_row("Steam Runtime", runtime))
                    .child(detail_row(
                        "Overlay",
                        if game.steam_overlay { "On" } else { "Off" },
                    ))
                    .child(detail_row("Launches", game.launch_count.to_string()))
                    .child(detail_row(
                        "Played",
                        format_duration(game.time_spent_seconds),
                    )),
            )
            .child(action_button("Play", true, move |_, _, cx| {
                play.update(cx, |view, cx| {
                    view.selected_game = Some(game_id.clone());
                    view.run_selected(false, cx);
                });
            }))
            .child(action_button("Debug launch", false, {
                let debug = entity.clone();
                move |_, _, cx| {
                    debug.update(cx, |view, cx| view.run_selected(true, cx));
                }
            }))
            .child(action_button("Stop", false, {
                let stop = entity.clone();
                move |_, _, cx| {
                    stop.update(cx, |view, cx| view.stop_selected(cx));
                }
            }))
            .child(action_button("Fetch cover", false, {
                let cover = entity.clone();
                move |_, _, cx| cover.update(cx, |view, cx| view.fetch_cover(cx))
            }))
            .child(action_button("Remove from library", false, {
                let remove = entity.clone();
                move |_, _, cx| remove.update(cx, |view, cx| view.remove_selected(cx))
            }))
            .child(action_button("Game settings", false, move |_, _, cx| {
                settings.update(cx, |view, cx| {
                    view.screen = Screen::GameSettings;
                    cx.notify();
                });
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(action_button("Desktop shortcut", false, move |_, _, cx| {
                        shortcut.update(cx, |view, cx| {
                            view.add_shortcut(false);
                            cx.notify();
                        });
                    }))
                    .child(action_button("App menu", false, move |_, _, cx| {
                        menu_shortcut.update(cx, |view, cx| {
                            view.add_shortcut(true);
                            cx.notify();
                        });
                    })),
            )
            .into_any_element()
    }

    fn toggle_game_option(&mut self, field: &str, cx: &mut Context<Self>) {
        let Some(id) = self.selected_game.clone() else {
            return;
        };
        if let Some(game) = self.config.games.iter_mut().find(|game| game.id == id) {
            match field {
                "overlay" => game.steam_overlay = !game.steam_overlay,
                "runtime" => game.steam_runtime = !game.steam_runtime,
                "wined3d" => game.use_wined3d = Some(!game.uses_wined3d(&self.config.launcher)),
                "wayland" => {
                    game.native_wayland = Some(!game.uses_native_wayland(&self.config.launcher))
                }
                _ => return,
            }
            self.save();
            cx.notify();
        }
    }

    fn choose_prefix(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from("Choose a Proton prefix")),
        });
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let Some(path) = path else {
                return;
            };
            entity.update(cx, |view, cx| {
                if let Some(id) = view.selected_game.clone()
                    && let Some(game) = view.config.games.iter_mut().find(|game| game.id == id)
                {
                    game.prefix_path = Some(path.clone());
                    view.save();
                    view.status = format!("Prefix set to {}", path.display());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn game_settings(&self, entity: Entity<Self>) -> impl gpui::IntoElement {
        let Some(game) = self.selected() else {
            return div().flex_1().into_any_element();
        };
        let back = entity.clone();
        let overlay = entity.clone();
        let runtime = entity.clone();
        let wined3d = entity.clone();
        let wayland = entity.clone();
        let prefix = entity.clone();
        let game_folder = game.root.clone();
        let prefix_path = game.prefix(&self.config.launcher);
        let env = if game.environment.is_empty() {
            "No custom environment variables".to_owned()
        } else {
            game.environment
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_4()
            .p_7()
            .overflow_hidden()
            .child(
                div()
                    .text_size(px(28.))
                    .child(format!("{} settings", game.name)),
            )
            .child(setting_row(
                "Executable",
                game.executable.display().to_string(),
            ))
            .child(setting_row(
                "Proton",
                game.proton_name(&self.config.launcher).to_owned(),
            ))
            .child(setting_row(
                "Proton prefix",
                prefix_path.display().to_string(),
            ))
            .child(toggle_row(
                "Steam overlay",
                game.steam_overlay,
                move |_, _, cx| {
                    overlay.update(cx, |view, cx| view.toggle_game_option("overlay", cx));
                },
            ))
            .child(toggle_row(
                "Steam Runtime",
                game.steam_runtime,
                move |_, _, cx| {
                    runtime.update(cx, |view, cx| view.toggle_game_option("runtime", cx));
                },
            ))
            .child(toggle_row(
                "WineD3D",
                game.uses_wined3d(&self.config.launcher),
                move |_, _, cx| {
                    wined3d.update(cx, |view, cx| view.toggle_game_option("wined3d", cx));
                },
            ))
            .child(toggle_row(
                "Native Wayland",
                game.uses_native_wayland(&self.config.launcher),
                move |_, _, cx| {
                    wayland.update(cx, |view, cx| view.toggle_game_option("wayland", cx));
                },
            ))
            .child(setting_row(
                "DLL overrides",
                if game.overrides.is_empty() {
                    "None".to_owned()
                } else {
                    game.overrides.clone()
                },
            ))
            .child(setting_row("Environment variables", env))
            .child(setting_row(
                "Arguments before executable",
                if game.args_before.is_empty() {
                    "None".to_owned()
                } else {
                    game.args_before.clone()
                },
            ))
            .child(setting_row(
                "Arguments after executable",
                if game.args_after.is_empty() {
                    "None".to_owned()
                } else {
                    game.args_after.clone()
                },
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(action_button("Choose prefix", false, move |_, _, cx| {
                        prefix.update(cx, |view, cx| view.choose_prefix(cx));
                    }))
                    .child(action_button("Open game folder", false, move |_, _, cx| {
                        cx.open_url(&format!("file://{}", game_folder.display()));
                    }))
                    .child(action_button("Open prefix", false, move |_, _, cx| {
                        cx.open_url(&format!("file://{}", prefix_path.display()));
                    })),
            )
            .child(
                div().flex().flex_wrap().gap_2().children(
                    [
                        ("winecfg", "Winecfg"),
                        ("regedit", "Regedit"),
                        ("taskmgr", "Task manager"),
                        ("explorer", "Explorer"),
                        ("cmd", "Command prompt"),
                        ("control", "Control panel"),
                    ]
                    .into_iter()
                    .map(|(utility, label)| {
                        let view = entity.clone();
                        action_button(label, false, move |_, _, cx| {
                            view.update(cx, |view, cx| view.run_utility(utility, cx))
                        })
                    }),
                ),
            )
            .child(action_button("Back to library", false, move |_, _, cx| {
                back.update(cx, |view, cx| {
                    view.screen = Screen::Library;
                    cx.notify();
                });
            }))
            .into_any_element()
    }

    fn settings(&self, entity: Entity<Self>) -> impl gpui::IntoElement {
        let back = entity.clone();
        let steam = entity.clone();
        let wined3d = entity.clone();
        let scan_paths = self
            .config
            .launcher
            .scan_paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_4()
            .p_7()
            .overflow_hidden()
            .child(div().text_size(px(28.)).child("Settings"))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("These controls use the same launch defaults as the legacy launcher."),
            )
            .child(setting_row(
                "Default Proton",
                self.config.launcher.default_proton.clone(),
            ))
            .child({
                let mut runners = div().flex().flex_wrap().gap_2();
                for proton in runner::installed_protons(&self.config.launcher.protons_path) {
                    let selected = proton == self.config.launcher.default_proton;
                    let name = proton.clone();
                    let view = entity.clone();
                    runners =
                        runners.child(action_button(name.clone(), selected, move |_, _, cx| {
                            view.update(cx, |view, cx| view.set_default_proton(name.clone(), cx));
                        }));
                }
                runners
            })
            .child(setting_row(
                "Proton directory",
                self.config.launcher.protons_path.display().to_string(),
            ))
            .child(action_button("Install latest GE-Proton", false, {
                let proton = entity.clone();
                move |_, _, cx| proton.update(cx, |view, cx| view.install_latest_proton(cx))
            }))
            .child(setting_row(
                "Prefix directory",
                self.config.launcher.prefixes_path.display().to_string(),
            ))
            .child(setting_row(
                "Scan folders",
                if scan_paths.is_empty() {
                    "No folders configured".to_owned()
                } else {
                    scan_paths.join("\n")
                },
            ))
            .child(toggle_row(
                "Start Steam before launching",
                self.config.launcher.request_steam,
                move |_, _, cx| {
                    steam.update(cx, |view, cx| view.toggle_steam_request(cx));
                },
            ))
            .child(toggle_row(
                "Use WineD3D by default",
                self.config.launcher.use_wined3d,
                move |_, _, cx| {
                    wined3d.update(cx, |view, cx| view.toggle_wined3d(cx));
                },
            ))
            .child(action_button("Back to library", false, move |_, _, cx| {
                back.update(cx, |view, cx| {
                    view.screen = Screen::Library;
                    cx.notify();
                });
            }))
    }

    fn logs(&self, entity: Entity<Self>) -> impl gpui::IntoElement {
        let back = entity.clone();
        let directory = crate::logging::log_directory(&self.storage.config_path);
        let mut body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_3()
            .p_7()
            .overflow_hidden()
            .child(div().text_size(px(28.)).child("Logs"))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(directory.display().to_string()),
            );
        if let Ok(entries) = std::fs::read_dir(&directory) {
            let mut paths = entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "log"))
                .collect::<Vec<_>>();
            paths.sort();
            paths.reverse();
            for path in paths.into_iter().take(30) {
                body = body.child(
                    div().p_3().rounded_md().bg(rgba(0xffffff08)).child(
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                );
            }
        }
        body.child(action_button("Back to library", false, move |_, _, cx| {
            back.update(cx, |view, cx| {
                view.screen = Screen::Library;
                cx.notify();
            });
        }))
    }
}

fn steam_is_running() -> bool {
    std::process::Command::new("pidof")
        .arg("steam")
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn action_button(
    label: impl Into<SharedString>,
    accent: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui::IntoElement {
    let label = label.into();
    div()
        .id(label.clone())
        .px_3()
        .py_2()
        .rounded_md()
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(if accent {
            rgba(RED << 8 | 0xff)
        } else {
            rgba(0xffffff12)
        })
        .text_color(rgb(TEXT))
        .text_size(px(12.))
        .hover(|this| {
            this.bg(if accent {
                rgba(0xf05a60ff)
            } else {
                rgba(0xffffff20)
            })
        })
        .on_click(on_click)
        .child(label)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ResponsiveGridLayout {
    columns: usize,
    card_width: f32,
    cover_height: f32,
    row_height: f32,
    detail_width: f32,
}

fn responsive_grid_layout(viewport_width: f32) -> ResponsiveGridLayout {
    let detail_width = if viewport_width >= 1_100. {
        330.
    } else if viewport_width >= 760. {
        270.
    } else {
        (viewport_width * 0.38).clamp(90., 205.)
    };
    let available_width = (viewport_width - detail_width - 40.).max(1.);
    let columns = (((available_width + 16.) / 220.).floor() as usize).clamp(1, 4);
    let gap_width = 16. * (columns.saturating_sub(1) as f32);
    let card_width = ((available_width - gap_width) / columns as f32).max(1.);
    let cover_height = (card_width * 0.58).clamp(72., 220.);
    ResponsiveGridLayout {
        columns,
        card_width,
        cover_height,
        row_height: cover_height + 76.,
        detail_width,
    }
}

fn game_card(
    game: &Game,
    selected: bool,
    width: f32,
    cover_height: f32,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui::IntoElement {
    let accent = if selected {
        rgba(RED << 8 | 0xff)
    } else {
        rgba(0xffffff12)
    };
    let mut cover = div()
        .h(px(cover_height))
        .w_full()
        .flex()
        .items_end()
        .p_3()
        .rounded_t_lg()
        .bg(rgba(0x28282fff));
    if let Some(banner) = game.banner.as_ref().filter(|path| path.is_file()) {
        cover = cover.child(
            img(banner.clone())
                .size_full()
                .object_fit(ObjectFit::Contain),
        );
    } else {
        let initials = game
            .name
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .take(2)
            .collect::<String>();
        cover = cover.child(
            div()
                .text_size(px(32.))
                .text_color(rgba(0xffffff60))
                .child(initials),
        );
    }
    div()
        .id(game.id.clone())
        .w(px(width))
        .h(px(cover_height + 76.))
        .flex_none()
        .rounded_lg()
        .overflow_hidden()
        .border_1()
        .border_color(accent)
        .bg(rgb(PANEL_LIGHT))
        .cursor(gpui::CursorStyle::PointingHand)
        .hover(|this| this.bg(rgba(0x2d2d35ff)))
        .on_click(on_click)
        .child(cover)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .child(div().truncate().child(game.name.clone()))
                .child(
                    div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                        game.proton_name(&crate::model::LauncherConfig::default())
                            .to_owned(),
                    ),
                ),
        )
}

fn format_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

fn detail_row(label: &str, value: impl Into<String>) -> impl gpui::IntoElement {
    div()
        .flex()
        .justify_between()
        .gap_3()
        .text_size(px(12.))
        .child(div().text_color(rgb(MUTED)).child(label.to_owned()))
        .child(div().truncate().child(value.into()))
}

fn setting_row(label: &str, value: String) -> impl gpui::IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(rgba(0xffffff08))
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(label.to_owned()),
        )
        .child(div().child(value))
}

fn toggle_row(
    label: &str,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui::IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .p_3()
        .rounded_md()
        .bg(rgba(0xffffff08))
        .child(label.to_owned())
        .child(action_button(
            if enabled { "On" } else { "Off" },
            enabled,
            on_click,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responsive_layout_scales_columns_with_window_width() {
        let narrow = responsive_grid_layout(640.);
        let medium = responsive_grid_layout(1_100.);
        let wide = responsive_grid_layout(1_800.);

        assert_eq!(narrow.columns, 1);
        assert_eq!(medium.columns, 3);
        assert_eq!(wide.columns, 4);
        assert!(narrow.card_width > 0.);
        assert!(medium.card_width > 0.);
        assert!(wide.card_width > 0.);
    }

    #[test]
    fn responsive_layout_always_keeps_detail_panel_inside_window() {
        for width in [320., 480., 640., 900., 1_200., 2_000.] {
            let layout = responsive_grid_layout(width);
            assert!(layout.detail_width + layout.card_width + 40. <= width + 1.);
        }
    }
}
