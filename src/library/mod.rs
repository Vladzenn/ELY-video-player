//! SQLite-backed library: folder playlists, resume positions and watched state.
//!
//! Playlists store a folder path; each scan rebuilds folder membership while
//! keeping per-file progress, which is keyed by the normalized file path so it
//! survives rescans, renames of folders and membership in multiple playlists.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use directories::BaseDirs;
use rusqlite::{Connection, OptionalExtension, params};

pub mod scan;

pub use scan::{is_audio_path, is_media_path, title_for_path};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS playlists (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_scanned_at INTEGER
);

CREATE TABLE IF NOT EXISTS media (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    duration REAL,
    position REAL NOT NULL DEFAULT 0,
    watched INTEGER NOT NULL DEFAULT 0,
    last_played_at INTEGER,
    added_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS playlist_items (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    sort_order INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, media_id)
);

CREATE INDEX IF NOT EXISTS idx_playlist_items_order
    ON playlist_items(playlist_id, sort_order);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audio_mix (
    media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    spec TEXT NOT NULL
);
"#;

/// Position fraction (within the last 5%) or absolute margin (10 s) that marks
/// an item as finished when the user stops before the file reaches EOF.
const FINISHED_TRAILING_SECONDS: f64 = 10.0;
const FINISHED_FRACTION: f64 = 0.05;
/// Short clips cap the trailing margin so a few seconds into them is not
/// already "finished": the margin never exceeds this fraction of duration.
const FINISHED_TRAILING_CAP_FRACTION: f64 = 0.2;
/// Resume only when there is at least this much progress; shorter positions
/// are treated as "start from the beginning".
const MIN_RESUME_SECONDS: f64 = 3.0;
/// Positions below this never show up in Continue Watching.
const MIN_CONTINUE_SECONDS: f64 = 1.0;

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// True when `position` is close enough to the end to count as watched.
pub fn is_finished(position: f64, duration: f64) -> bool {
    if !position.is_finite() || !duration.is_finite() || duration <= 0.0 {
        return false;
    }
    let trailing = FINISHED_TRAILING_SECONDS.min(duration * FINISHED_TRAILING_CAP_FRACTION);
    let margin = (duration * FINISHED_FRACTION).max(trailing);
    position >= duration - margin
}

/// Canonical, display-friendly absolute path (strips Windows `\\?\` prefixes).
pub fn normalize_path(path: &Path) -> PathBuf {
    let absolute = fs::canonicalize(path)
        .unwrap_or_else(|_| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    let text = absolute.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        absolute
    }
}

fn path_to_key(path: &Path) -> String {
    normalize_path(path).to_string_lossy().into_owned()
}

fn key_to_path(key: &str) -> PathBuf {
    PathBuf::from(key)
}

/// A folder playlist together with cheap aggregate counts.
#[derive(Debug, Clone)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    pub item_count: u32,
    pub watched_count: u32,
    pub last_scanned_at: Option<i64>,
}

/// One media row, optionally in the context of a playlist item.
#[derive(Debug, Clone)]
pub struct MediaItem {
    pub id: i64,
    pub path: PathBuf,
    pub title: String,
    pub duration: Option<f64>,
    pub position: f64,
    pub watched: bool,
    pub last_played_at: Option<i64>,
}

impl MediaItem {
    pub fn progress(&self) -> f64 {
        match self.duration {
            Some(duration) if duration > 0.0 => (self.position / duration).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }
}

/// An in-progress playlist item surfaced on the Home screen.
#[derive(Debug, Clone)]
pub struct ContinueItem {
    pub media_id: i64,
    pub path: PathBuf,
    pub title: String,
    pub duration: f64,
    pub position: f64,
    pub last_played_at: i64,
    pub collection: String,
    /// Playlist to open when the card is played from the library.
    pub playlist_id: i64,
}

impl ContinueItem {
    pub fn progress(&self) -> f64 {
        if self.duration > 0.0 {
            (self.position / self.duration).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn remaining(&self) -> f64 {
        (self.duration - self.position).max(0.0)
    }
}

/// Result of adding or rescanning a folder playlist.
#[derive(Debug, Clone, Copy)]
pub struct ScanSummary {
    pub playlist_id: i64,
    pub total: u32,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone)]
pub struct PlaybackState {
    pub id: i64,
    pub path: PathBuf,
    pub title: String,
    pub duration: Option<f64>,
    pub position: f64,
    pub watched: bool,
}

/// Handle to the library database.
pub struct Library {
    conn: Connection,
    path: PathBuf,
}

impl Library {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|error| format!("Could not open library {}: {error}", path.display()))?;
        Self::from_connection(conn, path.to_path_buf())
    }

    /// Opens the default library, honouring `ELY_DATA_DIR` for tests/portable runs.
    pub fn open_default() -> Result<Self, String> {
        let dir = if let Some(dir) = std::env::var_os("ELY_DATA_DIR").filter(|v| !v.is_empty()) {
            PathBuf::from(dir)
        } else {
            let base = BaseDirs::new()
                .ok_or_else(|| "Could not locate the user data directory.".to_owned())?;
            base.data_dir().join("ELY Video Player")
        };
        Self::open(&dir.join("library.db"))
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|error| error.to_string())?;
        Self::from_connection(conn, PathBuf::from(":memory:"))
    }

    fn from_connection(conn: Connection, path: PathBuf) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
        )
        .map_err(|error| error.to_string())?;
        conn.execute_batch(SCHEMA)
            .map_err(|error| format!("Could not initialise the library schema: {error}"))?;
        Ok(Self { conn, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    // ----- Playlists -------------------------------------------------------

    pub fn playlists(&self) -> Result<Vec<PlaylistSummary>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT p.id, p.name, p.path, p.last_scanned_at,
                        (SELECT COUNT(*) FROM playlist_items pi WHERE pi.playlist_id = p.id),
                        (SELECT COUNT(*) FROM playlist_items pi
                           JOIN media m ON m.id = pi.media_id
                          WHERE pi.playlist_id = p.id AND m.watched = 1)
                   FROM playlists p
                  ORDER BY p.name COLLATE NOCASE, p.id",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                let path: String = row.get(2)?;
                Ok(PlaylistSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    path: key_to_path(&path),
                    item_count: row.get::<_, i64>(4)?.max(0) as u32,
                    watched_count: row.get::<_, i64>(5)?.max(0) as u32,
                    last_scanned_at: row.get(3)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn playlist(&self, playlist_id: i64) -> Result<Option<PlaylistSummary>, String> {
        Ok(self
            .playlists()?
            .into_iter()
            .find(|playlist| playlist.id == playlist_id))
    }

    /// Adds `folder` as a playlist (or rescans it when already present).
    pub fn add_folder(&self, folder: &Path) -> Result<ScanSummary, String> {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder.", folder.display()));
        }
        let normalized = normalize_path(folder);
        let key = normalized.to_string_lossy().into_owned();
        let name = normalized
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| key.clone());
        let entries = scan::scan_folder(&normalized);

        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        let now = now_unix();

        let existing_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM playlists WHERE path = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;

        let playlist_id = if let Some(id) = existing_id {
            tx.execute(
                "UPDATE playlists SET name = ?1, last_scanned_at = ?2 WHERE id = ?3",
                params![name, now, id],
            )
            .map_err(|error| error.to_string())?;
            id
        } else {
            tx.execute(
                "INSERT INTO playlists(path, name, created_at, last_scanned_at)
                 VALUES (?1, ?2, ?3, ?3)",
                params![key, name, now],
            )
            .map_err(|error| error.to_string())?;
            tx.last_insert_rowid()
        };

        let old_ids: std::collections::HashSet<i64> = {
            let mut statement = tx
                .prepare("SELECT media_id FROM playlist_items WHERE playlist_id = ?1")
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map(params![playlist_id], |row| row.get(0))
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<std::collections::HashSet<_>, _>>()
                .map_err(|error| error.to_string())?
        };

        let mut new_ids: Vec<i64> = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let media_key = normalize_path(&entry.path).to_string_lossy().into_owned();
            tx.execute(
                "INSERT OR IGNORE INTO media(path, title, added_at) VALUES (?1, ?2, ?3)",
                params![media_key, title_for_path(&entry.path), now],
            )
            .map_err(|error| error.to_string())?;
            let media_id: i64 = tx
                .query_row(
                    "SELECT id FROM media WHERE path = ?1",
                    params![media_key],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            new_ids.push(media_id);
            tx.execute(
                "INSERT INTO playlist_items(playlist_id, media_id, sort_order)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(playlist_id, media_id) DO UPDATE SET sort_order = excluded.sort_order",
                params![playlist_id, media_id, index as i64],
            )
            .map_err(|error| error.to_string())?;
        }

        // Remove stale membership and compute scan deltas.
        let new_set: std::collections::HashSet<i64> = new_ids.iter().copied().collect();
        let added = new_set.iter().filter(|id| !old_ids.contains(id)).count() as u32;
        let stale: Vec<i64> = old_ids
            .iter()
            .copied()
            .filter(|id| !new_set.contains(id))
            .collect();
        for media_id in &stale {
            tx.execute(
                "DELETE FROM playlist_items WHERE playlist_id = ?1 AND media_id = ?2",
                params![playlist_id, media_id],
            )
            .map_err(|error| error.to_string())?;
        }
        prune_orphans(&tx)?;

        tx.commit().map_err(|error| error.to_string())?;

        Ok(ScanSummary {
            playlist_id,
            total: new_ids.len() as u32,
            added,
            removed: stale.len() as u32,
        })
    }

    /// Rescans a folder playlist using its stored folder path.
    pub fn rescan_playlist(&self, playlist_id: i64) -> Result<ScanSummary, String> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM playlists WHERE id = ?1",
                params![playlist_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some(path) = path else {
            return Err("That playlist no longer exists.".to_owned());
        };
        let folder = key_to_path(&path);
        if !folder.is_dir() {
            return Err(format!(
                "The folder {} is no longer available.",
                folder.display()
            ));
        }
        self.add_folder(&folder)
    }

    /// Removes a playlist; files that are not in any other playlist lose their
    /// unplayed library entries, while played entries are kept for history.
    pub fn remove_playlist(&self, playlist_id: i64) -> Result<(), String> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        tx.execute("DELETE FROM playlists WHERE id = ?1", params![playlist_id])
            .map_err(|error| error.to_string())?;
        prune_orphans(&tx)?;
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn playlist_items(&self, playlist_id: i64) -> Result<Vec<MediaItem>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT m.id, m.path, m.title, m.duration, m.position, m.watched, m.last_played_at
                   FROM playlist_items pi
                   JOIN media m ON m.id = pi.media_id
                  WHERE pi.playlist_id = ?1
                  ORDER BY pi.sort_order",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![playlist_id], row_to_media_item)
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    // ----- Media and playback state ---------------------------------------

    /// Finds or creates the media row for a directly opened file.
    pub fn upsert_media(&self, path: &Path) -> Result<PlaybackState, String> {
        let key = path_to_key(path);
        let title = title_for_path(path);
        let now = now_unix();
        self.conn
            .execute(
                "INSERT OR IGNORE INTO media(path, title, added_at) VALUES (?1, ?2, ?3)",
                params![key, title, now],
            )
            .map_err(|error| error.to_string())?;
        self.playback_state_by_key(&key)?
            .ok_or_else(|| "Could not create the media entry.".to_owned())
    }

    pub fn playback_state(&self, media_id: i64) -> Result<Option<PlaybackState>, String> {
        self.conn
            .query_row(
                "SELECT id, path, title, duration, position, watched FROM media WHERE id = ?1",
                params![media_id],
                |row| {
                    let path: String = row.get(1)?;
                    Ok(PlaybackState {
                        id: row.get(0)?,
                        path: key_to_path(&path),
                        title: row.get(2)?,
                        duration: row.get(3)?,
                        position: row.get(4)?,
                        watched: row.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    fn playback_state_by_key(&self, key: &str) -> Result<Option<PlaybackState>, String> {
        self.conn
            .query_row(
                "SELECT id, path, title, duration, position, watched FROM media WHERE path = ?1",
                params![key],
                |row| {
                    let path: String = row.get(1)?;
                    Ok(PlaybackState {
                        id: row.get(0)?,
                        path: key_to_path(&path),
                        title: row.get(2)?,
                        duration: row.get(3)?,
                        position: row.get(4)?,
                        watched: row.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    /// Records that playback started for `media_id`. Rewatching a finished item
    /// clears its watched flag so it can reappear in Continue Watching.
    pub fn begin_playback(&self, media_id: i64, start_position: f64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE media SET last_played_at = ?1, position = ?2, watched = 0 WHERE id = ?3",
                params![now_unix(), start_position.max(0.0), media_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Stores an in-progress position (and duration once mpv knows it).
    pub fn save_position(
        &self,
        media_id: i64,
        position: f64,
        duration: Option<f64>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE media
                    SET position = ?1,
                        duration = COALESCE(?2, duration)
                  WHERE id = ?3",
                params![position.max(0.0), duration.filter(|d| *d > 0.0), media_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Marks an item finished (watched) and parks its position at the end.
    pub fn mark_finished(&self, media_id: i64, duration: Option<f64>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE media
                    SET watched = 1,
                        duration = COALESCE(?1, duration),
                        position = COALESCE(?1, duration, position)
                  WHERE id = ?2",
                params![duration.filter(|d| *d > 0.0), media_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Manual watched toggle from playlist rows. Un-watching resets progress.
    pub fn set_watched(&self, media_id: i64, watched: bool) -> Result<(), String> {
        if watched {
            self.conn
                .execute(
                    "UPDATE media
                        SET watched = 1,
                            position = COALESCE(duration, position)
                      WHERE id = ?1",
                    params![media_id],
                )
                .map_err(|error| error.to_string())?;
        } else {
            self.conn
                .execute(
                    "UPDATE media SET watched = 0, position = 0 WHERE id = ?1",
                    params![media_id],
                )
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Stored multitrack mix for a media row, if the user changed it.
    pub fn audio_mix(&self, media_id: i64) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT spec FROM audio_mix WHERE media_id = ?1",
                params![media_id],
                |row| row.get::<_, String>(0),
            )
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other.to_string()),
            })
    }

    /// Saves (or clears, with `None`) the mix applied to a media row.
    pub fn set_audio_mix(&self, media_id: i64, spec: Option<&str>) -> Result<(), String> {
        match spec {
            Some(spec) => {
                self.conn
                    .execute(
                        "INSERT INTO audio_mix (media_id, spec) VALUES (?1, ?2)
                         ON CONFLICT(media_id) DO UPDATE SET spec = excluded.spec",
                        params![media_id, spec],
                    )
                    .map_err(|error| error.to_string())?;
            }
            None => {
                self.conn
                    .execute(
                        "DELETE FROM audio_mix WHERE media_id = ?1",
                        params![media_id],
                    )
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    }

    /// Position to resume from, or `None` to start at the beginning.
    pub fn resume_position(&self, state: &PlaybackState) -> Option<f64> {
        if state.watched {
            return None;
        }
        let duration = state.duration.filter(|d| *d > 0.0)?;
        let position = state.position;
        if position >= MIN_RESUME_SECONDS && position < duration && !is_finished(position, duration)
        {
            Some(position)
        } else {
            None
        }
    }

    /// In-progress items that belong to at least one playlist, most recent first.
    pub fn continue_watching(&self, limit: u32) -> Result<Vec<ContinueItem>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT m.id, m.path, m.title, m.duration, m.position, m.last_played_at,
                        (SELECT p.name
                           FROM playlist_items pi
                           JOIN playlists p ON p.id = pi.playlist_id
                          WHERE pi.media_id = m.id
                          ORDER BY pi.playlist_id
                          LIMIT 1) AS collection,
                        (SELECT pi.playlist_id
                           FROM playlist_items pi
                          WHERE pi.media_id = m.id
                          ORDER BY pi.playlist_id
                          LIMIT 1) AS playlist_id
                   FROM media m
                  WHERE m.last_played_at IS NOT NULL
                    AND m.watched = 0
                    AND m.duration IS NOT NULL
                    AND m.duration > 0
                    AND m.position >= ?1
                    AND m.position < m.duration
                    AND EXISTS (SELECT 1 FROM playlist_items pi WHERE pi.media_id = m.id)
                  ORDER BY m.last_played_at DESC
                  LIMIT ?2",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![MIN_CONTINUE_SECONDS, limit], |row| {
                let path: String = row.get(1)?;
                Ok(ContinueItem {
                    media_id: row.get(0)?,
                    path: key_to_path(&path),
                    title: row.get(2)?,
                    duration: row.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                    position: row.get(4)?,
                    last_played_at: row.get(5)?,
                    collection: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    playlist_id: row.get::<_, Option<i64>>(7)?.unwrap_or(0),
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    // ----- Settings --------------------------------------------------------

    pub fn get_setting(&self, key: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

fn row_to_media_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaItem> {
    let path: String = row.get(1)?;
    Ok(MediaItem {
        id: row.get(0)?,
        path: key_to_path(&path),
        title: row.get(2)?,
        duration: row.get(3)?,
        position: row.get(4)?,
        watched: row.get::<_, i64>(5)? != 0,
        last_played_at: row.get(6)?,
    })
}

/// Deletes media rows that are in no playlist and were never played.
fn prune_orphans(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "DELETE FROM media
          WHERE last_played_at IS NULL
            AND id NOT IN (SELECT media_id FROM playlist_items)",
        [],
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ely-library-{tag}-{}-{}",
            std::process::id(),
            now_unix()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"stub").unwrap();
    }

    #[test]
    fn scans_folder_adds_removes_and_keeps_progress() {
        let dir = temp_dir("scan");
        let folder = dir.join("Shows");
        touch(&folder.join("episode 10.mp4"));
        touch(&folder.join("episode 2.mp4"));
        touch(&folder.join("notes.txt"));
        touch(&folder.join("Season 1").join("episode 1.mkv"));
        touch(&folder.join("Song.flac"));

        let library = Library::open_in_memory().unwrap();
        let summary = library.add_folder(&folder).unwrap();
        assert_eq!(summary.total, 4);
        assert_eq!(summary.added, 4);
        assert_eq!(summary.removed, 0);

        let playlists = library.playlists().unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].name, "Shows");
        assert_eq!(playlists[0].item_count, 4);

        let items = library.playlist_items(summary.playlist_id).unwrap();
        let titles: Vec<&str> = items.iter().map(|item| item.title.as_str()).collect();
        // Root-level "episode ..." files sort before "Season 1/..." and "Song.flac".
        assert_eq!(titles, vec!["episode 2", "episode 10", "episode 1", "Song"]);

        // Start watching episode 2, persist progress and load the library again.
        let episode2 = &items[0];
        library.begin_playback(episode2.id, 0.0).unwrap();
        library
            .save_position(episode2.id, 42.0, Some(120.0))
            .unwrap();

        let state = library.playback_state(episode2.id).unwrap().unwrap();
        assert_eq!(library.resume_position(&state), Some(42.0));
        let continue_items = library.continue_watching(10).unwrap();
        assert_eq!(continue_items.len(), 1);
        assert_eq!(continue_items[0].title, "episode 2");
        assert!((continue_items[0].progress() - 0.35).abs() < 1e-6);

        // Add a file and delete another, then rescan: progress survives.
        touch(&folder.join("episode 3.mp4"));
        fs::remove_file(folder.join("Song.flac")).unwrap();
        let rescan = library.add_folder(&folder).unwrap();
        assert_eq!(rescan.playlist_id, summary.playlist_id);
        assert_eq!(rescan.total, 4);
        assert_eq!(rescan.added, 1);
        assert_eq!(rescan.removed, 1);
        let items = library.playlist_items(summary.playlist_id).unwrap();
        let titles: Vec<&str> = items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["episode 2", "episode 3", "episode 10", "episode 1"]
        );
        let episode2 = items.iter().find(|item| item.title == "episode 2").unwrap();
        assert!((episode2.position - 42.0).abs() < 1e-6);
        assert_eq!(episode2.duration, Some(120.0));

        // Finishing moves it out of Continue Watching; unwatching resets progress.
        library.mark_finished(episode2.id, Some(120.0)).unwrap();
        assert!(library.continue_watching(10).unwrap().is_empty());
        let state = library.playback_state(episode2.id).unwrap().unwrap();
        assert!(state.watched);
        assert_eq!(library.resume_position(&state), None);

        library.set_watched(episode2.id, false).unwrap();
        let state = library.playback_state(episode2.id).unwrap().unwrap();
        assert!(!state.watched);
        assert_eq!(state.position, 0.0);

        library.remove_playlist(summary.playlist_id).unwrap();
        assert!(library.playlists().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_progress_for_direct_files_and_shared_paths() {
        let dir = temp_dir("direct");
        let file = dir.join("movie.mp4");
        touch(&file);
        let library = Library::open_in_memory().unwrap();

        let state = library.upsert_media(&file).unwrap();
        let again = library.upsert_media(&file).unwrap();
        assert_eq!(state.id, again.id);

        // An item in a playlist shares its media row with direct playback.
        let summary = library.add_folder(&dir).unwrap();
        let items = library.playlist_items(summary.playlist_id).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, state.id);

        library.begin_playback(state.id, 0.0).unwrap();
        library.save_position(state.id, 30.0, Some(100.0)).unwrap();
        // Stopping at 96% counts as finished.
        assert!(is_finished(96.0, 100.0));
        assert!(!is_finished(80.0, 100.0));
        // Short clips use the trailing absolute margin.
        assert!(is_finished(55.0, 60.0));
        // Very short clips never mark progress near the start as finished.
        assert!(!is_finished(0.5, 8.0));
        assert!(!is_finished(5.0, 8.0));
        assert!(is_finished(7.0, 8.0));
        assert!(!is_finished(0.0, 1.0));

        // Removing the playlist keeps the played media row for future resume.
        library.remove_playlist(summary.playlist_id).unwrap();
        let state = library.playback_state(state.id).unwrap().unwrap();
        assert!((state.position - 30.0).abs() < 1e-6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_round_trip() {
        let library = Library::open_in_memory().unwrap();
        assert_eq!(library.get_setting("volume"), None);
        library.set_setting("volume", "85").unwrap();
        library.set_setting("volume", "90").unwrap();
        assert_eq!(library.get_setting("volume").as_deref(), Some("90"));
    }
}
