use crate::integrations;
use crate::model::{Game, Preferences};
use crate::process_monitor::{ProcessMonitor, ProcessSnapshot};
use crate::storage::{unix_time, Library};
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use sysinfo::{ProcessesToUpdate, System};

struct RunningGame {
    child: Option<Child>,
    monitor: ProcessMonitor,
    launched: Instant,
    last_tick: Instant,
    last_active: Option<Instant>,
    was_active: bool,
    active_elapsed: Duration,
    accounted_seconds: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Library,
    Integrations,
    Statistics,
    Settings,
    Editor,
}

pub struct GameConsoleApp {
    library: Library,
    data_dir: PathBuf,
    games: Vec<Game>,
    preferences: Preferences,
    screen: Screen,
    editor_return_screen: Screen,
    selected_id: Option<i64>,
    editor: Game,
    editor_original_title: String,
    editor_original_artwork: String,
    confirm_delete: bool,
    scan_receiver: Option<Receiver<Result<integrations::ScanReport, String>>>,
    running: HashMap<i64, RunningGame>,
    process_system: System,
    artwork_textures: HashMap<String, egui::TextureHandle>,
    artwork_errors: std::collections::HashSet<String>,
    logo: egui::TextureHandle,
    message: Option<String>,
}

impl GameConsoleApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let data_dir = dirs::data_local_dir()
            .expect("could not locate the platform's local application data directory")
            .join("GameConsole");
        let library = Library::open(&data_dir.join("library.sqlite3"))
            .expect("could not open GameConsole's local library database");
        let preferences = library
            .preference()
            .expect("could not read GameConsole preferences");
        set_theme(&cc.egui_ctx, preferences.dark_theme);
        let logo_pixels = crate::logo::pixels();
        let logo = cc.egui_ctx.load_texture(
            "gameconsole-logo",
            egui::ColorImage::from_rgba_unmultiplied([128, 128], &logo_pixels),
            egui::TextureOptions::LINEAR,
        );
        let games = library.games().expect("could not read the game library");
        Self {
            library,
            data_dir,
            games,
            preferences,
            screen: Screen::Library,
            editor_return_screen: Screen::Library,
            selected_id: None,
            editor: Game::default(),
            editor_original_title: String::new(),
            editor_original_artwork: String::new(),
            confirm_delete: false,
            scan_receiver: None,
            running: HashMap::new(),
            process_system: System::new_all(),
            artwork_textures: HashMap::new(),
            artwork_errors: std::collections::HashSet::new(),
            logo,
            message: None,
        }
    }

    fn refresh_games(&mut self) {
        match self.library.games() {
            Ok(games) => {
                if self
                    .selected_id
                    .is_some_and(|id| !games.iter().any(|game| game.id == id))
                {
                    self.selected_id = None;
                }
                self.games = games;
            }
            Err(error) => self.message = Some(format!("Could not refresh library: {error}")),
        }
    }

    fn start_scan(&mut self) {
        if self.scan_receiver.is_some() {
            return;
        }
        let root = if self.preferences.scan_root.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.preferences.scan_root.trim()))
        };
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = if let Some(path) = root.as_deref() {
                if !path.is_dir() {
                    Err(format!("scan folder does not exist: {}", path.display()))
                } else {
                    Ok(integrations::discover(Some(path)))
                }
            } else {
                Ok(integrations::discover(None))
            };
            let _ = sender.send(result);
        });
        self.scan_receiver = Some(receiver);
    }

    fn poll_scan(&mut self) {
        let Some(receiver) = self.scan_receiver.as_ref() else {
            return;
        };
        match receiver.try_recv() {
            Ok(Ok(report)) => {
                self.scan_receiver = None;
                let discovered = report.games.len();
                let mut import_errors = Vec::new();
                for discovered_game in report.games {
                    let mut game = Game::from(discovered_game);
                    if let Err(error) = self.library.save_discovered_game(&mut game) {
                        import_errors.push(format!("{}: {error}", game.title));
                    }
                }
                self.refresh_games();
                let mut messages = report.warnings;
                if !import_errors.is_empty() {
                    messages.push(format!("{} games could not be saved", import_errors.len()));
                }
                self.message = Some(format!(
                    "Scan complete: {} discovered; {} in library.{}",
                    discovered,
                    self.games.len(),
                    if messages.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", messages.join(" "))
                    }
                ));
            }
            Ok(Err(error)) => {
                self.scan_receiver = None;
                self.message = Some(format!("Scan failed: {error}"));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.scan_receiver = None;
                self.message = Some("Scan stopped unexpectedly.".into());
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn record_elapsed_playtime(&mut self) {
        let processes = self.current_processes();
        let mut completed = Vec::new();
        for (id, session) in &mut self.running {
            let root_alive = if let Some(child) = session.child.as_mut() {
                match child.try_wait() {
                    Ok(None) => true,
                    Ok(Some(_)) => {
                        session.child = None;
                        false
                    }
                    Err(error) => {
                        self.message = Some(format!("Could not check running game: {error}"));
                        session.child = None;
                        false
                    }
                }
            } else {
                false
            };
            let now = Instant::now();
            let active = session.monitor.refresh(&processes, root_alive);
            if active || session.was_active {
                session.active_elapsed += now.duration_since(session.last_tick);
            }
            session.last_tick = now;
            session.was_active = active;
            if active {
                session.last_active = Some(now);
            }

            let elapsed = session.active_elapsed.as_secs() as i64;
            let newly_elapsed = elapsed - session.accounted_seconds;
            if newly_elapsed >= 30 {
                match self.library.record_launch(*id, newly_elapsed) {
                    Ok(()) => session.accounted_seconds = elapsed,
                    Err(error) => {
                        self.message = Some(format!("Could not update playtime: {error}"));
                    }
                }
            }
            let no_longer_running = session.last_active.is_some_and(|last_active| {
                now.duration_since(last_active) > Duration::from_secs(3)
            }) || (session.last_active.is_none()
                && now.duration_since(session.launched) > Duration::from_secs(300));
            if no_longer_running {
                completed.push(*id);
            }
        }
        for id in completed {
            if let Some(session) = self.running.remove(&id) {
                let elapsed = session.active_elapsed.as_secs() as i64;
                let remaining = elapsed - session.accounted_seconds;
                if remaining > 0 {
                    if let Err(error) = self.library.record_launch(id, remaining) {
                        self.message = Some(format!("Could not save final playtime: {error}"));
                    }
                }
            }
            self.refresh_games();
        }
    }

    fn current_processes(&mut self) -> Vec<ProcessSnapshot> {
        self.process_system
            .refresh_processes(ProcessesToUpdate::All, true);
        self.process_system
            .processes()
            .iter()
            .map(|(pid, process)| ProcessSnapshot {
                pid: pid.as_u32(),
                parent_pid: process.parent().map(|parent| parent.as_u32()),
                started_at: process.start_time(),
                executable: process.exe().map(Path::to_path_buf),
            })
            .collect()
    }

    fn open_editor(&mut self, game: Option<&Game>) {
        self.editor = game.cloned().unwrap_or_else(|| Game {
            source: "Manual".into(),
            ..Game::default()
        });
        self.editor_original_title = self.editor.title.clone();
        self.editor_original_artwork = self.editor.artwork.clone();
        self.editor_return_screen = self.screen;
        self.screen = Screen::Editor;
    }

    fn save_editor(&mut self) {
        if self.editor.title.trim().is_empty() {
            self.message = Some("A game title is required.".into());
            return;
        }
        if self.editor.source_id.is_empty() {
            self.editor.title_override = false;
            self.editor.artwork_override = false;
        } else {
            self.editor.title_override |= self.editor.title != self.editor_original_title;
            self.editor.artwork_override |= self.editor.artwork != self.editor_original_artwork;
        }
        if let Err(error) = self.library.save_game(&mut self.editor) {
            self.message = Some(format!("Could not save game: {error}"));
            return;
        }
        self.selected_id = Some(self.editor.id);
        self.screen = self.editor_return_screen;
        self.refresh_games();
    }

    fn delete_selected(&mut self) {
        let Some(id) = self.selected_id else {
            return;
        };
        if let Err(error) = self.library.delete_game(id) {
            self.message = Some(format!("Could not remove game: {error}"));
        } else {
            self.selected_id = None;
            self.confirm_delete = false;
            self.refresh_games();
        }
    }

    fn launch_selected(&mut self, id: i64) {
        if self.running.contains_key(&id) {
            self.message = Some("This game is already being tracked.".into());
            return;
        }
        let Some(game) = self.games.iter().find(|game| game.id == id).cloned() else {
            return;
        };
        match launch_game(&game) {
            Ok(child) => {
                let steam_uri = game.executable.starts_with("steam://run/");
                let root_pid = (!steam_uri).then(|| child.id());
                let tracked_child = if steam_uri { None } else { Some(child) };
                let install_dir = Path::new(&game.install_dir)
                    .is_dir()
                    .then(|| PathBuf::from(&game.install_dir));
                let mut monitor = ProcessMonitor::new(root_pid, install_dir);
                let processes = self.current_processes();
                let now = Instant::now();
                let active = monitor.refresh(&processes, root_pid.is_some());
                if let Err(error) = self.library.record_launch(id, 0) {
                    self.message = Some(format!(
                        "Launched {}, but could not update last played: {error}",
                        game.title
                    ));
                } else if steam_uri {
                    self.message = Some(format!(
                        "Steam started {}. Playtime follows its running game process.",
                        game.title
                    ));
                } else {
                    self.message = Some(format!("Launched {}.", game.title));
                }
                self.running.insert(
                    id,
                    RunningGame {
                        child: tracked_child,
                        monitor,
                        launched: now,
                        last_tick: now,
                        last_active: active.then_some(now),
                        was_active: active,
                        active_elapsed: Duration::ZERO,
                        accounted_seconds: 0,
                    },
                );
                self.refresh_games();
            }
            Err(error) => self.message = Some(format!("Could not launch {}: {error}", game.title)),
        }
    }

    fn persist_preferences(&mut self) {
        if let Err(error) = self.library.save_preference(&self.preferences) {
            self.message = Some(format!("Could not save preferences: {error}"));
        }
    }

    fn visible_games(&self) -> Vec<Game> {
        let query = self.preferences.search.trim().to_lowercase();
        let mut games: Vec<Game> = self
            .games
            .iter()
            .filter(|game| {
                query.is_empty()
                    || game.title.to_lowercase().contains(&query)
                    || game.source.to_lowercase().contains(&query)
            })
            .filter(|game| {
                self.preferences.source_filter.is_empty()
                    || game.source == self.preferences.source_filter
            })
            .cloned()
            .collect();
        match self.preferences.sort.as_str() {
            "Recently played" => games.sort_by_key(|game| std::cmp::Reverse(game.last_played)),
            "Most played" => games.sort_by_key(|game| std::cmp::Reverse(game.playtime_seconds)),
            _ => games.sort_by_key(|game| game.title.to_lowercase()),
        }
        games
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("app_navigation")
            .resizable(false)
            .exact_width(218.0)
            .show(ctx, |ui| {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(42.0, 42.0)));
                    ui.vertical(|ui| {
                        ui.heading("GameConsole");
                        ui.small(format!("v{}", env!("CARGO_PKG_VERSION")));
                    });
                });
                ui.add_space(22.0);
                if ui
                    .add_sized([186.0, 38.0], egui::Button::new("＋  Add a game"))
                    .clicked()
                {
                    self.open_editor(None);
                }
                ui.add_space(18.0);
                nav_button(ui, &mut self.screen, Screen::Library, "▦", "Library");
                nav_button(
                    ui,
                    &mut self.screen,
                    Screen::Integrations,
                    "⤓",
                    "Integrations",
                );
                nav_button(ui, &mut self.screen, Screen::Statistics, "▥", "Statistics");
                nav_button(ui, &mut self.screen, Screen::Settings, "⚙", "Settings");

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.separator();
                    ui.label(format!("{} games in your library", self.games.len()));
                    ui.small("Local library · stored on this device");
                    if !self.running.is_empty() {
                        ui.add_space(8.0);
                        ui.label(format!("{} games running", self.running.len()));
                    }
                });
            });
    }

    fn render_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("app_header").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.heading(match self.screen {
                        Screen::Library => "Your library",
                        Screen::Integrations => "Game sources",
                        Screen::Statistics => "Your play history",
                        Screen::Settings => "Settings",
                        Screen::Editor => {
                            if self.editor.id == 0 {
                                "Add game"
                            } else {
                                "Edit game"
                            }
                        }
                    });
                    ui.small(match self.screen {
                        Screen::Library => "Find your next game",
                        Screen::Integrations => "Import installed games from local manifests",
                        Screen::Statistics => "A local overview of your collection",
                        Screen::Settings => "Preferences and library storage",
                        Screen::Editor => "Correct the title, cover, and launch details",
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.screen == Screen::Library {
                        ui.add_sized(
                            [230.0, 30.0],
                            egui::TextEdit::singleline(&mut self.preferences.search)
                                .hint_text("Search your games"),
                        );
                    }
                    if self.screen == Screen::Integrations
                        && ui.button("Scan all sources").clicked()
                    {
                        self.start_scan();
                    }
                    if self.scan_receiver.is_some() {
                        ui.spinner();
                    }
                });
            });
        });
    }

    fn render_library(&mut self, ctx: &egui::Context) {
        if self.selected_id.is_some() {
            self.render_details_panel(ctx);
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(message) = self.message.take() {
                ui.horizontal(|ui| {
                    ui.label(message);
                    if ui.small_button("Dismiss").clicked() {
                        self.message = None;
                    }
                });
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                ui.label("Source");
                egui::ComboBox::from_id_salt("library_source_filter")
                    .selected_text(if self.preferences.source_filter.is_empty() {
                        "All games"
                    } else {
                        &self.preferences.source_filter
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.preferences.source_filter,
                            String::new(),
                            "All games",
                        );
                        let sources = self
                            .games
                            .iter()
                            .map(|game| game.source.as_str())
                            .collect::<std::collections::BTreeSet<_>>();
                        for source in sources {
                            ui.selectable_value(
                                &mut self.preferences.source_filter,
                                source.to_owned(),
                                source,
                            );
                        }
                    });
                ui.label("Sort");
                egui::ComboBox::from_id_salt("library_sort")
                    .selected_text(&self.preferences.sort)
                    .show_ui(ui, |ui| {
                        for sort in ["Title", "Recently played", "Most played"] {
                            ui.selectable_value(&mut self.preferences.sort, sort.to_owned(), sort);
                        }
                    });
                ui.separator();
                ui.selectable_value(&mut self.preferences.grid, true, "Grid");
                ui.selectable_value(&mut self.preferences.grid, false, "List");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("{} games", self.games.len()));
                });
            });
            ui.add_space(10.0);
            let visible = self.visible_games();
            if visible.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(90.0);
                    ui.heading(if self.games.is_empty() {
                        "Your library is ready"
                    } else {
                        "No games match this search"
                    });
                    ui.label(if self.games.is_empty() {
                        "Add a game or scan your installed libraries to get started."
                    } else {
                        "Try another search or source filter."
                    });
                    if self.games.is_empty() {
                        ui.add_space(12.0);
                        if ui.button("Scan installed games").clicked() {
                            self.start_scan();
                        }
                    }
                });
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.preferences.grid {
                    let columns = ((ui.available_width() / 220.0).floor() as usize).max(1);
                    egui::Grid::new("game_grid")
                        .num_columns(columns)
                        .spacing([14.0, 14.0])
                        .show(ui, |ui| {
                            for (index, game) in visible.iter().enumerate() {
                                game_card(
                                    ui,
                                    game,
                                    &mut self.selected_id,
                                    &self.running,
                                    &mut self.artwork_textures,
                                    &mut self.artwork_errors,
                                    &mut self.message,
                                );
                                if (index + 1) % columns == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                } else {
                    for game in &visible {
                        game_row(ui, game, &mut self.selected_id, &self.running);
                    }
                }
            });
        });
    }

    fn render_details_panel(&mut self, ctx: &egui::Context) {
        let Some(id) = self.selected_id else {
            return;
        };
        let Some(game) = self.games.iter().find(|game| game.id == id).cloned() else {
            return;
        };
        egui::SidePanel::right("game_details")
            .resizable(true)
            .default_width(290.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Game details");
                    if ui.small_button("×").clicked() {
                        self.selected_id = None;
                    }
                });
                ui.separator();
                if !game.artwork.trim().is_empty()
                    && !self.artwork_textures.contains_key(&game.artwork)
                    && !self.artwork_errors.contains(&game.artwork)
                {
                    match load_artwork(ui.ctx(), &game.artwork) {
                        Ok(texture) => {
                            self.artwork_textures.insert(game.artwork.clone(), texture);
                        }
                        Err(error) => {
                            self.artwork_errors.insert(game.artwork.clone());
                            self.message = Some(format!("Could not load cover: {error}"));
                        }
                    }
                }
                if let Some(cover) = self.artwork_textures.get(&game.artwork) {
                    ui.add(
                        egui::Image::new(cover)
                            .fit_to_exact_size(egui::vec2(ui.available_width(), 220.0)),
                    );
                } else {
                    ui.add_space(10.0);
                    ui.label("No local cover art");
                }
                ui.add_space(12.0);
                ui.heading(&game.title);
                ui.label(format!(
                    "{} · {}",
                    game.source,
                    format_playtime(game.playtime_seconds)
                ));
                if game.title_override || game.artwork_override {
                    ui.small("Custom title or cover protected from rescans");
                }
                if let Some(last_played) = game.last_played {
                    ui.label(format!("Last played {}", format_timestamp(last_played)));
                } else {
                    ui.label("Not played yet");
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if self.running.contains_key(&id) {
                        ui.label("● Playing");
                    } else if ui.button("▶  Play").clicked() {
                        self.launch_selected(id);
                    }
                    if ui.button("Edit").clicked() {
                        self.open_editor(Some(&game));
                    }
                    if ui.button("Remove").clicked() {
                        self.confirm_delete = true;
                    }
                });
                ui.separator();
                egui::Grid::new("game_metadata")
                    .num_columns(1)
                    .spacing([4.0, 7.0])
                    .show(ui, |ui| {
                        ui.weak("Installed at");
                        ui.label(if game.install_dir.is_empty() {
                            "Not set"
                        } else {
                            &game.install_dir
                        });
                        ui.end_row();
                        ui.weak("Launch target");
                        ui.label(if game.executable.is_empty() {
                            "Not set"
                        } else {
                            &game.executable
                        });
                        ui.end_row();
                        ui.weak("Launch arguments");
                        ui.label(if game.launch_args.is_empty() {
                            "None"
                        } else {
                            &game.launch_args
                        });
                    });
            });
    }

    fn render_integrations(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label("GameConsole reads local install metadata only. It never signs in or changes your stores.");
            ui.add_space(16.0);
            let sources = [
                ("Steam", "Steam library folders and installed app manifests"),
                ("Epic Games", "Epic Launcher / Legendary installation manifests"),
                ("GOG", "GOG Galaxy product records and Heroic GOG metadata"),
                ("Heroic", "Heroic local cache and Legendary configuration"),
                ("Lutris", "Local Lutris game YAML files"),
            ];
            egui::Grid::new("integration_cards")
                .num_columns(2)
                .spacing([14.0, 14.0])
                .show(ui, |ui| {
                    for (index, (name, description)) in sources.iter().enumerate() {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_min_width(250.0);
                            ui.heading(*name);
                            ui.label(*description);
                            let count = self.games.iter().filter(|game| game.source == *name).count();
                            if count == 0 {
                                ui.weak("No games imported yet");
                            } else {
                                ui.label(format!("{count} games in your library"));
                            }
                            ui.label("Local scan · no account connection");
                        });
                        if index % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
            ui.add_space(16.0);
            if self.scan_receiver.is_some() {
                ui.spinner();
                ui.label("Scanning local manifests…");
            } else if let Some(message) = &self.message {
                ui.label(message);
            }
            ui.add_space(8.0);
            if ui.button("Scan all supported sources").clicked() {
                self.start_scan();
            }
            ui.label("To choose an additional executable folder, configure it in Settings.");
        });
    }

    fn render_statistics(&self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            let total_seconds: i64 = self.games.iter().map(|game| game.playtime_seconds).sum();
            let most_played = self
                .games
                .iter()
                .max_by_key(|game| game.playtime_seconds);
            let recently_played = self
                .games
                .iter()
                .filter(|game| game.last_played.is_some())
                .max_by_key(|game| game.last_played);
            ui.horizontal(|ui| {
                stat_card(ui, "Games", &self.games.len().to_string());
                stat_card(ui, "Recorded playtime", &format_playtime(total_seconds));
                stat_card(ui, "Currently running", &self.running.len().to_string());
            });
            ui.add_space(20.0);
            ui.columns(2, |columns| {
                columns[0].heading("Most played");
                if let Some(game) = most_played.filter(|game| game.playtime_seconds > 0) {
                    columns[0].label(&game.title);
                    columns[0].label(format_playtime(game.playtime_seconds));
                } else {
                    columns[0].weak("Play a game from GameConsole to start tracking.");
                }
                columns[0].add_space(16.0);
                columns[0].heading("Recently played");
                if let Some(game) = recently_played {
                    columns[0].label(&game.title);
                    if let Some(last_played) = game.last_played {
                        columns[0].small(format!("Last played {}", format_timestamp(last_played)));
                    }
                } else {
                    columns[0].weak("No games have been launched yet.");
                }

                columns[1].heading("By source");
                let mut counts = std::collections::BTreeMap::<&str, usize>::new();
                for game in &self.games {
                    *counts.entry(&game.source).or_default() += 1;
                }
                for (source, count) in counts {
                    columns[1].horizontal(|ui| {
                        ui.label(source);
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| ui.strong(count.to_string()),
                        );
                    });
                    columns[1].add(egui::ProgressBar::new(
                        count as f32 / self.games.len().max(1) as f32,
                    ));
                }
            });
            ui.add_space(20.0);
            ui.weak("Playtime is measured from detected game processes launched in this session. External launches and Steam URI games without a detectable install path are not counted.");
        });
    }

    fn render_settings(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.set_max_width(740.0);
            ui.heading("Appearance");
            ui.horizontal(|ui| {
                if ui
                    .selectable_value(&mut self.preferences.dark_theme, true, "Dark")
                    .clicked()
                {
                    set_theme(ctx, true);
                }
                if ui
                    .selectable_value(&mut self.preferences.dark_theme, false, "Light")
                    .clicked()
                {
                    set_theme(ctx, false);
                }
                ui.separator();
                ui.selectable_value(&mut self.preferences.grid, true, "Default: grid");
                ui.selectable_value(&mut self.preferences.grid, false, "Default: list");
            });
            ui.separator();
            ui.heading("Library scanning");
            ui.label("Optional folder scanned up to four levels deep (maximum 5,000 entries).");
            ui.add_sized(
                [ui.available_width(), 32.0],
                egui::TextEdit::singleline(&mut self.preferences.scan_root)
                    .hint_text("C:\\Games or /home/user/Games"),
            );
            if ui.button("Scan installed games").clicked() {
                self.start_scan();
            }
            ui.separator();
            ui.heading("Local data");
            ui.label(format!(
                "Library and settings are stored at {}",
                self.data_dir.display()
            ));
            ui.label("No account sign-in, cloud sync, or background telemetry is used.");
            ui.separator();
            ui.heading("About");
            ui.label(format!("GameConsole v{}", env!("CARGO_PKG_VERSION")));
            ui.label("Community-built native game library");
        });
    }

    fn render_editor(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Name and store metadata can be corrected here; custom titles and covers survive future scans.");
            });
            ui.add_space(12.0);
            ui.columns(2, |columns| {
                columns[0].heading("Game information");
                edit_field(&mut columns[0], "Game title", &mut self.editor.title);
                edit_field(&mut columns[0], "Store / source", &mut self.editor.source);
                edit_field(
                    &mut columns[0],
                    "Executable or launch URI",
                    &mut self.editor.executable,
                );
                edit_field(
                    &mut columns[0],
                    "Launch arguments",
                    &mut self.editor.launch_args,
                );
                edit_field(
                    &mut columns[0],
                    "Install folder",
                    &mut self.editor.install_dir,
                );

                columns[1].heading("Cover art");
                edit_field(
                    &mut columns[1],
                    "Local image path (JPEG, PNG, WebP)",
                    &mut self.editor.artwork,
                );
                columns[1].small("Images are loaded locally; no artwork is downloaded.");
                columns[1].add_space(12.0);
                if !self.editor.artwork.is_empty() {
                    if !self.artwork_textures.contains_key(&self.editor.artwork)
                        && !self.artwork_errors.contains(&self.editor.artwork)
                    {
                        match load_artwork(columns[1].ctx(), &self.editor.artwork) {
                            Ok(texture) => {
                                self.artwork_textures
                                    .insert(self.editor.artwork.clone(), texture);
                            }
                            Err(_) => {
                                self.artwork_errors.insert(self.editor.artwork.clone());
                            }
                        }
                    }
                    if let Some(texture) = self.artwork_textures.get(&self.editor.artwork) {
                        columns[1].add(
                            egui::Image::new(texture)
                                .fit_to_exact_size(egui::vec2(200.0, 260.0)),
                        );
                    } else {
                        columns[1].weak("Cover unavailable — check the image path.");
                    }
                } else {
                    columns[1].weak("Add a local cover image to preview it here.");
                }
                if !self.editor.source_id.is_empty() {
                    columns[1].checkbox(
                        &mut self.editor.title_override,
                        "Keep this title during rescans",
                    );
                    columns[1].checkbox(
                        &mut self.editor.artwork_override,
                        "Keep this cover during rescans",
                    );
                }
            });
            if let Some(message) = &self.message {
                ui.colored_label(egui::Color32::LIGHT_RED, message);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Save changes").clicked() {
                    self.save_editor();
                }
                if ui.button("Cancel").clicked() {
                    self.screen = self.editor_return_screen;
                }
            });
        });
    }

    fn render_delete_confirmation(&mut self, ctx: &egui::Context) {
        if !self.confirm_delete {
            return;
        }
        egui::Window::new("Remove game?")
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("This removes the game entry and its playtime from this library.");
                ui.horizontal(|ui| {
                    if ui.button("Remove").clicked() {
                        self.delete_selected();
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_delete = false;
                    }
                });
            });
    }
}

impl eframe::App for GameConsoleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let previous_preferences = self.preferences.clone();
        self.poll_scan();
        self.record_elapsed_playtime();
        self.render_sidebar(ctx);
        self.render_header(ctx);
        match self.screen {
            Screen::Library => self.render_library(ctx),
            Screen::Integrations => self.render_integrations(ctx),
            Screen::Statistics => self.render_statistics(ctx),
            Screen::Settings => self.render_settings(ctx),
            Screen::Editor => self.render_editor(ctx),
        }
        self.render_delete_confirmation(ctx);
        if self.preferences.search != previous_preferences.search
            || self.preferences.sort != previous_preferences.sort
            || self.preferences.source_filter != previous_preferences.source_filter
            || self.preferences.grid != previous_preferences.grid
            || self.preferences.dark_theme != previous_preferences.dark_theme
            || self.preferences.scan_root != previous_preferences.scan_root
        {
            self.persist_preferences();
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }
}

fn set_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals(if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
}

fn edit_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(label);
    ui.add_sized(
        [ui.available_width(), 30.0],
        egui::TextEdit::singleline(value),
    );
}

fn nav_button(ui: &mut egui::Ui, screen: &mut Screen, target: Screen, icon: &str, label: &str) {
    let response = ui.add_sized(
        [186.0, 36.0],
        egui::Button::new(format!("{icon}   {label}")).selected(*screen == target),
    );
    if response.clicked() {
        *screen = target;
    }
}

fn stat_card(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_width(180.0);
        ui.weak(label);
        ui.heading(value);
    });
}

fn game_card(
    ui: &mut egui::Ui,
    game: &Game,
    selected_id: &mut Option<i64>,
    running: &HashMap<i64, RunningGame>,
    textures: &mut HashMap<String, egui::TextureHandle>,
    artwork_errors: &mut std::collections::HashSet<String>,
    message: &mut Option<String>,
) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_width(200.0);
        ui.horizontal(|ui| {
            ui.weak(&game.source);
            if running.contains_key(&game.id) {
                ui.colored_label(egui::Color32::LIGHT_GREEN, "● Playing");
            }
        });
        let artwork = game.artwork.trim();
        if !artwork.is_empty()
            && !textures.contains_key(artwork)
            && !artwork_errors.contains(artwork)
        {
            match load_artwork(ui.ctx(), artwork) {
                Ok(texture) => {
                    textures.insert(artwork.to_owned(), texture);
                }
                Err(error) => {
                    artwork_errors.insert(artwork.to_owned());
                    *message = Some(format!("Could not load cover for {}: {error}", game.title));
                }
            }
        }
        if let Some(texture) = textures.get(artwork) {
            ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(188.0, 180.0)));
        } else {
            egui::Frame::new()
                .fill(ui.visuals().faint_bg_color)
                .show(ui, |ui| {
                    ui.set_min_size(egui::vec2(188.0, 180.0));
                    ui.centered_and_justified(|ui| {
                        ui.weak("No cover");
                    });
                });
        }
        let response = ui.add_sized(
            [188.0, 46.0],
            egui::Button::new(format!(
                "{}\n{}",
                game.title,
                format_playtime(game.playtime_seconds)
            ))
            .selected(*selected_id == Some(game.id)),
        );
        if response.clicked() {
            *selected_id = Some(game.id);
        }
    });
}

fn load_artwork(ctx: &egui::Context, path: &str) -> Result<egui::TextureHandle, String> {
    let path = Path::new(path);
    let size = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    if size > 20 * 1024 * 1024 {
        return Err("file exceeds the 20 MiB artwork limit".into());
    }
    let mut reader = image::ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|error| error.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let dimensions = [image.width() as usize, image.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(dimensions, image.as_raw());
    Ok(ctx.load_texture(
        path.to_string_lossy(),
        color_image,
        egui::TextureOptions::LINEAR,
    ))
}

fn game_row(
    ui: &mut egui::Ui,
    game: &Game,
    selected_id: &mut Option<i64>,
    running: &HashMap<i64, RunningGame>,
) {
    ui.horizontal(|ui| {
        let response = ui.selectable_label(
            *selected_id == Some(game.id),
            format!(
                "{}  ·  {}  ·  {}",
                game.title,
                game.source,
                format_playtime(game.playtime_seconds)
            ),
        );
        if response.clicked() {
            *selected_id = Some(game.id);
        }
        if running.contains_key(&game.id) {
            ui.colored_label(egui::Color32::LIGHT_GREEN, "● Playing");
        }
    });
}

fn launch_game(game: &Game) -> Result<Child, String> {
    if let Some(app_id) = game.executable.strip_prefix("steam://run/") {
        let uri = format!("steam://run/{app_id}");
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut command = Command::new("explorer.exe");
            command.arg(uri);
            command
        };
        #[cfg(target_os = "linux")]
        let mut command = {
            let mut command = Command::new("xdg-open");
            command.arg(uri);
            command
        };
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = Command::new("open");
            command.arg(uri);
            command
        };
        return command.spawn().map_err(|error| error.to_string());
    }
    let executable = Path::new(&game.executable);
    if !executable.is_file() {
        return Err(format!(
            "executable does not exist: {}",
            executable.display()
        ));
    }
    let working_directory = if game.install_dir.trim().is_empty() {
        executable.parent().unwrap_or_else(|| Path::new("."))
    } else {
        Path::new(&game.install_dir)
    };
    if !working_directory.is_dir() {
        return Err(format!(
            "working directory does not exist: {}",
            working_directory.display()
        ));
    }
    let mut command = Command::new(executable);
    command.current_dir(working_directory);
    for argument in parse_arguments(&game.launch_args)? {
        command.arg(argument);
    }
    command.spawn().map_err(|error| error.to_string())
}

fn parse_arguments(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    for character in input.chars() {
        if escaped {
            current.push(character);
            escaped = false;
        } else if character == '\\' && quote.is_some() {
            escaped = true;
        } else if Some(character) == quote {
            quote = None;
        } else if quote.is_none() && (character == '"' || character == '\'') {
            quote = Some(character);
        } else if quote.is_none() && character.is_whitespace() {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if escaped {
        current.push('\\');
    }
    if quote.is_some() {
        return Err("launch arguments contain an unclosed quote".into());
    }
    if !current.is_empty() {
        args.push(current);
    }
    Ok(args)
}

fn format_playtime(seconds: i64) -> String {
    let hours = seconds.max(0) / 3600;
    let minutes = (seconds.max(0) % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

fn format_timestamp(timestamp: i64) -> String {
    let elapsed = unix_time().saturating_sub(timestamp).max(0);
    if elapsed < 60 {
        "just now".into()
    } else if elapsed < 3600 {
        format!("{}m ago", elapsed / 60)
    } else if elapsed < 86400 {
        format!("{}h ago", elapsed / 3600)
    } else {
        format!("{}d ago", elapsed / 86400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_support_spaces_without_invoking_a_shell() {
        assert_eq!(
            parse_arguments("--profile \"My Save\" 'two words'").unwrap(),
            ["--profile", "My Save", "two words"]
        );
        assert!(parse_arguments("\"unfinished").is_err());
    }

    #[test]
    fn invalid_executable_fails_before_process_creation() {
        let game = Game {
            title: "Missing".into(),
            executable: "path-that-does-not-exist/game.exe".into(),
            ..Game::default()
        };
        assert!(launch_game(&game).is_err());
    }
}
