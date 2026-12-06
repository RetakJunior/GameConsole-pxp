use crate::integrations;
use crate::model::{Game, Preferences};
use crate::storage::{unix_time, Library};
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

struct RunningGame {
    child: Child,
    started: Instant,
    accounted_seconds: i64,
}

pub struct GameConsoleApp {
    library: Library,
    games: Vec<Game>,
    preferences: Preferences,
    selected_id: Option<i64>,
    editor: Game,
    editor_open: bool,
    confirm_delete: bool,
    scan_receiver: Option<Receiver<Result<integrations::ScanReport, String>>>,
    running: HashMap<i64, RunningGame>,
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
            games,
            preferences,
            selected_id: None,
            editor: Game::default(),
            editor_open: false,
            confirm_delete: false,
            scan_receiver: None,
            running: HashMap::new(),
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
                    if let Err(error) = self.library.save_game(&mut game) {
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
        let mut completed = Vec::new();
        for (id, session) in &mut self.running {
            let elapsed = session.started.elapsed().as_secs() as i64;
            let newly_elapsed = elapsed - session.accounted_seconds;
            if newly_elapsed >= 30 {
                match self.library.record_launch(*id, newly_elapsed) {
                    Ok(()) => session.accounted_seconds = elapsed,
                    Err(error) => {
                        self.message = Some(format!("Could not update playtime: {error}"));
                    }
                }
            }
            match session.child.try_wait() {
                Ok(Some(_)) => completed.push(*id),
                Ok(None) => {}
                Err(error) => {
                    self.message = Some(format!("Could not check running game: {error}"));
                    completed.push(*id);
                }
            }
        }
        for id in completed {
            if let Some(session) = self.running.remove(&id) {
                let elapsed = session.started.elapsed().as_secs() as i64;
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

    fn open_editor(&mut self, game: Option<&Game>) {
        self.editor = game.cloned().unwrap_or_else(|| Game {
            source: "Manual".into(),
            ..Game::default()
        });
        self.editor_open = true;
    }

    fn save_editor(&mut self) {
        if self.editor.title.trim().is_empty() {
            self.message = Some("A game title is required.".into());
            return;
        }
        if let Err(error) = self.library.save_game(&mut self.editor) {
            self.message = Some(format!("Could not save game: {error}"));
            return;
        }
        self.selected_id = Some(self.editor.id);
        self.editor_open = false;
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
        let Some(game) = self.games.iter().find(|game| game.id == id) else {
            return;
        };
        match launch_game(game) {
            Ok(child) => {
                if game.executable.starts_with("steam://run/") {
                    if let Err(error) = self.library.record_launch(id, 0) {
                        self.message = Some(format!(
                            "Launched {}, but could not save last played: {error}",
                            game.title
                        ));
                    } else {
                        self.message = Some(format!(
                            "Launched {}. Playtime for Steam URI launches is not tracked.",
                            game.title
                        ));
                    }
                    drop(child);
                    self.refresh_games();
                } else {
                    self.running.insert(
                        id,
                        RunningGame {
                            child,
                            started: Instant::now(),
                            accounted_seconds: 0,
                        },
                    );
                    self.message = Some(format!("Launched {}.", game.title));
                }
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
        egui::SidePanel::left("library_sidebar")
            .resizable(true)
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.heading("Your library");
                ui.add_space(8.0);
                ui.label("Search");
                ui.text_edit_singleline(&mut self.preferences.search);
                ui.add_space(8.0);
                ui.label("Sort by");
                egui::ComboBox::from_id_salt("sort_games")
                    .selected_text(&self.preferences.sort)
                    .show_ui(ui, |ui| {
                        for item in ["Title", "Recently played", "Most played"] {
                            ui.selectable_value(&mut self.preferences.sort, item.into(), item);
                        }
                    });
                ui.label("Source");
                egui::ComboBox::from_id_salt("filter_games_by_source")
                    .selected_text(if self.preferences.source_filter.is_empty() {
                        "All sources"
                    } else {
                        &self.preferences.source_filter
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.preferences.source_filter,
                            String::new(),
                            "All sources",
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
                ui.add_space(8.0);
                ui.checkbox(&mut self.preferences.grid, "Grid layout");
                if ui
                    .checkbox(&mut self.preferences.dark_theme, "Dark theme")
                    .changed()
                {
                    set_theme(ctx, self.preferences.dark_theme);
                }
                ui.separator();
                ui.label("Optional folder scan");
                ui.text_edit_singleline(&mut self.preferences.scan_root);
                ui.add_space(6.0);
                ui.label("Scans up to four folder levels for executable files.");
                ui.add_space(10.0);
                if ui.button("Scan installed games").clicked() {
                    self.start_scan();
                }
                if self.scan_receiver.is_some() {
                    ui.spinner();
                    ui.label("Reading local game manifests…");
                }
                ui.separator();
                ui.label(format!("{} games", self.games.len()));
                let sources = self
                    .games
                    .iter()
                    .map(|game| game.source.as_str())
                    .collect::<std::collections::BTreeSet<_>>();
                for source in sources {
                    ui.label(format!(
                        "{}  ·  {}",
                        source,
                        self.games.iter().filter(|g| g.source == source).count()
                    ));
                }
            });
    }

    fn render_library(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(38.0, 38.0)));
                ui.heading("GameConsole");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("＋ Add game").clicked() {
                        self.open_editor(None);
                    }
                    if ui.button("⟳ Scan").clicked() {
                        self.start_scan();
                    }
                });
            });
            ui.separator();
            if let Some(message) = self.message.take() {
                ui.horizontal(|ui| {
                    ui.label(message);
                    if ui.small_button("Dismiss").clicked() {
                        self.message = None;
                    }
                });
                ui.add_space(4.0);
            }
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
                        "Add a game manually or scan for installed games."
                    } else {
                        "Try a different title or source."
                    });
                });
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.preferences.grid {
                    egui::Grid::new("game_grid")
                        .num_columns(3)
                        .spacing([12.0, 12.0])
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
                                if (index + 1) % 3 == 0 {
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
            ui.separator();
            if let Some(id) = self.selected_id {
                if let Some(game) = self.games.iter().find(|game| game.id == id).cloned() {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&game.title);
                        ui.label(format!(
                            "{} · {}",
                            game.source,
                            format_playtime(game.playtime_seconds)
                        ));
                        if let Some(last_played) = game.last_played {
                            ui.label(format!("Last played {}", format_timestamp(last_played)));
                        }
                        if self.running.contains_key(&id) {
                            ui.label("Running");
                        } else if ui.button("Play").clicked() {
                            self.launch_selected(id);
                        }
                        if ui.button("Edit").clicked() {
                            self.open_editor(Some(&game));
                        }
                        if ui.button("Remove").clicked() {
                            self.confirm_delete = true;
                        }
                    });
                }
            }
        });
    }

    fn render_editor(&mut self, ctx: &egui::Context) {
        if !self.editor_open {
            return;
        }
        let mut open = true;
        egui::Window::new(if self.editor.id == 0 {
            "Add game"
        } else {
            "Edit game"
        })
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(440.0);
            edit_field(ui, "Title", &mut self.editor.title);
            edit_field(ui, "Source", &mut self.editor.source);
            edit_field(ui, "Executable / launch URI", &mut self.editor.executable);
            edit_field(ui, "Launch arguments", &mut self.editor.launch_args);
            edit_field(ui, "Install folder", &mut self.editor.install_dir);
            edit_field(ui, "Artwork path", &mut self.editor.artwork);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    self.save_editor();
                }
                if ui.button("Cancel").clicked() {
                    self.editor_open = false;
                }
            });
        });
        if !open {
            self.editor_open = false;
        }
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
        self.render_library(ctx);
        self.render_editor(ctx);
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
    ui.text_edit_singleline(value);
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
    ui.vertical(|ui| {
        let artwork = game.artwork.trim();
        if !artwork.is_empty() {
            if !textures.contains_key(artwork) && !artwork_errors.contains(artwork) {
                match load_artwork(ui.ctx(), artwork) {
                    Ok(texture) => {
                        textures.insert(artwork.to_owned(), texture);
                    }
                    Err(error) => {
                        artwork_errors.insert(artwork.to_owned());
                        *message = Some(format!(
                            "Could not load artwork for {}: {error}",
                            game.title
                        ));
                    }
                }
            }
            if let Some(texture) = textures.get(artwork) {
                ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(180.0, 86.0)));
            }
        }
        let response = ui.add_sized(
            [180.0, 76.0],
            egui::Button::new(format!(
                "{}\n{}\n{}",
                game.title,
                game.source,
                format_playtime(game.playtime_seconds)
            ))
            .selected(*selected_id == Some(game.id)),
        );
        if response.clicked() {
            *selected_id = Some(game.id);
        }
        if running.contains_key(&game.id) {
            ui.label("Running");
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
            ui.label("Running");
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
