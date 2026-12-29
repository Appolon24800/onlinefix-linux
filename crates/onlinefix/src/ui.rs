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

const BG: u32 = 0x0d0d10;
const SURFACE: u32 = 0x121216;
const PANEL: u32 = 0x17171c;
const PANEL_LIGHT: u32 = 0x202026;
const TEXT: u32 = 0xf4f3f5;
const MUTED: u32 = 0x98969f;
const RED: u32 = 0xed3b48;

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
        let page = match self.screen {
            Screen::Library => self
                .library(entity.clone(), viewport_width)
                .into_any_element(),
            Screen::Settings => self.settings(entity.clone()).into_any_element(),
            Screen::Logs => self.logs(entity.clone()).into_any_element(),
            Screen::GameSettings => self.game_settings(entity.clone()).into_any_element(),
        };
        let mut shell = div()
            .size_full()
            .flex()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family("Inter");
        if show_sidebar(viewport_width) {
            shell = shell.child(self.sidebar(entity.clone()));
        }
        shell.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.page_header(entity.clone(), viewport_width))
                .child(page)
                .child(
                    div()
                        .h(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px_8()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child(self.status.clone()),
                ),
        )
    }
}

impl LauncherView {
    fn sidebar(&self, entity: Entity<Self>) -> impl gpui::IntoElement {
        let library = entity.clone();
        let logs = entity.clone();
        let settings = entity.clone();
        let scan = entity.clone();
        let folder = entity.clone();
        let prefix = entity.clone();
        let executable = entity.clone();
        let is_library = self.screen == Screen::Library;
        let is_logs = self.screen == Screen::Logs;
        let is_settings = self.screen == Screen::Settings;

        div()
            .w(px(208.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .px_4()
            .py_6()
            .bg(rgb(SURFACE))
            .border_r_1()
            .border_color(rgba(0xffffff0d))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .child(
                        div()
                            .w(px(30.))
                            .h(px(30.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .bg(rgba(RED << 8 | 0xff))
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child("OF"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0()
                            .child(div().text_size(px(14.)).child("OnlineFix"))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .child("Linux"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .mt_10()
                    .child(nav_button("Library", is_library, move |_, _, cx| {
                        library.update(cx, |view, cx| {
                            view.screen = Screen::Library;
                            cx.notify();
                        });
                    }))
                    .child(nav_button("Logs", is_logs, move |_, _, cx| {
                        logs.update(cx, |view, cx| {
                            view.screen = Screen::Logs;
                            cx.notify();
                        });
                    }))
                    .child(nav_button("Settings", is_settings, move |_, _, cx| {
                        settings.update(cx, |view, cx| {
                            view.screen = Screen::Settings;
                            cx.notify();
                        });
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_t_1()
                    .border_color(rgba(0xffffff0d))
                    .pt_4()
                    .child(sidebar_action("Scan folders", move |_, _, cx| {
                        scan.update(cx, |view, cx| view.scan_configured(cx));
                    }))
                    .child(sidebar_action("Add folder", move |_, _, cx| {
                        folder.update(cx, |view, cx| view.choose_folder(cx));
                    }))
                    .child(sidebar_action("Import prefix", move |_, _, cx| {
                        prefix.update(cx, |view, cx| view.choose_prefix_folder(cx));
                    }))
                    .child(sidebar_action("Add executable", move |_, _, cx| {
                        executable.update(cx, |view, cx| view.choose_executable(cx));
                    })),
            )
            .child(
                div()
                    .px_2()
                    .pt_5()
                    .text_size(px(10.))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "{} game{}",
                        self.config.games.len(),
                        if self.config.games.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    )),
            )
    }

    fn page_header(&self, entity: Entity<Self>, viewport_width: f32) -> impl gpui::IntoElement {
        let add_folder = entity.clone();
        let add_executable = entity.clone();
        let title = match self.screen {
            Screen::Library => "Library",
            Screen::Settings => "Settings",
            Screen::Logs => "Logs",
            Screen::GameSettings => "Game settings",
        };
        let compact = viewport_width < 760.;
        let mut header = div()
            .h(px(72.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px(px(if compact { 20. } else { 32. }))
            .border_b_1()
            .border_color(rgba(0xffffff0d));
        header =
            header.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_3()
                    .child(div().text_size(px(21.)).child(title))
                    .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                        match self.screen {
                            Screen::Library => "Your installed games",
                            Screen::Settings => "Launcher defaults",
                            Screen::Logs => "Recent launch output",
                            Screen::GameSettings => "Per-game configuration",
                        },
                    )),
            );
        if self.screen == Screen::Library {
            header = header.child(
                div()
                    .flex()
                    .gap_2()
                    .child(action_button("Add folder", false, move |_, _, cx| {
                        add_folder.update(cx, |view, cx| view.choose_folder(cx));
                    }))
                    .child(action_button("Add game", true, move |_, _, cx| {
                        add_executable.update(cx, |view, cx| view.choose_executable(cx));
                    })),
            );
        }
        header
    }

    fn library(&self, entity: Entity<Self>, viewport_width: f32) -> impl gpui::IntoElement {
        if self.config.games.is_empty() {
            let scan = entity.clone();
            let add = entity.clone();
            return div()
                .flex()
                .flex_1()
                .min_h_0()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_4()
                .px_6()
                .child(
                    div()
                        .w(px(44.))
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .bg(rgba(RED << 8 | 0x24))
                        .text_size(px(15.))
                        .text_color(rgba(0xff8b92ff))
                        .child("+"),
                )
                .child(div().text_size(px(21.)).child("No games yet"))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child("Scan a folder or add an executable to build your library"),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(action_button("Scan folders", true, move |_, _, cx| {
                            scan.update(cx, |view, cx| view.scan_configured(cx));
                        }))
                        .child(action_button("Add executable", false, move |_, _, cx| {
                            add.update(cx, |view, cx| view.choose_executable(cx));
                        })),
                )
                .into_any_element();
        }

        let selected = self.selected().cloned();
        let games = self.config.games.clone();
        let selected_id = self.selected_game.clone();
        let list_entity = entity.clone();
        let row_height = library_row_height(viewport_width);
        let list = uniform_list("library-games", games.len(), move |range, _window, _cx| {
            range
                .map(|index| {
                    let game = &games[index];
                    let id = game.id.clone();
                    let is_selected = selected_id.as_deref() == Some(game.id.as_str());
                    let view = list_entity.clone();
                    game_row(game, is_selected, row_height, move |_, _, cx| {
                        view.update(cx, |view, cx| view.select_game(id.clone(), cx));
                    })
                    .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0();

        let scan = entity.clone();
        let debug = entity.clone();
        let stop = entity.clone();
        let settings = entity.clone();
        let game_id = selected.as_ref().map(|game| game.id.clone());
        let hero = selected.map(|game| {
            let id = game.id.clone();
            let game_name = game.name.clone();
            let executable = game.executable.display().to_string();
            let game_folder = game.root.clone();
            let play = entity.clone();
            let open_folder = entity.clone();
            let open_settings = entity.clone();
            let artwork = game.banner.clone();
            div()
                .h(px(196.))
                .flex_none()
                .flex()
                .overflow_hidden()
                .border_1()
                .border_color(rgba(0xffffff12))
                .bg(rgb(PANEL))
                .child(game_artwork(artwork, 300., 196.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .flex_1()
                        .min_w_0()
                        .p_6()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(div().text_size(px(25.)).truncate().child(game_name.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(MUTED))
                                        .truncate()
                                        .child(executable),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(action_button("Play", true, move |_, _, cx| {
                                    play.update(cx, |view, cx| {
                                        view.selected_game = Some(id.clone());
                                        view.run_selected(false, cx);
                                    });
                                }))
                                .child(action_button("Game settings", false, move |_, _, cx| {
                                    open_settings.update(cx, |view, cx| {
                                        view.screen = Screen::GameSettings;
                                        cx.notify();
                                    });
                                }))
                                .child(action_button("Open folder", false, move |_, _, cx| {
                                    open_folder.update(cx, |_, cx| {
                                        cx.open_url(&format!("file://{}", game_folder.display()));
                                    });
                                })),
                        ),
                )
        });

        let mut body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_5()
            .px_8()
            .py_6();
        if let Some(hero) = hero {
            body = body.child(hero);
        }
        body = body
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("All games"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(action_button("Scan", false, move |_, _, cx| {
                                scan.update(cx, |view, cx| view.scan_configured(cx));
                            }))
                            .child(action_button("Debug launch", false, move |_, _, cx| {
                                debug.update(cx, |view, cx| view.run_selected(true, cx));
                            }))
                            .child(action_button("Stop", false, move |_, _, cx| {
                                stop.update(cx, |view, cx| view.stop_selected(cx));
                            }))
                            .child({
                                let settings = settings;
                                action_button("Game settings", false, move |_, _, cx| {
                                    if game_id.is_some() {
                                        settings.update(cx, |view, cx| {
                                            view.screen = Screen::GameSettings;
                                            cx.notify();
                                        });
                                    }
                                })
                            }),
                    ),
            )
            .child(list);
        body.into_any_element()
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
        let cover = entity.clone();
        let remove = entity.clone();
        let desktop_shortcut = entity.clone();
        let menu_shortcut = entity.clone();
        let game_folder = game.root.clone();
        let prefix_path = game.prefix(&self.config.launcher);
        let env = if game.environment.is_empty() {
            "None".to_owned()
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
            .gap_5()
            .px_8()
            .py_6()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(action_button("Back", false, move |_, _, cx| {
                        back.update(cx, |view, cx| {
                            view.screen = Screen::Library;
                            cx.notify();
                        });
                    }))
                    .child(div().text_size(px(24.)).child(game.name.clone())),
            )
            .child(
                settings_section("Launch")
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
                    )),
            )
            .child(
                settings_section("Overrides")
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
                    )),
            )
            .child(
                settings_section("Folders and utilities")
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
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
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .pt_3()
                            .child(action_button("Fetch cover", false, move |_, _, cx| {
                                cover.update(cx, |view, cx| view.fetch_cover(cx));
                            }))
                            .child(action_button("Desktop shortcut", false, move |_, _, cx| {
                                desktop_shortcut.update(cx, |view, cx| {
                                    view.add_shortcut(false);
                                    cx.notify();
                                });
                            }))
                            .child(action_button(
                                "App menu shortcut",
                                false,
                                move |_, _, cx| {
                                    menu_shortcut.update(cx, |view, cx| {
                                        view.add_shortcut(true);
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(action_button(
                                "Remove from library",
                                false,
                                move |_, _, cx| {
                                    remove.update(cx, |view, cx| view.remove_selected(cx));
                                },
                            )),
                    ),
            )
            .into_any_element()
    }

    fn settings(&self, entity: Entity<Self>) -> impl gpui::IntoElement {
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
            .gap_5()
            .px_8()
            .py_6()
            .overflow_hidden()
            .child(
                settings_section("Proton")
                    .child(setting_row(
                        "Default Proton",
                        self.config.launcher.default_proton.clone(),
                    ))
                    .child(
                        div().flex().flex_wrap().gap_2().children(
                            runner::installed_protons(&self.config.launcher.protons_path)
                                .into_iter()
                                .map(|proton| {
                                    let selected = proton == self.config.launcher.default_proton;
                                    let view = entity.clone();
                                    let name = proton.clone();
                                    action_button(proton, selected, move |_, _, cx| {
                                        view.update(cx, |view, cx| {
                                            view.set_default_proton(name.clone(), cx)
                                        });
                                    })
                                }),
                        ),
                    )
                    .child(setting_row(
                        "Proton directory",
                        self.config.launcher.protons_path.display().to_string(),
                    ))
                    .child(action_button("Install latest GE-Proton", false, {
                        let proton = entity.clone();
                        move |_, _, cx| proton.update(cx, |view, cx| view.install_latest_proton(cx))
                    })),
            )
            .child(
                settings_section("Launch defaults")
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
                        move |_, _, cx| steam.update(cx, |view, cx| view.toggle_steam_request(cx)),
                    ))
                    .child(toggle_row(
                        "Use WineD3D by default",
                        self.config.launcher.use_wined3d,
                        move |_, _, cx| wined3d.update(cx, |view, cx| view.toggle_wined3d(cx)),
                    )),
            )
            .into_any_element()
    }

    fn logs(&self, _entity: Entity<Self>) -> impl gpui::IntoElement {
        let directory = crate::logging::log_directory(&self.storage.config_path);
        let mut body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_4()
            .px_8()
            .py_6()
            .overflow_hidden()
            .child(
                div()
                    .text_size(px(12.))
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
            if paths.is_empty() {
                body = body.child(
                    div()
                        .py_8()
                        .text_size(px(13.))
                        .text_color(rgb(MUTED))
                        .child("No launch logs yet"),
                );
            }
            for path in paths.into_iter().take(30) {
                body = body.child(
                    div()
                        .py_3()
                        .border_b_1()
                        .border_color(rgba(0xffffff0d))
                        .child(
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or_default()
                                .to_owned(),
                        ),
                );
            }
        }
        body
    }
}

fn steam_is_running() -> bool {
    std::process::Command::new("pidof")
        .arg("steam")
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn show_sidebar(viewport_width: f32) -> bool {
    viewport_width >= 760.
}

fn library_row_height(viewport_width: f32) -> f32 {
    if viewport_width < 1_000. { 78. } else { 84. }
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
        .border_1()
        .border_color(if accent {
            rgba(RED << 8 | 0xff)
        } else {
            rgba(0xffffff18)
        })
        .bg(if accent {
            rgba(RED << 8 | 0xff)
        } else {
            rgba(0xffffff08)
        })
        .text_color(rgb(TEXT))
        .text_size(px(12.))
        .hover(|this| {
            this.bg(if accent {
                rgba(0xf35560ff)
            } else {
                rgba(0xffffff14)
            })
        })
        .on_click(on_click)
        .child(label)
}

fn nav_button(
    label: &'static str,
    selected: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui::IntoElement {
    div()
        .id(SharedString::from(format!("nav-{label}")))
        .w_full()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_md()
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(if selected {
            rgba(RED << 8 | 0x1f)
        } else {
            rgba(0)
        })
        .text_color(if selected { rgb(TEXT) } else { rgb(MUTED) })
        .hover(|this| this.bg(rgba(0xffffff0c)))
        .on_click(on_click)
        .child(div().w(px(4.)).h(px(4.)).rounded_full().bg(if selected {
            rgba(RED << 8 | 0xff)
        } else {
            rgba(0xffffff35)
        }))
        .child(label)
}

fn sidebar_action(
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui::IntoElement {
    div()
        .id(SharedString::from(format!("sidebar-{label}")))
        .w_full()
        .px_2()
        .py_2()
        .rounded_md()
        .cursor(gpui::CursorStyle::PointingHand)
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .hover(|this| this.text_color(rgb(TEXT)).bg(rgba(0xffffff08)))
        .on_click(on_click)
        .child(label)
}

fn game_row(
    game: &Game,
    selected: bool,
    height: f32,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui::IntoElement {
    let mut row = div()
        .id(game.id.clone())
        .w_full()
        .h(px(height))
        .flex()
        .items_center()
        .gap_4()
        .px_2()
        .border_b_1()
        .border_color(rgba(0xffffff0d))
        .cursor(gpui::CursorStyle::PointingHand)
        .bg(if selected {
            rgba(RED << 8 | 0x12)
        } else {
            rgba(0)
        })
        .hover(|this| this.bg(rgba(0xffffff08)))
        .on_click(on_click);
    row = row.child(game_artwork(game.banner.clone(), 112., height - 18.));
    row.child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(div().truncate().child(game.name.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(
                        game.proton_name(&crate::model::LauncherConfig::default())
                            .to_owned(),
                    )
                    .child(div().w(px(3.)).h(px(3.)).rounded_full().bg(rgb(MUTED)))
                    .child(format!("{} launches", game.launch_count)),
            ),
    )
    .child(
        div()
            .px_3()
            .text_size(px(12.))
            .text_color(if selected { rgb(RED) } else { rgb(MUTED) })
            .child("Open"),
    )
}

fn game_artwork(path: Option<PathBuf>, width: f32, height: f32) -> impl gpui::IntoElement {
    let mut artwork = div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .bg(rgb(PANEL_LIGHT));
    if let Some(path) = path.filter(|path| path.is_file()) {
        artwork = artwork.child(img(path).size_full().object_fit(ObjectFit::Cover));
    } else {
        artwork = artwork.child(
            div()
                .text_size(px(22.))
                .text_color(rgba(0xffffff50))
                .child("OF"),
        );
    }
    artwork
}

fn settings_section(title: &'static str) -> gpui::Div {
    div().flex().flex_col().gap_0().child(
        div()
            .pb_2()
            .text_size(px(12.))
            .text_color(rgb(RED))
            .child(title),
    )
}

fn setting_row(label: &str, value: String) -> impl gpui::IntoElement {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap_6()
        .py_3()
        .border_b_1()
        .border_color(rgba(0xffffff0d))
        .child(
            div()
                .w(px(180.))
                .flex_none()
                .text_color(rgb(MUTED))
                .child(label.to_owned()),
        )
        .child(div().flex_1().min_w_0().text_color(rgb(TEXT)).child(value))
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
        .gap_6()
        .py_3()
        .border_b_1()
        .border_color(rgba(0xffffff0d))
        .child(div().text_color(rgb(MUTED)).child(label.to_owned()))
        .child(action_button(
            if enabled { "On" } else { "Off" },
            enabled,
            on_click,
        ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn compact_windows_drop_the_sidebar() {
        assert!(!super::show_sidebar(759.));
        assert!(super::show_sidebar(760.));
    }

    #[test]
    fn library_rows_get_more_breathing_room_on_wide_windows() {
        assert_eq!(super::library_row_height(900.), 78.);
        assert_eq!(super::library_row_height(1_000.), 84.);
    }
}
