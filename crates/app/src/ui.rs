//! What the window draws: a tab per board, and the board in front, whose controls the person operates.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::{EguiContexts, egui};
use symbios_canvas_protocol::{HeldItem, Id, Keys, Node, State};

use crate::actions::{self, Run};
use crate::boards::{Boards, Source};
use crate::controls::{Controls, Press};
use crate::events::EventLog;
use crate::shown::{Loader, Shown};
use crate::tabs::{Tab, Tabs};

/// Draws the tabs and the board in front, and takes the person's pick of a tab and what the person does through the
/// board's controls, in the same frame, after the page is drawn ([`take`]): the board's values take what the person
/// changed, each button the person pressed is a press event by the person, and the actions the person set off run.
/// The tab in front counts as seen while the person is in the window.
///
/// Since egui 0.36 a panel is shown inside a `Ui`, so the canvas draws into one root `Ui` over the whole viewport,
/// as bevy_egui's own side-panel example does.
pub fn draw(
    mut contexts: EguiContexts,
    mut tabs: ResMut<Tabs>,
    // The boards and their events together, which the person's input changes.
    (mut boards, mut events): (ResMut<Boards>, ResMut<EventLog>),
    mut shown: ResMut<Shown>,
    loader: Res<Loader>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut styled: Local<bool>,
) {
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    if !*styled {
        // A text cursor that blinks would draw a frame every half second while a field has the keyboard focus.
        ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
        *styled = true;
    }
    shown.take_ready(&loader, ctx);
    // Read through the resource first, so that a frame with nothing to clear leaves it unchanged.
    let in_window = windows.single().is_ok_and(|window| window.focused);
    if in_window && tabs.front_tab().is_some_and(Tab::is_marked) {
        tabs.look();
    }

    let mut root = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("canvas"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    let mut picked = None;
    let mut done = None;
    if !tabs.tabs().is_empty() {
        egui::Panel::top("tabs")
            .resizable(false)
            .show(&mut root, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (index, tab) in tabs.tabs().iter().enumerate() {
                        if tab_button(ui, tab, tabs.front() == Some(index)).clicked() {
                            picked = Some(index);
                        }
                    }
                });
            });
    }
    egui::CentralPanel::default().show(&mut root, |ui| match tabs.front_tab() {
        Some(tab) => {
            let found = boards.find(&tab.session, &tab.board);
            let none = State::new();
            let no_keys = Keys::default();
            let mut controls = Controls::live(
                found.map_or(&none, |board| &board.values),
                egui::Id::new(("board", &tab.session, &tab.board)),
            )
            .with_keys(found.map_or(&no_keys, |board| &board.keys));
            page(
                ui,
                &Page {
                    heading: &tab.heading(),
                    session: &tab.session,
                    board: &tab.board,
                    revision: tab.revision,
                    items: found
                        .map(|board| board.items.as_slice())
                        .unwrap_or_default(),
                    layout: found.and_then(|board| board.layout.as_ref()),
                },
                &mut shown,
                &loader,
                &mut controls,
            );
            let drawn = controls.finish();
            if !drawn.changed.is_empty() || !drawn.pressed.is_empty() || !drawn.runs.is_empty() {
                done = Some((
                    tab.session.clone(),
                    tab.board.clone(),
                    drawn.changed,
                    drawn.pressed,
                    drawn.runs,
                ));
            }
        }
        None => {
            ui.centered_and_justified(|ui| {
                ui.label("No boards yet. An agent puts one here with the canvas command line.");
            });
        }
    });
    if let Some(index) = picked {
        tabs.pick(index);
    }
    if let Some((session, board, changed, pressed, runs)) = done {
        let values = !changed.is_empty() || !runs.is_empty();
        take(
            Source::Person,
            &session,
            &board,
            (changed, pressed, runs),
            &mut boards,
            &mut events,
        );
        if values {
            // What else on the page shows a changed value, such as the value beside a slider, or a value an action
            // changed, shows it in the next frame.
            ctx.request_repaint();
        }
    }
}

/// Takes what `source`, the person in the window or the stand-in in the person's place, did through the controls of
/// the session's board in a pass, in the frame of the pass: the board's values take each value `changed`, each on its
/// own, so that one the board refuses, such as text past its caps, leaves the others ([`Boards::operate`]); then each
/// button `pressed` is a press event of the board, by `source`, which answers the session's waiting `events` calls
/// in this frame ([`EventLog::press`]); then each list of actions in `runs` runs, in order ([`actions::perform`]);
/// last, the board's `when`s follow the values that differ from those before the pass ([`actions::follow`]). The
/// actions of the pass, the `when`s' with them, keep to the caps of one trigger ([`actions::Budget`]).
pub fn take(
    source: Source,
    session: &Id,
    board: &Id,
    (changed, pressed, runs): (State, Vec<Press>, Vec<Run>),
    boards: &mut Boards,
    events: &mut EventLog,
) {
    let before = actions::before(boards, session, board);
    for (name, value) in changed {
        if let Err(failure) = boards.operate(source, session, board, &State::from([(name, value)]))
        {
            debug!(
                "board {session}/{board}: a change {} made is not taken: {}",
                source.who(),
                failure.message
            );
        }
    }
    for press in pressed {
        events.press(source, session, board, &press.item, &press.label);
    }
    let mut budget = actions::Budget::default();
    actions::perform(source, session, board, &runs, &mut budget, boards, events);
    if let Some(before) = before {
        actions::follow(source, session, board, &before, &mut budget, boards, events);
    }
}

/// One tab: the board's title, then its session in small type, with a dot in the corner while it is marked.
fn tab_button(ui: &mut egui::Ui, tab: &Tab, in_front: bool) -> egui::Response {
    let mut label = egui::text::LayoutJob::default();
    label.append(
        &tab.label(),
        0.0,
        egui::TextFormat::simple(
            egui::TextStyle::Button.resolve(ui.style()),
            ui.visuals().text_color(),
        ),
    );
    label.append(
        tab.session.as_str(),
        8.0,
        egui::TextFormat::simple(
            egui::TextStyle::Small.resolve(ui.style()),
            ui.visuals().weak_text_color(),
        ),
    );
    let response = ui.selectable_label(in_front, label).on_hover_text(format!(
        "board `{}` of session `{}`, revision {}",
        tab.board, tab.session, tab.revision
    ));
    if tab.is_marked() {
        let corner = response.rect.right_top() + egui::vec2(-4.0, 4.0);
        ui.painter()
            .circle_filled(corner, 3.5, ui.visuals().warn_fg_color);
    }
    response
}

/// What a board shows as a page: the board in front, or a board a snapshot draws (crate::snapshot), each from what
/// it is given rather than from the live board.
pub struct Page<'a> {
    /// Its heading ([`crate::tabs::heading`]).
    pub heading: &'a str,
    /// The session it belongs to.
    pub session: &'a Id,
    /// Its id in its session.
    pub board: &'a Id,
    /// The revision it shows.
    pub revision: u64,
    /// Its items, in the order they were put.
    pub items: &'a [HeldItem],
    /// Its layout; `None` for the default, one column.
    pub layout: Option<&'a Node>,
}

/// A board as a page: its heading, the line that says where it comes from, and its items as its layout places them,
/// in an area that scrolls; its controls drawn by `controls`, with the board's values.
///
/// A board whose layout holds a `scroll` node gives its layout's root the height below the heading, when the root
/// takes it for the values shown, and its scrolling regions scroll in it ([`Shown::draw_filling`]); a root that does
/// not take it is as tall as its content. Either way the board scrolls as a whole when what it shows is taller than
/// the window: the root that takes no height, the parts that do not scroll when they are taller than the window,
/// and the items the layout does not name, which follow below the root. So nothing it shows is out of reach.
///
/// Last, the keys the board binds that were pressed in the pass run their actions ([`Controls::press_keys`]), unless
/// a widget had the keyboard as the pass began, so that one press does not do two things: a key typed into a field,
/// or the Enter that sends from it, is the field's; Space or Enter on a button reached with Tab presses the button,
/// and the arrows move a slider reached so. egui gives the keyboard on a click only to a field and a number's box,
/// so after a click on a button the board's keys still run.
pub fn page(
    ui: &mut egui::Ui,
    page: &Page<'_>,
    shown: &mut Shown,
    loader: &Loader,
    controls: &mut Controls<'_>,
) {
    let widget_has_keyboard = ui.ctx().memory(|memory| memory.focused()).is_some();
    ui.heading(page.heading);
    ui.label(
        egui::RichText::new(format!(
            "{} / {}, revision {}",
            page.session, page.board, page.revision
        ))
        .weak(),
    );
    ui.separator();
    let filling = page
        .layout
        .filter(|layout| !page.items.is_empty() && layout.has_scroll());
    if let Some(layout) = filling {
        let room = ui.available_height().max(0.0);
        // It scrolls only when what it shows is taller than `room`: a root that takes the room ends within it.
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                shown.draw_filling(ui, page.items, layout, room, loader, controls);
            });
    } else {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if page.items.is_empty() {
                    ui.weak("No items yet. An agent puts them here with `canvas item put`.");
                } else {
                    shown.draw(ui, page.items, page.layout, loader, controls);
                }
            });
    }
    if !widget_has_keyboard {
        controls.press_keys(ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use symbios_canvas_protocol::{By, EventKind, HeldContent, StateValue};

    use super::*;
    use crate::boards::Document;
    use crate::controls::Drawn;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn a_button_the_person_presses_in_the_window_counts_up_and_is_a_press_event_by_the_person() {
        let held: HeldItem = serde_json::from_value(json!({
            "id": "play",
            "content": {"kind": "button", "label": "Play", "value": "plays"}
        }))
        .unwrap();
        let HeldContent::Control(control) = &held.content else {
            panic!("{held:?}");
        };
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::default();
        let document = Document {
            keys: Default::default(),
            when: Vec::new(),
            title: "Song".into(),
            items: vec![held.clone()],
            layout: None,
            state: serde_json::from_value(json!({"plays": 0})).unwrap(),
        };
        boards.apply(&s1, &song, document, false).unwrap();
        let mut events = EventLog::default();
        let values = boards.find(&s1, &song).unwrap().values.clone();
        // The window's page, as egui draws it: a pass with the pointer over the button, the press, the release.
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut pass = |input: Vec<egui::Event>| -> Drawn {
            let mut controls = Controls::live(&values, egui::Id::new(("board", &s1, &song)));
            time += 1.0 / 60.0;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(time),
                events: input,
                ..egui::RawInput::default()
            };
            ctx.run_ui(raw, |ui| controls.draw(ui, &held, control))
                .drop_without_applying_deltas();
            controls.finish()
        };
        let spot = pass(Vec::new()).places[&id("play")].rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: spot,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let moved = pass(vec![egui::Event::PointerMoved(spot)]);
        let held_down = pass(vec![button(true)]);
        let released = pass(vec![button(false)]);

        assert!(moved.pressed.is_empty() && held_down.pressed.is_empty());
        assert_eq!(
            released.pressed,
            [Press {
                item: id("play"),
                label: "Play".into()
            }]
        );
        take(
            Source::Person,
            &s1,
            &song,
            (released.changed, released.pressed, released.runs),
            &mut boards,
            &mut events,
        );
        let page = events.page(&s1, 0);
        assert_eq!(page.events.len(), 1);
        let event = &page.events[0];
        assert_eq!(event.by, By::Person);
        assert_eq!((&event.session, &event.board), (&s1, &song));
        assert_eq!(
            event.what,
            EventKind::Press {
                item: id("play"),
                label: "Play".into()
            }
        );
        assert_eq!(
            boards.find(&s1, &song).unwrap().values[&id("plays")],
            StateValue::Number(1.0),
            "its count goes up as well"
        );
    }

    #[test]
    fn a_button_with_a_do_runs_its_actions_in_place_of_a_press_and_records_none() {
        let held: HeldItem = serde_json::from_value(json!({
            "id": "next",
            "content": {"kind": "button", "label": "Next"},
            "do": [{"step": "slide", "max": 1}, {"send": "turned", "values": ["slide"]}]
        }))
        .unwrap();
        let HeldContent::Control(control) = &held.content else {
            panic!("{held:?}");
        };
        let (s1, deck) = (id("s1"), id("deck"));
        let mut boards = Boards::default();
        let document = Document {
            keys: Default::default(),
            when: Vec::new(),
            title: "Deck".into(),
            items: vec![held.clone()],
            layout: None,
            state: serde_json::from_value(json!({"slide": 0})).unwrap(),
        };
        boards.apply(&s1, &deck, document, false).unwrap();
        let mut events = EventLog::default();
        let values = boards.find(&s1, &deck).unwrap().values.clone();
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut pass = |input: Vec<egui::Event>| -> Drawn {
            let mut controls = Controls::live(&values, egui::Id::new(("board", &s1, &deck)));
            time += 1.0 / 60.0;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(time),
                events: input,
                ..egui::RawInput::default()
            };
            ctx.run_ui(raw, |ui| controls.draw(ui, &held, control))
                .drop_without_applying_deltas();
            controls.finish()
        };
        let spot = pass(Vec::new()).places[&id("next")].rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: spot,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        pass(vec![egui::Event::PointerMoved(spot)]);
        pass(vec![button(true)]);
        let released = pass(vec![button(false)]);

        assert!(
            released.pressed.is_empty(),
            "a button with a `do` records no press"
        );
        assert!(
            released.changed.is_empty(),
            "a button without `value` counts nothing"
        );
        assert_eq!(released.runs.len(), 1);
        take(
            Source::Person,
            &s1,
            &deck,
            (released.changed, released.pressed, released.runs),
            &mut boards,
            &mut events,
        );
        assert_eq!(
            boards.find(&s1, &deck).unwrap().values[&id("slide")],
            StateValue::Number(1.0)
        );
        let page = events.page(&s1, 0);
        assert_eq!(page.events.len(), 1, "the send, and no press");
        assert_eq!(page.events[0].by, By::Person);
        let EventKind::Send {
            what,
            values,
            item,
            label,
            ..
        } = &page.events[0].what
        else {
            panic!("{:?}", page.events[0].what);
        };
        assert_eq!(what, &id("turned"));
        assert_eq!(values[&id("slide")], StateValue::Number(1.0));
        assert_eq!(item.as_ref(), Some(&id("next")));
        assert_eq!(label.as_deref(), Some("Next"));
    }

    /// A board's page drawn frame by frame in an egui context of its own, as the stand-in's page is, with contents
    /// made ready by loaders of its own.
    struct Drawing {
        ctx: egui::Context,
        shown: Shown,
        loader: Loader,
        items: Vec<HeldItem>,
        layout: Node,
        values: State,
        _dir: crate::control::tests::TestDir,
    }

    /// One frame of a [`Drawing`]: how many passes egui ran, whether the board's layout asked for another frame, and
    /// where each item was drawn in the last pass.
    struct Frame {
        passes: usize,
        repaint: bool,
        items: std::collections::HashMap<Id, crate::controls::Place>,
    }

    impl Drawing {
        fn new(items: Vec<HeldItem>, layout: serde_json::Value, values: serde_json::Value) -> Self {
            let dir = crate::control::tests::TestDir::new("ui-drawing");
            let store = crate::store::Store::open(
                &dir.join("store"),
                symbios_canvas_protocol::MAX_STORE_BYTES,
            )
            .unwrap();
            let (wake, _wakes) = std::sync::mpsc::channel();
            let loader = Loader::start(store, crate::control::Waker::Headless(wake)).unwrap();
            let layout: Node = serde_json::from_value(layout).unwrap();
            layout.check().unwrap();
            Self {
                ctx: egui::Context::default(),
                shown: Shown::default(),
                loader,
                items,
                layout,
                values: serde_json::from_value(values).unwrap(),
                _dir: dir,
            }
        }

        fn frame(&mut self, width: f32, height: f32) -> Frame {
            let (s1, board) = (id("s1"), id("board"));
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, height),
                )),
                ..egui::RawInput::default()
            };
            let mut passes = 0;
            let mut items = std::collections::HashMap::new();
            let (shown, loader) = (&mut self.shown, &self.loader);
            let shows = Page {
                heading: "Board",
                session: &s1,
                board: &board,
                revision: 1,
                items: &self.items,
                layout: Some(&self.layout),
            };
            let output = self.ctx.run_ui(input, |ui| {
                passes += 1;
                let mut controls = Controls::still(&self.values);
                egui::CentralPanel::default().show(ui, |ui| {
                    page(ui, &shows, shown, loader, &mut controls);
                });
                items = controls.finish().items;
            });
            // egui's own scroll bars ask for frames of their own as they fade in.
            let repaint = self
                .ctx
                .repaint_causes()
                .iter()
                .any(|cause| cause.file.ends_with("shown.rs"));
            output.drop_without_applying_deltas();
            Frame {
                passes,
                repaint,
                items,
            }
        }
    }

    /// A button on the number `presses` for each of `names`.
    fn buttons(names: &[&str]) -> Vec<HeldItem> {
        names
            .iter()
            .map(|name| {
                serde_json::from_value(json!({
                    "id": name,
                    "content": {"kind": "button", "label": name, "value": "presses"}
                }))
                .unwrap()
            })
            .collect()
    }

    /// A column of a title, a deck whose page holds a column of a subhead, a feed of 40 posts and a subfoot, and a
    /// footer: a column that shares its height nested in one that shares it.
    fn nested_feed() -> (Vec<HeldItem>, serde_json::Value) {
        let posts: Vec<String> = (0..40).map(|number| format!("post{number}")).collect();
        let mut names = vec!["title", "subhead", "subfoot", "footer", "other"];
        names.extend(posts.iter().map(String::as_str));
        let feed: Vec<serde_json::Value> = posts.iter().map(|name| json!({"item": name})).collect();
        let layout = json!({"column": [
            {"item": "title"},
            {"pages": [
                {"column": [{"item": "subhead"}, {"scroll": {"column": feed}}, {"item": "subfoot"}]},
                {"item": "other"}
            ], "page": "page"},
            {"item": "footer"}
        ]});
        (buttons(&names), layout)
    }

    #[test]
    fn a_shared_column_nested_in_another_settles_in_the_first_frame_and_asks_for_no_pass_after() {
        let (items, layout) = nested_feed();
        let mut drawing = Drawing::new(items, layout, json!({"page": 0, "presses": 0}));

        let first = drawing.frame(800.0, 600.0);
        let second = drawing.frame(800.0, 600.0);

        assert!(first.passes <= 2, "{} passes", first.passes);
        for frame in [&first, &second] {
            let place = |name: &str| frame.items[&id(name)];
            let (subfoot, footer) = (place("subfoot"), place("footer"));
            // The footer at the bottom, within the panel's margin and the spacing after it.
            assert!(
                footer.rect.bottom() <= 592.0 && footer.rect.bottom() > 592.0 - 12.0,
                "the footer at the bottom: {footer:?}"
            );
            assert_eq!(footer.seen, footer.rect, "the footer in sight");
            // The feed reaches down to the subfoot, with no blank band between them: the post cut at the region's
            // end shows down to just above it.
            let cut = (0..40)
                .map(|number| place(&format!("post{number}")))
                .find(|post| post.seen.is_positive() && post.seen != post.rect)
                .expect("one post is cut at the region's end");
            assert!(
                cut.seen.bottom() <= subfoot.rect.top()
                    && cut.seen.bottom() > subfoot.rect.top() - 8.0,
                "{cut:?} {subfoot:?}"
            );
        }
        assert_eq!(second.passes, 1, "the second frame asks for no discard");
        assert!(!second.repaint, "nor for another frame");
        assert_eq!(first.items, second.items, "and draws as the first did");
    }

    #[test]
    fn a_shared_column_whose_fixed_parts_are_taller_than_the_window_settles_and_its_footer_follows_below()
     {
        let (items, layout) = nested_feed();
        let mut drawing = Drawing::new(items, layout, json!({"page": 0, "presses": 0}));

        let first = drawing.frame(800.0, 120.0);
        let second = drawing.frame(800.0, 120.0);
        let third = drawing.frame(800.0, 120.0);

        assert!(first.passes <= 2, "{} passes", first.passes);
        assert_eq!(second.passes, 1, "the second frame asks for no discard");
        assert!(!second.repaint && !third.repaint, "nor for another frame");
        assert_eq!(third.passes, 1);
        let footer = second.items[&id("footer")];
        // The feed has no height left, and the footer is below the window, where the board scrolls to it.
        assert!(footer.rect.top() > 120.0, "{footer:?}");
        assert_eq!(footer.seen, egui::Rect::NOTHING);
        assert_eq!(second.items, third.items);
    }

    /// A board's page drawn pass by pass by [`page`], as the window draws the board in front, with live controls that
    /// take the keys `keys` binds.
    struct Live {
        drawing: Drawing,
        keys: Keys,
        time: f64,
    }

    impl Live {
        fn new(
            items: serde_json::Value,
            values: serde_json::Value,
            keys: serde_json::Value,
        ) -> Self {
            let items: Vec<HeldItem> = serde_json::from_value(items).unwrap();
            let layout = json!({"column": items.iter().map(|held| json!({"item": held.id})).collect::<Vec<_>>()});
            let mut live = Self {
                drawing: Drawing::new(items, layout, values),
                keys: serde_json::from_value(keys).unwrap(),
                time: 0.0,
            };
            // A new context lays out its fonts in its first pass, and a layout can take another to settle.
            live.pass(Vec::new());
            live.pass(Vec::new());
            live
        }

        /// One pass with `events` as its input: what the controls did.
        fn pass(&mut self, events: Vec<egui::Event>) -> Drawn {
            let (s1, board) = (id("s1"), id("board"));
            self.time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            };
            let drawing = &mut self.drawing;
            let shows = Page {
                heading: "Board",
                session: &s1,
                board: &board,
                revision: 1,
                items: &drawing.items,
                layout: Some(&drawing.layout),
            };
            let mut controls =
                Controls::live(&drawing.values, egui::Id::new(("board", &s1, &board)))
                    .with_keys(&self.keys);
            let (shown, loader) = (&mut drawing.shown, &drawing.loader);
            drawing
                .ctx
                .run_ui(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        page(ui, &shows, shown, loader, &mut controls);
                    });
                })
                .drop_without_applying_deltas();
            controls.finish()
        }

        /// Whether a widget has the keyboard.
        fn focused(&self) -> bool {
            self.drawing.ctx.memory(|memory| memory.focused()).is_some()
        }

        /// A click at the middle of the item `item`, over three passes, as the person's: what the last did.
        fn click(&mut self, item: &str) -> Drawn {
            let spot = self.pass(Vec::new()).places[&id(item)].rect.center();
            let button = |pressed| egui::Event::PointerButton {
                pos: spot,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.pass(vec![egui::Event::PointerMoved(spot)]);
            self.pass(vec![button(true)]);
            self.pass(vec![button(false)])
        }
    }

    /// The key `key` pressed, or let go, with `modifiers` held; `repeat` as egui-winit says it of a key held down.
    fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers,
        }
    }

    /// The key `key` pressed and let go, with nothing held.
    fn tap(key_pressed: egui::Key) -> Vec<egui::Event> {
        vec![
            key(key_pressed, true, egui::Modifiers::NONE, false),
            key(key_pressed, false, egui::Modifiers::NONE, false),
        ]
    }

    /// The keys a pass's runs were set off by.
    fn keyed(drawn: &Drawn) -> Vec<&str> {
        drawn
            .runs
            .iter()
            .map(|run| match &run.trigger {
                actions::Trigger::Key(key) => key.as_str(),
                _ => "not a key",
            })
            .collect()
    }

    #[test]
    fn a_board_key_runs_while_no_widget_has_the_keyboard_and_a_focused_button_takes_its_space_alone()
     {
        let mut live = Live::new(
            json!([
                {"id": "go", "content": {"kind": "button", "label": "Go", "value": "presses"}},
                {"id": "gain", "content": {"kind": "slider", "value": "gain", "min": 0, "max": 10}}
            ]),
            json!({"presses": 0, "gain": 5, "count": 0}),
            json!({"N": [{"step": "count"}], "Space": [{"step": "count"}], "ArrowRight": [{"step": "count"}]}),
        );

        let free = live.pass(tap(egui::Key::N));
        // Tab gives the keyboard to the first widget, the button.
        live.pass(tap(egui::Key::Tab));
        let tabbed = live.focused();
        let spaced = live.pass(tap(egui::Key::Space));
        let typed = live.pass(tap(egui::Key::N));
        // Escape takes the keyboard from the widget, and the board's keys run again.
        live.pass(tap(egui::Key::Escape));
        let freed = live.pass(tap(egui::Key::N));

        assert_eq!(keyed(&free), ["N"]);
        assert!(tabbed, "Tab focused a widget");
        assert!(
            keyed(&spaced).is_empty(),
            "Space pressed the focused button, and ran no key"
        );
        assert_eq!(spaced.pressed.len(), 1, "{:?}", spaced.pressed);
        assert!(keyed(&typed).is_empty());
        assert_eq!(keyed(&freed), ["N"]);
    }

    #[test]
    fn after_a_click_on_a_button_the_board_keys_still_run_and_a_click_into_a_field_takes_them() {
        let mut live = Live::new(
            json!([
                {"id": "go", "content": {"kind": "button", "label": "Go", "value": "presses"}},
                {"id": "note", "content": {"kind": "field", "value": "note"}}
            ]),
            json!({"presses": 0, "note": "", "count": 0}),
            json!({"N": [{"step": "count"}]}),
        );

        let clicked = live.click("go");
        let after_button = live.pass(tap(egui::Key::N));
        live.click("note");
        let in_field = live.pass(tap(egui::Key::N));

        assert_eq!(clicked.pressed.len(), 1);
        assert_eq!(
            keyed(&after_button),
            ["N"],
            "egui gives a button no keyboard on a click"
        );
        assert!(keyed(&in_field).is_empty());
    }

    #[test]
    fn a_key_with_shift_held_runs_the_binding_of_the_character_it_makes_and_a_letter_keeps_shift() {
        let mut live = Live::new(
            json!([{"id": "go", "content": {"kind": "button", "label": "Go", "value": "presses"}}]),
            json!({"presses": 0, "count": 0}),
            json!({"Questionmark": [{"step": "count"}], "N": [{"step": "count"}], "Shift+N": [{"step": "count"}]}),
        );
        let shift = egui::Modifiers::SHIFT;

        // "?" on a US layout: Shift held, as egui names the character made.
        let asked = live.pass(vec![
            key(egui::Key::Questionmark, true, shift, false),
            key(egui::Key::Questionmark, false, shift, false),
        ]);
        let plain = live.pass(tap(egui::Key::Questionmark));
        let shifted = live.pass(vec![
            key(egui::Key::N, true, shift, false),
            key(egui::Key::N, false, shift, false),
        ]);
        let letter = live.pass(tap(egui::Key::N));

        assert_eq!(keyed(&asked), ["Questionmark"]);
        assert_eq!(keyed(&plain), ["Questionmark"]);
        assert_eq!(keyed(&shifted), ["Shift+N"]);
        assert_eq!(keyed(&letter), ["N"]);
    }

    #[test]
    fn a_held_ctrl_enter_sends_from_a_field_of_several_lines_once() {
        let mut live = Live::new(
            json!([{"id": "note", "content": {"kind": "field", "value": "note", "lines": 3},
                    "do": [{"send": "noted", "values": ["note"]}]}]),
            json!({"note": ""}),
            json!({}),
        );
        let ctrl = egui::Modifiers::CTRL;
        live.click("note");
        let sends = |drawn: &Drawn| drawn.runs.len();

        let pressed = live.pass(vec![key(egui::Key::Enter, true, ctrl, false)]);
        // Held down: egui-winit says so of its repeats, and egui of a press with no release between.
        let repeated = live.pass(vec![key(egui::Key::Enter, true, ctrl, true)]);
        let again = live.pass(vec![key(egui::Key::Enter, true, ctrl, false)]);
        live.pass(vec![key(egui::Key::Enter, false, ctrl, false)]);
        let next = live.pass(vec![key(egui::Key::Enter, true, ctrl, false)]);

        assert!(live.focused(), "the field keeps the keyboard");
        assert_eq!(sends(&pressed), 1);
        assert_eq!(sends(&repeated), 0, "a repeat sends nothing");
        assert_eq!(sends(&again), 0, "nor a press with no release between");
        assert_eq!(sends(&next), 1, "a new press sends again");
    }
}
