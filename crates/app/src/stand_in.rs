//! The stand-in (canvas #41): input in the person's place, which only a canvas started for tests takes (`stand_in`),
//! so that a test presses, drags and types through a board's controls, and turns the mouse wheel over its scrolling
//! regions (canvas #43), as the person would. A canvas with a window
//! refuses it, as the person's input is the person's ([`StandIn`] is there only in a canvas started for tests).
//!
//! The stand-in draws the board's page in an egui context of its own, not one of bevy_egui's: it needs no renderer, so
//! it works without one (`CANVAS_HEADLESS=1`) as well as with one (`CANVAS_HEADLESS=render`). The page is drawn as the
//! window draws the board in front, at the call's size, at 1 pixel per point and in the dark theme, with its contents
//! made ready by loaders of its own, as a snapshot's are. Each step is fed to it as raw input over as many passes as
//! egui needs to see it, a pass with the pointer over the spot before a press and one after the release, so that the
//! real widgets answer it: a slider takes the value of the spot clicked, a field the text typed, a scrolling region
//! the wheel turned over it. What the controls
//! change goes to the board's values as the person's changes go, marked as the stand-in's ([`Source::StandIn`]), and a
//! button it presses is a press event by the stand-in, as the person's is by the person. The context stays with its
//! board from one call to the next, so that what has the keyboard focus stays as well, and how far each scrolling
//! region is scrolled, and goes when the board goes ([`StandIn::forget`]).
//!
//! A `note` step writes a note as the person writes one in the window's panel of notes (canvas #19), by the stand-in:
//! on the board, on an item, at the pixel of an image that a spot of it, as the page draws it, falls on
//! ([`Pass::pixel_now`]), or at the point of a 3D view's scene that the ray through a spot of the view hits, with its
//! node, as the panel's pick of a spot puts it (canvas #23, [`Pass::point_now`]); it is kept, and recorded as a
//! `note` event by the stand-in ([`notes::write`]). The page has no panel: the stand-in's page draws the board's
//! notes, and a click on a pin or a badge does nothing there.
//!
//! A `rate` step rates the board as the person rates it with the pair in the window's tab bar (canvas #20), by the
//! stand-in, at the board's latest revision ([`rating::rate`]): the same pick as the last one at that revision records
//! nothing, and any other records a `rating` event by the stand-in. The page has no tab bar, so the step presses no
//! button of it.
//!
//! A `chat` step sends a line in the field of a feed with `chat` as the person sends one (canvas #45): a click into the
//! field, the End key, the words typed and Enter, through the page's input, so that the field itself sends the line,
//! which is kept as the feed's entry by the stand-in and recorded as a `chat` event by the stand-in ([`feeds::send`]).
//! The spaces at a line's two ends are dropped, and a line that is blank then is not sent, as the field sends none.
//!
//! A `key` step of the canvas's own keys (canvas #52) does what the person's does in the window, for the board it
//! was given: F5 turns the full view on with the board in front, or off when it shows the board, and Escape leaves
//! it; F6 opens the window's panel of notes, which the page has not, and so does nothing. None runs a binding of the
//! board, nor does Escape while the full view shows it. The page itself stays as the normal view draws the board:
//! only the window draws the full view.
//!
//! An `allow` step presses the board's "Allow sound here" (canvas #30), the button under its title that the page shows
//! once a sound of the board was refused, as the person's press does: sound is allowed on the board until the canvas
//! ends. A `click` at a sound item presses its play button, which plays or stops it, and allows sound on the board as
//! well. A canvas started for tests plays its sounds silently, keeping each one's time ([`crate::sound`]). A key the
//! stand-in presses in a field passes chimes over for a while, as the person's typing does ([`crate::chimes`]); nothing
//! the stand-in does sets one off.

use std::collections::{HashMap, HashSet, hash_map};
use std::thread;
use std::time::{Duration, Instant};

use bevy::prelude::{Mut, Resource, World};
use bevy_egui::egui;
use symbios_canvas_protocol::{
    Code, Failure, HeldContent, HeldItem, Id, MAX_NOTES, NotePlace, Size, StateRead, Step,
    check_chat_line, check_note,
};

use crate::boards::{Boards, Source, no_such_board};
use crate::control::Waker;
use crate::controls::{Controls, Place, pixel_at};
use crate::events::EventLog;
use crate::feeds;
use crate::notes::{self, Spot};
use crate::picks::View;
use crate::rating;
use crate::shown::{Loader, Shown};
use crate::store::Store;
use crate::views;
use crate::{tabs, ui};

/// The size of the page the steps meet when the call names none, as a snapshot's without a window.
const DEFAULT_SIZE: Size = Size {
    width: 1280,
    height: 800,
};

/// How far the page's clock moves in a pass, in seconds: a frame at 60 frames a second.
const PASS_SECS: f64 = 1.0 / 60.0;

/// How far the page's clock moves before each step, in seconds: past the time in which egui takes two clicks for a
/// double click, so that each step is one of its own.
const STEP_GAP_SECS: f64 = 1.0;

/// How many moves a drag takes from its start to its end, each in a pass of its own, as a hand's would.
const DRAG_MOVES: u32 = 8;

/// The least passes the page is drawn before the first step of a call: a new context lays out its fonts in its first,
/// and a layout can take another to settle.
const SETTLE_PASSES: u32 = 2;

/// How long the page waits for its contents to be ready before the steps run all the same, as the place of a control
/// below a text follows from the text.
const SETTLE_WITHIN: Duration = Duration::from_secs(10);

/// The stand-in's pages, one for each board it has met, by session and board. It is a resource only of a canvas
/// started for tests, which is how such a canvas is told from the person's.
#[derive(Resource, Default)]
pub struct StandIn {
    pages: HashMap<(Id, Id), Page>,
}

impl StandIn {
    /// Drops the page of the session's board, as the board goes.
    pub fn forget(&mut self, session: &Id, board: &Id) {
        self.pages.remove(&(session.clone(), board.clone()));
    }

    /// Whether the stand-in holds a page of the session's board.
    #[cfg(test)]
    pub fn has_page(&self, session: &Id, board: &Id) -> bool {
        self.pages.contains_key(&(session.clone(), board.clone()))
    }
}

/// One board's page as the stand-in draws it: its own egui context, which keeps what has the keyboard focus, its own
/// contents and the loaders that make them ready, its clock, and where each control and each item was drawn in the
/// last pass.
struct Page {
    ctx: egui::Context,
    shown: Shown,
    /// The page's own loaders: what they make ready goes to the page that asked, never to another page, which would
    /// leave this one waiting for it. Their threads end as the page goes.
    loader: Loader,
    /// The time of the next pass, in seconds since the page was made.
    time: f64,
    /// Where each control was drawn in the last pass, by its item's id.
    places: HashMap<Id, Place>,
    /// Where each item was drawn in the last pass, by its id.
    items: HashMap<Id, Place>,
    /// Where each link of a styled text was drawn in the last pass, by its item's id and its name.
    links: HashMap<(Id, Id), Place>,
    /// The controls a press at the pointer would have reached in the last pass, by their items' ids.
    pointed: HashSet<Id>,
    /// The links a press at the pointer would have reached in the last pass, by their items' ids and their names.
    pointed_links: HashSet<(Id, Id)>,
    /// The items the last pass did not draw as their `shown`, or a node's they are in, is false or gives no value,
    /// by their ids.
    hidden: HashSet<Id>,
    /// The controls the last pass drew greyed as their `enabled` is false or gives no value, by their items' ids.
    disabled: HashSet<Id>,
    /// The items of `hidden` and `disabled` whose `shown` or `enabled`, or a node's `shown`, gave no value rather
    /// than false, by their ids.
    no_value: HashSet<Id>,
    /// Where each image was drawn in the last pass, its picture's own place, by its item's id, and whether its
    /// picture was there.
    images: HashMap<Id, (Place, bool)>,
    /// Where each 3D view was drawn in the last pass, its own place within its item's, by its item's id.
    views: HashMap<Id, Place>,
    /// The 3D views a click could pick a point of in the last pass, as it drew them, by their items' ids (canvas
    /// #23).
    picks: HashMap<Id, View>,
    /// Where the board's "Allow sound here" was drawn in the last pass, when it was, and whether a press at the
    /// pointer would have reached it (canvas #30).
    allow: Option<(Place, bool)>,
}

impl Page {
    /// A page whose loaders read from `store` and wake the loop with `waker`, and whose scenes are drawn on stages of
    /// their own through `views`, in a canvas that renders, so that a click on one picks a point of it (canvas #23).
    fn new(store: Store, waker: Waker, views: Option<views::Link>) -> Result<Self, Failure> {
        let loader = Loader::start(store, waker).map_err(|why| {
            Failure::new(
                Code::Internal,
                format!("the stand-in's page could not start its loaders: {why}"),
                "the canvas's log may say more",
            )
        })?;
        let loader = match views {
            Some(link) => loader.with_views(link),
            None => loader,
        };
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        // As in the window, where a blinking cursor would keep drawing frames.
        ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
        Ok(Self {
            ctx,
            shown: Shown::default(),
            loader,
            time: 0.0,
            places: HashMap::new(),
            items: HashMap::new(),
            links: HashMap::new(),
            pointed: HashSet::new(),
            pointed_links: HashSet::new(),
            hidden: HashSet::new(),
            disabled: HashSet::new(),
            no_value: HashSet::new(),
            images: HashMap::new(),
            views: HashMap::new(),
            picks: HashMap::new(),
            allow: None,
        })
    }

    /// What the `shown` or the `enabled` that keeps the item `item` from the steps gave, as a failure says it.
    fn gave(&self, item: &Id) -> &'static str {
        if self.no_value.contains(item) {
            "no value"
        } else {
            "false"
        }
    }
}

/// What one pass of a page is drawn for: the board and the page's size.
struct Pass<'a> {
    session: &'a Id,
    board: &'a Id,
    size: Size,
}

impl Pass<'_> {
    /// Draws the board's page once, as it is now, with `events`, and takes what the stand-in did through its controls
    /// as the window takes the person's ([`ui::take`]): the board's values take what they changed, each value on its
    /// own, each button pressed is a press event by the stand-in, and the actions it set off run.
    ///
    /// The page shows how the board stands with the agent of its session, as the window's does (canvas #46): the line
    /// under its title, its items' marks and whether the stand-in's entries and notes were read.
    fn draw(
        &self,
        world: &mut World,
        page: &mut Page,
        events: Vec<egui::Event>,
    ) -> Result<(), Failure> {
        let owned = world
            .resource::<Boards>()
            .find(self.session, self.board)
            .map(crate::heard::owned)
            .unwrap_or_default();
        let heard = world.get_resource_mut::<EventLog>().map(|mut events| {
            events
                .heard(self.session, self.board, Instant::now(), &owned)
                .0
        });
        let full = self.shown_full(world);
        let boards = world.resource::<Boards>();
        let found = boards
            .find(self.session, self.board)
            .ok_or_else(|| no_such_board(self.board))?;
        // The stand-in types as the person does: a key it presses in a field passes chimes over (canvas #31).
        let typing = page.ctx.text_edit_focused() && crate::chimes::keys_in(&events);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size.width as f32, self.size.height as f32),
            )),
            time: Some(page.time),
            events,
            ..egui::RawInput::default()
        };
        page.time += PASS_SECS;
        page.shown.take_ready(&page.loader, &page.ctx);
        let heading = tabs::heading(&found.title, self.board);
        let shows = ui::Page {
            heading: &heading,
            session: self.session,
            board: self.board,
            revision: found.revision,
            items: &found.items,
            layout: found.layout.as_ref(),
            heard: heard.as_ref(),
            asks_sound: boards.sounds.asks(self.session, self.board),
        };
        let mut controls = Controls::live(
            &found.values,
            egui::Id::new(("board", self.session, self.board)),
        )
        .with_starts(&found.state)
        .with_clocks(found.clocks_shown(boards.clock_time()))
        .with_tracks(&found.tracks)
        .with_keys(&found.keys)
        .in_full_view(full)
        .with_notes(&found.notes.list)
        .with_feeds(self.session, &found.feeds)
        .with_sounding(boards.sounds.sounding_on(self.session, self.board));
        if let Some(heard) = &heard {
            controls = controls.with_heard(heard);
        }
        let (shown, loader) = (&mut page.shown, &page.loader);
        page.ctx
            .run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui::page(ui, &shows, shown, loader, &mut controls);
                });
            })
            .drop_without_applying_deltas();
        let mut drawn = controls.finish();
        let said = std::mem::take(&mut drawn.said);
        let moved = std::mem::take(&mut drawn.moved);
        // The keys the stand-in holds down on its page, before the pass's actions run, and for those that run before
        // its next pass (canvas #97).
        let held = std::mem::take(&mut drawn.held);
        world.resource_mut::<Boards>().hold_keys(
            Source::StandIn,
            Some((self.session, self.board)),
            held,
        );
        page.places = drawn.places;
        page.items = drawn.items;
        page.links = drawn.links;
        page.pointed = drawn.pointed;
        page.pointed_links = drawn.pointed_links;
        page.hidden = drawn.hidden;
        page.disabled = drawn.disabled;
        page.no_value = drawn.no_value;
        page.images = drawn.images;
        page.views = drawn.views;
        page.picks = drawn.picks;
        page.allow = drawn.allow;
        if typing {
            world
                .resource_mut::<Boards>()
                .sounds
                .chimes
                .typed(Instant::now());
        }
        if drawn.allowed {
            // The stand-in's press allows sound on the board as the person's does (canvas #30).
            world
                .resource_mut::<Boards>()
                .sounds
                .allow(self.session, self.board);
        }
        if !said.is_empty() {
            world.resource_scope(|world, mut events: Mut<EventLog>| {
                for (item, line) in &said {
                    feeds::send(
                        Source::StandIn,
                        self.session,
                        self.board,
                        (item, line),
                        &mut world.resource_mut::<Boards>(),
                        &mut events,
                    )?;
                }
                Ok::<(), Failure>(())
            })?;
        }
        if !moved.is_empty() {
            ui::move_clocks(
                Source::StandIn,
                self.session,
                self.board,
                moved,
                &mut world.resource_mut::<Boards>(),
            );
        }
        if drawn.changed.is_empty() && drawn.pressed.is_empty() && drawn.runs.is_empty() {
            return Ok(());
        }
        world.resource_scope(|world, mut events: Mut<EventLog>| {
            ui::take(
                Source::StandIn,
                self.session,
                self.board,
                (drawn.changed, drawn.pressed, drawn.runs),
                &mut world.resource_mut::<Boards>(),
                &mut events,
            );
        });
        Ok(())
    }

    /// Whether a click at the item `item`, the `index`th step, can pick a point if it is a 3D view (canvas #23): the
    /// last pass drew the view with what a click on it hits. A view whose stage is still building its scene, or one
    /// of a canvas that draws no scenes, fails the step with [`Code::BadRequest`] before the pointer moves, so that the
    /// `send` of its `do` never lacks the point because the stand-in clicked too soon.
    fn picks(&self, world: &World, page: &Page, index: usize, item: &Id) -> Result<(), Failure> {
        if !page.views.contains_key(item) || page.picks.contains_key(item) {
            return Ok(());
        }
        let (message, hint) = if world.contains_resource::<views::Views>() {
            (
                format!(
                    "input[{index}]: the scene `{item}` is not ready to pick yet: its stage is still building what it \
                     shows"
                ),
                "run the step again in a moment; `canvas snapshot` shows the scene once it is ready",
            )
        } else {
            (
                format!(
                    "input[{index}]: the scene `{item}` cannot pick a point: this canvas draws no scenes, as it was \
                     started with CANVAS_HEADLESS=1"
                ),
                "start the canvas for tests with CANVAS_HEADLESS=render, which draws scenes as the window does",
            )
        };
        Err(Failure::new(Code::BadRequest, message, hint))
    }

    /// Whether the full view shows the board (canvas #52): it is in front, and the window shows it without its tabs.
    fn shown_full(&self, world: &World) -> bool {
        world
            .get_resource::<tabs::Tabs>()
            .and_then(tabs::Tabs::full_tab)
            .is_some_and(|tab| tab.session == *self.session && tab.board == *self.board)
    }

    /// Takes a key of the canvas's own that a `key` step pressed, as the window takes the person's (canvas #52),
    /// the board looked at being the one the step was given: F5 turns the full view off when it shows the board, and
    /// else brings the board to the front as the person's pick of its tab does and turns it on; Escape leaves the full
    /// view that shows the board, when no widget had the keyboard as the step began, as a board's key would run then.
    /// F6 opens and closes the window's panel of notes, which the stand-in's page has not: it does nothing here, and
    /// runs no binding of the board, as no canvas key does.
    fn canvas_key(&self, world: &mut World, key: egui::Key, keyboard_free: bool) {
        let shown_full = self.shown_full(world);
        let Some(mut tabs) = world.get_resource_mut::<tabs::Tabs>() else {
            return;
        };
        match key {
            egui::Key::F5 if shown_full => {
                tabs.set_full(false);
            }
            egui::Key::F5 => {
                if tabs.pick_board(self.session, self.board) {
                    tabs.set_full(true);
                }
            }
            egui::Key::Escape if shown_full && keyboard_free => {
                tabs.set_full(false);
            }
            _ => {}
        }
    }

    /// Draws the page until every content it shows is ready, at least [`SETTLE_PASSES`] times, and at most for
    /// [`SETTLE_WITHIN`]: a control's place follows from what is above it.
    fn settle(&self, world: &mut World, page: &mut Page) -> Result<(), Failure> {
        let until = Instant::now() + SETTLE_WITHIN;
        let mut passes = 0;
        loop {
            self.draw(world, page, Vec::new())?;
            passes += 1;
            if passes >= SETTLE_PASSES && (!page.shown.waiting() || Instant::now() >= until) {
                return Ok(());
            }
            if page.shown.waiting() {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Runs one step on the page, the `index`th of its call.
    fn run(
        &self,
        world: &mut World,
        page: &mut Page,
        index: usize,
        step: &Step,
    ) -> Result<(), Failure> {
        page.time += STEP_GAP_SECS;
        match step {
            Step::Click { item, at } => {
                let spot = self.spot_now(page, index, item, at.unwrap_or([0.5, 0.5]))?;
                self.enabled(page, index, item)?;
                self.picks(world, page, index, item)?;
                self.draw(world, page, vec![egui::Event::PointerMoved(spot)])?;
                self.reached(page, index, item)?;
                self.draw(world, page, vec![button(spot, true)])?;
                self.draw(world, page, vec![button(spot, false)])?;
            }
            Step::Link { item, link } => {
                let spot = self.link_spot_now(page, index, item, link)?;
                self.draw(world, page, vec![egui::Event::PointerMoved(spot)])?;
                if !page.pointed_links.contains(&(item.clone(), link.clone())) {
                    return Err(self.link_covered(index, item, link));
                }
                self.draw(world, page, vec![button(spot, true)])?;
                self.draw(world, page, vec![button(spot, false)])?;
            }
            Step::Drag {
                item,
                from,
                to,
                shift,
            } => {
                let start = self.spot_now(page, index, item, *from)?;
                let end = self.spot_now(page, index, item, *to)?;
                self.enabled(page, index, item)?;
                self.draw(world, page, vec![egui::Event::PointerMoved(start)])?;
                self.reached(page, index, item)?;
                let held = egui::Modifiers {
                    shift: *shift,
                    ..egui::Modifiers::NONE
                };
                self.draw(
                    world,
                    page,
                    vec![egui::Event::ModifiersChanged(held), button(start, true)],
                )?;
                for done in 1..=DRAG_MOVES {
                    let at = start.lerp(end, done as f32 / DRAG_MOVES as f32);
                    self.draw(world, page, vec![egui::Event::PointerMoved(at)])?;
                }
                self.draw(
                    world,
                    page,
                    vec![
                        button(end, false),
                        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                    ],
                )?;
            }
            Step::Type { text } => {
                self.draw(world, page, vec![egui::Event::Text(text.clone())])?;
            }
            Step::Chat { item, text } => {
                let spot = self.spot_now(page, index, item, [0.5, 0.5])?;
                self.draw(world, page, vec![egui::Event::PointerMoved(spot)])?;
                self.reached(page, index, item)?;
                self.draw(world, page, vec![button(spot, true)])?;
                self.draw(world, page, vec![button(spot, false)])?;
                // On at the end of the words the field holds, as the person types on.
                self.draw(world, page, vec![key(egui::Key::End, true)])?;
                self.draw(world, page, vec![key(egui::Key::End, false)])?;
                self.draw(world, page, vec![egui::Event::Text(text.clone())])?;
                self.draw(world, page, vec![key(egui::Key::Enter, true)])?;
                self.draw(world, page, vec![key(egui::Key::Enter, false)])?;
            }
            Step::Scroll { item, by, ctrl } => {
                let spot = self.centre_now(page, index, item)?;
                self.draw(world, page, vec![egui::Event::PointerMoved(spot)])?;
                // As a touchpad's scroll comes, which egui takes at once, where a wheel's notches it eases out over
                // frames: the region moves by `by` in this pass. A positive `by` brings what is further down into
                // sight, which egui calls moving the content up. With Ctrl held, egui takes it as a zoom, which a
                // scene under the pointer takes (canvas #22).
                let held = egui::Modifiers {
                    ctrl: *ctrl,
                    command: *ctrl,
                    ..egui::Modifiers::NONE
                };
                let wheel = |delta: egui::Vec2, phase| egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta,
                    phase,
                    modifiers: held,
                };
                let delta = -egui::vec2(by[0] as f32, by[1] as f32);
                self.draw(
                    world,
                    page,
                    vec![
                        egui::Event::ModifiersChanged(held),
                        wheel(egui::Vec2::ZERO, egui::TouchPhase::Start),
                        wheel(delta, egui::TouchPhase::Move),
                    ],
                )?;
                self.draw(
                    world,
                    page,
                    vec![
                        wheel(egui::Vec2::ZERO, egui::TouchPhase::End),
                        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                    ],
                )?;
            }
            Step::Note { text, on, at } => {
                let spot = match (on, at) {
                    (Some(item), Some(at)) if page.views.contains_key(item) => {
                        self.point_now(world, page, index, item, *at)?
                    }
                    (Some(item), Some(at)) => Spot {
                        point: self.pixel_now(page, index, item, *at)?,
                        ..Spot::on(Some(item.clone()))
                    },
                    _ => Spot::on(on.clone()),
                };
                world
                    .resource_scope(|world, mut events: Mut<EventLog>| {
                        notes::write(
                            Source::StandIn,
                            self.session,
                            self.board,
                            (text.clone(), spot),
                            &mut world.resource_mut::<Boards>(),
                            &mut events,
                        )
                    })
                    .map_err(|failure| at_step(index, failure))?;
            }
            Step::Rate { helpful } => {
                world
                    .resource_scope(|world, mut events: Mut<EventLog>| {
                        rating::rate(
                            Source::StandIn,
                            self.session,
                            self.board,
                            *helpful,
                            &mut world.resource_mut::<Boards>(),
                            &mut events,
                        )
                    })
                    .map_err(|failure| at_step(index, failure))?;
            }
            // A key kept down, or let go (canvas #97): the page's egui context holds it down from pass to pass, as
            // the window's holds the person's, and a `held` of the board reads it.
            Step::Key {
                key,
                hold: Some(down),
                ..
            } => {
                let named = key_named(index, key)?;
                self.draw(
                    world,
                    page,
                    vec![egui::Event::Key {
                        key: named,
                        physical_key: None,
                        pressed: *down,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                )?;
            }
            Step::Key {
                key,
                ctrl,
                shift,
                hold: None,
            } => {
                let named = key_named(index, key)?;
                // A key that a step before it holds down is down already (canvas #97): pressed again it would be
                // a repeat to egui, which runs nothing, and its release would let the key go unasked.
                if page.ctx.input(|input| input.keys_down.contains(&named)) {
                    return Err(at_step(
                        index,
                        Failure::new(
                            Code::BadRequest,
                            format!(
                                "the key `{key}` is held down, by a step with `hold` before it"
                            ),
                            format!(
                                "let it go first, with {{\"key\": \"{key}\", \"hold\": false}}"
                            ),
                        ),
                    ));
                }
                let keyboard_free = page.ctx.memory(|memory| memory.focused()).is_none();
                let held = egui::Modifiers {
                    ctrl: *ctrl,
                    shift: *shift,
                    command: *ctrl,
                    ..egui::Modifiers::NONE
                };
                let key = |pressed| egui::Event::Key {
                    key: named,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: held,
                };
                self.draw(
                    world,
                    page,
                    vec![egui::Event::ModifiersChanged(held), key(true)],
                )?;
                self.draw(
                    world,
                    page,
                    vec![
                        key(false),
                        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                    ],
                )?;
                self.canvas_key(world, named, keyboard_free);
            }
            Step::Hand {
                hash,
                what,
                name,
                on,
            } => {
                let store = world.resource::<crate::store::Store>().clone();
                crate::handed::hand(
                    (self.session, self.board),
                    (hash, *what, name.as_deref()),
                    on.as_ref(),
                    &store,
                    &mut world.resource_mut::<EventLog>(),
                )
                .map_err(|failure| at_step(index, failure))?;
            }
            Step::AllowSound => {
                let spot = self.allow_now(page, index)?;
                self.draw(world, page, vec![egui::Event::PointerMoved(spot)])?;
                if !page.allow.is_some_and(|(_, reached)| reached) {
                    return Err(self.allow_failure(index, "is covered by what is drawn over it"));
                }
                self.draw(world, page, vec![button(spot, true)])?;
                self.draw(world, page, vec![button(spot, false)])?;
            }
        }
        // A pass after the step, so that what the step asked for, such as the keyboard focus, has come.
        self.draw(world, page, Vec::new())
    }

    /// The spot of the item's control at `at`, two fractions of its width and height from its top left corner, as
    /// the last pass drew it ([`aim`]); refused when the control is not in sight there.
    fn spot(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        at: [f64; 2],
    ) -> Result<egui::Pos2, Failure> {
        let place = page
            .places
            .get(item)
            .ok_or_else(|| self.not_drawn(page, index, "control", item))?;
        let spot = aim(place, at);
        if place.seen.contains(spot) {
            return Ok(spot);
        }
        Err(self.out_of_sight(index, "control", item, place))
    }

    /// The spot `at` names of the image `item`, two fractions of its picture's place as the last pass drew it, the
    /// centre of a pixel ([`aim`]), with that place and whether its picture was there; refused when the image is not
    /// in sight there, as a click's spot is.
    fn image_spot(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        at: [f64; 2],
    ) -> Result<(egui::Pos2, Place, bool), Failure> {
        let (place, ready) = page
            .images
            .get(item)
            .ok_or_else(|| self.not_drawn(page, index, "image", item))?;
        let spot = aim(place, at);
        if place.seen.contains(spot) {
            return Ok((spot, *place, *ready));
        }
        Err(self.out_of_sight(index, "image", item, place))
    }

    /// The pixel of the image `item`, in its stored pixels, that a `note` step's spot `at` falls on, for the step about
    /// to run ([`Self::image_spot`]): none while its picture is not there, as the person picks none on a picture still
    /// loading, and the note is on the image. A failure says that the steps before it ran, as [`Self::spot_now`]'s
    /// does.
    fn pixel_now(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        at: [f64; 2],
    ) -> Result<Option<[u32; 2]>, Failure> {
        if !page.images.contains_key(item) {
            return Err(self.not_drawn_now(page, index, "image", item));
        }
        let (spot, place, ready) = self
            .image_spot(page, index, item, at)
            .map_err(moved_by_a_step)?;
        Ok(match place.pixels {
            Some(pixels) if ready => pixel_at(place.rect, pixels, spot),
            _ => None,
        })
    }

    /// The spot `at` names of the 3D view `item`, two fractions of its own place as the last pass drew it ([`aim`]);
    /// refused when the view is not in sight there, as a click's spot is.
    fn view_spot(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        at: [f64; 2],
    ) -> Result<egui::Pos2, Failure> {
        let place = page
            .views
            .get(item)
            .ok_or_else(|| self.not_drawn(page, index, "3D view", item))?;
        let spot = aim(place, at);
        if place.seen.contains(spot) {
            return Ok(spot);
        }
        Err(self.out_of_sight(index, "3D view", item, place))
    }

    /// Where a `note` step at the spot `at` of the 3D view `item`, for the step about to run, puts the note, as the
    /// person's pick of that spot in the window's panel of notes puts it ([`Controls::pickable`]): at the point the ray
    /// through the spot hits, in the space of the innermost node with an id round the surface hit, with that node, or
    /// in the scene's own without one; on the view as a whole where the ray hits nothing. Refused while the view's
    /// stage is not ready to pick, as a click is ([`Self::picks`]), so that the note never lacks its point because the
    /// stand-in wrote it too soon; a failure says that the steps before it ran, as [`Self::spot_now`]'s does.
    ///
    /// [`Controls::pickable`]: crate::controls::Controls::pickable
    fn point_now(
        &self,
        world: &World,
        page: &Page,
        index: usize,
        item: &Id,
        at: [f64; 2],
    ) -> Result<Spot, Failure> {
        let spot = self
            .view_spot(page, index, item, at)
            .map_err(moved_by_a_step)?;
        self.picks(world, page, index, item)?;
        let mut noted = Spot::on(Some(item.clone()));
        if let Some(hit) = page.picks.get(item).and_then(|view| view.hit_at(spot)) {
            let (at, node) = hit.noted();
            noted.at = Some(at);
            noted.node = node;
        }
        Ok(noted)
    }

    /// The spot where a `click` step with `link` clicks the link `link` of the styled text `item`, as the last pass
    /// drew it: the middle of the first character in sight of the spans that name it ([`Drawn::links`]). Refused when
    /// the page drew the item but no span that names the link is in sight there; the item not drawn is refused as any
    /// step's is.
    ///
    /// [`Drawn::links`]: crate::controls::Drawn::links
    fn link_spot(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        link: &Id,
    ) -> Result<egui::Pos2, Failure> {
        let Some(drawn) = page.items.get(item) else {
            return Err(self.not_drawn(page, index, "item", item));
        };
        match page.links.get(&(item.clone(), link.clone())) {
            Some(place) if place.seen.is_positive() => Ok(place.seen.center()),
            found => Err(Failure::new(
                Code::BadRequest,
                format!(
                    "input[{index}]: no span of the styled text `{item}` that names the link `{link}` is in sight on \
                     the stand-in's page of {}",
                    self.size
                ),
                format!(
                    "give `size` a height that reaches down to it, such as {}x{}, or bring it into sight with a \
                     `scroll` step over the scrolling region it is in",
                    self.size.width,
                    (found
                        .map_or(drawn.rect.bottom(), |place| place.rect.bottom())
                        .ceil() as u32
                        + 64)
                        .clamp(Size::MIN, Size::MAX)
                ),
            )),
        }
    }

    /// [`Self::link_spot`] for a step about to run, as [`Self::spot_now`] is to [`Self::spot`].
    fn link_spot_now(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        link: &Id,
    ) -> Result<egui::Pos2, Failure> {
        if !page.items.contains_key(item) {
            return Err(self.not_drawn_now(page, index, "item", item));
        }
        self.link_spot(page, index, item, link)
            .map_err(moved_by_a_step)
    }

    /// The failure for a `click` step with `link` whose spot is covered by what is drawn over the link, which a press
    /// there would reach in its place, found before the press, so that nothing is pressed.
    fn link_covered(&self, index: usize, item: &Id, link: &Id) -> Failure {
        let ran = if index > 0 {
            "; the steps before it ran, and what they changed stays"
        } else {
            ""
        };
        Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the link `{link}` of `{item}` is covered by what is drawn over it on the stand-in's \
                 page of {}, which a press there would reach in its place{ran}",
                self.size
            ),
            format!(
                "change the layout so that nothing is drawn over it; `canvas board get {}` shows the layout",
                self.board
            ),
        )
    }

    /// The centre of the part of the item in sight, as the last pass drew it, where a `scroll` step turns the wheel, of
    /// a scene's view itself, which may be narrower than its item; refused when none of it is in sight.
    fn centre(&self, page: &Page, index: usize, item: &Id) -> Result<egui::Pos2, Failure> {
        let place = page
            .views
            .get(item)
            .or_else(|| page.items.get(item))
            .ok_or_else(|| self.not_drawn(page, index, "item", item))?;
        if place.seen.is_positive() {
            return Ok(place.seen.center());
        }
        Err(self.out_of_sight(index, "item", item, place))
    }

    /// [`Self::centre`] for a step about to run, as [`Self::spot_now`] is to [`Self::spot`].
    fn centre_now(&self, page: &Page, index: usize, item: &Id) -> Result<egui::Pos2, Failure> {
        if !page.items.contains_key(item) {
            return Err(self.not_drawn_now(page, index, "item", item));
        }
        self.centre(page, index, item).map_err(moved_by_a_step)
    }

    /// Whether the item's control takes input, as the last pass drew it: one whose live `enabled` is false, or gives
    /// no value, is drawn greyed and takes none, so a step aimed at it fails, before the pointer moves; the steps
    /// before it ran, and what they changed stays. Checked as the step runs, not before the call's first step, as a
    /// step before it, such as text typed into a field, can change what `enabled` gives.
    fn enabled(&self, page: &Page, index: usize, item: &Id) -> Result<(), Failure> {
        if !page.disabled.contains(item) {
            return Ok(());
        }
        let ran = if index > 0 {
            "; the steps before it ran, and what they changed stays"
        } else {
            ""
        };
        Err(Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the control `{item}` is not enabled on the stand-in's page of {}, as its live \
                 `enabled` gives {}, and it takes no input{ran}",
                self.size,
                page.gave(item)
            ),
            format!(
                "set the values its `enabled` reads so that it gives true, with steps before it or with `canvas state \
                 set`; `canvas board get {}` shows its `live`",
                self.board
            ),
        ))
    }

    /// Whether a press at the spot the pointer was moved to in the last pass reaches the item's control, and is not
    /// taken by what is drawn over the control there, as a node of `layers` drawn after it ([`Drawn::pointed`]).
    /// Checked before the press, so that nothing is pressed when it fails; the steps before it ran, and what they
    /// changed stays.
    ///
    /// [`Drawn::pointed`]: crate::controls::Drawn::pointed
    fn reached(&self, page: &Page, index: usize, item: &Id) -> Result<(), Failure> {
        if page.pointed.contains(item) {
            return Ok(());
        }
        let ran = if index > 0 {
            "; the steps before it ran, and what they changed stays"
        } else {
            ""
        };
        Err(Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the spot of the control `{item}` is covered by what is drawn over it on the \
                 stand-in's page of {}, which a press there would reach in its place{ran}",
                self.size
            ),
            format!(
                "aim at a spot of it that nothing covers, with `at`, or change the layout so that nothing is drawn \
                 over it; `canvas board get {}` shows the layout",
                self.board
            ),
        ))
    }

    /// The centre of the board's "Allow sound here", as the last pass drew it, for an `allow` step, the `index`th
    /// (canvas #30); refused when the page shows no such button, as a board shows it only once a sound was refused
    /// on it while sound is not allowed there, or when it is out of sight.
    fn allow_now(&self, page: &Page, index: usize) -> Result<egui::Pos2, Failure> {
        let Some((place, _)) = page.allow else {
            return Err(self.allow_failure(index, "is not shown"));
        };
        let spot = aim(&place, [0.5, 0.5]);
        if place.seen.contains(spot) {
            return Ok(spot);
        }
        Err(self.allow_failure(index, "is out of sight"))
    }

    /// The failure of an `allow` step, the `index`th, whose button `is` as it says.
    fn allow_failure(&self, index: usize, is: &str) -> Failure {
        let ran = if index > 0 {
            "; the steps before it ran, and what they changed stays"
        } else {
            ""
        };
        Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the \"Allow sound here\" of board `{}` {is} on the stand-in's page of {}{ran}",
                self.board, self.size
            ),
            format!(
                "a board shows it under its title once it refused to play a sound, until sound is allowed on it; \
                 `canvas board get {}` gives its `sound`",
                self.board
            ),
        )
    }

    /// The failure for a step whose `what`, the control or the item `item`, is drawn at `place` but out of sight.
    fn out_of_sight(&self, index: usize, what: &str, item: &Id, place: &Place) -> Failure {
        Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the {what} `{item}` is out of sight on the stand-in's page of {}",
                self.size
            ),
            format!(
                "give `size` a height that reaches down to it, such as {}x{}, or bring it into sight with a `scroll` \
                 step over the scrolling region it is in",
                self.size.width,
                (place.rect.bottom().ceil() as u32 + 64).clamp(Size::MIN, Size::MAX)
            ),
        )
    }

    /// The failure for a step whose `what`, the control or the item `item`, the page did not draw: the board has it,
    /// so its live `shown`, or that of a layout's node it is in, gives false or no value ([`Self::hidden`]), or it is
    /// on a page of a `pages` node that does not show.
    fn not_drawn(&self, page: &Page, index: usize, what: &str, item: &Id) -> Failure {
        if page.hidden.contains(item) {
            return self.hidden(page, index, what, item, "");
        }
        Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the {what} `{item}` is not drawn on the stand-in's page of {}: it is on a page that \
                 does not show",
                self.size
            ),
            self.not_drawn_hint(),
        )
    }

    /// [`Self::not_drawn`] for a step about to run, after the steps before it ran: one of them may have turned the
    /// page, as a press of a button that counts the value a `pages` node turns on does, or hidden it, or none of them
    /// showed it, as a step after the first whose control the page did not draw, and a step after a `scroll` step,
    /// are checked only as they run.
    fn not_drawn_now(&self, page: &Page, index: usize, what: &str, item: &Id) -> Failure {
        if page.hidden.contains(item) {
            return self.hidden(
                page,
                index,
                what,
                item,
                " after the steps before it; those steps ran, and what they changed stays",
            );
        }
        Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the {what} `{item}` is not drawn on the stand-in's page of {}: it is on a page that \
                 does not show after the steps before it; those steps ran, and what they changed stays",
                self.size
            ),
            self.not_drawn_hint(),
        )
    }

    /// The failure for a step whose `what`, the control or the item `item`, is not drawn as its live `shown`, or that
    /// of a layout's node it is in, gives false or no value, as `page` noted it; `after` says when, for a step about to
    /// run.
    fn hidden(&self, page: &Page, index: usize, what: &str, item: &Id, after: &str) -> Failure {
        Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the {what} `{item}` is not drawn on the stand-in's page of {}: its live `shown`, or \
                 that of a layout node it is in, gives {}{after}",
                self.size,
                page.gave(item)
            ),
            format!(
                "set the values its `shown` reads so that it gives true, with steps before it or with `canvas state \
                 set`; `canvas board get {}` shows its `live` and the layout",
                self.board
            ),
        )
    }

    /// The hint of [`Self::not_drawn`] and [`Self::not_drawn_now`].
    fn not_drawn_hint(&self) -> String {
        format!(
            "set the value its `pages` node turns on to the page it is on, with steps before it or with `canvas \
             state set`; `canvas board get {}` shows the layout",
            self.board
        )
    }

    /// [`Self::spot`] for a step about to run. Its control was in sight before the call's first step ran, or the page
    /// did not draw it then, or it comes after a `scroll` step, so a failure here means that the steps before it moved
    /// the control out of sight, as text typed into a field of several lines grows the field, or left it where the page
    /// does not draw it, hidden or on a page that does not show: the failure says that those steps ran, as what they
    /// changed stays.
    fn spot_now(
        &self,
        page: &Page,
        index: usize,
        item: &Id,
        at: [f64; 2],
    ) -> Result<egui::Pos2, Failure> {
        if !page.places.contains_key(item) {
            return Err(self.not_drawn_now(page, index, "control", item));
        }
        self.spot(page, index, item, at).map_err(moved_by_a_step)
    }
}

/// The failure of the `index`th step of a call as it ran, which says the step, and that the steps before it ran.
fn at_step(index: usize, failure: Failure) -> Failure {
    Failure {
        message: format!(
            "input[{index}]: {}{}",
            failure.message,
            if index > 0 {
                "; the steps before it ran, and what they changed stays"
            } else {
                ""
            }
        ),
        ..failure
    }
}

/// `failure`, of a step whose control or item, drawn on the page, was in sight before the call's first step ran, or is
/// aimed at after a `scroll` step: a step before it moved it, and those steps ran.
fn moved_by_a_step(failure: Failure) -> Failure {
    Failure {
        message: format!(
            "{}, where a step before it moved it; the steps before it ran, and what they changed stays",
            failure.message
        ),
        ..failure
    }
}

/// The spot `at` names of a control drawn at `place`, two fractions of its width and height from its top left corner.
/// Of an image with a `do`, it is the centre of a pixel, whatever the scale the image is drawn at: the pixel `at`
/// names along each side, `[0, 0]` the top left one and `[1, 1]` the bottom right one, the nearer where `at` falls
/// between two, so that the click's `point` is that pixel, and the spot is inside the image. Of any other control, it
/// is inside the control's rect by half a point, so that a spot on its edge is on it.
fn aim(place: &Place, at: [f64; 2]) -> egui::Pos2 {
    let rect = place.rect;
    let Some(pixels) = place.pixels else {
        let rect = rect.shrink(0.5);
        return rect.min + egui::vec2(at[0] as f32 * rect.width(), at[1] as f32 * rect.height());
    };
    // The centre of the pixel `at` names, as a fraction of the side of `pixels`.
    let centre = |at: f64, pixels: u32| {
        let pixels = f64::from(pixels.max(1));
        ((at.clamp(0.0, 1.0) * (pixels - 1.0)).round() + 0.5) / pixels
    };
    rect.min
        + egui::vec2(
            (centre(at[0], pixels[0]) * f64::from(rect.width())) as f32,
            (centre(at[1], pixels[1]) * f64::from(rect.height())) as f32,
        )
}

/// A press, or a release, of `named`, with no key held with it.
fn key(named: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: named,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// A press, or a release, of the primary button at `spot`.
fn button(spot: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: spot,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// The key egui names `name`, or a board binds by it ([`symbios_canvas_protocol::action::KEY_NAMES`]), for the
/// `index`th step of a call.
fn key_named(index: usize, name: &str) -> Result<egui::Key, Failure> {
    // Every name a board binds a key by, the name egui's `Key` has in the code, such as `Num1`, which egui does not
    // read as a key's name, and any name egui reads.
    let bound = || {
        egui::Key::ALL
            .iter()
            .copied()
            .find(|key| format!("{key:?}") == name)
    };
    egui::Key::from_name(name).or_else(bound).ok_or_else(|| {
        Failure::new(
            Code::BadRequest,
            format!("input[{index}]: egui names no key `{name}`"),
            "name a key as egui does, such as Enter, Tab, Backspace, ArrowLeft or A",
        )
    })
}

/// Whether a `chat` step, the `index`th, can send a line in the field of `held`, an item of `board`: `held` is a feed
/// with `chat`; each refusal is [`Code::BadRequest`], as for any other step that aims at what it cannot reach.
fn check_chat(index: usize, board: &Id, held: &HeldItem) -> Result<(), Failure> {
    let item = &held.id;
    match held.content {
        HeldContent::Feed { chat: true, .. } => Ok(()),
        HeldContent::Feed { chat: false, .. } => Err(Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the feed `{item}` has no field: its `chat` is false, and a `chat` step sends a line \
                 in a feed's field"
            ),
            format!("put the feed with `\"chat\": true`; `canvas board get {board}` shows it"),
        )),
        _ => Err(Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the item `{item}` is a {}, and a `chat` step sends a line in the field of a feed",
                held.content.kind()
            ),
            format!(
                "aim it at a feed with `chat`; `canvas board get {board}` lists the board's items with their kinds"
            ),
        )),
    }
}

/// Whether a `click` step with `link`, the `index`th, can click the link `link` of `held`, an item of `board`: `held`
/// is a styled text, has the link, and a span of its content names it ([`HeldContent::Styled`]'s `links`); each refusal
/// is [`Code::BadRequest`], as for any other click a step cannot do.
fn check_link(index: usize, board: &Id, held: &HeldItem, link: &Id) -> Result<(), Failure> {
    let item = &held.id;
    let HeldContent::Styled { links: named, .. } = &held.content else {
        return Err(Failure::new(
            Code::BadRequest,
            format!(
                "input[{index}]: the item `{item}` is a {}, and a `click` step with `link` clicks a link of a styled \
                 text",
                held.content.kind()
            ),
            format!(
                "aim it at a styled text whose spans name the link; `canvas board get {board}` lists the board's \
                 items with their kinds"
            ),
        ));
    };
    if !held.links.has(link.as_str()) {
        return Err(Failure::new(
            Code::BadRequest,
            format!("input[{index}]: the styled text `{item}` has no link `{link}`"),
            format!("name one of its `links`; `canvas board get {board}` shows them"),
        ));
    }
    if !named.iter().any(|name| name == link.as_str()) {
        return Err(Failure::new(
            Code::BadRequest,
            format!("input[{index}]: no span of the styled text `{item}` names its link `{link}`"),
            format!(
                "name a link one of its spans names; `canvas board get {board}` shows them as its content's `links`"
            ),
        ));
    }
    Ok(())
}

/// Whether the `index`th step, a drag at the scene `item` of `board` whose `orbit` is `orbit`, can run: a drag turns
/// its camera, as the person's does, unless `orbit` is false, a refusal of [`Code::BadRequest`]. A click on a scene
/// is checked as a click on any item that is no control: it reaches one with a `do` (canvas #23).
fn check_scene_drag(
    index: usize,
    board: &Id,
    item: &Id,
    orbit: Option<bool>,
) -> Result<(), Failure> {
    if orbit != Some(false) {
        return Ok(());
    }
    Err(Failure::new(
        Code::BadRequest,
        format!(
            "input[{index}]: the scene `{item}` has `orbit` false, which keeps the person's hand off its camera"
        ),
        format!(
            "set its camera's values with `canvas state set {board}`, or put the scene without `orbit: false`"
        ),
    ))
}

/// The failure for a `stand_in` that reached a canvas with a window.
fn refused() -> Failure {
    Failure::new(
        Code::BadRequest,
        "only a canvas started for tests takes stand-in input, as the person's input is the person's, and this \
         canvas has a window",
        "start a canvas for tests, with CANVAS_HEADLESS=1 or CANVAS_HEADLESS=render and a socket of its own in \
         CANVAS_SOCKET, and send it there",
    )
}

/// Answers a `stand_in` of the session's board: runs `input`'s steps on the board's page, at `size`, and answers the
/// board's values after them. A canvas with a window refuses it ([`StandIn`]). A call that cannot run whole is refused
/// before any step runs: one of more than [`Step::MOST_IN_A_CALL`] steps, of a size out of range, or with a step that
/// aims at an item the board lacks, a click at an item that is no control and has no `do`, a click on a link of an item
/// that is no styled text, of a link the item lacks or no span of it names, a drag at an item that is no control, a key
/// egui does not name, a note whose text `note_add` would refuse, a note's `at` on an item that is neither an image
/// nor a 3D view, a note past the board's cap of notes, or a step before the first `scroll` step that aims at a control or an
/// item out of sight on the page as it stands before the steps. A step can still move a later step's control out of
/// sight, as text typed into a field of several lines grows the field, and a `scroll` step moves what is after it: the
/// later step's aim is checked as it runs, and one out of sight fails the call, after the steps before it ran, and what
/// they changed stays ([`Pass::spot_now`]). So does a click or a drag whose spot is covered by what is drawn over its
/// control, which a press there would reach in its place, before the press ([`Pass::reached`]). A step at an item that
/// a live `shown` hides fails as not drawn, and says why ([`Pass::hidden`]); a click or a drag at a control whose live
/// `enabled` is false fails as it runs, before the pointer moves ([`Pass::enabled`]).
pub fn answer(
    world: &mut World,
    session: &Id,
    board: &Id,
    input: &[Step],
    size: Option<Size>,
) -> Result<StateRead, Failure> {
    if !world.contains_resource::<StandIn>() {
        return Err(refused());
    }
    if input.len() > Step::MOST_IN_A_CALL {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the stand-in takes at most {} steps a call, and this one has {}",
                Step::MOST_IN_A_CALL,
                input.len()
            ),
            "send the steps in several calls: the page keeps what has the keyboard focus from one to the next",
        ));
    }
    let size = size.unwrap_or(DEFAULT_SIZE);
    size.check().map_err(|failure| Failure {
        message: format!("a stand-in's page of {size} is out of range"),
        ..failure
    })?;
    let found = world
        .resource::<Boards>()
        .find(session, board)
        .ok_or_else(|| no_such_board(board))?;
    let mut notes = found.notes.list.len();
    for (index, step) in input.iter().enumerate() {
        // A note's text is checked as `note_add` checks one, first, and a chat line's as the field takes one.
        if let Step::Note { text, .. } = step {
            check_note(text, NotePlace::default(), None).map_err(|failure| Failure {
                message: format!("input[{index}]: {}", failure.message),
                ..failure
            })?;
        }
        if let Step::Chat { text, .. } = step {
            check_chat_line(text).map_err(|failure| Failure {
                message: format!("input[{index}]: {}", failure.message),
                ..failure
            })?;
        }
        if let Some(item) = step.item() {
            let held = found
                .items
                .iter()
                .find(|held| held.id == *item)
                .ok_or_else(|| {
                    Failure::new(
                        Code::NoSuchItem,
                        format!("input[{index}]: board `{board}` has no item `{item}`"),
                        format!("`canvas board get {board}` lists the board's items"),
                    )
                })?;
            // A click on a link reaches a link of a styled text that one of its spans names.
            if let Step::Link { link, .. } = step {
                check_link(index, board, held, link)?;
            }
            // A chat line goes into the field of a feed with `chat`.
            if matches!(step, Step::Chat { .. }) {
                check_chat(index, board, held)?;
            }
            // A scene takes a drag, which turns its camera, while its `orbit` lets the person's hand on it; a click
            // on it, as on any item with a `do`, picks a point of it (canvas #23).
            if let HeldContent::Scene { orbit, .. } = &held.content
                && matches!(step, Step::Drag { .. })
            {
                check_scene_drag(index, board, item, *orbit)?;
                continue;
            }
            // A click reaches a control, or an item with a `do`, or a scene a node of which has one (canvas #56), which
            // runs as it is clicked; a drag only a control.
            let reaches = match step {
                Step::Scroll { .. }
                | Step::Note { .. }
                | Step::Link { .. }
                | Step::Chat { .. }
                | Step::Hand { .. } => true,
                Step::Click { .. } => {
                    matches!(
                        held.content,
                        HeldContent::Control(_) | HeldContent::Sound { .. }
                    ) || !held.actions.is_empty()
                        || crate::controls::node_does(held)
                }
                _ => matches!(held.content, HeldContent::Control(_)),
            };
            if !reaches {
                return Err(Failure::new(
                    Code::BadRequest,
                    format!(
                        "input[{index}]: the item `{item}` is a {}{}, and a step aims at a control",
                        held.content.kind(),
                        if held.actions.is_empty() {
                            " without a `do`"
                        } else {
                            ""
                        }
                    ),
                    format!(
                        "aim a `click` or a `drag` at a button, a toggle, a choice, a slider, a number or a field, or \
                         a `click` at a sound or an item with a `do`; `canvas board get {board}` lists the board's \
                         items with their kinds"
                    ),
                ));
            }
            if matches!(step, Step::Note { at: Some(_), .. })
                && !matches!(
                    held.content,
                    HeldContent::Image { .. } | HeldContent::Scene { .. }
                )
            {
                return Err(Failure::new(
                    Code::BadContent,
                    format!(
                        "input[{index}]: the item `{item}` is a {}, and a `note` step's `at` is a spot of an image or \
                         of a 3D view",
                        held.content.kind()
                    ),
                    "leave `at` out for a note on the whole item",
                ));
            }
        }
        if matches!(step, Step::Note { .. }) {
            notes += 1;
            if notes > MAX_NOTES {
                return Err(Failure::new(
                    Code::TooLarge,
                    format!(
                        "input[{index}]: its note would take board `{board}` past the {MAX_NOTES} notes a board \
                         keeps"
                    ),
                    format!("remove notes first: `canvas note list {board}` lists them"),
                ));
            }
        }
        if let Step::Key { key, hold, .. } = step {
            let named = key_named(index, key)?;
            // A key kept down is one a board's `held` may ask about (canvas #97), by the name a board gives it:
            // neither the canvas's own, which would do nothing of what they do, nor egui's Tab, nor a modifier key.
            if hold.is_some()
                && let Err(failure) =
                    symbios_canvas_protocol::action::read_held_key(&format!("{named:?}"))
            {
                return Err(Failure::new(
                    Code::BadRequest,
                    format!(
                        "input[{index}]: `hold` keeps a key down for a board's `held`, and {}",
                        failure.message
                    ),
                    failure.hint,
                ));
            }
        }
    }
    let store = world.resource::<Store>().clone();
    let waker = world.resource::<Waker>().clone();
    world.resource_scope(|world, mut stand_in: Mut<StandIn>| {
        let page = match stand_in.pages.entry((session.clone(), board.clone())) {
            hash_map::Entry::Occupied(page) => page.into_mut(),
            hash_map::Entry::Vacant(place) => {
                // In a canvas that renders, its scenes on stages of their own, as a picture's are.
                let link = world
                    .get_resource_mut::<views::Views>()
                    .map(|mut views| views.link(false));
                place.insert(Page::new(store, waker, link)?)
            }
        };
        let pass = Pass {
            session,
            board,
            size,
        };
        pass.settle(world, page)?;
        // Each control or item a step aims at is in sight on the page as it stands before any step runs, up to the
        // first `scroll` step, which moves what the steps after it aim at. One that the page does not draw, hidden by
        // a live `shown` or on a page of a `pages` node that does not show, is refused here only for the first step:
        // a step before a later one can show it, as a toggle that a `shown` reads or a press that turns the page
        // does, so a later one is checked as it runs ([`Pass::spot_now`]).
        for (index, step) in input.iter().enumerate() {
            match step {
                Step::Click { item, at } => {
                    if index == 0 || page.places.contains_key(item) {
                        pass.spot(page, index, item, at.unwrap_or([0.5, 0.5]))?;
                    }
                }
                Step::Drag { item, from, to, .. } => {
                    if index == 0 || page.places.contains_key(item) {
                        pass.spot(page, index, item, *from)?;
                        pass.spot(page, index, item, *to)?;
                    }
                }
                Step::Link { item, link } => {
                    if index == 0 || page.items.contains_key(item) {
                        pass.link_spot(page, index, item, link)?;
                    }
                }
                Step::Scroll { item, .. } => {
                    if index == 0 || page.items.contains_key(item) {
                        pass.centre(page, index, item)?;
                    }
                    break;
                }
                Step::Note {
                    on: Some(item),
                    at: Some(at),
                    ..
                } => {
                    if page.views.contains_key(item) {
                        pass.view_spot(page, index, item, *at)?;
                    } else if index == 0 || page.images.contains_key(item) {
                        pass.image_spot(page, index, item, *at)?;
                    }
                }
                Step::Chat { item, .. } => {
                    if index == 0 || page.places.contains_key(item) {
                        pass.spot(page, index, item, [0.5, 0.5])?;
                    }
                }
                Step::Note { .. }
                | Step::Type { .. }
                | Step::Key { .. }
                | Step::Rate { .. }
                | Step::Hand { .. }
                | Step::AllowSound => {}
            }
        }
        for (index, step) in input.iter().enumerate() {
            pass.run(world, page, index, step)?;
        }
        Ok::<(), Failure>(())
    })?;
    let boards = world.resource::<Boards>();
    let (state, clocks) = boards
        .find(session, board)
        .map(|found| (found.values.clone(), found.clocks_now(boards.clock_time())))
        .unwrap_or_default();
    Ok(StateRead {
        board: board.clone(),
        state,
        clocks,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use serde_json::json;
    use symbios_canvas_protocol::{HeldItem, MAX_STORE_BYTES, State, StateValue};

    use super::*;
    use crate::boards::Document;
    use crate::control::tests::TestDir;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// The world of a canvas started for tests, with a store of its own, whose session `s1` has the board `song`
    /// holding `items` and declaring `state`.
    fn canvas(dir: &TestDir, items: Vec<HeldItem>, state: &serde_json::Value) -> World {
        laid_out(dir, items, state, None)
    }

    /// [`canvas`], the board laid out by `layout`.
    fn laid_out(
        dir: &TestDir,
        items: Vec<HeldItem>,
        state: &serde_json::Value,
        layout: Option<serde_json::Value>,
    ) -> World {
        made(
            dir,
            Document {
                keys: Default::default(),
                when: Vec::new(),
                title: "Song".into(),
                items,
                layout: layout.map(|layout| serde_json::from_value(layout).unwrap()),
                state: serde_json::from_value(state.clone()).unwrap(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            },
        )
    }

    /// [`canvas`], the board made by `document`.
    fn made(dir: &TestDir, document: Document) -> World {
        let mut world = World::new();
        world.insert_resource(Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap());
        // Nothing waits on the loop's end: the stand-in draws its pages itself, in the call.
        world.insert_resource(Waker::Headless(mpsc::channel().0));
        world.init_resource::<StandIn>();
        world.init_resource::<EventLog>();
        let mut boards = Boards::default();
        boards
            .apply(&id("s1"), &id("song"), document, false)
            .unwrap();
        world.insert_resource(boards);
        world
    }

    /// A button on the number `value`.
    fn button(item: &str, value: &str) -> HeldItem {
        control(
            item,
            json!({"kind": "button", "label": item, "value": value}),
        )
    }

    /// Where the stand-in's page of the board `song` drew the item `item` in its last pass.
    fn drawn_at(world: &World, item: &str) -> Place {
        world.resource::<StandIn>().pages[&(id("s1"), id("song"))].items[&id(item)]
    }

    fn control(item: &str, wire: serde_json::Value) -> HeldItem {
        HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id(item),
            title: None,
            caption: None,
            content: serde_json::from_value(wire).unwrap(),
        }
    }

    /// A control of each kind, each on a value [`start`] declares.
    fn controls() -> Vec<HeldItem> {
        vec![
            control(
                "play",
                json!({"kind": "button", "label": "Play", "value": "plays"}),
            ),
            control(
                "loop",
                json!({"kind": "toggle", "label": "Loop", "value": "looped"}),
            ),
            control(
                "chord",
                json!({"kind": "choice", "label": "Chord", "value": "chord", "style": "list",
                       "options": ["C", "G", {"value": "Am", "label": "A minor"}]}),
            ),
            control(
                "level",
                json!({"kind": "slider", "label": "Level", "value": "level", "min": 0, "max": 100, "step": 25}),
            ),
            control(
                "tempo",
                json!({"kind": "number", "label": "Tempo", "value": "bpm", "min": 40, "max": 400, "step": 1}),
            ),
            control(
                "notes",
                json!({"kind": "field", "label": "Notes", "value": "notes", "placeholder": "What the song is"}),
            ),
        ]
    }

    /// The state [`controls`] show.
    fn start() -> serde_json::Value {
        json!({"plays": 0, "looped": false, "chord": "C", "level": 0, "bpm": 90, "notes": ""})
    }

    /// Runs the steps `input` on the board `song` of session `s1`, at `size`.
    fn run(
        world: &mut World,
        input: serde_json::Value,
        size: Option<Size>,
    ) -> Result<State, Failure> {
        let input: Vec<Step> = serde_json::from_value(input).unwrap();
        answer(world, &id("s1"), &id("song"), &input, size).map(|read| read.state)
    }

    /// A scene item `item` of one box, whose camera is `camera`, with `more` of its fields.
    fn scene(item: &str, camera: serde_json::Value, more: serde_json::Value) -> HeldItem {
        let mut content = json!({
            "kind": "scene", "nodes": [{"box": [1, 1, 1]}], "camera": camera, "size": [320, 200],
            "models": {}, "bounds": [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]]
        });
        content
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        control(item, content)
    }

    #[test]
    fn a_drag_on_a_scene_turns_its_camera_and_a_scroll_zooms_it_as_the_persons_wheel_does() {
        let dir = TestDir::new("stand-in-scene");
        let mut world = canvas(
            &dir,
            vec![
                scene(
                    "view",
                    json!({"yaw": "yaw", "pitch": "pitch", "distance": "far", "target": ["x", 0, 0]}),
                    json!({}),
                ),
                scene("still", json!({"yaw": "yaw"}), json!({"orbit": false})),
                HeldItem {
                    actions: serde_json::from_value(json!([{"send": "picked"}])).unwrap(),
                    ..scene("sends", json!({}), json!({}))
                },
            ],
            &json!({"yaw": 0, "pitch": 0, "far": 4, "x": 0}),
        );
        let number = |state: &State, name: &str| match state[&id(name)] {
            StateValue::Number(number) => number,
            ref other => panic!("{other:?}"),
        };

        // The plain wheel over a scene not pressed on scrolls the board, as over any item: no zoom.
        let scrolled = run(
            &mut world,
            json!([{"scroll": "view", "by": [0, 100]}]),
            None,
        )
        .unwrap();
        assert_eq!(number(&scrolled, "far"), 4.0);
        // A drag to the left turns the scene with the hand: its yaw grows, as the person's drag sets it.
        let dragged = run(
            &mut world,
            json!([{"drag": "view", "from": [0.5, 0.5], "to": [0.3, 0.5]}]),
            None,
        )
        .unwrap();
        assert!(number(&dragged, "yaw") > 0.0, "{dragged:?}");
        assert_eq!(number(&dragged, "pitch"), 0.0);
        // Pressed on, the wheel zooms it: turned toward the person, farther away.
        let farther = run(
            &mut world,
            json!([{"scroll": "view", "by": [0, 100]}]),
            None,
        )
        .unwrap();
        assert!(number(&farther, "far") > 4.0, "{farther:?}");
        // With Ctrl, the wheel always zooms.
        let nearer = run(
            &mut world,
            json!([{"scroll": "view", "by": [0, -300], "ctrl": true}]),
            None,
        )
        .unwrap();
        assert!(
            number(&nearer, "far") < number(&farther, "far"),
            "{nearer:?}"
        );
        // Shift pans: the target moves, here its named x, to the left as the hand goes right.
        let panned = run(
            &mut world,
            json!([{"drag": "view", "from": [0.5, 0.5], "to": [0.7, 0.5], "shift": true}]),
            None,
        )
        .unwrap();
        assert_ne!(number(&panned, "x"), 0.0, "{panned:?}");
        assert_eq!(
            number(&panned, "yaw"),
            number(&nearer, "yaw"),
            "a pan turns nothing"
        );

        // A click reaches a scene with a `do` alone, and picks a point of it only where scenes are drawn: not in a
        // canvas without a renderer, as this one. A scene whose `orbit` is false takes no drag.
        let clicked = run(&mut world, json!([{"click": "view"}]), None).unwrap_err();
        assert_eq!(clicked.code, Code::BadRequest);
        assert!(
            clicked.message.contains("is a scene without a `do`"),
            "{}",
            clicked.message
        );
        let unpicked = run(&mut world, json!([{"click": "sends"}]), None).unwrap_err();
        assert_eq!(unpicked.code, Code::BadRequest);
        assert!(
            unpicked.message.contains("draws no scenes")
                && unpicked.hint.contains("CANVAS_HEADLESS=render"),
            "{unpicked:?}"
        );
        let kept_off = run(
            &mut world,
            json!([{"drag": "still", "from": [0.5, 0.5], "to": [0.1, 0.5]}]),
            None,
        )
        .unwrap_err();
        assert_eq!(kept_off.code, Code::BadRequest);
        assert!(
            kept_off.message.contains("`orbit` false"),
            "{}",
            kept_off.message
        );
    }

    #[test]
    fn each_control_changes_its_value_as_the_stand_in_clicks_drags_and_types_through_it() {
        let dir = TestDir::new("stand-in-controls");
        let mut world = canvas(&dir, controls(), &start());

        let pressed = run(
            &mut world,
            json!([{"click": "play"}, {"click": "play"}, {"click": "loop"}]),
            None,
        )
        .unwrap();
        // The third option, one per line, and three quarters along a slider from 0 to 100 by 25.
        let picked = run(
            &mut world,
            json!([{"click": "chord", "at": [0.1, 0.85]}, {"click": "level", "at": [0.75, 0.5]}]),
            None,
        )
        .unwrap();
        let dragged = run(
            &mut world,
            json!([{"drag": "tempo", "from": [0.5, 0.5], "to": [1.0, 0.5]}]),
            None,
        )
        .unwrap();
        let typed = run(
            &mut world,
            json!([{"click": "notes"}, {"type": "hello"}]),
            None,
        )
        .unwrap();
        // The field keeps the keyboard focus from one call to the next.
        let more = run(
            &mut world,
            json!([{"type": " world"}, {"key": "Backspace"}]),
            None,
        )
        .unwrap();

        let value = |state: &State, name: &str| state[&id(name)].clone();
        assert_eq!(
            value(&pressed, "plays"),
            StateValue::Number(2.0),
            "each press adds 1"
        );
        assert_eq!(value(&pressed, "looped"), StateValue::Bool(true));
        assert_eq!(value(&picked, "chord"), StateValue::Text("Am".into()));
        assert_eq!(value(&picked, "level"), StateValue::Number(75.0));
        let StateValue::Number(bpm) = value(&dragged, "bpm") else {
            panic!("{dragged:?}");
        };
        assert!(
            bpm > 90.0 && bpm <= 400.0 && bpm.fract() == 0.0,
            "dragged to {bpm}"
        );
        assert_eq!(value(&typed, "notes"), StateValue::Text("hello".into()));
        assert_eq!(value(&more, "notes"), StateValue::Text("hello worl".into()));
        let boards = world.resource::<Boards>();
        let board = boards.find(&id("s1"), &id("song")).unwrap();
        assert_eq!(board.revision, 1, "a control's change is no revision");
        assert_eq!(board.values, more);
        assert!(
            boards.has_unsaved(),
            "kept as the person's are, by the end of the frame"
        );
    }

    #[test]
    fn a_guard_that_gives_no_value_holds_as_false_and_live_words_keep_to_a_controls_cap() {
        use symbios_canvas_protocol::{EventKind, MAX_LABEL_BYTES};

        let dir = TestDir::new("stand-in-live-guards");
        let live = |item: HeldItem, live: serde_json::Value| HeldItem {
            live: serde_json::from_value(live).unwrap(),
            ..item
        };
        let v = |name: &str| json!({"value": name});
        // Past the 65,536 bytes of a text value: no value.
        let long = json!({"format": ["{}{}", v("long"), v("long")]});
        // A word of 4,098 bytes, whose last character, of three bytes, crosses the cap of a control's words.
        let words = "€".repeat(MAX_LABEL_BYTES / 3 + 1);
        let items = vec![
            // The board the critic confirmed, a = b = budget = 1e308: the sum is the largest number, past the budget.
            live(
                button("buy", "buys"),
                json!({"enabled": {"le": [{"add": [v("a"), v("b")]}, v("budget")]}}),
            ),
            live(
                button("send", "sends"),
                json!({"enabled": {"ne": [long, ""]}}),
            ),
            live(
                button("secret", "sends"),
                json!({"shown": {"eq": [long, ""]}}),
            ),
            live(button("say", "says"), json!({"label": v("words")})),
        ];
        let state = json!({
            "a": 1e308, "b": 1e308, "budget": 1e308, "buys": 0, "sends": 0, "says": 0,
            "long": "w".repeat(40_000), "words": words,
        });
        let mut world = canvas(&dir, items, &state);

        let buy = run(&mut world, json!([{"click": "buy"}]), None).unwrap_err();
        let send = run(&mut world, json!([{"click": "send"}]), None).unwrap_err();
        let secret = run(&mut world, json!([{"click": "secret"}]), None).unwrap_err();
        // The button is as wide as its first 500 characters: its left end is in sight.
        let said = run(
            &mut world,
            json!([{"click": "say", "at": [0.01, 0.5]}]),
            None,
        )
        .unwrap();

        assert!(
            buy.message
                .starts_with("input[0]: the control `buy` is not enabled")
                && buy.message.contains("as its live `enabled` gives false,"),
            "{}",
            buy.message
        );
        assert!(
            send.message
                .contains("as its live `enabled` gives no value, and it takes no input"),
            "{}",
            send.message
        );
        assert!(
            secret
                .message
                .contains("its live `shown`, or that of a layout node it is in, gives no value"),
            "{}",
            secret.message
        );
        assert_eq!(said[&id("buys")], StateValue::Number(0.0));
        assert_eq!(said[&id("says")], StateValue::Number(1.0));
        let page = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        let labels: Vec<&str> = page
            .events
            .iter()
            .filter_map(|event| match &event.what {
                EventKind::Press { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        let cut = "€".repeat(MAX_LABEL_BYTES / 3);
        assert_eq!(
            labels,
            [cut.as_str()],
            "cut where a character ends, at or below the cap"
        );
        assert!(cut.len() <= MAX_LABEL_BYTES && words.len() > MAX_LABEL_BYTES);
    }

    #[test]
    fn a_button_the_stand_in_clicks_is_a_press_event_by_the_stand_in_and_no_other_control_is_one() {
        use symbios_canvas_protocol::{By, EventKind};

        let dir = TestDir::new("stand-in-press");
        let mut world = canvas(&dir, controls(), &start());

        run(
            &mut world,
            json!([
                {"click": "play"},
                {"click": "loop"},
                {"click": "level", "at": [0.75, 0.5]},
                {"click": "notes"},
                {"type": "hello"},
                {"click": "play"}
            ]),
            None,
        )
        .unwrap();

        let page = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        let presses: Vec<(u64, By, &EventKind)> = page
            .events
            .iter()
            .map(|event| (event.seq, event.by, &event.what))
            .collect();
        let play = EventKind::Press {
            item: id("play"),
            label: "Play".into(),
        };
        assert_eq!(
            presses,
            [(1, By::StandIn, &play), (2, By::StandIn, &play)],
            "each press of the button, and nothing the other controls changed"
        );
        assert!(page.events.iter().all(|event| event.board == id("song")));
    }

    #[test]
    fn a_key_held_with_hold_stays_down_on_the_page_for_the_boards_held_until_a_step_lets_it_go() {
        let dir = TestDir::new("stand-in-hold");
        let mut world = made(
            &dir,
            Document {
                keys: serde_json::from_value(json!({
                    "W": [{"step": "plays"}],
                    "Num1": [{"set": {"bpm": {"choose": [{"held": "ArrowLeft"}, 1, 2]}}}]
                }))
                .unwrap(),
                when: Vec::new(),
                title: "Song".into(),
                items: controls(),
                layout: None,
                state: serde_json::from_value(start()).unwrap(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            },
        );
        let held = |world: &World, key: &str| {
            world
                .resource::<Boards>()
                .key_held(&id("s1"), &id("song"), key)
        };
        let plays = |values: &State| values[&id("plays")].clone();

        // The press runs the key's binding once, as any press does, and the key stays down after the call; held
        // again, it is a repeat, which runs nothing.
        let pressed = run(&mut world, json!([{"key": "W", "hold": true}]), None).unwrap();
        assert_eq!(plays(&pressed), StateValue::Number(1.0));
        assert!(held(&world, "W") && !held(&world, "ArrowLeft"));
        assert!(
            !world
                .resource::<Boards>()
                .key_held(&id("s2"), &id("song"), "W")
        );
        let again = run(&mut world, json!([{"key": "W", "hold": true}]), None).unwrap();
        assert_eq!(plays(&again), StateValue::Number(1.0));
        // A key by a name egui reads for it is held by the name a board gives it, and an action that another key
        // runs reads it.
        let read = run(
            &mut world,
            json!([{"key": "Left", "hold": true}, {"key": "Num1"}]),
            None,
        )
        .unwrap();
        assert_eq!(read[&id("bpm")], StateValue::Number(1.0));
        assert!(held(&world, "W") && held(&world, "ArrowLeft"));
        // A plain press of a key held down is refused: it is down already.
        let down = run(&mut world, json!([{"key": "Num1"}, {"key": "W"}]), None).unwrap_err();
        assert_eq!(
            (down.code, down.message.as_str()),
            (
                Code::BadRequest,
                "input[1]: the key `W` is held down, by a step with `hold` before it; the steps before it ran, and \
                 what they changed stays"
            )
        );
        assert!(
            down.hint.contains(r#"{"key": "W", "hold": false}"#),
            "{}",
            down.hint
        );
        assert!(held(&world, "W"), "still held");
        // Let go, each is held no more, the other still is, and a press of it runs its binding again.
        let let_go = run(
            &mut world,
            json!([{"key": "ArrowLeft", "hold": false}, {"key": "Num1"}]),
            None,
        )
        .unwrap();
        assert_eq!(let_go[&id("bpm")], StateValue::Number(2.0));
        assert!(held(&world, "W") && !held(&world, "ArrowLeft"));
        let free = run(
            &mut world,
            json!([{"key": "W", "hold": false}, {"key": "W"}]),
            None,
        )
        .unwrap();
        assert_eq!(plays(&free), StateValue::Number(2.0));
        assert!(!held(&world, "W"));
        // A modifier key is no key a board can ask about, so none is held for one.
        let shift = run(
            &mut world,
            json!([{"key": "ShiftLeft", "hold": true}]),
            None,
        )
        .unwrap_err();
        assert_eq!(shift.code, Code::BadRequest);
        assert!(
            shift.message.contains("ShiftLeft, a modifier key"),
            "{}",
            shift.message
        );
    }

    #[test]
    fn a_bound_key_an_item_clicked_and_a_field_sent_from_run_their_actions_and_a_field_keeps_its_keys()
     {
        use symbios_canvas_protocol::{By, EventKind};

        let dir = TestDir::new("stand-in-actions");
        let words = "Click me";
        Store::open(&dir.join("store"), MAX_STORE_BYTES)
            .unwrap()
            .put(words.as_bytes())
            .unwrap();
        let mut items = controls();
        for held in &mut items {
            if held.id == id("notes") {
                held.actions =
                    serde_json::from_value(json!([{"send": "noted", "values": ["notes"]}]))
                        .unwrap();
            }
        }
        let mut story = control(
            "story",
            json!({"kind": "field", "label": "Story", "value": "story", "lines": 3}),
        );
        story.actions =
            serde_json::from_value(json!([{"send": "told", "values": ["story"]}])).unwrap();
        items.push(story);
        let mut state = start();
        state["story"] = json!("");
        items.push(HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: serde_json::from_value(json!([{"toggle": "looped"}])).unwrap(),
            live: Default::default(),
            id: id("words"),
            title: Some("Words".into()),
            caption: None,
            content: HeldContent::Text {
                hash: crate::store::content_hash(words.as_bytes()),
                size: words.len() as u64,
            },
        });
        let mut world = made(
            &dir,
            Document {
                keys: serde_json::from_value(
                    json!({"Num1": [{"step": "plays"}], "Ctrl+ArrowRight": [{"step": "bpm", "by": 10}]}),
                )
                .unwrap(),
                when: Vec::new(),
                title: "Song".into(),
                items,
                layout: None,
                state: serde_json::from_value(state).unwrap(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            },
        );

        let keyed = run(
            &mut world,
            json!([
                {"key": "Num1"},
                {"key": "ArrowRight", "ctrl": true},
                {"key": "ArrowRight"},
                {"click": "words"}
            ]),
            None,
        )
        .unwrap();
        // The field has the keyboard: the key it takes runs nothing, and Enter sends from it.
        let sent = run(
            &mut world,
            json!([{"click": "notes"}, {"type": "hi"}, {"key": "1"}, {"key": "Enter"}]),
            None,
        )
        .unwrap();
        // In a field of several lines Enter starts a line, and Ctrl+Enter sends.
        let told = run(
            &mut world,
            json!([{"click": "story"}, {"type": "a"}, {"key": "Enter"}, {"type": "b"}, {"key": "Enter", "ctrl": true}]),
            None,
        )
        .unwrap();

        assert_eq!(keyed[&id("plays")], StateValue::Number(1.0));
        assert_eq!(
            keyed[&id("bpm")],
            StateValue::Number(100.0),
            "Ctrl+ArrowRight, and not ArrowRight alone"
        );
        assert_eq!(
            keyed[&id("looped")],
            StateValue::Bool(true),
            "the text's `do`"
        );
        assert_eq!(sent[&id("plays")], StateValue::Number(1.0));
        assert_eq!(sent[&id("notes")], StateValue::Text("hi".into()));
        assert_eq!(told[&id("story")], StateValue::Text("a\nb".into()));
        let page = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        let events: Vec<(By, &EventKind)> = page
            .events
            .iter()
            .map(|event| (event.by, &event.what))
            .collect();
        assert_eq!(
            events,
            [
                (
                    By::StandIn,
                    &EventKind::Send {
                        link: None,
                        what: id("noted"),
                        values: State::from([(id("notes"), StateValue::Text("hi".into()))]),
                        item: Some(id("notes")),
                        label: Some("Notes".into()),
                        point: None,
                        shape: None,
                        node: None,
                        normal: None,
                        mesh: None,
                        key: None,
                        when: None,
                        clock: None,
                        beat: None,
                        at: None,
                    }
                ),
                (
                    By::StandIn,
                    &EventKind::Send {
                        link: None,
                        what: id("told"),
                        values: State::from([(id("story"), StateValue::Text("a\nb".into()))]),
                        item: Some(id("story")),
                        label: Some("Story".into()),
                        point: None,
                        shape: None,
                        node: None,
                        normal: None,
                        mesh: None,
                        key: None,
                        when: None,
                        clock: None,
                        beat: None,
                        at: None,
                    }
                )
            ]
        );
    }

    /// An image item of `size` pixels, the content `hash` names, whose `do` sends `picked`.
    fn picked(item: &str, hash: &str, size: [u32; 2]) -> HeldItem {
        HeldItem {
            actions: serde_json::from_value(json!([{"send": "picked"}])).unwrap(),
            ..control(
                item,
                json!({"kind": "image", "hash": hash, "format": "png", "size": 3, "width": size[0],
                       "height": size[1]}),
            )
        }
    }

    /// The `point` of each `send` the session `s1` recorded, in order.
    fn points(world: &mut World) -> Vec<Option<[u32; 2]>> {
        let page = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        page.events
            .iter()
            .map(|event| match &event.what {
                symbios_canvas_protocol::EventKind::Send { point, .. } => {
                    point.map(|point| match point {
                        symbios_canvas_protocol::Point::Pixel(pixel) => pixel,
                        units => panic!("an image's click at {units:?}"),
                    })
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_clicks_at_names_a_pixel_of_an_image_with_a_do_at_any_scale() {
        let dir = TestDir::new("stand-in-pixels");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let big = store.put(&crate::items::tests::png(3000, 2000)).unwrap();
        let small = store.put(&crate::items::tests::png(640, 400)).unwrap();
        let mut world = canvas(
            &dir,
            vec![
                picked("big", big.as_str(), [3000, 2000]),
                picked("small", small.as_str(), [640, 400]),
            ],
            &json!({}),
        );
        let clicks = |item: &str| {
            [[0.0, 0.0], [1.0, 1.0], [0.5, 0.5]].map(|at| json!({"click": item, "at": at}))
        };

        // On a page as wide as the default one, the large image is drawn smaller than it is stored, the small one at
        // its size.
        run(
            &mut world,
            json!([clicks("big"), clicks("small")].concat()),
            Some(Size {
                width: 1280,
                height: 1400,
            }),
        )
        .unwrap();
        let drawn = |item: &str| {
            world.resource::<StandIn>().pages[&(id("s1"), id("song"))].places[&id(item)]
        };
        let (scaled, own) = (drawn("big").rect, drawn("small").rect);

        assert!(
            scaled.width() < 1280.0 && scaled.width() > 1000.0,
            "{scaled:?}"
        );
        assert_eq!(own.size(), egui::vec2(640.0, 400.0));
        assert_eq!(
            points(&mut world),
            [
                Some([0, 0]),
                Some([2999, 1999]),
                Some([1500, 1000]),
                Some([0, 0]),
                Some([639, 399]),
                Some([320, 200])
            ]
        );
    }

    #[test]
    fn a_click_on_an_image_whose_picture_is_not_there_records_a_send_without_a_point() {
        let dir = TestDir::new("stand-in-not-there");
        // A content the store lacks: it fails to load, and the patch in its place says so.
        let mut world = canvas(
            &dir,
            vec![picked(
                "gone",
                "0e7d91c4b2f35a6819e2d3c4b5a69788",
                [3000, 2000],
            )],
            &json!({}),
        );

        run(
            &mut world,
            json!([{"click": "gone"}, {"click": "gone", "at": [0.25, 0.75]}]),
            None,
        )
        .unwrap();

        assert_eq!(points(&mut world), [None, None]);
    }

    #[test]
    fn a_click_on_a_drawing_with_a_do_sends_the_spot_in_its_units_and_the_shape_it_fell_on() {
        let dir = TestDir::new("stand-in-drawing");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // 100 units a side drawn at 200 points: two points a unit.
        let drawing: symbios_canvas_protocol::Content = serde_json::from_value(json!({
            "kind": "draw", "view": [0, 0, 100, 100], "size": [200, 200], "shapes": [
                {"id": "under", "rect": [0, 0, 50, 100], "fill": "blue"},
                {"id": "dot", "circle": [75, 50, 10], "fill": "red"},
                {"group": [{"circle": [75, 85, 8]}], "id": "ring", "stroke": "green", "stroke_width": 2}
            ]
        }))
        .unwrap();
        let bytes = drawing.stored().unwrap();
        let hash = store.put(&bytes).unwrap();
        let item = HeldItem {
            actions: serde_json::from_value(json!([{"send": "picked"}])).unwrap(),
            ..control(
                "chord",
                json!({"kind": "draw", "hash": hash.as_str(), "size": bytes.len(), "shapes": 4,
                       "view": [0, 0, 100, 100], "drawn": [200, 200]}),
            )
        };
        let mut world = canvas(&dir, vec![item], &json!({}));

        // On the rectangle, on the dot, beside both, and on the stroke of a shape with no id in a group with one.
        run(
            &mut world,
            json!([
                {"click": "chord", "at": [0.25, 0.5]},
                {"click": "chord", "at": [0.75, 0.5]},
                {"click": "chord", "at": [0.75, 0.15]},
                {"click": "chord", "at": [0.83, 0.85]}
            ]),
            None,
        )
        .unwrap();

        let place = world.resource::<StandIn>().pages[&(id("s1"), id("song"))].places[&id("chord")];
        assert_eq!(place.rect.size(), egui::vec2(200.0, 200.0));
        let page = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        let sent: Vec<([f64; 2], Option<String>)> = page
            .events
            .iter()
            .map(|event| match &event.what {
                symbios_canvas_protocol::EventKind::Send {
                    point: Some(symbios_canvas_protocol::Point::Units(point)),
                    shape,
                    ..
                } => (*point, shape.as_ref().map(ToString::to_string)),
                other => panic!("{other:?}"),
            })
            .collect();
        // A spot `at` is half a point inside the drawing's edges: (0.5 + at * 199) / 2 units from its corner.
        let units = |at: f64| (0.5 + at * 199.0) / 2.0;
        let expected = [
            ([0.25, 0.5], Some("under")),
            ([0.75, 0.5], Some("dot")),
            ([0.75, 0.15], None),
            ([0.83, 0.85], Some("ring")),
        ];
        assert_eq!(sent.len(), expected.len());
        for ((point, shape), (at, named)) in sent.iter().zip(expected) {
            assert_eq!(shape.as_deref(), named, "{point:?}");
            for (got, at) in point.iter().zip(at) {
                assert!((got - units(at)).abs() < 0.002, "{point:?} for {at}");
                // Rounded to 0.001 of a unit.
                assert!(
                    ((got * 1000.0).round() - got * 1000.0).abs() < 1e-6,
                    "{got}"
                );
            }
        }
    }

    /// A note as a test reads it: its number, its writer, and its place, item and point.
    type Noted = (u64, Source, Option<String>, Option<[u32; 2]>);

    /// The session `s1`'s board `song`'s notes: number, writer, item and point, oldest first.
    fn noted(world: &World) -> Vec<Noted> {
        world
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap()
            .notes
            .list
            .iter()
            .map(|note| {
                (
                    note.note,
                    note.by,
                    note.item.as_ref().map(ToString::to_string),
                    note.point,
                )
            })
            .collect()
    }

    #[test]
    fn a_note_step_writes_the_stand_ins_note_at_the_pixel_of_its_spot_and_records_its_event() {
        let dir = TestDir::new("stand-in-notes");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let big = store.put(&crate::items::tests::png(3000, 2000)).unwrap();
        let mut plain = picked("plain", big.as_str(), [3000, 2000]);
        plain.actions = Vec::new();
        let mut world = canvas(
            &dir,
            vec![
                plain,
                picked("gone", "0e7d91c4b2f35a6819e2d3c4b5a69788", [300, 200]),
                button("play", "plays"),
            ],
            &json!({"plays": 0}),
        );

        run(
            &mut world,
            json!([
                {"note": "On the board."},
                {"note": "On the button.", "on": "play"},
                {"note": "Here.", "on": "plain", "at": [0.25, 0.75]},
                {"note": "Not there yet.", "on": "gone", "at": [0.5, 0.5]}
            ]),
            Some(Size {
                width: 1280,
                height: 1400,
            }),
        )
        .unwrap();
        let page = world.resource_mut::<EventLog>().page(&id("s1"), 0, None);

        assert_eq!(
            noted(&world),
            [
                (1, Source::StandIn, None, None),
                (2, Source::StandIn, Some("play".into()), None),
                (3, Source::StandIn, Some("plain".into()), Some([750, 1499])),
                (4, Source::StandIn, Some("gone".into()), None),
            ],
            "the pixel of the spot, at the image's scale; on the image whose picture is not there"
        );
        assert_eq!(page.events.len(), 4, "one note event each");
        assert!(
            page.events
                .iter()
                .all(|event| event.by == symbios_canvas_protocol::By::StandIn)
        );
        assert_eq!(
            page.events[2].what,
            symbios_canvas_protocol::EventKind::Note {
                note: 3,
                item: Some(id("plain")),
                point: Some([750, 1499]),
                at: None,
                node: None,
                text: "Here.".into()
            }
        );
        assert_eq!(
            world
                .resource::<Boards>()
                .find(&id("s1"), &id("song"))
                .unwrap()
                .revision,
            1,
            "a note makes no revision"
        );
    }

    #[test]
    fn a_rate_step_rates_the_boards_latest_revision_by_the_stand_in_once_per_pick() {
        use symbios_canvas_protocol::{By, EventKind};
        let dir = TestDir::new("stand-in-rate");
        let mut world = canvas(&dir, vec![button("play", "plays")], &json!({"plays": 0}));

        let state = run(
            &mut world,
            json!([
                {"rate": "helpful"},
                {"rate": "helpful"},
                {"click": "play"},
                {"rate": "not_helpful"}
            ]),
            None,
        )
        .unwrap();
        let held = world
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap()
            .rated;
        world
            .resource_mut::<Boards>()
            .make(&id("s1"), &id("song"), "Song, v2")
            .unwrap();
        run(&mut world, json!([{"rate": "not_helpful"}]), None).unwrap();
        let seen: Vec<(By, EventKind)> = world
            .resource_mut::<EventLog>()
            .page(&id("s1"), 0, None)
            .events
            .into_iter()
            .map(|event| (event.by, event.what))
            .collect();

        assert_eq!(state[&id("plays")], StateValue::Number(1.0));
        assert_eq!(held, Some(false), "the last pick is the board's");
        let rating = |helpful, revision| (By::StandIn, EventKind::Rating { helpful, revision });
        assert_eq!(
            seen,
            [
                rating(true, 1),
                (
                    By::StandIn,
                    EventKind::Press {
                        item: id("play"),
                        label: "play".into()
                    }
                ),
                rating(false, 1),
                rating(false, 2)
            ],
            "the same pick again records nothing; the other one, and a pick at a new revision, do"
        );
    }

    #[test]
    fn a_note_step_with_a_problem_is_refused_before_any_step_runs() {
        let dir = TestDir::new("stand-in-notes-refused");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let small = store.put(&crate::items::tests::png(200, 100)).unwrap();
        let mut world = canvas(
            &dir,
            vec![
                picked("small", small.as_str(), [200, 100]),
                button("play", "plays"),
            ],
            &json!({"plays": 0}),
        );
        let press = json!({"click": "play"});
        let refused = |world: &mut World, step: serde_json::Value| {
            run(world, json!([press, step]), None).unwrap_err()
        };

        let blank = refused(&mut world, json!({"note": "  "}));
        let long = refused(
            &mut world,
            json!({"note": "a".repeat(symbios_canvas_protocol::MAX_NOTE_BYTES + 1)}),
        );
        let missing = refused(&mut world, json!({"note": "a", "on": "gone"}));
        let not_image = refused(
            &mut world,
            json!({"note": "a", "on": "play", "at": [0.5, 0.5]}),
        );
        let out_of_sight = run(
            &mut world,
            json!([{"note": "a", "on": "small", "at": [0.5, 0.5]}]),
            Some(Size {
                width: 640,
                height: 64,
            }),
        )
        .unwrap_err();
        for _ in 0..MAX_NOTES - 1 {
            world
                .resource_mut::<Boards>()
                .add_note(
                    &id("s1"),
                    &id("song"),
                    Source::Agent,
                    "a".into(),
                    Spot::default(),
                    None,
                )
                .unwrap();
        }
        let two_past = run(
            &mut world,
            json!([press, {"note": "a"}, {"note": "b"}]),
            None,
        )
        .unwrap_err();

        assert_eq!(
            (blank.code, blank.message.as_str()),
            (Code::BadContent, "input[1]: a note's text is blank")
        );
        assert_eq!(long.code, Code::TooLarge);
        assert_eq!(missing.code, Code::NoSuchItem);
        assert_eq!(not_image.code, Code::BadContent, "{}", not_image.message);
        assert_eq!(out_of_sight.code, Code::BadRequest);
        assert!(
            out_of_sight
                .message
                .contains("the image `small` is out of sight"),
            "{}",
            out_of_sight.message
        );
        assert_eq!(
            two_past.code,
            Code::TooLarge,
            "the second note is one past the cap"
        );
        assert!(
            two_past.message.starts_with("input[2]: "),
            "{}",
            two_past.message
        );
        let values = world
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap();
        assert_eq!(
            values.values[&id("plays")],
            StateValue::Number(0.0),
            "no step ran: the press before each refused step did not"
        );
        assert_eq!(values.notes.list.len(), MAX_NOTES - 1);
    }

    #[test]
    fn a_call_that_cannot_run_whole_is_refused_before_any_step_runs() {
        let dir = TestDir::new("stand-in-refused");
        let mut items = controls();
        items.push(HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("words"),
            title: None,
            caption: None,
            content: HeldContent::Text {
                hash: crate::store::content_hash(b"words"),
                size: 5,
            },
        });
        let mut world = canvas(&dir, items, &start());
        let mut refused = |input: serde_json::Value, size: Option<Size>| {
            run(&mut world, input, size).unwrap_err()
        };
        let press = json!({"click": "play"});

        let ghost = refused(json!([press, {"click": "ghost"}]), None);
        let words = refused(
            json!([press, {"drag": "words", "from": [0, 0], "to": [1, 1]}]),
            None,
        );
        let key = refused(json!([press, {"key": "Hyper"}]), None);
        let kept = refused(json!([press, {"key": "F5", "hold": true}]), None);
        let many = refused(json!(vec![press.clone(); Step::MOST_IN_A_CALL + 1]), None);
        let tiny = refused(
            json!([press]),
            Some(Size {
                width: 8,
                height: 8,
            }),
        );
        let below = refused(
            json!([press, {"type": "x"}, {"click": "notes"}]),
            Some(Size {
                width: 1280,
                height: 160,
            }),
        );
        let input: Vec<Step> = serde_json::from_value(json!([press])).unwrap();
        let elsewhere = answer(&mut world, &id("s2"), &id("song"), &input, None).unwrap_err();

        assert_eq!(
            (ghost.code, ghost.message.as_str()),
            (
                Code::NoSuchItem,
                "input[1]: board `song` has no item `ghost`"
            )
        );
        assert_eq!(
            (words.code, words.message.as_str()),
            (
                Code::BadRequest,
                "input[1]: the item `words` is a text without a `do`, and a step aims at a control"
            )
        );
        assert_eq!(
            (key.code, key.message.as_str()),
            (Code::BadRequest, "input[1]: egui names no key `Hyper`")
        );
        assert_eq!(
            (kept.code, kept.message.as_str()),
            (
                Code::BadRequest,
                "input[1]: `hold` keeps a key down for a board's `held`, and `held` asks about F5, which the canvas \
                 takes for itself"
            )
        );
        assert_eq!(many.code, Code::TooLarge);
        assert_eq!(
            (tiny.code, tiny.message.as_str()),
            (Code::BadContent, "a stand-in's page of 8x8 is out of range")
        );
        assert_eq!(below.code, Code::BadRequest);
        assert!(
            below.message.starts_with(
                "input[2]: the control `notes` is out of sight on the stand-in's page of 1280x160"
            ),
            "{}",
            below.message
        );
        assert_eq!(elsewhere.code, Code::NoSuchBoard);
        let board = world
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap();
        assert_eq!(
            board.values,
            serde_json::from_value::<State>(start()).unwrap(),
            "no step ran"
        );
    }

    #[test]
    fn a_number_typed_counts_whole_once_enter_is_pressed() {
        let dir = TestDir::new("stand-in-typed-number");
        let items = vec![control(
            "count",
            json!({"kind": "number", "label": "Count", "value": "count", "step": 5}),
        )];
        let mut world = canvas(&dir, items, &json!({"count": 20}));

        // A click gives the box the keyboard focus with its text selected, which what is typed takes the place of,
        // a key at a time, as a person types.
        let typed = run(
            &mut world,
            json!([{"click": "count"}, {"type": "1"}, {"type": "5"}]),
            None,
        )
        .unwrap();
        let entered = run(&mut world, json!([{"key": "Enter"}]), None).unwrap();

        // Taken a key at a time, "1" would have been kept to the step as 0, which egui then shows in place of the
        // text typed, and "5" typed after it would have made 5.
        assert_eq!(
            typed[&id("count")],
            StateValue::Number(20.0),
            "nothing typed counts before Enter"
        );
        assert_eq!(entered[&id("count")], StateValue::Number(15.0));
    }

    #[test]
    fn a_step_whose_control_an_earlier_step_moved_out_of_sight_fails_the_call_with_the_earlier_steps_done()
     {
        let dir = TestDir::new("stand-in-moved");
        let items = vec![
            control(
                "notes",
                json!({"kind": "field", "label": "Notes", "value": "notes", "lines": 3}),
            ),
            control(
                "go",
                json!({"kind": "button", "label": "Go", "value": "goes"}),
            ),
        ];
        let mut world = canvas(&dir, items, &json!({"notes": "", "goes": 0}));
        let tall = Size {
            width: 1280,
            height: 2000,
        };
        run(&mut world, json!([]), Some(tall)).unwrap();
        let bottom = world.resource::<StandIn>().pages[&(id("s1"), id("song"))].places[&id("go")]
            .rect
            .bottom();
        // A page that ends a little below the button, which a field grown by many lines pushes past its end.
        let short = Size {
            width: 1280,
            height: bottom.ceil() as u32 + 16,
        };
        let words = "a word or two ".repeat(200);

        let moved = run(
            &mut world,
            json!([{"click": "notes"}, {"type": words}, {"click": "go"}]),
            Some(short),
        )
        .unwrap_err();

        assert_eq!(moved.code, Code::BadRequest);
        assert!(
            moved
                .message
                .starts_with("input[2]: the control `go` is out of sight")
                && moved.message.ends_with(
                    "where a step before it moved it; the steps before it ran, and what they changed stays"
                ),
            "{}",
            moved.message
        );
        let board = world
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap();
        assert_eq!(board.values[&id("notes")], StateValue::Text(words));
        assert_eq!(board.values[&id("goes")], StateValue::Number(0.0));
    }

    #[test]
    fn a_page_that_holds_no_scrolling_region_scrolls_as_a_board_so_its_end_is_in_reach() {
        let dir = TestDir::new("stand-in-deep-page");
        // A text for each line of the page, each kept in the store, and the button at the end of the page.
        let mut items = Vec::new();
        let mut lines = Vec::new();
        {
            let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
            for number in 0..60 {
                let words = format!("Line {number} of a long page");
                store.put(words.as_bytes()).unwrap();
                items.push(HeldItem {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id(&format!("line{number}")),
                    title: None,
                    caption: None,
                    content: HeldContent::Text {
                        hash: crate::store::content_hash(words.as_bytes()),
                        size: words.len() as u64,
                    },
                });
                lines.push(json!({"item": format!("line{number}")}));
            }
        }
        items.push(button("deep", "deep"));
        items.push(button("x", "x"));
        lines.push(json!({"item": "deep"}));
        let layout =
            json!({"pages": [{"column": lines}, {"scroll": {"item": "x"}}], "page": "page"});
        let mut world = laid_out(
            &dir,
            items,
            &json!({"page": 0, "deep": 0, "x": 0}),
            Some(layout),
        );

        let below = run(&mut world, json!([{"click": "deep"}]), None).unwrap_err();
        let pressed = run(
            &mut world,
            json!([{"scroll": "line0", "by": [0, 100_000]}, {"click": "deep"}]),
            None,
        )
        .unwrap();

        assert!(
            below
                .message
                .starts_with("input[0]: the control `deep` is out of sight"),
            "{}",
            below.message
        );
        assert_eq!(pressed[&id("deep")], StateValue::Number(1.0));
        let deep = drawn_at(&world, "deep");
        assert_eq!(deep.seen, deep.rect, "scrolled into sight: {deep:?}");
    }

    #[test]
    fn two_feeds_side_by_side_scroll_each_on_its_own_between_a_header_and_a_footer_that_stay() {
        let dir = TestDir::new("stand-in-two-feeds");
        let feed = |prefix: &str| -> (Vec<HeldItem>, serde_json::Value) {
            let names: Vec<String> = (0..80).map(|number| format!("{prefix}{number}")).collect();
            let posts: Vec<serde_json::Value> =
                names.iter().map(|name| json!({"item": name})).collect();
            (
                names.iter().map(|name| button(name, "posts")).collect(),
                json!({"scroll": {"column": posts}}),
            )
        };
        let ((left, left_node), (right, right_node)) = (feed("a"), feed("b"));
        let mut items = vec![button("head", "heads"), button("foot", "feet")];
        items.extend(left);
        items.extend(right);
        let layout = json!({"column": [
            {"item": "head"},
            {"row": [left_node, right_node]},
            {"item": "foot"}
        ]});
        let mut world = laid_out(
            &dir,
            items,
            &json!({"heads": 0, "feet": 0, "posts": 0}),
            Some(layout),
        );

        let footed = run(&mut world, json!([{"click": "foot"}]), None).unwrap();
        let (foot, b0) = (drawn_at(&world, "foot"), drawn_at(&world, "b0"));
        let left_end = run(
            &mut world,
            json!([{"scroll": "a0", "by": [0, 100_000]}, {"click": "a79"}]),
            None,
        )
        .unwrap();
        let after_left = (
            drawn_at(&world, "foot"),
            drawn_at(&world, "a0"),
            drawn_at(&world, "b0"),
        );
        let right_end = run(
            &mut world,
            json!([{"scroll": "b0", "by": [0, 100_000]}, {"click": "b79"}, {"click": "foot"}]),
            None,
        )
        .unwrap();

        assert_eq!(footed[&id("feet")], StateValue::Number(1.0));
        assert!(
            foot.rect.bottom() <= 800.0 && foot.rect.bottom() > 800.0 - 24.0,
            "the footer at the bottom of the page: {foot:?}"
        );
        assert_eq!(foot.seen, foot.rect, "the footer in sight");
        assert_eq!(left_end[&id("posts")], StateValue::Number(1.0));
        assert_eq!(
            after_left.0, foot,
            "the footer stays as the left feed scrolls"
        );
        assert_eq!(
            after_left.1.seen,
            egui::Rect::NOTHING,
            "the left feed scrolled"
        );
        assert_eq!(after_left.2, b0, "and the right one did not");
        assert_eq!(right_end[&id("posts")], StateValue::Number(2.0));
        assert_eq!(right_end[&id("feet")], StateValue::Number(2.0));
        assert_eq!(
            drawn_at(&world, "foot"),
            foot,
            "the footer stays as the right feed scrolls"
        );
        assert_eq!(drawn_at(&world, "b0").seen, egui::Rect::NOTHING);
    }

    #[test]
    fn a_click_on_a_control_that_another_covers_fails_before_the_press_and_one_on_a_spot_it_leaves_is_taken()
     {
        use symbios_canvas_protocol::EventKind;

        let state = json!({"under": 0, "over": 0});
        let items = || {
            vec![
                button("under", "under"),
                control(
                    "over",
                    json!({"kind": "button", "label": "over", "value": "over"}),
                ),
            ]
        };
        let long = || {
            vec![
                control(
                    "under",
                    json!({"kind": "button", "label": "under, a button with a long label", "value": "under"}),
                ),
                button("over", "over"),
            ]
        };
        let dir = TestDir::new("stand-in-covered");
        let mut covered = laid_out(
            &dir,
            items(),
            &state,
            Some(json!({"layers": [{"item": "under"}, {"item": "over", "at": [0, 0]}]})),
        );
        let other = TestDir::new("stand-in-uncovered");
        let mut beside = laid_out(
            &other,
            long(),
            &state,
            Some(
                json!({"layers": [{"item": "under"}, {"item": "over", "at": [0, 0], "size": [40, 40]}]}),
            ),
        );

        let failed = run(
            &mut covered,
            json!([{"click": "over"}, {"click": "under"}]),
            None,
        )
        .unwrap_err();
        let dragged = run(
            &mut covered,
            json!([{"drag": "under", "from": [0.5, 0.5], "to": [0.6, 0.5]}]),
            None,
        )
        .unwrap_err();
        let taken = run(
            &mut beside,
            json!([{"click": "under", "at": [0.9, 0.5]}]),
            None,
        )
        .unwrap();
        let still_covered = run(
            &mut beside,
            json!([{"click": "under", "at": [0.02, 0.5]}]),
            None,
        )
        .unwrap_err();

        assert_eq!(failed.code, Code::BadRequest);
        assert!(
            failed.message.starts_with(
                "input[1]: the spot of the control `under` is covered by what is drawn over it"
            ) && failed
                .message
                .ends_with("the steps before it ran, and what they changed stays"),
            "{}",
            failed.message
        );
        assert!(failed.hint.contains("`at`"), "{}", failed.hint);
        assert!(
            dragged
                .message
                .starts_with("input[0]: the spot of the control `under` is covered"),
            "{}",
            dragged.message
        );
        let values = &covered
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap()
            .values;
        assert_eq!(
            (&values[&id("over")], &values[&id("under")]),
            (&StateValue::Number(1.0), &StateValue::Number(0.0)),
            "the step before ran, and nothing was pressed for the covered one"
        );
        let page = covered.resource_mut::<EventLog>().page(&id("s1"), 0, None);
        let pressed: Vec<&EventKind> = page.events.iter().map(|event| &event.what).collect();
        assert_eq!(
            pressed,
            [&EventKind::Press {
                item: id("over"),
                label: "over".into()
            }]
        );
        assert_eq!(taken[&id("under")], StateValue::Number(1.0));
        assert_eq!(taken[&id("over")], StateValue::Number(0.0));
        assert!(
            still_covered.message.contains("is covered"),
            "{}",
            still_covered.message
        );
    }

    #[test]
    fn a_control_on_a_page_that_does_not_show_after_the_steps_before_it_says_so() {
        let dir = TestDir::new("stand-in-turned");
        let items = vec![button("next", "page"), button("back", "backs")];
        let layout = json!({"pages": [{"item": "next"}, {"item": "back"}], "page": "page"});
        let mut world = laid_out(&dir, items, &json!({"page": 0, "backs": 0}), Some(layout));

        // A press of `next` counts up the value the pages turn on, which turns the page away from it.
        let turned = run(
            &mut world,
            json!([{"click": "next"}, {"click": "next"}]),
            None,
        )
        .unwrap_err();

        assert_eq!(
            turned.message,
            "input[1]: the control `next` is not drawn on the stand-in's page of 1280x800: it is on a page that does \
             not show after the steps before it; those steps ran, and what they changed stays"
        );
        let board = world.resource::<Boards>();
        assert_eq!(
            board.find(&id("s1"), &id("song")).unwrap().values[&id("page")],
            StateValue::Number(1.0)
        );
    }

    #[test]
    fn a_step_after_the_first_reaches_a_control_that_a_step_before_it_shows() {
        let dir = TestDir::new("stand-in-shown-by-a-step");
        let go = HeldItem {
            live: serde_json::from_value(json!({"shown": {"value": "more"}})).unwrap(),
            ..button("go", "goes")
        };
        let items = vec![
            control(
                "more",
                json!({"kind": "toggle", "label": "More", "value": "more"}),
            ),
            go,
            button("next", "page"),
            button("back", "backs"),
        ];
        let layout = json!({"column": [
            {"item": "more"},
            {"item": "go"},
            {"pages": [{"item": "next"}, {"item": "back"}], "page": "page"},
        ]});
        let state = json!({"more": false, "goes": 0, "page": 0, "backs": 0});
        let mut world = laid_out(&dir, items, &state, Some(layout));
        let number = |values: &State, name: &str| values[&id(name)].clone();

        // The first step is checked before any step runs: nothing before it can show its control.
        let first = run(&mut world, json!([{"click": "go"}]), None).unwrap_err();
        // A press of `next` turns the page to `back`, which the steps after it then reach.
        let turned = run(
            &mut world,
            json!([{"click": "next"}, {"click": "back"}]),
            None,
        )
        .unwrap();
        // A control that no step before it shows fails as it runs, after them.
        let still = run(
            &mut world,
            json!([{"click": "back"}, {"click": "go"}]),
            None,
        )
        .unwrap_err();
        // The toggle that `go`'s `shown` reads shows it, and the step after it presses it.
        let shown = run(
            &mut world,
            json!([{"click": "more"}, {"click": "go"}]),
            None,
        )
        .unwrap();

        assert_eq!(first.code, Code::BadRequest);
        assert!(
            first.message.starts_with(
                "input[0]: the control `go` is not drawn on the stand-in's page of 1280x800: its live `shown`"
            ) && first.message.ends_with("gives false"),
            "{}",
            first.message
        );
        assert_eq!(
            (number(&turned, "page"), number(&turned, "backs")),
            (StateValue::Number(1.0), StateValue::Number(1.0))
        );
        assert_eq!(still.code, Code::BadRequest);
        assert!(
            still.message.starts_with("input[1]: the control `go` is not drawn")
                && still.message.ends_with(
                    "gives false after the steps before it; those steps ran, and what they changed stays"
                ),
            "{}",
            still.message
        );
        assert_eq!(
            (
                number(&shown, "more"),
                number(&shown, "goes"),
                number(&shown, "backs")
            ),
            (
                StateValue::Bool(true),
                StateValue::Number(1.0),
                StateValue::Number(2.0)
            ),
            "the press of `back` before the refused step stays"
        );
    }

    /// The entries of the feed `chat` of the board `song`: number, writer and words.
    fn chatted(world: &World) -> Vec<(u64, Source, String)> {
        world
            .resource::<Boards>()
            .find(&id("s1"), &id("song"))
            .unwrap()
            .feeds
            .get(&id("chat"))
            .map(|feed| {
                feed.entries
                    .iter()
                    .map(|entry| (entry.entry, entry.by, entry.spans[0].text.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_chat_step_sends_a_line_through_the_feeds_field_as_the_stand_ins_entry_and_chat_event() {
        use symbios_canvas_protocol::{By, EventKind};
        let dir = TestDir::new("stand-in-chat");
        let mut world = canvas(
            &dir,
            vec![
                control("chat", json!({"kind": "feed", "chat": true})),
                button("play", "plays"),
            ],
            &json!({"plays": 0}),
        );
        run(
            &mut world,
            json!([{"chat": "chat", "text": "Yes, go"}, {"chat": "chat", "text": "   "}]),
            None,
        )
        .unwrap();
        // The blank line is not sent, and its spaces stay in the field: they go with the next line, as spaces at its
        // start, which are dropped.
        run(&mut world, json!([{"click": "play"}]), None).unwrap();
        run(
            &mut world,
            json!([{"chat": "chat", "text": "ahead."}]),
            None,
        )
        .unwrap();

        assert_eq!(
            chatted(&world),
            [
                (1, Source::StandIn, "Yes, go".to_owned()),
                (2, Source::StandIn, "ahead.".to_owned())
            ],
            "the blank line was not sent, and its spaces went with the next line, without them"
        );
        let events = world
            .resource_mut::<EventLog>()
            .page(&id("s1"), 0, None)
            .events;
        let chats: Vec<(By, EventKind)> = events
            .into_iter()
            .filter(|event| matches!(event.what, EventKind::Chat { .. }))
            .map(|event| (event.by, event.what))
            .collect();
        assert_eq!(
            chats,
            [
                (
                    By::StandIn,
                    EventKind::Chat {
                        item: id("chat"),
                        entry: 1,
                        text: "Yes, go".into()
                    }
                ),
                (
                    By::StandIn,
                    EventKind::Chat {
                        item: id("chat"),
                        entry: 2,
                        text: "ahead.".into()
                    }
                ),
            ]
        );
    }

    #[test]
    fn a_chat_step_on_no_feed_a_feed_without_chat_out_of_sight_or_past_the_cap_is_refused_before_any_step()
     {
        let dir = TestDir::new("stand-in-chat-refused");
        let mut items: Vec<HeldItem> = (0..40)
            .map(|number| button(&format!("b{number}"), "plays"))
            .collect();
        items.push(control("quiet", json!({"kind": "feed"})));
        items.push(control("chat", json!({"kind": "feed", "chat": true})));
        let layout = json!({"column": [{"column": (0..40).map(|number| json!({"item": format!("b{number}")})).collect::<Vec<_>>()},
                                       {"item": "quiet"}, {"item": "chat"}]});
        let mut world = laid_out(&dir, items, &json!({"plays": 0}), Some(layout));
        let refused = |world: &mut World, step: serde_json::Value, size: Option<Size>| {
            run(world, json!([{"click": "b0"}, step]), size).unwrap_err()
        };

        let no_feed = refused(&mut world, json!({"chat": "b1", "text": "hi"}), None);
        let quiet = refused(&mut world, json!({"chat": "quiet", "text": "hi"}), None);
        let long = refused(
            &mut world,
            json!({"chat": "chat", "text": "x".repeat(symbios_canvas_protocol::MAX_CHAT_LINE_BYTES + 1)}),
            None,
        );
        let missing = refused(&mut world, json!({"chat": "gone", "text": "hi"}), None);
        let first = run(
            &mut world,
            json!([{"chat": "chat", "text": "hi"}]),
            Some(Size {
                width: 400,
                height: 200,
            }),
        )
        .unwrap_err();

        assert_eq!(no_feed.code, Code::BadRequest);
        assert!(
            no_feed
                .message
                .starts_with("input[1]: the item `b1` is a button"),
            "{}",
            no_feed.message
        );
        assert_eq!(quiet.code, Code::BadRequest);
        assert!(
            quiet.message.contains("its `chat` is false"),
            "{}",
            quiet.message
        );
        assert_eq!(long.code, Code::TooLarge);
        assert!(long.message.starts_with("input[1]: "), "{}", long.message);
        assert_eq!(missing.code, Code::NoSuchItem);
        assert_eq!(first.code, Code::BadRequest);
        assert!(first.message.contains("out of sight"), "{}", first.message);
        assert_eq!(
            world
                .resource::<Boards>()
                .find(&id("s1"), &id("song"))
                .unwrap()
                .values[&id("plays")],
            StateValue::Number(0.0),
            "no step ran"
        );
        assert_eq!(chatted(&world), []);
    }
}
