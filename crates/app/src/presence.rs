//! Is the person there (canvas #21): what the canvas's window knows of its person, which `status` reports in `window`
//! ([`window_status`]), so that an agent can judge whether a board will be seen now. The mirror of [`crate::heard`],
//! which shows the person whether an agent listens.
//!
//! Only the window's own input is read, nothing outside the canvas, and none of it is kept on disk. The person used
//! the window when they pressed a key or a mouse button in it, turned the wheel over it, touched it, made a gesture on
//! a touchpad over it, wrote through an input method in it, or moved the pointer over it ([`notice`]). None of these
//! counts: a key or a button released, since Bevy makes up the releases of the keys still held when the window loses
//! the focus; the pointer arriving over a window that came up under it, since Bevy gives the first move after the
//! pointer entered no `delta`; the window gaining or losing the focus, which the person need not have done; the
//! mouse's own motion, which the device reports wherever the pointer is; and anything the stand-in does, which has a
//! page of its own and never reaches the window. One move the person did not make is not told apart: the desktop
//! moving the pointer itself, as KWin does when a screen goes, onto the window it was over. It is rare.
//!
//! The keyboard focus is where the person's keys go, and says no more: the desktop may give it to the window once,
//! when it opens (docs/plan.md, "Quiet when idle"), with nobody at the desk. So the focus with no use since the canvas
//! started says nothing of the person.
//!
//! Whether the person can see the window is known only in part ([`visible`]). While the windowing system says it is
//! fully covered, as X11 and macOS can, it does not, whatever has the focus or the pointer. Else while it has the
//! keyboard focus, or the pointer is over it, it shows: a windowing system sends the pointer to a window only where it
//! shows. Else nothing tells: Wayland tells a window neither that it is covered nor that it is minimized (winit 0.30),
//! so there a window the person is not in is neither seen nor unseen.

use bevy::input::ButtonState;
use bevy::prelude::*;
use bevy::window::{Ime, PrimaryWindow, WindowEvent};
use symbios_canvas_protocol::{Front, WindowStatus};

use crate::tabs::Tabs;

/// What the window has noticed of its person ([`notice`]). Only the canvas with a window has it.
#[derive(Resource, Debug, Default)]
pub struct Presence {
    /// When the person last used the window, in seconds since the Unix epoch, to the millisecond; none when they have
    /// not since the canvas started.
    last_input: Option<f64>,
    /// Whether the windowing system last said the window is fully covered; none when it has not said.
    occluded: Option<bool>,
}

/// Notices the person's use of the window, in each frame the window's events wake ([`notice`]). For the canvas with a
/// window only: one without a window reports none in its status.
pub fn plugin(app: &mut App) {
    app.init_resource::<Presence>()
        .add_systems(PreUpdate, notice);
}

/// Notes the time now as the person's last use of the window when one of the window's events of this frame was a use
/// of it, and what the windowing system last said of the window being covered ([`Presence`]). It asks for no frame of
/// its own: the events woke this one.
fn notice(mut presence: ResMut<Presence>, mut events: MessageReader<WindowEvent>) {
    let mut used = false;
    for event in events.read() {
        match event {
            WindowEvent::KeyboardInput(key) => used |= key.state == ButtonState::Pressed,
            WindowEvent::MouseButtonInput(button) => used |= button.state == ButtonState::Pressed,
            WindowEvent::CursorMoved(moved) => {
                used |= moved.delta.is_some_and(|delta| delta != Vec2::ZERO);
            }
            WindowEvent::Ime(Ime::Preedit { value, .. }) => used |= !value.is_empty(),
            WindowEvent::MouseWheel(_)
            | WindowEvent::TouchInput(_)
            | WindowEvent::PinchGesture(_)
            | WindowEvent::RotationGesture(_)
            | WindowEvent::DoubleTapGesture(_)
            | WindowEvent::PanGesture(_)
            | WindowEvent::Ime(Ime::Commit { .. }) => used = true,
            WindowEvent::WindowOccluded(occluded) => presence.occluded = Some(occluded.occluded),
            _ => {}
        }
    }
    if used {
        presence.last_input = Some(crate::events::now());
    }
}

/// What `status` reports in `window` (canvas #21): whether the window has the keyboard focus, whether the person can
/// see it ([`visible`]), when they last used it, the board in front, and the board the full view shows (canvas #52);
/// none when the canvas has no window.
pub fn window_status(world: &mut World) -> Option<WindowStatus> {
    let presence = world.get_resource::<Presence>()?;
    let (last_input, occluded) = (presence.last_input, presence.occluded);
    let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let (focused, pointer) = windows.iter(world).next().map_or((false, false), |window| {
        (window.focused, window.physical_cursor_position().is_some())
    });
    let tabs = world.get_resource::<Tabs>();
    let named = |tab: &crate::tabs::Tab| Front {
        session: tab.session.clone(),
        board: tab.board.clone(),
    };
    Some(WindowStatus {
        focused,
        visible: visible(focused, pointer, occluded),
        last_input,
        front: tabs.and_then(Tabs::front_tab).map(named),
        full: tabs.and_then(Tabs::full_tab).map(named),
    })
}

/// Whether the person can see the window, as far as the canvas can tell: it does not while the windowing system says
/// it is fully covered, which a window kept above it or a screen locker covers whatever has the focus; else it shows
/// while it has the keyboard focus or the `pointer` is over it; else nothing tells.
fn visible(focused: bool, pointer: bool, occluded: Option<bool>) -> Option<bool> {
    if occluded == Some(true) {
        Some(false)
    } else if focused || pointer {
        Some(true)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use bevy::input::keyboard::{Key, KeyboardFocusLost, KeyboardInput};
    use bevy::input::mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel};
    use bevy::input::touch::TouchPhase;
    use bevy::math::DVec2;
    use bevy::window::{CursorMoved, WindowFocused, WindowOccluded};
    use symbios_canvas_protocol::Id;

    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_message::<WindowEvent>().add_plugins(plugin);
        app
    }

    /// The window's events of one frame, then the frame.
    fn frame(app: &mut App, events: Vec<WindowEvent>) {
        for event in events {
            app.world_mut().write_message(event);
        }
        app.update();
    }

    fn presence(app: &App) -> (Option<f64>, Option<bool>) {
        let presence = app.world().resource::<Presence>();
        (presence.last_input, presence.occluded)
    }

    fn key(state: ButtonState) -> WindowEvent {
        WindowEvent::KeyboardInput(KeyboardInput {
            key_code: KeyCode::Enter,
            logical_key: Key::Enter,
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        })
    }

    fn button(state: ButtonState) -> WindowEvent {
        WindowEvent::MouseButtonInput(MouseButtonInput {
            button: MouseButton::Left,
            state,
            window: Entity::PLACEHOLDER,
        })
    }

    fn moved(delta: Option<Vec2>) -> WindowEvent {
        WindowEvent::CursorMoved(CursorMoved {
            window: Entity::PLACEHOLDER,
            position: Vec2::new(40.0, 30.0),
            delta,
        })
    }

    fn occluded(occluded: bool) -> WindowEvent {
        WindowEvent::WindowOccluded(WindowOccluded {
            window: Entity::PLACEHOLDER,
            occluded,
        })
    }

    #[test]
    fn a_press_a_turn_of_the_wheel_or_a_move_of_the_pointer_over_the_window_is_a_use_of_it() {
        let wheel = WindowEvent::MouseWheel(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: -1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        let written = WindowEvent::Ime(Ime::Commit {
            window: Entity::PLACEHOLDER,
            value: "é".to_owned(),
        });
        for used in [
            key(ButtonState::Pressed),
            button(ButtonState::Pressed),
            wheel,
            moved(Some(Vec2::new(3.0, 0.0))),
            written,
        ] {
            let mut app = app();
            let before = crate::events::now();
            frame(&mut app, vec![used.clone()]);
            let (last_input, _) = presence(&app);
            let at = last_input.unwrap_or_else(|| panic!("{used:?} is a use of the window"));
            assert!(
                at >= before && at <= crate::events::now(),
                "noted at the time now"
            );
        }
    }

    #[test]
    fn a_release_the_pointer_arriving_the_focus_changing_and_the_mouse_device_moving_are_no_use_of_the_window()
     {
        let mut app = app();
        frame(
            &mut app,
            vec![
                key(ButtonState::Released),
                button(ButtonState::Released),
                moved(None),
                moved(Some(Vec2::ZERO)),
                WindowEvent::WindowFocused(WindowFocused {
                    window: Entity::PLACEHOLDER,
                    focused: true,
                }),
                WindowEvent::WindowFocused(WindowFocused {
                    window: Entity::PLACEHOLDER,
                    focused: false,
                }),
                WindowEvent::KeyboardFocusLost(KeyboardFocusLost),
                // The device's own motion, which it reports wherever the pointer is, over other windows too.
                WindowEvent::MouseMotion(MouseMotion {
                    delta: Vec2::new(5.0, 2.0),
                }),
                WindowEvent::Ime(Ime::Preedit {
                    window: Entity::PLACEHOLDER,
                    value: String::new(),
                    cursor: None,
                }),
            ],
        );
        assert_eq!(presence(&app), (None, None));
        // A use in a later frame is noted, and a frame with none after it leaves it as it was.
        frame(&mut app, vec![key(ButtonState::Pressed)]);
        let (noted, _) = presence(&app);
        assert!(noted.is_some());
        frame(&mut app, vec![key(ButtonState::Released)]);
        assert_eq!(presence(&app).0, noted);
    }

    #[test]
    fn what_the_windowing_system_last_said_of_the_window_being_covered_is_kept_and_is_no_use() {
        let mut app = app();
        frame(&mut app, vec![occluded(false), occluded(true)]);
        assert_eq!(presence(&app), (None, Some(true)));
        frame(&mut app, vec![occluded(false)]);
        assert_eq!(presence(&app), (None, Some(false)));
    }

    #[test]
    fn the_window_does_not_show_while_covered_shows_while_focused_or_under_the_pointer_and_else_nothing_tells()
     {
        // Covered, as the windowing system says: whatever has the focus or the pointer, as a screen locker covers it.
        for (focused, pointer) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(visible(focused, pointer, Some(true)), Some(false));
        }
        for occluded in [None, Some(false)] {
            assert_eq!(visible(true, false, occluded), Some(true));
            assert_eq!(visible(false, true, occluded), Some(true));
        }
        // Wayland says nothing, and X11 saying that a window is not covered does not say the person sees it.
        assert_eq!(visible(false, false, None), None);
        assert_eq!(visible(false, false, Some(false)), None);
    }

    #[test]
    fn status_reports_no_window_without_one_and_with_one_its_focus_its_pointer_and_the_board_in_front()
     {
        let mut world = World::new();
        assert_eq!(window_status(&mut world), None, "a canvas without a window");

        world.insert_resource(Presence {
            last_input: Some(1_765_400_020.25),
            occluded: Some(true),
        });
        let window = world
            .spawn((
                Window {
                    focused: false,
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        assert_eq!(
            window_status(&mut world),
            Some(WindowStatus {
                focused: false,
                visible: Some(false),
                last_input: Some(1_765_400_020.25),
                front: None,
                full: None,
            }),
            "covered, and no board in front"
        );

        let mut tabs = Tabs::default();
        tabs.put(&id("s1"), &id("plan"), "Plan", 1);
        tabs.put(&id("s2"), &id("other"), "Other", 1);
        world.insert_resource(tabs);
        // Uncovered again, as the windowing system says.
        world.resource_mut::<Presence>().occluded = Some(false);
        world
            .get_mut::<Window>(window)
            .unwrap()
            .set_physical_cursor_position(Some(DVec2::new(10.0, 10.0)));
        let under_the_pointer = window_status(&mut world).unwrap();
        assert_eq!(under_the_pointer.visible, Some(true));
        assert!(!under_the_pointer.focused);
        assert_eq!(
            under_the_pointer.front,
            Some(Front {
                session: id("s1"),
                board: id("plan"),
            }),
            "the first tab stays in front"
        );

        let mut shown = world.get_mut::<Window>(window).unwrap();
        shown.set_physical_cursor_position(None);
        shown.focused = true;
        let focused = window_status(&mut world).unwrap();
        assert!(focused.focused);
        assert_eq!(focused.visible, Some(true));

        world.resource_mut::<Presence>().occluded = Some(true);
        let covered = window_status(&mut world).unwrap();
        assert!(covered.focused, "the focus stays where it was");
        assert_eq!(
            covered.visible,
            Some(false),
            "covered, whatever has the focus"
        );
        assert_eq!(covered.full, None, "the window shows its tabs");

        // The full view shows the board in front (canvas #52), and the status names it until it ends.
        assert!(world.resource_mut::<Tabs>().set_full(true));
        let full = window_status(&mut world).unwrap();
        assert_eq!(
            full.full,
            Some(Front {
                session: id("s1"),
                board: id("plan"),
            })
        );
        assert_eq!(full.full, full.front);
        world.resource_mut::<Tabs>().show(&id("s2"), &id("other"));
        assert_eq!(
            window_status(&mut world).unwrap().full,
            Some(Front {
                session: id("s2"),
                board: id("other"),
            }),
            "another board brought to the front shows in it"
        );
        world.resource_mut::<Tabs>().set_full(false);
        assert_eq!(window_status(&mut world).unwrap().full, None);
    }
}
