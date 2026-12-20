//! Words the person copies out of the canvas (canvas #101): what they marked with the pointer on a board, in a chat
//! or in a field goes to the clipboard with Ctrl+C, and Ctrl+X cuts it out of a field as well.
//!
//! egui marks the words and makes the text; an integration carries the two ends: it tells a pass that the person
//! asked for a copy, and it takes the text egui hands out after the pass to the clipboard. bevy_egui has both in
//! its `manage_clipboard` feature, which the canvas builds without: that feature's Ctrl+V types the clipboard's text
//! into the page, and Ctrl+V is the canvas's own, with which the person hands the agent what the clipboard holds
//! (canvas #81, [`crate::handed`]). So the canvas carries both ends itself. [`keys`] tells a pass of the person's
//! Ctrl+C as egui's `Copy` event and of their Ctrl+X as its `Cut` event, which the labels with marked words and the
//! field that has the keyboard read as they are drawn. [`take`] takes the text egui hands out with the frame's
//! output and writes it to the clipboard.
//!
//! The clipboard is written as it is read: through a Wayland compositor's data-control protocol ([`Wayland`]),
//! which needs no window, no focus and no serial of the key pressed. The text stays the clipboard's while the canvas
//! runs and nothing else is copied; a clipboard manager, as a desktop has one, keeps it past the canvas. A compositor
//! without the protocol, and X11, take none, and the window's line says so ([`Handing::copied`]). Writing waits for
//! the compositor alone, never for another program, so it is done in the frame: 9 ms, measured once in a debug
//! build against a KWin of its own.
//!
//! Ctrl+C and Ctrl+X are the canvas's own keys: no board binds them
//! ([`symbios_canvas_protocol::action::CANVAS_COPY_KEYS`]).

use bevy::prelude::{Changed, Query, ResMut, With};
use bevy_egui::{EguiOutput, PrimaryEguiContext, egui};

use crate::handed::Handing;

/// Tells the pass of `ctx` what the person asked of the words they marked: egui's `Copy` event for a Ctrl+C in the
/// pass's input, and its `Cut` event for a Ctrl+X, each pressed rather than repeated as it is held, with neither Alt
/// nor Shift. Called as the pass begins, before a label or a field is drawn, as each reads the event when it is
/// drawn. An input that holds one of the two events already, as an integration with a clipboard of its own gives it,
/// gets none added.
pub fn keys(ctx: &egui::Context) {
    let asked: Vec<egui::Event> = ctx.input(|input| {
        if input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy | egui::Event::Cut))
        {
            return Vec::new();
        }
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.command && !modifiers.alt && !modifiers.shift => match key {
                    egui::Key::C => Some(egui::Event::Copy),
                    egui::Key::X => Some(egui::Event::Cut),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    });
    if !asked.is_empty() {
        ctx.input_mut(|input| input.events.extend(asked));
    }
}

/// The text `output` hands out for the clipboard: that of its last copy that is not empty, as a clipboard holds one.
pub fn text(output: &egui::PlatformOutput) -> Option<&str> {
    output
        .commands
        .iter()
        .rev()
        .find_map(|command| match command {
            egui::OutputCommand::CopyText(text) if !text.is_empty() => Some(text.as_str()),
            _ => None,
        })
}

/// The output of the window's page, in a frame whose pass gave a new one: an output that stays from an earlier
/// frame, as it does when a frame runs no pass, is not read again.
pub type PageOutput<'w, 's> =
    Query<'w, 's, &'static EguiOutput, (With<PrimaryEguiContext>, Changed<EguiOutput>)>;

/// Writes the text egui handed out in this frame's pass of the window's page to the clipboard, and says in the
/// window's line how that went ([`Handing::copied`]). It runs after bevy_egui processed the pass's output, in
/// `PostUpdate`.
pub fn take(page: PageOutput, handing: ResMut<Handing>) {
    take_to(&Wayland, &page, handing);
}

/// What [`take`] does, with `clipboard` as the clipboard.
fn take_to(clipboard: &dyn Clipboard, page: &PageOutput, mut handing: ResMut<Handing>) {
    for output in page {
        // The resource is changed in a frame that copies alone.
        if let Some(text) = text(&output.platform_output) {
            handing.copied(clipboard.write(text).map(|()| text.chars().count()));
        }
    }
}

/// The clipboard, as a copy writes it.
trait Clipboard {
    /// Makes `text` the clipboard's text.
    fn write(&self, text: &str) -> Result<(), String>;
}

/// The clipboard of the Wayland session, written through the compositor's data-control protocol, on a connection of
/// its own, as [`crate::handed`] reads it. The text is offered under the common names of plain text, and a thread of
/// `wl-clipboard-rs` gives it to whoever asks, until the clipboard holds something else.
struct Wayland;

impl Clipboard for Wayland {
    fn write(&self, text: &str) -> Result<(), String> {
        use wl_clipboard_rs::copy::{MimeType, Options, Source};
        Options::new()
            .copy(Source::Bytes(text.as_bytes().into()), MimeType::Text)
            .map_err(|error| {
                format!(
                    "the clipboard cannot be written here, as Ctrl+C needs a Wayland compositor with the \
                     data-control protocol: {error}"
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use bevy::prelude::{App, PostUpdate};
    use symbios_canvas_protocol::MAX_STORE_BYTES;

    use super::*;
    use crate::control::Waker;
    use crate::control::tests::TestDir;
    use crate::store::Store;

    /// Ctrl as the window gives it, which is egui's `command` as well where Ctrl is the key of commands.
    const CTRL: egui::Modifiers = egui::Modifiers {
        ctrl: true,
        command: true,
        ..egui::Modifiers::NONE
    };

    /// The key `key` going down, or up, with `modifiers` held.
    fn key(key: egui::Key, modifiers: egui::Modifiers, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    /// What a pass of `ctx` with `events` as its input holds of egui's `Copy` and `Cut` events once [`keys`] told
    /// it.
    fn told_in(ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<egui::Event> {
        ctx.begin_pass(egui::RawInput {
            events,
            ..egui::RawInput::default()
        });
        keys(ctx);
        let told = ctx.input(|input| {
            input
                .events
                .iter()
                .filter(|event| matches!(event, egui::Event::Copy | egui::Event::Cut))
                .cloned()
                .collect()
        });
        ctx.end_pass().textures_delta.clear();
        told
    }

    /// [`told_in`] a window that saw no key before.
    fn told(events: Vec<egui::Event>) -> Vec<egui::Event> {
        told_in(&egui::Context::default(), events)
    }

    #[test]
    fn ctrl_c_is_a_copy_and_ctrl_x_a_cut_once_for_a_press() {
        assert_eq!(
            told(vec![key(egui::Key::C, CTRL, true)]),
            [egui::Event::Copy]
        );
        assert_eq!(
            told(vec![key(egui::Key::X, CTRL, true)]),
            [egui::Event::Cut]
        );
        // Neither the key alone, nor with Shift or Alt as well, nor another key with Ctrl.
        for (pressed, modifiers) in [
            (egui::Key::C, egui::Modifiers::NONE),
            (egui::Key::C, CTRL | egui::Modifiers::SHIFT),
            (egui::Key::X, CTRL | egui::Modifiers::ALT),
            (egui::Key::V, CTRL),
            (egui::Key::A, CTRL),
        ] {
            assert_eq!(
                told(vec![key(pressed, modifiers, true)]),
                [],
                "{pressed:?} {modifiers:?}"
            );
        }
        // A key held down comes again and again as pressed, which egui counts as repeats: one copy for the press,
        // none for a repeat, none for the release, and one again for the next press.
        let ctx = egui::Context::default();
        let down = || vec![key(egui::Key::C, CTRL, true)];
        assert_eq!(told_in(&ctx, down()), [egui::Event::Copy]);
        assert_eq!(told_in(&ctx, down()), []);
        assert_eq!(told_in(&ctx, vec![key(egui::Key::C, CTRL, false)]), []);
        assert_eq!(told_in(&ctx, down()), [egui::Event::Copy]);
        // An input that holds the event already gets none added.
        assert_eq!(
            told(vec![key(egui::Key::C, CTRL, true), egui::Event::Copy]),
            [egui::Event::Copy]
        );
    }

    #[test]
    fn the_text_of_an_output_is_its_last_copy_that_is_not_empty() {
        let output = |texts: &[&str]| egui::PlatformOutput {
            commands: texts
                .iter()
                .map(|text| egui::OutputCommand::CopyText((*text).to_owned()))
                .collect(),
            ..egui::PlatformOutput::default()
        };
        assert_eq!(text(&output(&[])), None);
        assert_eq!(text(&output(&[""])), None);
        assert_eq!(text(&output(&["one", "two", ""])), Some("two"));
    }

    /// A clipboard that notes each text written to it, and takes none while `refuses` says why.
    #[derive(Clone, Default)]
    struct Noted {
        written: Arc<Mutex<Vec<String>>>,
        refuses: Option<&'static str>,
    }

    impl Clipboard for Noted {
        fn write(&self, text: &str) -> Result<(), String> {
            match self.refuses {
                Some(why) => Err(why.to_owned()),
                None => {
                    self.written.lock().unwrap().push(text.to_owned());
                    Ok(())
                }
            }
        }
    }

    /// An app with the window's page, whose frames take what the page's output copies to `clipboard`; and the page.
    fn app_copying_to(dir: &TestDir, clipboard: Noted) -> (App, bevy::prelude::Entity) {
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let mut app = App::new();
        app.insert_resource(Handing::new(store, Waker::Headless(mpsc::channel().0)))
            .add_systems(
                PostUpdate,
                move |page: PageOutput, handing: ResMut<Handing>| {
                    take_to(&clipboard, &page, handing);
                },
            );
        let page = app
            .world_mut()
            .spawn((EguiOutput::default(), PrimaryEguiContext))
            .id();
        (app, page)
    }

    /// Gives the page of `app` the output of a pass that copied `texts`.
    fn pass_copying(app: &mut App, page: bevy::prelude::Entity, texts: &[&str]) {
        let mut output = app.world_mut().get_mut::<EguiOutput>(page).unwrap();
        output.platform_output = egui::PlatformOutput {
            commands: texts
                .iter()
                .map(|text| egui::OutputCommand::CopyText((*text).to_owned()))
                .collect(),
            ..egui::PlatformOutput::default()
        };
    }

    #[test]
    fn a_pass_that_copied_writes_the_clipboard_once_and_the_line_says_so() {
        let dir = TestDir::new("copied-take");
        let clipboard = Noted::default();
        let (mut app, page) = app_copying_to(&dir, clipboard.clone());
        let line = |app: &App| {
            app.world()
                .resource::<Handing>()
                .notice(Instant::now())
                .map(str::to_owned)
        };
        // A frame whose pass copied nothing writes nothing and says nothing.
        app.update();
        pass_copying(&mut app, page, &[]);
        app.update();
        assert_eq!(*clipboard.written.lock().unwrap(), [""; 0]);
        assert_eq!(line(&app), None);

        pass_copying(&mut app, page, &["kquitapp6 plasmashell"]);
        app.update();
        assert_eq!(
            *clipboard.written.lock().unwrap(),
            ["kquitapp6 plasmashell"]
        );
        assert_eq!(line(&app).as_deref(), Some("Copied 21 characters"));
        // The frames after it, which run no pass or one that copies nothing, write it no second time.
        app.update();
        app.update();
        assert_eq!(clipboard.written.lock().unwrap().len(), 1);

        // Characters are counted, not bytes, and one is one.
        pass_copying(&mut app, page, &["é"]);
        app.update();
        assert_eq!(line(&app).as_deref(), Some("Copied 1 character"));
        assert_eq!(clipboard.written.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_clipboard_that_takes_none_is_said_in_the_line() {
        let dir = TestDir::new("copied-refused");
        let clipboard = Noted {
            refuses: Some("no compositor answers"),
            ..Noted::default()
        };
        let (mut app, page) = app_copying_to(&dir, clipboard.clone());
        pass_copying(&mut app, page, &["words"]);
        app.update();
        assert_eq!(*clipboard.written.lock().unwrap(), [""; 0]);
        assert_eq!(
            app.world().resource::<Handing>().notice(Instant::now()),
            Some("Not copied: no compositor answers")
        );
    }

    /// The clipboard of the Wayland session this test runs in, written and read back. It replaces what the person's
    /// clipboard holds, so it runs only when asked for by name, and then in a session of its own:
    /// `cargo test -p symbios-canvas the_wayland_clipboard -- --ignored`.
    #[test]
    #[ignore = "writes the clipboard of the Wayland session it runs in"]
    fn the_wayland_clipboard_holds_what_was_written_to_it() {
        use std::io::Read as _;
        use wl_clipboard_rs::paste::{ClipboardType, MimeType, Seat, get_contents};

        let text = "copied out of the canvas: é, 34 %";
        let started = Instant::now();
        Wayland.write(text).unwrap();
        let wrote_in = started.elapsed();
        let (mut pipe, _) =
            get_contents(ClipboardType::Regular, Seat::Unspecified, MimeType::Text).unwrap();
        let mut read = String::new();
        pipe.read_to_string(&mut read).unwrap();
        assert_eq!(read, text);
        println!("written in {wrote_in:?}");
    }
}
