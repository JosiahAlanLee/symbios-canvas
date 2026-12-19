//! The window's size and position, remembered between runs in `$XDG_STATE_HOME/symbios-canvas/window.json`, which
//! says its format (canvas #74, [`mod@crate::format`]): one of a newer format is not used, nor written over.
//!
//! Wayland neither tells a client where its window is nor lets it choose, so under Wayland only the size is
//! remembered, and the compositor places the window.

use std::fs;
use std::io::{self, Write};
use std::num::NonZero;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy::window::{ExitSystems, PrimaryWindow, WindowMoved, WindowResized, WindowResolution};
use serde::{Deserialize, Serialize};

/// A window's size and place.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Geometry {
    /// The inner width, in logical pixels.
    pub width: f32,
    /// The inner height, in logical pixels.
    pub height: f32,
    /// The top-left corner, in physical pixels, where the platform reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[i32; 2]>,
}

impl Geometry {
    /// The size a first run opens at.
    pub const DEFAULT: Self = Self {
        width: 1280.0,
        height: 800.0,
        position: None,
    };

    /// The least a remembered side may be, in logical pixels.
    const MIN_SIDE: f32 = 320.0;

    /// The most a remembered side may be, in logical pixels.
    const MAX_SIDE: f32 = 16_384.0;

    /// The geometry, when a window can take it: both sides numbers within range.
    fn sane(self) -> Option<Self> {
        let side = |value: f32| (Self::MIN_SIDE..=Self::MAX_SIDE).contains(&value);
        (side(self.width) && side(self.height)).then_some(self)
    }

    /// The primary window, opened at this geometry.
    ///
    /// It never asks for the keyboard focus (docs/plan.md, "Quiet when idle"). winit honours that only on Windows and
    /// macOS: on Linux the window manager decides, and KWin at its default setting focuses a new window once, when
    /// it opens, which the owner accepted (canvas #7). Its name is the Wayland app id and the X11 class, by which the
    /// desktop groups it and a window rule can find it.
    pub fn window(self) -> Window {
        Window {
            title: "symbios-canvas".into(),
            name: Some("symbios-canvas".into()),
            // Read as logical pixels while the window is made, before its scale factor is known.
            resolution: WindowResolution::new(
                self.width.round() as u32,
                self.height.round() as u32,
            ),
            position: self.position.map_or(WindowPosition::Automatic, |[x, y]| {
                WindowPosition::At(IVec2::new(x, y))
            }),
            focused: false,
            // A wish for the shortest queue of frames to the display, as each frame that waits there is a frame
            // between the person's input and the picture (canvas #99). Bevy asks for two. The renderer holds the
            // wish to what the window system allows and makes the swapchain one image larger than it, so what it
            // gains depends on the driver, and may be nothing.
            desired_maximum_frame_latency: NonZero::new(1),
            ..default()
        }
    }
}

/// A file of the window's geometry as it is written, with its format.
#[derive(Serialize)]
struct GeometryOut {
    format: u32,
    #[serde(flatten)]
    geometry: Geometry,
}

/// A file of the window's geometry as it is read: one without a format is of the first, and one of a newer format than
/// this build reads does not read.
#[derive(Deserialize)]
struct GeometryIn {
    #[serde(
        rename = "format",
        default = "crate::format::first",
        deserialize_with = "crate::format::known"
    )]
    _format: u32,
    #[serde(flatten)]
    geometry: Geometry,
}

/// The geometry kept at `path`: `None` when there is none, or when it does not read as one a window can take. For
/// tests: the app reads it with [`remembered`].
#[cfg(test)]
pub fn load(path: &Path) -> Option<Geometry> {
    match read(path) {
        Read::Geometry(geometry) => Some(geometry),
        Read::Nothing | Read::Newer => None,
    }
}

/// What a file of the window's geometry holds.
enum Read {
    /// A geometry a window can take.
    Geometry(Geometry),
    /// No file, or none this build can use, which the canvas's end writes anew.
    Nothing,
    /// One of a format newer than this build reads, which a newer build wrote: left as it is (canvas #74).
    Newer,
}

/// What the file at `path` holds, with the log told why when it holds no geometry a window can take.
fn read(path: &Path) -> Read {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Read::Nothing,
        Err(error) => {
            warn!(
                "could not read {}: {error}; the window opens at its default size",
                path.display()
            );
            return Read::Nothing;
        }
    };
    if let Ok(file) = serde_json::from_str::<GeometryIn>(&text)
        && let Some(geometry) = file.geometry.sane()
    {
        return Read::Geometry(geometry);
    }
    if let Some(format) =
        crate::format::of(text.as_bytes()).filter(|format| *format > crate::format::FORMAT)
    {
        warn!(
            "{} is of format {format}, which a newer build wrote; this build, {}, reads format {} and older, so the \
             window opens at its default size, and the file is left as it is",
            path.display(),
            crate::format::BUILD,
            crate::format::FORMAT
        );
        return Read::Newer;
    }
    warn!(
        "{} holds no window size this canvas can use; the window opens at its default size",
        path.display()
    );
    Read::Nothing
}

/// The window's geometry as the file at `path` keeps it, or the default, and where to keep it when the app ends: at
/// `path`, but for a file of a newer format, which is left as it is.
pub fn remembered(path: Option<PathBuf>) -> Remembered {
    match path.as_deref().map(read) {
        Some(Read::Geometry(geometry)) => Remembered { path, geometry },
        Some(Read::Newer) => Remembered {
            path: None,
            geometry: Geometry::DEFAULT,
        },
        Some(Read::Nothing) | None => Remembered {
            path,
            geometry: Geometry::DEFAULT,
        },
    }
}

/// Keeps `geometry` at `path`, in a directory only its owner can open, by writing a file beside it and renaming it
/// over the old one.
pub fn save(path: &Path, geometry: Geometry) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let partial = path.with_extension("json.partial");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)?;
    let written = GeometryOut {
        format: crate::format::FORMAT,
        geometry,
    };
    file.write_all(serde_json::to_string_pretty(&written)?.as_bytes())?;
    file.write_all(b"\n")?;
    drop(file);
    fs::rename(&partial, path)
}

/// The window's geometry as the person last left it, and where to keep it when the app ends ([`remembered`]).
#[derive(Resource, Debug)]
pub struct Remembered {
    /// Where the geometry is kept; `None` without a home, or where a newer build keeps its own.
    pub path: Option<PathBuf>,
    /// The geometry now.
    pub geometry: Geometry,
}

/// Follows the window's geometry, and keeps it when the app ends. The app inserts [`Remembered`] first.
pub fn plugin(app: &mut App) {
    app.add_systems(Update, follow)
        // Bevy ends the app when its window closes from its exit systems in `Last`, so the geometry is kept after
        // them, in the same frame, which is the app's last.
        .add_systems(Last, save_on_exit.after(ExitSystems));
}

/// Follows the window's size and position as the person changes them.
fn follow(
    mut resized: MessageReader<WindowResized>,
    mut moved: MessageReader<WindowMoved>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut remembered: ResMut<Remembered>,
) {
    let Ok(primary) = primary.single() else {
        return;
    };
    for event in resized.read().filter(|event| event.window == primary) {
        remembered.geometry.width = event.width;
        remembered.geometry.height = event.height;
    }
    for event in moved.read().filter(|event| event.window == primary) {
        remembered.geometry.position = Some([event.position.x, event.position.y]);
    }
}

/// Keeps the geometry when the app ends, however it ends: the window closed, `canvas stop`, or Ctrl+C.
fn save_on_exit(mut exits: MessageReader<AppExit>, remembered: Res<Remembered>) {
    if exits.read().next().is_none() {
        return;
    }
    let Some(path) = &remembered.path else {
        return;
    };
    match remembered.geometry.sane() {
        Some(geometry) => match save(path, geometry) {
            Ok(()) => debug!("kept the window's size in {}", path.display()),
            Err(error) => warn!(
                "could not keep the window's size in {}: {error}",
                path.display()
            ),
        },
        None => debug!(
            "left {} as it was: the window ended at a size not worth keeping",
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_geometry_out_of_range_or_not_a_number_is_not_used() {
        assert_eq!(Geometry::DEFAULT.sane(), Some(Geometry::DEFAULT));
        for (width, height) in [
            (100.0, 800.0),
            (1280.0, 20_000.0),
            (f32::NAN, 800.0),
            (1280.0, f32::INFINITY),
        ] {
            let geometry = Geometry {
                width,
                height,
                position: None,
            };
            assert_eq!(geometry.sane(), None, "{geometry:?}");
        }
    }

    #[test]
    fn a_kept_geometry_reads_back_and_a_damaged_one_is_passed_over() {
        let dir = std::env::temp_dir().join(format!(
            "symbios-canvas-window-state-{}",
            std::process::id()
        ));
        let path = dir.join("symbios-canvas").join("window.json");
        let geometry = Geometry {
            width: 1500.0,
            height: 900.0,
            position: Some([40, -12]),
        };
        save(&path, geometry).unwrap();
        assert_eq!(load(&path), Some(geometry));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"position\""), "{text}");
        assert!(
            text.contains(&format!("\"format\": {}", crate::format::FORMAT)),
            "{text}"
        );

        // A later build's extra key is passed over, and a size without a place, or a format, reads without one.
        fs::write(&path, r#"{"width": 800, "height": 600, "maximized": true}"#).unwrap();
        assert_eq!(
            load(&path),
            Some(Geometry {
                width: 800.0,
                height: 600.0,
                position: None
            })
        );

        let newer = format!(
            r#"{{"format": {}, "width": 800, "height": 600}}"#,
            crate::format::FORMAT + 1
        );
        for damaged in [
            "",
            "{",
            r#"{"width": 800}"#,
            r#"{"width": 10, "height": 10}"#,
            &newer,
        ] {
            fs::write(&path, damaged).unwrap();
            assert_eq!(load(&path), None, "{damaged}");
            // A damaged file is written anew as the app ends; one of a newer format is left as it is.
            let remembered = remembered(Some(path.clone()));
            assert_eq!(remembered.geometry, Geometry::DEFAULT, "{damaged}");
            assert_eq!(remembered.path.is_none(), damaged == newer, "{damaged}");
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(load(&path), None);
        let remembered = remembered(Some(path.clone()));
        assert_eq!(remembered.path, Some(path));
        assert_eq!(remembered.geometry, Geometry::DEFAULT);
    }

    /// The first run on the desktop lost the geometry: the save ran in `Last` before Bevy's exit systems, which
    /// wrote the app's exit after it, in the app's last frame.
    #[test]
    fn the_geometry_is_kept_when_the_app_ends_in_bevys_exit_systems() {
        let dir =
            std::env::temp_dir().join(format!("symbios-canvas-window-exit-{}", std::process::id()));
        let path = dir.join("window.json");
        let geometry = Geometry {
            width: 1000.0,
            height: 700.0,
            position: None,
        };
        let mut app = App::new();
        app.add_message::<WindowResized>()
            .add_message::<WindowMoved>()
            .insert_resource(Remembered {
                path: Some(path.clone()),
                geometry,
            })
            .add_plugins(plugin)
            // The window closing, as Bevy ends the app for it.
            .add_systems(
                Last,
                (|mut exit: MessageWriter<AppExit>| {
                    exit.write(AppExit::Success);
                })
                .in_set(ExitSystems),
            );
        app.update();
        assert_eq!(load(&path), Some(geometry));
        fs::remove_dir_all(&dir).unwrap();
    }
}
