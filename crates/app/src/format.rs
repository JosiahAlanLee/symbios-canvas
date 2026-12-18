//! The format of the canvas's files on disk (canvas #74). Each kind of file the canvas writes says the format it is of
//! in its `format`, and so do its two directories, each in a file of its own, `format.json`: the data directory, which
//! holds the boards and the store, and the state directory, which holds the event logs and the window's size. A file
//! or a directory without one is of format 1, as everything a build before the number wrote is.
//!
//! A build reads its own format and those before it, and never goes on from what a newer build wrote: an older build
//! is never started on newer data (docs/plan.md, "Owner decisions (2026-12-18)"), so the number is strict. A directory
//! of a newer format refuses the canvas its start, with the number and the build that wrote it ([`check_dir`]); a
//! board a file of which is of a newer format is held back, left as it is on disk, and `status` lists it
//! ([`crate::persist::Disk::load`]); and any other file of a newer format does not read ([`known`]), as a file that
//! does not read today does not. The lines of an event log carry no number of their own: the state directory's covers
//! them. Nor does a content in the store, which is the bytes it holds: the data directory's covers the store.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use bevy::log::warn;
use serde::{Deserialize, Deserializer, Serialize};

/// The format of the files this build writes, and the newest it reads.
pub const FORMAT: u32 = 1;

/// This build, as a directory's file of its format names the build that wrote it.
pub const BUILD: &str = concat!("symbios-canvas ", env!("CARGO_PKG_VERSION"));

/// The name of a directory's file of its format.
const FILE: &str = "format.json";

/// The name a directory's file of its format is written under, beside its place, before it is moved there. It starts
/// with a dot, as no id does, so that no board or log is ever read from it; one a canvas that stopped left is written
/// over the next time.
const WRITING: &str = ".writing-format.json";

/// The format of a file without one: the first.
pub const fn first() -> u32 {
    1
}

/// A file's `format`, read for a file this build reads: one newer than [`FORMAT`] does not read, so that a file a
/// newer build wrote is never taken for one of this build's, and the reason names its number.
pub fn known<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let format = u32::deserialize(deserializer)?;
    if format > FORMAT {
        return Err(serde::de::Error::custom(newer(format)));
    }
    Ok(format)
}

/// What a file of format `format`, newer than [`FORMAT`], is.
pub fn newer(format: u32) -> String {
    format!(
        "it is of format {format}, which a newer build wrote; this build, {BUILD}, reads format {FORMAT} and older"
    )
}

/// What a file says of its format, read loosely, whatever else it holds.
#[derive(Deserialize)]
struct Header {
    #[serde(default = "first")]
    format: u32,
}

/// The format of the file whose bytes are `bytes`, read loosely, whatever else it holds: its `format`, or 1 for a file
/// without one; `None` for one that is no JSON object, or whose `format` is no whole number.
pub fn of(bytes: &[u8]) -> Option<u32> {
    serde_json::from_slice::<Header>(bytes)
        .ok()
        .map(|header| header.format)
}

/// A directory's file of its format, as it is written.
#[derive(Serialize)]
struct DirOut<'a> {
    format: u32,
    by: &'a str,
}

/// A directory's file of its format, as it is read: loosely, as a newer build may say more in it.
#[derive(Deserialize)]
struct DirIn {
    format: u32,
    #[serde(default)]
    by: Option<String>,
}

/// Checks the format of the canvas's directory `dir`, which holds its `what`, such as `data`, with its lock taken:
/// writes its file of its format, this build's, when it has none, as a directory a build before the number used, or a
/// new one, is of this format, or when the file is empty, as a crash while it was first written can leave it and no
/// build writes it; and refuses a directory of a newer format, naming the number and the build that wrote it. A file of
/// its format that does not read refuses the start as well, since it may be a newer build's: the reason names the
/// file, for the person to look into.
pub fn check_dir(dir: &Path, what: &str) -> Result<(), String> {
    let path = dir.join(FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return write(dir).map_err(|error| {
                format!(
                    "the canvas's {what} at {}: writing {FILE}: {error}",
                    dir.display()
                )
            });
        }
        Err(error) => {
            return Err(format!(
                "the canvas's {what} at {}: reading {FILE}: {error}",
                dir.display()
            ));
        }
    };
    if bytes.trim_ascii().is_empty() {
        warn!(
            "the canvas's {what} at {}: {} is empty, as a crash while it was first written leaves it, and is written \
             anew",
            dir.display(),
            path.display()
        );
        return write(dir).map_err(|error| {
            format!(
                "the canvas's {what} at {}: writing {FILE}: {error}",
                dir.display()
            )
        });
    }
    let read: DirIn = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "the canvas's {what} at {}: {} says no format this build reads ({error}); look into it, and remove it if \
             what is there is this build's, which then writes its own",
            dir.display(),
            path.display()
        )
    })?;
    if read.format > FORMAT {
        let by = read
            .by
            .map_or_else(String::new, |by| format!(", written by {by}"));
        return Err(format!(
            "the canvas's {what} at {} is of format {}{by}, newer than this build, {BUILD}, reads (format {FORMAT} and \
             older): start the build that wrote it, or give this one directories of its own with XDG_DATA_HOME and \
             XDG_STATE_HOME",
            dir.display(),
            read.format
        ));
    }
    Ok(())
}

/// Writes `dir`'s file of its format, this build's, beside its place and moved there once its bytes are on the disk,
/// private to its owner: it is written once, as the directory is first used, so the wait for the disk costs nothing
/// that matters, and a crash cannot leave it empty.
fn write(dir: &Path) -> io::Result<()> {
    let json = serde_json::to_vec(&DirOut {
        format: FORMAT,
        by: BUILD,
    })
    .map_err(io::Error::other)?;
    let writing = dir.join(WRITING);
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&writing)
        .and_then(|mut file| file.write_all(&json).and_then(|()| file.sync_data()))
        .and_then(|()| fs::rename(&writing, dir.join(FILE)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::tests::TestDir;

    #[test]
    fn a_file_without_a_format_is_of_the_first_and_one_that_is_no_object_has_none() {
        assert_eq!(of(br#"{"session": "s1", "values": {}}"#), Some(1));
        assert_eq!(of(br#"{"format": 2, "more": [1, 2]}"#), Some(2));
        assert_eq!(of(br#"{"format": "2"}"#), None);
        assert_eq!(of(b"[1, 2]"), None);
        assert_eq!(of(b"not json"), None);
    }

    #[test]
    fn a_format_newer_than_this_builds_does_not_read_and_says_its_number() {
        #[derive(Debug, Deserialize)]
        struct File {
            #[serde(default = "first", deserialize_with = "known")]
            format: u32,
        }
        let read = |json: &str| serde_json::from_str::<File>(json).map(|file| file.format);
        assert_eq!(read("{}").unwrap(), 1);
        assert_eq!(read(&format!(r#"{{"format": {FORMAT}}}"#)).unwrap(), FORMAT);
        let error = read(&format!(r#"{{"format": {}}}"#, FORMAT + 1))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("format {}", FORMAT + 1)) && error.contains(BUILD),
            "{error}"
        );
    }

    #[test]
    fn a_directory_without_a_format_gets_this_builds_and_one_of_a_newer_is_refused() {
        let dir = TestDir::new("format-dir");
        check_dir(&dir, "data").unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::json!({ "format": FORMAT, "by": BUILD }),
            "a directory a build before the number used is of this format"
        );
        check_dir(&dir, "data").expect("this build's own reads");
        let newer = FORMAT + 1;
        fs::write(
            dir.join(FILE),
            format!(r#"{{"format": {newer}, "by": "symbios-canvas 9.0.0", "moved": true}}"#),
        )
        .unwrap();
        let refused = check_dir(&dir, "data").unwrap_err();
        assert!(
            refused.contains(&format!("format {newer}"))
                && refused.contains("symbios-canvas 9.0.0")
                && refused.contains(BUILD),
            "{refused}"
        );
        assert!(
            fs::read_to_string(dir.join(FILE))
                .unwrap()
                .contains("9.0.0"),
            "a newer build's file is left as it is"
        );
        fs::write(dir.join(FILE), "{").unwrap();
        let unread = check_dir(&dir, "state").unwrap_err();
        assert!(unread.contains(FILE), "{unread}");
        // An empty one, as a crash while it was first written leaves it, is written anew.
        for empty in ["", " \n"] {
            fs::write(dir.join(FILE), empty).unwrap();
            check_dir(&dir, "state").unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&fs::read(dir.join(FILE)).unwrap())
                    .unwrap(),
                serde_json::json!({ "format": FORMAT, "by": BUILD })
            );
        }
    }
}
