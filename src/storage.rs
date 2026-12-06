use crate::model::{Game, Preferences};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub struct Library {
    connection: Connection,
}

impl Library {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        }
        let connection = Connection::open(path)?;
        connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS games (
                 id INTEGER PRIMARY KEY,
                 title TEXT NOT NULL,
                 source TEXT NOT NULL DEFAULT 'Manual',
                 source_id TEXT NOT NULL DEFAULT '',
                 executable TEXT NOT NULL DEFAULT '',
                 launch_args TEXT NOT NULL DEFAULT '',
                 install_dir TEXT NOT NULL DEFAULT '',
                 artwork TEXT NOT NULL DEFAULT '',
                 title_override INTEGER NOT NULL DEFAULT 0,
                 artwork_override INTEGER NOT NULL DEFAULT 0,
                 playtime_seconds INTEGER NOT NULL DEFAULT 0,
                 last_played INTEGER
             );
             CREATE UNIQUE INDEX IF NOT EXISTS unique_imported_games
                 ON games(source, source_id) WHERE source_id <> '';
             CREATE TABLE IF NOT EXISTS settings (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )?;
        Self::ensure_column(&connection, "title_override")?;
        Self::ensure_column(&connection, "artwork_override")?;
        Ok(Self { connection })
    }

    pub fn games(&self) -> rusqlite::Result<Vec<Game>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, source, source_id, executable, launch_args, install_dir,
                    artwork, playtime_seconds, last_played, title_override, artwork_override
             FROM games ORDER BY title COLLATE NOCASE",
        )?;
        let games = statement
            .query_map([], |row| {
                Ok(Game {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    source: row.get(2)?,
                    source_id: row.get(3)?,
                    executable: row.get(4)?,
                    launch_args: row.get(5)?,
                    install_dir: row.get(6)?,
                    artwork: row.get(7)?,
                    playtime_seconds: row.get(8)?,
                    last_played: row.get(9)?,
                    title_override: row.get(10)?,
                    artwork_override: row.get(11)?,
                })
            })?
            .collect();
        games
    }

    pub fn save_game(&self, game: &mut Game) -> rusqlite::Result<()> {
        if game.id != 0 {
            self.connection.execute(
                "UPDATE games SET title=?1, source=?2, source_id=?3, executable=?4,
                 launch_args=?5, install_dir=?6, artwork=?7, title_override=?8,
                 artwork_override=?9 WHERE id=?10",
                params![
                    game.title.trim(),
                    game.source,
                    game.source_id,
                    game.executable,
                    game.launch_args,
                    game.install_dir,
                    game.artwork,
                    game.title_override,
                    game.artwork_override,
                    game.id
                ],
            )?;
        } else {
            self.connection.execute(
                "INSERT INTO games
                 (title, source, source_id, executable, launch_args, install_dir, artwork,
                  title_override, artwork_override)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    game.title.trim(),
                    game.source,
                    game.source_id,
                    game.executable,
                    game.launch_args,
                    game.install_dir,
                    game.artwork,
                    game.title_override,
                    game.artwork_override
                ],
            )?;
            game.id = self.connection.last_insert_rowid();
        }
        Ok(())
    }

    pub fn save_discovered_game(&self, game: &mut Game) -> rusqlite::Result<()> {
        self.connection.execute(
            "INSERT INTO games
             (title, source, source_id, executable, launch_args, install_dir, artwork)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(source, source_id) WHERE source_id <> '' DO UPDATE SET
                title=CASE WHEN games.title_override=1 THEN games.title ELSE excluded.title END,
                executable=CASE WHEN excluded.executable='' THEN games.executable
                                ELSE excluded.executable END,
                install_dir=CASE WHEN excluded.install_dir='' THEN games.install_dir
                                 ELSE excluded.install_dir END,
                artwork=CASE WHEN games.artwork_override=1 OR excluded.artwork=''
                             THEN games.artwork ELSE excluded.artwork END",
            params![
                game.title.trim(),
                game.source,
                game.source_id,
                game.executable,
                game.launch_args,
                game.install_dir,
                game.artwork
            ],
        )?;
        if !game.source_id.is_empty() {
            game.id = self.connection.query_row(
                "SELECT id FROM games WHERE source=?1 AND source_id=?2",
                params![game.source, game.source_id],
                |row| row.get(0),
            )?;
        } else {
            game.id = self.connection.last_insert_rowid();
        }
        Ok(())
    }

    pub fn delete_game(&self, id: i64) -> rusqlite::Result<()> {
        self.connection
            .execute("DELETE FROM games WHERE id=?1", [id])?;
        Ok(())
    }

    fn ensure_column(connection: &Connection, name: &str) -> rusqlite::Result<()> {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('games') WHERE name=?1)",
            [name],
            |row| row.get(0),
        )?;
        if !exists {
            connection.execute_batch(&format!(
                "ALTER TABLE games ADD COLUMN {name} INTEGER NOT NULL DEFAULT 0;"
            ))?;
        }
        Ok(())
    }

    pub fn record_launch(&self, id: i64, elapsed_seconds: i64) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE games SET playtime_seconds=playtime_seconds + ?1, last_played=?2 WHERE id=?3",
            params![elapsed_seconds.max(0), unix_time(), id],
        )?;
        Ok(())
    }

    pub fn preference(&self) -> rusqlite::Result<Preferences> {
        self.connection
            .query_row(
                "SELECT value FROM settings WHERE key='preferences'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        value.len(),
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })
            })
            .unwrap_or_else(|| Ok(Preferences::default()))
    }

    pub fn save_preference(&self, preferences: &Preferences) -> rusqlite::Result<()> {
        let value = serde_json::to_string(preferences)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        self.connection.execute(
            "INSERT INTO settings(key, value) VALUES('preferences', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [value],
        )?;
        Ok(())
    }
}

pub fn unix_time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_and_preferences_survive_reopening_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        {
            let library = Library::open(&path).unwrap();
            let mut game = Game {
                title: "Test game".into(),
                source: "Manual".into(),
                ..Game::default()
            };
            library.save_game(&mut game).unwrap();
            library.record_launch(game.id, 12).unwrap();
            let preferences = Preferences {
                search: "test".into(),
                source_filter: "Steam".into(),
                dark_theme: false,
                ..Preferences::default()
            };
            library.save_preference(&preferences).unwrap();
        }

        let library = Library::open(&path).unwrap();
        let games = library.games().unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "Test game");
        assert_eq!(games[0].playtime_seconds, 12);
        assert_eq!(library.preference().unwrap().search, "test");
        assert_eq!(library.preference().unwrap().source_filter, "Steam");
    }

    #[test]
    fn adds_override_columns_to_existing_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE games (
                        id INTEGER PRIMARY KEY,
                        title TEXT NOT NULL,
                        source TEXT NOT NULL DEFAULT 'Manual',
                        source_id TEXT NOT NULL DEFAULT '',
                        executable TEXT NOT NULL DEFAULT '',
                        launch_args TEXT NOT NULL DEFAULT '',
                        install_dir TEXT NOT NULL DEFAULT '',
                        artwork TEXT NOT NULL DEFAULT '',
                        playtime_seconds INTEGER NOT NULL DEFAULT 0,
                        last_played INTEGER
                    );",
                )
                .unwrap();
        }

        let library = Library::open(&path).unwrap();
        let mut game = Game {
            title: "Migrated game".into(),
            title_override: true,
            ..Game::default()
        };
        library.save_game(&mut game).unwrap();
        assert!(library.games().unwrap()[0].title_override);
    }

    #[test]
    fn imported_games_are_upserted_by_source_identity() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.sqlite3")).unwrap();
        let mut first = Game {
            title: "Old title".into(),
            source: "Steam".into(),
            source_id: "123".into(),
            ..Game::default()
        };
        library.save_discovered_game(&mut first).unwrap();
        let mut refreshed = Game {
            title: "New title".into(),
            source: "Steam".into(),
            source_id: "123".into(),
            ..Game::default()
        };
        library.save_discovered_game(&mut refreshed).unwrap();
        let games = library.games().unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "New title");
    }

    #[test]
    fn rescans_preserve_user_title_and_artwork_corrections() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.sqlite3")).unwrap();
        let mut imported = Game {
            title: "Manifest title".into(),
            source: "Steam".into(),
            source_id: "456".into(),
            artwork: "manifest-cover.jpg".into(),
            ..Game::default()
        };
        library.save_discovered_game(&mut imported).unwrap();

        imported.title = "Corrected title".into();
        imported.title_override = true;
        imported.artwork = "correct-cover.jpg".into();
        imported.artwork_override = true;
        library.save_game(&mut imported).unwrap();

        let mut refreshed = Game {
            title: "Stale manifest title".into(),
            source: "Steam".into(),
            source_id: "456".into(),
            artwork: "stale-cover.jpg".into(),
            ..Game::default()
        };
        library.save_discovered_game(&mut refreshed).unwrap();

        let stored = library.games().unwrap().remove(0);
        assert_eq!(stored.title, "Corrected title");
        assert_eq!(stored.artwork, "correct-cover.jpg");
        assert!(stored.title_override);
        assert!(stored.artwork_override);
    }

    #[test]
    fn multiple_manual_games_can_share_a_source() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.sqlite3")).unwrap();
        for title in ["First", "Second"] {
            let mut game = Game {
                title: title.into(),
                source: "Manual".into(),
                ..Game::default()
            };
            library.save_game(&mut game).unwrap();
        }
        assert_eq!(library.games().unwrap().len(), 2);
    }
}
