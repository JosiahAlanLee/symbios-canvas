//! symbios-canvas: a canvas that stays open on a person's desktop, which AI agents fill through the `canvas`
//! command line (docs/plan.md).
//!
//! One window that draws a frame only on the person's input, a window event or a call on its control socket
//! ([`control`]), never asks for the keyboard focus, and remembers its size. Each board gets a tab, marked while an
//! agent has changed it since the person last looked. The boards, their items, their revisions and the values of their
//! state are kept in the canvas's data directory, and come back when it starts again; the events of each session, such
//! as a button pressed, in its state directory ([`events`]), which an agent reads or waits for. It speaks the protocol
//! of `symbios-canvas-protocol`.
//!
//! With `CANVAS_HEADLESS=1` in its environment it runs without a window, for tests: it answers on its socket, draws
//! nothing, and sleeps between calls as the window does. With `CANVAS_HEADLESS=render` it runs without a window too,
//! but renders off screen and so takes snapshots, for tests that look at pixels: on a GPU, or on a software renderer
//! such as Mesa's lavapipe where there is none ([`Mode`]). Either takes input in the person's place, the stand-in
//! ([`stand_in`]), which the canvas with a window refuses.

mod actions;
mod alarm;
mod boards;
mod chimes;
mod clock;
mod clocks;
mod collect;
mod control;
mod controls;
mod copied;
mod curation;
mod draw;
mod events;
mod feeds;
mod format;
mod full;
mod grown;
mod handed;
mod heard;
mod items;
mod markdown;
mod notes;
mod persist;
mod picks;
mod presence;
mod rating;
mod search;
mod shown;
mod snapshot;
mod sound;
mod stand_in;
mod store;
mod styled;
mod tabs;
mod ui;
mod views;
mod window_state;

use std::ffi::OsString;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bevy::app::{PluginsState, TaskPoolPlugin, TerminalCtrlCHandlerPlugin};
use bevy::asset::{AssetMetaCheck, AssetPlugin};
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::pipelined_rendering::PipelinedRenderingPlugin;
use bevy::render::view::Msaa;
use bevy::window::{ExitCondition, ExitSystems, WindowFocused};
use bevy::winit::{UpdateMode, WinitPlugin, WinitSettings};
use bevy_egui::{
    EguiGlobalSettings, EguiInput, EguiInputSet, EguiPlugin, EguiPostUpdateSet, EguiPreUpdateSet,
    EguiPrimaryContextPass, PrimaryEguiContext,
};
use symbios_canvas_protocol::{
    MAX_STORE_BYTES, PROTOCOL_VERSION, SoundSettings, data_dir, socket_path, state_dir,
};

use crate::boards::Boards;
use crate::store::Store;
use crate::tabs::Tabs;

fn main() -> AppExit {
    let env = |name: &str| std::env::var_os(name);
    let socket = match socket_path(env) {
        Ok(socket) => socket,
        Err(failure) => return refuse(&format!("{}; {}", failure.message, failure.hint)),
    };
    // Before any window, so that a canvas refused here never shows one.
    let (hold, listener) = match control::open(&socket, control::LOCK_WAIT) {
        Ok(opened) => opened,
        Err(message) => return refuse(&message),
    };
    let Some(data) = data_dir(env) else {
        return refuse(
            "there is no place for the canvas's boards: neither XDG_DATA_HOME nor HOME is set to an absolute path",
        );
    };
    // The boards' lock comes before the store, so that one canvas at a time uses this data directory, the store in
    // it included, whatever socket it answers on.
    let disk = match persist::Disk::open(&data.join("boards"), control::LOCK_WAIT) {
        Ok(disk) => disk,
        Err(message) => return refuse(&message),
    };
    // With the lock taken, and before anything in the directory is read or written: a build never goes on from data
    // a newer build wrote (canvas #74).
    if let Err(message) = format::check_dir(&data, "data") {
        return refuse(&message);
    }
    // The events' lock too, so that one canvas at a time writes the events of this state directory; none without
    // one, as the events are then kept in memory only. Its format is checked once the lock is taken, before anything
    // in it is touched, as the data's is.
    let events = match state_dir(env).map(|state| {
        events::EventLog::open_checked(state.join("events"), control::LOCK_WAIT, || {
            format::check_dir(&state, "state")
        })
    }) {
        Some(Ok(events)) => Some(events),
        Some(Err(message)) => return refuse(&message),
        None => None,
    };
    let store = match Store::open(&data.join("store"), MAX_STORE_BYTES) {
        Ok(store) => store,
        Err(message) => return refuse(&message),
    };
    let mut app = App::new();
    let mode = mode(env);
    if mode.takes_stand_in() {
        app.init_resource::<stand_in::StandIn>();
    }
    let waker = match mode {
        Mode::Window => match with_window(&mut app, env, &store) {
            Ok(waker) => waker,
            Err(message) => return refuse(&message),
        },
        Mode::Headless => without_window(&mut app, false, &store),
        Mode::Rendering => match snapshot::WindowlessSize::of_env(env) {
            Ok(size) => without_window(app.insert_resource(size), true, &store),
            Err(message) => return refuse(&message),
        },
    };
    // Once the log is set up, so that a revision passed over as the boards load is said in it.
    let mut boards = match Boards::open(disk) {
        Ok(boards) => boards,
        Err(message) => return refuse(&message),
    };
    // From here on each revision written keeps what it names from the collector, which runs a while after the start,
    // off every frame (canvas #33).
    let collecting = collect::Collecting::default();
    if let Some(dir) = boards.collect_with(store.clone()) {
        collect::start(
            &dir,
            events.as_ref().and_then(events::EventLog::dir),
            store.clone(),
            collect::Times::from_env(),
            collecting.clone(),
        );
    }
    app.insert_resource(collecting);
    // What the settings file allows of sound, read once as the canvas starts (canvas #30), and the chimes it turns on
    // (canvas #31); and what plays the boards' sounds and the chimes: the sound device, opened at the first play the
    // canvas allows, or, on a canvas started for tests, nothing aloud.
    let settings_file = sound::settings_path(env);
    let (settings, chimes_on) = match &settings_file {
        Some(path) => {
            let (settings, why) = sound::read_settings(path);
            if let Some(why) = why {
                warn!("{why}; sound is allowed board by board, as the person allows it");
            }
            let (on, passed_over) = chimes::read_chimes(path);
            for why in passed_over {
                warn!("{why}");
            }
            (settings, on)
        }
        None => (SoundSettings::BoardByBoard, Vec::new()),
    };
    let output: Box<dyn sound::Output> = match mode {
        Mode::Window => Box::new(sound::Device::new(store.clone(), waker.clone())),
        Mode::Headless | Mode::Rendering => Box::new(sound::Silent::default()),
    };
    boards.use_sounds(sound::Sounds::new(output, settings));
    // And the time after which an unpinned board left unused is archived, which the "Boards" menu sets (canvas #33).
    app.insert_resource(curation::ArchiveAfter::read(settings_file.clone()));
    boards.sounds.chimes = chimes::Chimes::new(&chimes_on, settings_file);
    // One pool grows the scenes' Symbios content and bakes the synths' notes (M6), made here so that both share it.
    let grower = grown::Grower::default();
    boards.sounds.synths.use_grower(grower.clone());
    app.insert_resource(grower);
    let events = events.unwrap_or_else(|| {
        warn!(
            "there is no place for the events: neither XDG_STATE_HOME nor HOME is set to an absolute path; they are \
             kept in memory only until the canvas ends"
        );
        events::EventLog::default()
    });
    let mut tabs = Tabs::default();
    // An archived board has no tab (canvas #33).
    for board in boards.all().iter().filter(|board| !board.shelf.archived) {
        tabs.restore(&board.session, &board.id, &board.title, board.revision);
    }
    info!("{} boards kept from the last run", boards.count());
    // The boards, their events, their tabs and the store of what they show, which calls change in either mode; and
    // the values of the boards' state that wait to be kept on disk, and what each session's agent was given, written
    // at the end of a frame, and in the app's last frame after Bevy's exit systems, which end the app when its window
    // closes. The cues the boards' clocks passed run first in each frame, before its calls and its input, and the
    // next cue wakes the canvas once the frame has changed what it changes (canvas #49). So do the sounds that end,
    // and the next end wakes it (canvas #30). At the end of each frame, before the wakes, the plays of the cues ahead
    // are placed on the sound device at their beats (canvas #55), and the next to place wakes it as a cue does.
    app.insert_resource(boards)
        .insert_resource(events)
        .insert_resource(tabs)
        .insert_resource(store.clone())
        .insert_resource(waker.clone())
        .init_resource::<clocks::Cueing>()
        .add_systems(First, (sound::tick, clocks::run_cues).chain())
        .add_systems(
            Last,
            (
                boards::keep_values,
                events::keep_read,
                clocks::place_cues
                    .before(clocks::wake_for_cues)
                    .before(sound::wake_for_sounds),
                clocks::wake_for_cues,
                sound::wake_for_sounds,
            )
                .after(ExitSystems),
        );
    let connections = match control::serve(&mut app, &socket, listener, waker, store) {
        Ok(connections) => connections,
        Err(message) => return refuse(&message),
    };
    let exit = app.run();
    // The answers still on their way go out first, the one to a `stop` among them. The boards' lock went with the
    // app, which its runner owned, as its loop ended; the socket goes before its lock, so that the next canvas finds
    // neither.
    if !connections.settle(control::SETTLE_WITHIN) {
        warn!("the canvas ends with a connection it did not finish serving");
    }
    drop(hold);
    exit
}

/// Says why the canvas will not start, on stderr, which `canvas start` keeps in its log, and ends it.
fn refuse(message: &str) -> AppExit {
    eprintln!("symbios-canvas: {message}");
    AppExit::error()
}

/// How the canvas runs, as `CANVAS_HEADLESS` says ([`mode`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// With its window: the person's canvas. `CANVAS_HEADLESS` unset, or set to anything but the values below.
    Window,
    /// Without a window or a renderer, for tests: `CANVAS_HEADLESS=1`.
    Headless,
    /// Without a window, rendering off screen so that it takes snapshots, for tests that look at pixels:
    /// `CANVAS_HEADLESS=render`.
    Rendering,
}

impl Mode {
    /// Whether a canvas of the mode takes input in the person's place, the stand-in: only one started for tests, as
    /// the person's input is the person's.
    fn takes_stand_in(self) -> bool {
        match self {
            Self::Window => false,
            Self::Headless | Self::Rendering => true,
        }
    }
}

/// The mode `CANVAS_HEADLESS` asks for.
fn mode(env: impl Fn(&str) -> Option<OsString>) -> Mode {
    match env("CANVAS_HEADLESS") {
        Some(value) if value == "1" => Mode::Headless,
        Some(value) if value == "render" => Mode::Rendering,
        _ => Mode::Window,
    }
}

/// The canvas with its window: the person's view of the boards, whose contents a loader reads from `store`.
fn with_window(
    app: &mut App,
    env: impl Fn(&str) -> Option<OsString>,
    store: &Store,
) -> Result<control::Waker, String> {
    let remembered = window_state::remembered(state_dir(env).map(|dir| dir.join("window.json")));
    let geometry = remembered.geometry;
    // The canvas's store serves the models of its scenes, read before the asset plugin starts (canvas #22).
    views::register_source(app, store);
    app.insert_resource(WinitSettings {
        focused_mode: quiet(),
        unfocused_mode: quiet(),
    })
    .add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(geometry.window()),
                ..default()
            })
            .set(assets())
            // Each frame is rendered as it is computed, and not while the next one is (canvas #99): with Bevy's
            // pipelined rendering a frame reads its input, then waits for the frame before to be rendered, a whole
            // frame of the display, before it is rendered itself. That is a frame between the person's input and
            // the picture, wherever frames follow one another: while a clock runs, a slider is dragged, a view
            // turned. The price: a frame is computed and rendered one after the other, so both must fit in a frame
            // of the display, and a call or a cue that comes while a frame waits for the display waits with it.
            .disable::<PipelinedRenderingPlugin>(),
    )
    .add_plugins(EguiPlugin::default())
    .insert_resource(remembered)
    .insert_resource(Frames {
        drawn: 0,
        since: Instant::now(),
    })
    .add_systems(Startup, (say_versions, spawn_camera))
    // The pointer brought to a changed zoom before the frame's moves and presses reach egui (canvas #52).
    .add_systems(
        PreUpdate,
        full::pointer_follows_zoom
            .after(bevy_egui::input::read_egui_zoom_factor_system)
            .before(EguiInputSet::FocusContext),
    )
    // egui's clock read as the frame's input reaches it, so that a press after a rest is a click (canvas #92).
    .add_plugins(clock_for_egui)
    // egui's held keys kept those the person holds: none stays down that was let go while another window had the
    // keyboard, or under another name than it went down with (canvas #97).
    .add_plugins(held_keys_for_egui)
    // The keys the frame's input pressed and let go, held and let go for the frame's cues, which run before its pass
    // finds them (canvas #99).
    .add_plugins(keys_before_cues)
    .add_systems(EguiPrimaryContextPass, ui::draw)
    .add_plugins((
        window_state::plugin,
        snapshot::plugin,
        presence::plugin,
        views::plugin,
    ))
    .add_systems(Update, say_focus)
    .add_systems(Last, draw_while_clocks_run)
    // After Bevy's exit systems, which end the app in `Last` when its window closes, so that the last frame is
    // counted and said.
    .add_systems(Last, (count_frames, say_frames).chain().after(ExitSystems));
    let waker = control::Waker::window(app);
    // What the person hands over (canvas #81): a drop where the window system tells the window of one, and what a
    // thread read of the clipboard or of the files, taken before the frame's input reaches egui, so that a text a
    // field takes is typed into it in that frame.
    app.insert_resource(handed::Handing::new(store.clone(), waker.clone()))
        .add_systems(First, handed::take_done)
        .add_systems(Update, handed::take_drops)
        // What the person copies out (canvas #101): the text egui hands out with the pass's output goes to the
        // clipboard once bevy_egui has processed that output.
        .add_systems(
            PostUpdate,
            copied::take.after(EguiPostUpdateSet::ProcessOutput),
        );
    let link = app.world_mut().resource_mut::<views::Views>().link(true);
    app.insert_resource(shown::Loader::start(store.clone(), waker.clone())?.with_views(link))
        .init_resource::<shown::Shown>();
    Ok(waker)
}

/// The canvas without a window, for tests: the socket, the log and Ctrl+C, and a loop that sleeps until something
/// wakes it ([`run_headless`]). One that `renders` has the window's renderer and egui too, without winit, which only a
/// window needs: it draws nothing of its own, and takes snapshots as the canvas with a window takes them
/// ([`snapshot`]), each in its own egui context.
fn without_window(app: &mut App, renders: bool, store: &Store) -> control::Waker {
    let (wake, wakes) = mpsc::channel();
    let ctrl_c = wake.clone();
    TerminalCtrlCHandlerPlugin::register_exit_handler(move || {
        // INTENTIONAL: a loop that has ended needs no waking.
        let _ = ctrl_c.send(());
    });
    if renders {
        views::register_source(app, store);
        app.add_plugins(
            DefaultPlugins
                .set(assets())
                .set(WindowPlugin {
                    primary_window: None,
                    // With no window, the default would end the app at its first frame.
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                // A pipeline is compiled in the frame that first needs it, before that frame renders. egui draws
                // nothing while its pipeline is being compiled, and without a window no display paces the frames:
                // a picture's few settled frames could pass, and the picture be read back empty, while a software
                // renderer still compiled.
                .set(RenderPlugin {
                    synchronous_pipeline_compilation: true,
                    ..default()
                })
                // As the window renders: each frame as it is computed (canvas #99).
                .disable::<PipelinedRenderingPlugin>()
                .disable::<WinitPlugin>(),
        )
        .add_plugins(EguiPlugin::default())
        // Only a picture's camera has an egui context, made with it; none is the primary.
        .insert_resource(EguiGlobalSettings {
            auto_create_primary_context: false,
            ..default()
        })
        .add_plugins((snapshot::plugin, views::plugin))
        // Its frames counted and said as the window's are, so that a test can see it rest (canvas #22).
        .insert_resource(Frames {
            drawn: 0,
            since: Instant::now(),
        })
        .add_systems(Last, (count_frames, say_frames).chain().after(ExitSystems));
    } else {
        app.add_plugins((
            TaskPoolPlugin::default(),
            LogPlugin::default(),
            TerminalCtrlCHandlerPlugin,
        ));
    }
    app.add_systems(Startup, say_versions)
        .set_runner(move |app| run_headless(app, &wakes));
    control::Waker::Headless(wake)
}

/// The headless canvas's loop: a frame, then sleep until something wakes it, as the window's loop sleeps until an
/// event: a call, Ctrl+C, and in a canvas that renders a picture under way, frame after frame, and the loaders of what
/// it shows. Wake-ups that come during a frame make one more frame between them.
fn run_headless(mut app: App, wakes: &mpsc::Receiver<()>) -> AppExit {
    // As Bevy's own runners do: plugins that build their parts in the background finish first.
    if app.plugins_state() != PluginsState::Cleaned {
        while app.plugins_state() == PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
    }
    loop {
        app.update();
        if let Some(exit) = app.should_exit() {
            return exit;
        }
        if wakes.recv().is_err() {
            error!("nothing can wake the headless canvas any more; it ends");
            return AppExit::error();
        }
        while wakes.try_recv().is_ok() {}
    }
}

/// How the window's loop waits between frames: for the person's input in the window, a window event or a wake-up,
/// with no timer of its own, so that an idle canvas draws nothing (docs/plan.md, "Quiet when idle"). Device events,
/// such as the mouse moving over other windows, do not wake it.
fn quiet() -> UpdateMode {
    UpdateMode::reactive_low_power(Duration::MAX)
}

/// How the window's loop waits between frames while a clock of the board in front runs: then it draws every frame,
/// in Bevy's continuous mode, so that the clock moves on screen. While none does but its 3D views are busy, a model
/// loading or a pipeline compiling, it draws a frame every [`views::BUSY_FRAME`], as neither wakes it by itself
/// (canvas #22). Otherwise it is [`quiet`] again. A clock that runs on a board behind draws nothing: its cues wake
/// the canvas as they come ([`clocks::wake_for_cues`]).
fn update_mode(front_clock_runs: bool, views_busy: bool) -> UpdateMode {
    if front_clock_runs {
        UpdateMode::Continuous
    } else if views_busy {
        UpdateMode::reactive_low_power(views::BUSY_FRAME)
    } else {
        quiet()
    }
}

/// What Bevy's asset plugin reads: no meta file beside an asset, as the store holds none, and each model is loaded
/// with settings of the canvas's own ([`views`]).
fn assets() -> AssetPlugin {
    AssetPlugin {
        meta_check: AssetMetaCheck::Never,
        ..default()
    }
}

/// Has the window draw every frame while a clock of the board in front runs, and wait quietly again once none does
/// ([`update_mode`]): Bevy reads its settings again after each frame.
fn draw_while_clocks_run(
    boards: Res<Boards>,
    tabs: Res<Tabs>,
    views: Res<views::Views>,
    mut settings: ResMut<WinitSettings>,
) {
    let runs = tabs
        .front_tab()
        .is_some_and(|tab| boards.runs_a_clock(&tab.session, &tab.board));
    let mode = update_mode(runs, views.busy());
    if settings.focused_mode != mode || settings.unfocused_mode != mode {
        debug!(
            "the window {}",
            if runs {
                "draws every frame while a clock of the board in front runs"
            } else if views.busy() {
                "draws a frame every 16 ms while its 3D views are busy"
            } else {
                "waits quietly again"
            }
        );
        settings.focused_mode = mode;
        settings.unfocused_mode = mode;
    }
}

/// Logs the app's version and the protocol version it speaks, so that the log says which build is running.
fn say_versions() {
    info!(
        "symbios-canvas {}, protocol {PROTOCOL_VERSION}",
        env!("CARGO_PKG_VERSION")
    );
}

/// Logs, at `debug` level, each time the window gains or loses the keyboard focus, so that the log shows whether
/// it ever took the focus without the person (docs/plan.md, "Quiet when idle").
fn say_focus(mut focus: MessageReader<WindowFocused>) {
    for event in focus.read() {
        debug!(
            "the window {} the keyboard focus",
            if event.focused { "has" } else { "lost" }
        );
    }
}

/// Gives the window's egui context, the one that takes the person's input, the time as the frame's input reaches it,
/// in seconds since the app started. bevy_egui gives it Bevy's real time, which is when the frame before ended, as
/// the renderer sent it; the window draws only when something happens ([`quiet`]), so after a rest that is when the
/// rest began. egui took a press read then as held since, and takes no click from a press held longer than 0.8 s: a
/// click on a button the pointer had rested over was lost, and one soon after it was taken (canvas #92). A picture's
/// context takes no input and draws a transition as it ends: it keeps Bevy's time.
fn egui_reads_the_clock(
    time: Res<Time<Real>>,
    mut inputs: Query<&mut EguiInput, With<PrimaryEguiContext>>,
) {
    let now = time.startup().elapsed().as_secs_f64();
    for mut input in &mut inputs {
        input.time = Some(now);
    }
}

/// Has the window's egui context read the clock ([`egui_reads_the_clock`]) in `PreUpdate`, after bevy_egui has
/// written the frame's input and before egui runs on it.
fn clock_for_egui(app: &mut App) {
    app.add_systems(
        PreUpdate,
        egui_reads_the_clock
            .after(EguiPreUpdateSet::ProcessInput)
            .before(EguiPreUpdateSet::BeginPass),
    );
}

/// The name egui has for the key of `key`, as bevy_egui gives it to egui: by the character the key makes, and by its
/// place on the keyboard where that character has no name.
fn egui_key_of(key: &KeyboardInput) -> Option<bevy_egui::egui::Key> {
    use bevy_egui::helpers::{bevy_to_egui_key, bevy_to_egui_physical_key};

    bevy_to_egui_key(&key.logical_key).or_else(|| bevy_to_egui_physical_key(&key.key_code))
}

/// Takes the keys the frame's input pressed and let go into what the person holds on the board in front, before the
/// frame's cues run (canvas #99). The window's pass says which keys are held ([`controls::Controls::hold_keys`]), but
/// it runs late in a frame and the cues early ([`clocks::run_cues`]): a cue read the keys of the pass before, a
/// frame between a key and what a clock makes of it, as it goes down and as it is let go. So the frame's key events
/// are read here first, under the names bevy_egui gives egui for them ([`egui_key_of`]), which are those the pass
/// finds:
///
/// - A key that goes down is held at once, where the last pass took held keys
///   ([`boards::Boards::keys_ahead`]): on the board in front, its page live, no widget at the keyboard, neither Ctrl
///   nor Alt down. A repeat of a key held down changes nothing.
/// - A key let go is let go at once.
/// - With Ctrl or Alt down once the frame's events are read, every key is let go, and none pressed counts until a
///   pass says so again; one pressed and let go between two frames changes nothing, as the pass never sees it down.
///   The window losing the keyboard lets every key go.
///
/// The pass of the same frame then says what is held, as every pass does, and where the two differ the pass is right
/// and the cues of that one frame read wrongly. They differ where the page stops taking held keys between the pass
/// before and this one, which this step cannot know: a key pressed in the frame a field takes the keyboard, or after
/// a pass in which a menu opened or another tab was picked; and where a key is let go under another name than it
/// went down with, which egui learns of in this frame ([`egui_holds_the_keys_the_person_holds`]). And a key counts a
/// frame later, as before this step, where the page begins to take held keys: in the frame after Ctrl or Alt is let
/// go, or a field gives the keyboard back, or the board comes to the front.
fn keys_held_before_the_cues(
    mut keys: MessageReader<KeyboardInput>,
    mut focus: MessageReader<WindowFocused>,
    mut boards: ResMut<Boards>,
) {
    // Every one is read, so that none is left for the next frame.
    let left = focus.read().filter(|event| !event.focused).count() > 0;
    if keys.is_empty() && !left {
        // The boards are left as they are, and not marked as changed.
        return;
    }
    // Whether Ctrl, and Alt, is down once the events are read, where one of them says.
    let (mut ctrl, mut alt) = (None, None);
    for key in keys.read() {
        let pressed = key.state.is_pressed();
        match key.logical_key {
            Key::Control => ctrl = Some(pressed),
            Key::Alt => alt = Some(pressed),
            _ => {
                let Some(name) = egui_key_of(key) else {
                    continue;
                };
                let name = format!("{name:?}");
                if !pressed {
                    boards.release_ahead(&name);
                } else if !key.repeat {
                    boards.press_ahead(&name);
                }
            }
        }
    }
    if ctrl == Some(true) || alt == Some(true) {
        boards.let_go_ahead(true);
    } else if left {
        boards.let_go_ahead(false);
    }
}

/// Takes the frame's keys before its cues run ([`keys_held_before_the_cues`]): in `First`, ahead of
/// [`clocks::run_cues`].
fn keys_before_cues(app: &mut App) {
    app.add_systems(First, keys_held_before_the_cues.before(clocks::run_cues));
}

/// Keeps the keys egui holds down in the window's context those the person holds (canvas #97), which a board's
/// `held` reads. egui holds a key down by its name, from a press of that name to a release of it, and two things
/// would leave one down that the person let go:
///
/// - The window loses the keyboard with a key down. bevy_winit lets every key go itself then, but a frame later,
///   when one comes, and not at all where the keyboard goes and comes back between two frames; and bevy_egui tells
///   egui nothing of the focus. So egui is told here, in the frame the keyboard goes, and lets go of every key and
///   modifier at once.
/// - A key is let go under another name than it went down with. bevy_egui names a key by the character it makes, so
///   that one key has two names where Shift or AltGr makes another character of it, as `Num1` and `Exclamationmark`,
///   and for some characters it has no name, and passes no release on. So each key is followed here by its place on
///   the keyboard, its key code, with the names it went down with, a repeat under another name adding one. As it is
///   let go, a release of each of those names that its own release does not carry goes into the frame's input,
///   unless another key still holds that name down.
///
/// Until a key is let go nothing is added, so that a key held down stays one press to egui, whatever Shift does
/// meanwhile.
fn egui_holds_the_keys_the_person_holds(
    mut down: Local<std::collections::HashMap<KeyCode, Vec<bevy_egui::egui::Key>>>,
    mut keys: MessageReader<KeyboardInput>,
    mut focus: MessageReader<WindowFocused>,
    modifiers: Res<bevy_egui::input::ModifierKeysState>,
    mut inputs: Query<&mut EguiInput, With<PrimaryEguiContext>>,
) {
    use bevy_egui::egui;

    // The names to let go, of the keys let go in this frame.
    let mut let_go: Vec<egui::Key> = Vec::new();
    for key in keys.read() {
        // The name bevy_egui gave egui for it, when it gave one.
        let named = egui_key_of(key);
        if key.state.is_pressed() {
            if let Some(named) = named {
                let names = down.entry(key.key_code).or_default();
                if !names.contains(&named) {
                    names.push(named);
                }
            }
        } else if let Some(names) = down.remove(&key.key_code) {
            for name in names {
                if Some(name) != named && !let_go.contains(&name) {
                    let_go.push(name);
                }
            }
        }
    }
    // Every one is read, so that none is left for the next frame.
    let left = focus.read().filter(|event| !event.focused).count() > 0;
    if left {
        // egui lets go of every key, and those bevy_winit lets go a frame later find none.
        down.clear();
    } else {
        let_go.retain(|name| !down.values().any(|names| names.contains(name)));
    }
    if !left && let_go.is_empty() {
        // The input is left as it is, and not marked as changed.
        return;
    }
    for mut input in &mut inputs {
        if left {
            input.events.push(egui::Event::WindowFocused(false));
            continue;
        }
        let modifiers = modifiers.to_egui_modifiers();
        input
            .events
            .extend(let_go.iter().map(|name| egui::Event::Key {
                key: *name,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            }));
    }
}

/// Keeps the keys egui holds down in the window's context those the person holds
/// ([`egui_holds_the_keys_the_person_holds`]) in `PreUpdate`, after bevy_egui has written the frame's input and
/// before egui runs on it.
fn held_keys_for_egui(app: &mut App) {
    app.add_systems(
        PreUpdate,
        egui_holds_the_keys_the_person_holds
            .after(EguiPreUpdateSet::ProcessInput)
            .before(EguiPreUpdateSet::BeginPass),
    );
}

/// The camera the canvas's panels are drawn through. It draws only egui, which draws one sample a pixel whatever the
/// camera's multisampling, so it has none: a texture of four samples a pixel would only be cleared and resolved, and,
/// while pictures are taken and the camera draws only every so often, made again each time (canvas #91).
fn spawn_camera(mut commands: Commands) {
    commands.spawn((Camera2d, Msaa::Off));
}

/// How many frames the app has drawn since it started, which it says when it ends: the measure of "quiet when
/// idle".
#[derive(Resource)]
struct Frames {
    drawn: u64,
    since: Instant,
}

/// Counts the frame, and at `trace` level logs it, so that `RUST_LOG=symbios_canvas=trace` shows when each frame
/// was drawn.
fn count_frames(mut frames: ResMut<Frames>) {
    frames.drawn += 1;
    trace!("frame {}", frames.drawn);
}

fn say_frames(mut exits: MessageReader<AppExit>, frames: Res<Frames>) {
    if exits.read().next().is_some() {
        info!(
            "drew {} frames in {:.0} s",
            frames.drawn,
            frames.since.elapsed().as_secs_f64()
        );
    }
}

#[cfg(test)]
mod tests {
    use bevy::input::keyboard::Key as Logical;

    use super::*;

    #[test]
    fn only_a_canvas_started_for_tests_takes_stand_in_input() {
        let with = |value: &'static str| {
            move |name: &str| (name == "CANVAS_HEADLESS").then(|| OsString::from(value))
        };
        assert_eq!(mode(|_| None), Mode::Window);
        assert_eq!(mode(with("1")), Mode::Headless);
        assert_eq!(mode(with("render")), Mode::Rendering);
        assert_eq!(mode(with("yes")), Mode::Window);
        assert_eq!(mode(with("")), Mode::Window);
        assert!(!Mode::Window.takes_stand_in());
        assert!(Mode::Headless.takes_stand_in());
        assert!(Mode::Rendering.takes_stand_in());
    }

    #[test]
    fn the_window_draws_every_frame_only_while_a_clock_of_the_board_in_front_runs() {
        assert_eq!(update_mode(true, false), UpdateMode::Continuous);
        assert_eq!(update_mode(true, true), UpdateMode::Continuous);
        assert_eq!(update_mode(false, false), quiet());
        assert_ne!(update_mode(false, false), UpdateMode::Continuous);
    }

    #[test]
    fn the_window_draws_a_frame_every_16_ms_while_its_views_are_busy_and_no_clock_runs() {
        assert_eq!(
            update_mode(false, true),
            UpdateMode::reactive_low_power(Duration::from_millis(16))
        );
        // The window's settings follow the views as each frame ends.
        for (busy, mode) in [
            (
                true,
                UpdateMode::reactive_low_power(Duration::from_millis(16)),
            ),
            (false, quiet()),
        ] {
            let mut world = World::new();
            world.insert_resource(Boards::default());
            world.insert_resource(Tabs::default());
            world.insert_resource(views::Views::busy_as(busy));
            world.insert_resource(WinitSettings::game());
            bevy::ecs::system::RunSystemOnce::run_system_once(&mut world, draw_while_clocks_run)
                .unwrap();
            let settings = world.resource::<WinitSettings>();
            assert_eq!(
                (settings.focused_mode, settings.unfocused_mode),
                (mode, mode),
                "busy {busy}"
            );
        }
    }

    /// The window's egui context, with bevy_egui's writing of a frame's input in its sets and, when `clock`, the
    /// canvas's reading of the clock as the window's app has it ([`clock_for_egui`]), in an app that started a minute
    /// ago: the app, the context, egui's context and when the app started.
    fn clock_app(clock: bool) -> (App, Entity, bevy_egui::egui::Context, Instant) {
        use bevy_egui::EguiContext;
        use bevy_egui::input::{
            EguiFileDragAndDropMessage, EguiInputEvent, ModifierKeysState, WindowToEguiContextMap,
            write_egui_input_system,
        };

        let started = Instant::now() - Duration::from_secs(60);
        let mut app = App::new();
        app.add_message::<EguiInputEvent>()
            .add_message::<EguiFileDragAndDropMessage>()
            .init_resource::<ModifierKeysState>()
            .init_resource::<WindowToEguiContextMap>()
            .insert_resource(Time::<Real>::new(started))
            .configure_sets(
                PreUpdate,
                (EguiPreUpdateSet::ProcessInput, EguiPreUpdateSet::BeginPass).chain(),
            )
            .add_systems(
                PreUpdate,
                write_egui_input_system
                    .in_set(EguiInputSet::WriteEguiEvents)
                    .in_set(EguiPreUpdateSet::ProcessInput),
            );
        if clock {
            app.add_plugins(clock_for_egui);
        }
        let context = app
            .world_mut()
            .spawn((PrimaryEguiContext, Camera::default()))
            .id();
        let ctx = app
            .world_mut()
            .get_mut::<EguiContext>(context)
            .unwrap()
            .get_mut()
            .clone();
        (app, context, ctx, started)
    }

    #[test]
    fn a_click_on_a_button_the_pointer_rested_over_is_taken() {
        use bevy_egui::egui;
        use bevy_egui::input::EguiInputEvent;

        /// One frame of the window: Bevy stamps it `stamp` seconds after the app started, which is when the frame
        /// before ended, the `events` reach egui through bevy_egui, and egui draws a button. Where the button is, and
        /// whether it was clicked.
        fn frame(
            (app, context, ctx, started): &mut (App, Entity, egui::Context, Instant),
            stamp: f64,
            events: Vec<egui::Event>,
        ) -> (egui::Pos2, bool) {
            app.world_mut()
                .resource_mut::<Time<Real>>()
                .update_with_instant(*started + Duration::from_secs_f64(stamp));
            for event in events {
                app.world_mut().write_message(EguiInputEvent {
                    context: *context,
                    event,
                });
            }
            app.update();
            let input = app
                .world_mut()
                .get_mut::<EguiInput>(*context)
                .unwrap()
                .take();
            let mut button = None;
            let mut output = ctx.run_ui(input, |ui| {
                let response = ui.button("Next");
                button = Some((response.rect.center(), response.clicked()));
            });
            output.textures_delta.clear();
            button.expect("the button drawn")
        }
        let button = |pressed: bool, pos: egui::Pos2| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // The pointer comes to rest over the button, the person reads for 10 s and clicks. The window draws nothing
        // while they read, so the frame that reads the press is stamped with when the frame before ended, as the rest
        // began, and the frame that reads the release, 10 s later. egui takes no click from a press held longer than
        // 5 s here, in place of its 0.8 s, so that a slow test machine, whose real time between the press and the
        // release the canvas's clock reads, cannot make it a long press.
        let clicked = |clock: bool| {
            let mut app = clock_app(clock);
            app.2
                .options_mut(|options| options.input_options.max_click_duration = 5.0);
            let (at, _) = frame(&mut app, 50.0, Vec::new());
            frame(&mut app, 50.01, vec![egui::Event::PointerMoved(at)]);
            frame(&mut app, 50.02, vec![button(true, at)]);
            frame(&mut app, 60.02, vec![button(false, at)]).1
        };
        assert!(clicked(true));
        // Without the canvas's clock egui takes the press as held for the whole rest, and no click.
        assert!(!clicked(false));
    }

    /// One frame of the window, in which the `events` reach egui through bevy_egui, and the window loses the keyboard
    /// when `leaves`: the keys egui holds down after it, in the order of their names.
    fn keys_after(
        (app, context, ctx, _): &mut (App, Entity, bevy_egui::egui::Context, Instant),
        events: Vec<bevy_egui::egui::Event>,
        leaves: bool,
    ) -> Vec<bevy_egui::egui::Key> {
        use bevy_egui::input::EguiInputEvent;

        for event in events {
            app.world_mut().write_message(EguiInputEvent {
                context: *context,
                event,
            });
        }
        if leaves {
            app.world_mut().write_message(WindowFocused {
                window: *context,
                focused: false,
            });
        }
        app.update();
        let input = app
            .world_mut()
            .get_mut::<EguiInput>(*context)
            .unwrap()
            .take();
        let mut output = ctx.run_ui(input, |_| {});
        output.textures_delta.clear();
        let mut down: Vec<bevy_egui::egui::Key> =
            ctx.input(|input| input.keys_down.iter().copied().collect());
        // By their names, in one order whatever the set's.
        down.sort_by_key(|key| format!("{key:?}"));
        down
    }

    /// A key event as bevy_egui writes one: the key by the character it makes, and where it is on the keyboard.
    fn key_event(
        key: bevy_egui::egui::Key,
        place: Option<bevy_egui::egui::Key>,
        pressed: bool,
    ) -> bevy_egui::egui::Event {
        bevy_egui::egui::Event::Key {
            key,
            physical_key: place,
            pressed,
            repeat: false,
            modifiers: bevy_egui::egui::Modifiers::NONE,
        }
    }

    /// The window's egui context as [`clock_app`] has it, in an app that hears of the keyboard's keys and of the
    /// window's focus, and, when `keeps`, keeps egui's held keys those the person holds ([`held_keys_for_egui`]).
    fn keys_app(keeps: bool) -> (App, Entity, bevy_egui::egui::Context, Instant) {
        let mut app = clock_app(true);
        app.0
            .add_message::<WindowFocused>()
            .add_message::<KeyboardInput>();
        if keeps {
            app.0.add_plugins(held_keys_for_egui);
        }
        app
    }

    /// One frame of the window in which the keyboard's `keys` reach it, each its key code, the key by the character
    /// it makes, and whether it went down, and in which the window loses the keyboard when `leaves`: the keys egui
    /// holds down after it ([`keys_after`]). Each reaches egui as bevy_egui passes it on: under the name of its
    /// character, or of its place where the character has none, and not at all where neither has one.
    fn keyboard_after(
        app: &mut (App, Entity, bevy_egui::egui::Context, Instant),
        keys: &[(KeyCode, Logical, bool)],
        leaves: bool,
    ) -> Vec<bevy_egui::egui::Key> {
        use bevy::input::ButtonState;
        use bevy_egui::helpers::{bevy_to_egui_key, bevy_to_egui_physical_key};

        let mut events = Vec::new();
        for (code, logical, pressed) in keys {
            let place = bevy_to_egui_physical_key(code);
            if let Some(key) = bevy_to_egui_key(logical).or(place) {
                events.push(key_event(key, place, *pressed));
            }
            let window = app.1;
            app.0.world_mut().write_message(KeyboardInput {
                key_code: *code,
                logical_key: logical.clone(),
                state: if *pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
                text: None,
                repeat: false,
                window,
            });
        }
        keys_after(app, events, leaves)
    }

    /// The key that makes the character `makes`.
    fn makes(makes: &str) -> Logical {
        Logical::Character(makes.into())
    }

    #[test]
    fn a_key_held_as_the_window_loses_the_keyboard_is_let_go_in_egui() {
        use bevy_egui::egui::Key;

        let w = |pressed: bool| (KeyCode::KeyW, makes("w"), pressed);
        let held = |keeps: bool| {
            let mut app = keys_app(keeps);
            assert_eq!(keyboard_after(&mut app, &[w(true)], false), [Key::W]);
            assert_eq!(keyboard_after(&mut app, &[], false), [Key::W], "held");
            // The window loses the keyboard with the key down.
            let after = keyboard_after(&mut app, &[], true);
            // bevy_winit lets the key go a frame later, which finds nothing to let go; back in the window, a key
            // pressed is held as any is.
            assert_eq!(keyboard_after(&mut app, &[w(false)], false), []);
            assert_eq!(keyboard_after(&mut app, &[w(true)], false), [Key::W]);
            assert_eq!(keyboard_after(&mut app, &[w(false)], false), []);
            after
        };
        assert_eq!(held(true), []);
        // Without it egui holds the key down until bevy_winit's release, a frame later, when one comes.
        assert_eq!(held(false), [Key::W]);
    }

    #[test]
    fn a_key_let_go_under_another_name_than_it_went_down_with_is_let_go_in_egui_under_each_of_its_names()
     {
        use bevy_egui::egui::Key;

        // The key of 1, which makes "!" with Shift; the key of 2 beside it; the 1 and the 4 of the number pad, the
        // 4 an arrow while NumLock is off; and the key of the quote, whose character with Shift, the double quote,
        // egui has no name for, nor bevy_egui one for its place.
        let one = |pressed: bool| (KeyCode::Digit1, makes("1"), pressed);
        let bang = |pressed: bool| (KeyCode::Digit1, makes("!"), pressed);
        let two = |pressed: bool| (KeyCode::Digit2, makes("2"), pressed);
        let four = |pressed: bool| (KeyCode::Digit4, makes("4"), pressed);
        let pad_one = |pressed: bool| (KeyCode::Numpad1, makes("1"), pressed);
        let pad_left = |pressed: bool| (KeyCode::Numpad4, Logical::ArrowLeft, pressed);
        let quote = |pressed: bool| (KeyCode::Quote, makes("'"), pressed);
        let double_quote = |pressed: bool| (KeyCode::Quote, makes("\""), pressed);
        let held = |keeps: bool| {
            let mut app = keys_app(keeps);
            let mut frame =
                |keys: &[(KeyCode, Logical, bool)]| keyboard_after(&mut app, keys, false);
            vec![
                // Pressed without Shift, and let go with it; the key beside it is held on.
                frame(&[one(true), two(true)]),
                frame(&[bang(false)]),
                frame(&[two(false)]),
                // Pressed with Shift, and let go without it.
                frame(&[bang(true)]),
                frame(&[one(false)]),
                // Held while Shift goes down and comes up: its repeats come under the other name and then under
                // its own again, and nothing is let go meanwhile, so that it stays one press; let go, both names go.
                frame(&[one(true)]),
                frame(&[bang(true)]),
                frame(&[one(true)]),
                frame(&[one(false)]),
                // A key whose release has no name at all.
                frame(&[quote(true)]),
                frame(&[double_quote(false)]),
                // Two keys that bevy_egui gives one place, each under its own name: one let go leaves the other.
                frame(&[pad_left(true), four(true)]),
                frame(&[four(false)]),
                frame(&[pad_left(false)]),
                // Two keys down under one name: the one let go under another name leaves it to the other.
                frame(&[one(true), pad_one(true)]),
                frame(&[bang(false)]),
                frame(&[pad_one(false)]),
                // Let go and pressed again within one frame, it is down.
                frame(&[one(true)]),
                frame(&[bang(false), one(true)]),
                frame(&[one(false)]),
            ]
        };
        let none: Vec<Key> = Vec::new();
        assert_eq!(
            held(true),
            [
                vec![Key::Num1, Key::Num2],
                vec![Key::Num2],
                none.clone(),
                vec![Key::Exclamationmark],
                none.clone(),
                vec![Key::Num1],
                vec![Key::Exclamationmark, Key::Num1],
                vec![Key::Exclamationmark, Key::Num1],
                none.clone(),
                vec![Key::Quote],
                none.clone(),
                vec![Key::ArrowLeft, Key::Num4],
                vec![Key::ArrowLeft],
                none.clone(),
                vec![Key::Num1],
                vec![Key::Num1],
                none.clone(),
                vec![Key::Num1],
                vec![Key::Num1],
                none.clone(),
            ]
        );
        // Without it egui holds a key down under each name it went down with and was not let go under.
        let without = held(false);
        assert_eq!(without[1], [Key::Num1, Key::Num2]);
        assert_eq!(without[4], [Key::Exclamationmark]);
        assert_eq!(without[8], [Key::Exclamationmark]);
        assert_eq!(without[10], [Key::Exclamationmark, Key::Quote]);
        assert_eq!(without[19], [Key::Quote]);
    }

    /// An app of the two systems that matter to a key a clock's cue reads (canvas #99): the frame's keys taken
    /// before the cues, when `ahead`, as the window has them ([`keys_before_cues`]), and the cues. Its board `walk` of
    /// the session `s1` counts its cues in `n`, sixty-four of them a second, and in `x` those that found `W` held;
    /// its page takes held keys, as a pass of the window found.
    fn cue_app(ahead: bool) -> App {
        use symbios_canvas_protocol::{Id, Keys, Transport};

        use crate::boards::Document;

        let id = |name: &str| Id::new(name).unwrap();
        let (s1, walk) = (id("s1"), id("walk"));
        let cue = serde_json::json!({"every": 0.015625, "do": [{"set": {
            "n": {"add": [{"value": "n"}, 1]},
            "x": {"add": [{"value": "x"}, {"choose": [{"held": "W"}, 1, 0]}]},
        }}]});
        let mut boards = Boards::default();
        boards
            .apply(
                &s1,
                &walk,
                Document {
                    title: "Walk".into(),
                    items: Vec::new(),
                    layout: None,
                    state: serde_json::from_value(serde_json::json!({"n": 0, "x": 0})).unwrap(),
                    keys: Keys::default(),
                    when: Vec::new(),
                    clocks: serde_json::from_value(
                        serde_json::json!({"walk": {"tempo": 60, "cues": [cue]}}),
                    )
                    .unwrap(),
                    tracks: Vec::new(),
                    transitions: Vec::new(),
                },
                false,
            )
            .unwrap();
        boards
            .move_clock(
                &s1,
                &walk,
                &walk,
                None,
                Some(Transport::Play),
                Instant::now(),
            )
            .unwrap();
        boards.keys_ahead(Some((&s1, &walk, false)));
        let mut app = App::new();
        app.add_message::<WindowFocused>()
            .add_message::<KeyboardInput>()
            .insert_resource(boards)
            .insert_resource(events::EventLog::default())
            .add_systems(First, clocks::run_cues);
        if ahead {
            app.add_plugins(keys_before_cues);
        }
        app
    }

    /// The cues the board of [`cue_app`] has run, and those of them that found `W` held.
    fn cues_run(app: &App) -> (f64, f64) {
        use symbios_canvas_protocol::{Id, StateValue};

        let id = |name: &str| Id::new(name).unwrap();
        let read = app
            .world()
            .resource::<Boards>()
            .state(&id("s1"), &id("walk"), &[])
            .unwrap();
        let number = |name: &str| match read.state[&id(name)] {
            StateValue::Number(number) => number,
            ref other => panic!("{other:?}"),
        };
        (number("n"), number("x"))
    }

    /// One frame of [`cue_app`], a sixteenth of a second after the one before, so that cues are due in it, in which
    /// `keys` reach the window, each its key code, the key by what it makes, and whether it went down, and in which
    /// the window loses the keyboard when `leaves`: whether its cues found `W` held, every one of them `Some(true)`,
    /// none `Some(false)`, and None where some did and some did not. At least one cue runs in it.
    fn cues_found_held(
        app: &mut App,
        keys: &[(KeyCode, Logical, bool)],
        leaves: bool,
    ) -> Option<bool> {
        use bevy::input::ButtonState;

        let window = Entity::PLACEHOLDER;
        for (code, logical, pressed) in keys {
            app.world_mut().write_message(KeyboardInput {
                key_code: *code,
                logical_key: logical.clone(),
                state: if *pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
                text: None,
                repeat: false,
                window,
            });
        }
        if leaves {
            app.world_mut().write_message(WindowFocused {
                window,
                focused: false,
            });
        }
        let (cues_before, held_before) = cues_run(app);
        std::thread::sleep(Duration::from_millis(62));
        app.update();
        let (cues, held) = cues_run(app);
        let (cues, held) = (cues - cues_before, held - held_before);
        assert!(cues >= 1.0, "a cue ran in the frame: {cues}");
        if held == cues {
            Some(true)
        } else if held == 0.0 {
            Some(false)
        } else {
            None
        }
    }

    #[test]
    fn a_key_that_goes_down_or_up_before_a_frame_is_held_or_let_go_for_every_cue_of_that_frame() {
        let w = |pressed: bool| (KeyCode::KeyW, makes("w"), pressed);
        let (all, none) = (Some(true), Some(false));
        // Without the step, a cue reads what the last pass found: nothing, as no pass runs here.
        let mut before = cue_app(false);
        assert_eq!(cues_found_held(&mut before, &[w(true)], false), none);
        assert_eq!(cues_found_held(&mut before, &[], false), none);

        // With it, as the window has it: every cue of the frame the key went down before finds it held, and of
        // the frames after it.
        let mut app = cue_app(true);
        assert_eq!(
            cues_found_held(&mut app, &[], false),
            none,
            "no key is down"
        );
        assert_eq!(cues_found_held(&mut app, &[w(true)], false), all);
        assert_eq!(cues_found_held(&mut app, &[], false), all);
        // And none of the frame it was let go before.
        assert_eq!(cues_found_held(&mut app, &[w(false)], false), none);
        assert_eq!(cues_found_held(&mut app, &[], false), none);
        // Pressed and let go between two frames, it was held in none; let go and pressed, in every one.
        assert_eq!(cues_found_held(&mut app, &[w(true), w(false)], false), none);
        assert_eq!(cues_found_held(&mut app, &[w(true)], false), all);
        assert_eq!(cues_found_held(&mut app, &[w(false), w(true)], false), all);
    }

    #[test]
    fn a_key_counts_ahead_of_the_pass_only_where_the_last_pass_took_held_keys() {
        use symbios_canvas_protocol::Id;

        let id = |name: &str| Id::new(name).unwrap();
        let w = |pressed: bool| (KeyCode::KeyW, makes("w"), pressed);
        let ctrl = |pressed: bool| (KeyCode::ControlLeft, Logical::Control, pressed);
        let alt = |pressed: bool| (KeyCode::AltLeft, Logical::Alt, pressed);
        let (all, none) = (Some(true), Some(false));
        // What a pass of the window says of the page: whether it takes held keys.
        let takes = |app: &mut App, takes: bool| {
            let (s1, walk) = (id("s1"), id("walk"));
            app.world_mut()
                .resource_mut::<Boards>()
                .keys_ahead(takes.then_some((&s1, &walk, false)));
        };

        // The page took none as the last pass found it: a widget had the keyboard, or Ctrl or Alt was down.
        let mut app = cue_app(true);
        takes(&mut app, false);
        assert_eq!(cues_found_held(&mut app, &[w(true)], false), none);
        assert_eq!(cues_found_held(&mut app, &[w(false)], false), none);

        for modifier in [ctrl, alt] {
            // Ctrl or Alt down as a frame begins lets the key go, and none counts until a pass says so again.
            let mut app = cue_app(true);
            assert_eq!(cues_found_held(&mut app, &[w(true)], false), all);
            assert_eq!(cues_found_held(&mut app, &[modifier(true)], false), none);
            assert_eq!(cues_found_held(&mut app, &[w(false), w(true)], false), none);
            assert_eq!(cues_found_held(&mut app, &[modifier(false)], false), none);
            // The pass after it finds the key down and the page taking keys again: here it only opens the page.
            takes(&mut app, true);
            assert_eq!(cues_found_held(&mut app, &[w(false)], false), none);
            assert_eq!(cues_found_held(&mut app, &[w(true)], false), all);
            // One pressed and let go between two frames, which no pass sees down, lets nothing go; nor does a key
            // pressed with it then count for less.
            assert_eq!(
                cues_found_held(&mut app, &[modifier(true), modifier(false)], false),
                all
            );
            assert_eq!(cues_found_held(&mut app, &[w(false)], false), none);
            assert_eq!(
                cues_found_held(&mut app, &[modifier(true), w(true), modifier(false)], false),
                all
            );
            // A key pressed in the frame the modifier goes down, and stays down, counts in none.
            assert_eq!(cues_found_held(&mut app, &[w(false)], false), none);
            assert_eq!(
                cues_found_held(&mut app, &[w(true), modifier(true)], false),
                none
            );
        }

        // The window losing the keyboard lets every key go.
        let mut app = cue_app(true);
        assert_eq!(cues_found_held(&mut app, &[w(true)], false), all);
        assert_eq!(cues_found_held(&mut app, &[], true), none);
        assert_eq!(cues_found_held(&mut app, &[], false), none);

        // A repeat of a key that was down as the page began to take keys does not count before a pass finds it.
        let mut app = cue_app(true);
        takes(&mut app, false);
        assert_eq!(cues_found_held(&mut app, &[w(true)], false), none);
        takes(&mut app, true);
        let window = Entity::PLACEHOLDER;
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyW,
            logical_key: makes("w"),
            state: bevy::input::ButtonState::Pressed,
            text: None,
            repeat: true,
            window,
        });
        assert_eq!(cues_found_held(&mut app, &[], false), none);
    }
}
