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
        Ok(Self { connection })
    }

    pub fn games(&self) -> rusqlite::Result<Vec<Game>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, source, source_id, executable, launch_args, install_dir,
                    artwork, playtime_seconds, last_played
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
                })
            })?
            .collect();
        games
    }

    pub fn save_game(&self, game: &mut Game) -> rusqlite::Result<()> {
        if game.source_id.is_empty() {
            if game.id == 0 {
                self.connection.execute(
                    "INSERT INTO games
                     (title, source, source_id, executable, launch_args, install_dir, artwork)
                     VALUES (?1, ?2, '', ?3, ?4, ?5, ?6)",
                    params![
                        game.title.trim(),
                        game.source,
                        game.executable,
                        game.launch_args,
                        game.install_dir,
                        game.artwork
                    ],
                )?;
                game.id = self.connection.last_insert_rowid();
            } else {
                self.connection.execute(
                    "UPDATE games SET title=?1, source=?2, executable=?3, launch_args=?4,
                     install_dir=?5, artwork=?6 WHERE id=?7",
                    params![
                        game.title.trim(),
                        game.source,
                        game.executable,
                        game.launch_args,
                        game.install_dir,
                        game.artwork,
                        game.id
                    ],
                )?;
            }
        } else {
            self.connection.execute(
                "INSERT INTO games
                 (title, source, source_id, executable, launch_args, install_dir, artwork)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(source, source_id) WHERE source_id <> '' DO UPDATE SET
                    title=excluded.title, executable=excluded.executable,
                    install_dir=excluded.install_dir",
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
            game.id = self.connection.query_row(
                "SELECT id FROM games WHERE source=?1 AND source_id=?2",
                params![game.source, game.source_id],
                |row| row.get(0),
            )?;
        }
        Ok(())
    }

    pub fn delete_game(&self, id: i64) -> rusqlite::Result<()> {
        self.connection
            .execute("DELETE FROM games WHERE id=?1", [id])?;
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
    fn imported_games_are_upserted_by_source_identity() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(&dir.path().join("library.sqlite3")).unwrap();
        let mut first = Game {
            title: "Old title".into(),
            source: "Steam".into(),
            source_id: "123".into(),
            ..Game::default()
        };
        library.save_game(&mut first).unwrap();
        let mut refreshed = Game {
            title: "New title".into(),
            source: "Steam".into(),
            source_id: "123".into(),
            ..Game::default()
        };
        library.save_game(&mut refreshed).unwrap();
        let games = library.games().unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "New title");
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
