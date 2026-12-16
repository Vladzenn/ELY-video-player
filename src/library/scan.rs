//! Folder scanning and natural sorting for folder playlists.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "mts",
    "ogv", "3gp", "vob", "divx", "rmvb", "asf",
];

const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma", "mka", "ac3", "dts", "alac", "aiff",
    "ape", "wv",
];

/// Directories that never contain user media or would be slow to crawl.
const SKIPPED_DIRS: &[&str] = &["$RECYCLE.BIN", "System Volume Information"];

const MAX_SCAN_DEPTH: usize = 12;

/// One media file discovered while scanning a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanEntry {
    pub path: PathBuf,
    /// Path relative to the scanned folder using forward slashes; used for sorting.
    pub relative: String,
}

/// Returns the lowercase extension when it is a supported video or audio container.
fn media_kind(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some("video")
    } else if AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        Some("audio")
    } else {
        None
    }
}

pub fn is_media_path(path: &Path) -> bool {
    media_kind(path).is_some()
}

pub fn is_audio_path(path: &Path) -> bool {
    media_kind(path) == Some("audio")
}

/// Recursively collects supported media files below `root`, sorted naturally by
/// relative path. Hidden and system folders are skipped, and unreadable entries
/// are ignored so a single permission error cannot abort the scan.
pub fn scan_folder(root: &Path) -> Vec<ScanEntry> {
    let mut entries = Vec::new();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];

    while let Some((dir, prefix, depth)) = stack.pop() {
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if is_skipped_name(&name) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Do not follow directory symlinks/junctions: they can create cycles.
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if depth < MAX_SCAN_DEPTH {
                    let next_prefix = if prefix.is_empty() {
                        name
                    } else {
                        format!("{prefix}/{name}")
                    };
                    stack.push((path, next_prefix, depth + 1));
                }
            } else if file_type.is_file() && is_media_path(&path) {
                let relative = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                entries.push(ScanEntry { path, relative });
            }
        }
    }

    entries.sort_by(|a, b| natural_cmp(&a.relative, &b.relative));
    entries
}

fn is_skipped_name(name: &str) -> bool {
    name.starts_with('.')
        || SKIPPED_DIRS
            .iter()
            .any(|skipped| name.eq_ignore_ascii_case(skipped))
}

/// Friendly display title from a path: the file stem, falling back to the full name.
pub fn title_for_path(path: &Path) -> String {
    path.file_stem()
        .or_else(|| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Number(&'a str),
    Text(&'a str),
}

fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut digits = false;
    for (index, ch) in text.char_indices() {
        let is_digit = ch.is_ascii_digit();
        match start {
            None => {
                start = Some(index);
                digits = is_digit;
            }
            Some(begin) if is_digit != digits => {
                tokens.push(make_token(&text[begin..index], digits));
                start = Some(index);
                digits = is_digit;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        tokens.push(make_token(&text[begin..], digits));
    }
    tokens
}

fn make_token(text: &str, digits: bool) -> Token<'_> {
    if digits {
        Token::Number(text)
    } else {
        Token::Text(text)
    }
}

fn compare_numbers(a: &str, b: &str) -> Ordering {
    let a_trimmed = a.trim_start_matches('0');
    let b_trimmed = b.trim_start_matches('0');
    a_trimmed
        .len()
        .cmp(&b_trimmed.len())
        .then_with(|| a_trimmed.cmp(b_trimmed))
        // Fewer leading zeros sorts first, so "01" precedes "1".
        .then_with(|| a.len().cmp(&b.len()))
}

/// Case-insensitive natural ordering: digit runs compare numerically, so
/// `Episode 2` sorts before `Episode 10`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a_tokens = tokenize(a);
    let b_tokens = tokenize(b);
    for (left, right) in a_tokens.iter().zip(b_tokens.iter()) {
        let ordering = match (left, right) {
            (Token::Number(x), Token::Number(y)) => compare_numbers(x, y),
            (Token::Text(x), Token::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
            (Token::Number(_), Token::Text(_)) => Ordering::Less,
            (Token::Text(_), Token::Number(_)) => Ordering::Greater,
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a_tokens.len().cmp(&b_tokens.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_handles_numbers_and_case() {
        let mut names = vec![
            "clip 10.mp4",
            "clip 2.mp4",
            "clip 1.mp4",
            "Clip 3.mp4",
            "clip 02.mp4",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "clip 1.mp4",
                "clip 2.mp4",
                "clip 02.mp4",
                "Clip 3.mp4",
                "clip 10.mp4"
            ]
        );
    }

    #[test]
    fn natural_order_handles_folders_and_leading_text() {
        let mut names = vec!["Season 10/ep1.mkv", "Season 2/ep10.mkv", "Season 2/ep2.mkv"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec!["Season 2/ep2.mkv", "Season 2/ep10.mkv", "Season 10/ep1.mkv"]
        );
    }

    #[test]
    fn classifies_media_extensions_case_insensitively() {
        assert!(is_media_path(Path::new("Movie.MP4")));
        assert!(is_audio_path(Path::new("song.flac")));
        assert!(!is_audio_path(Path::new("movie.mkv")));
        assert!(!is_media_path(Path::new("notes.txt")));
        assert!(!is_media_path(Path::new("noextension")));
    }

    #[test]
    fn extracts_display_titles() {
        assert_eq!(
            title_for_path(Path::new("C:/videos/My Clip.mp4")),
            "My Clip"
        );
        assert_eq!(title_for_path(Path::new("C:/videos/.hidden")), ".hidden");
    }
}
