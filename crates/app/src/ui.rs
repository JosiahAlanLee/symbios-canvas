//! What the window draws: a tab per board, a line in the pulldown of its session in the tab bar (canvas #94), and the
//! board in front, whose controls the person operates; the panel of the board's notes, where the person writes one
//! (canvas #19); and the pair with which the person rates the board, Helpful or Not helpful (canvas #20). The board in
//! front shows how it stands with the agent of its session (canvas #46): whether it listens, on the line under its
//! title, and whether what the person sent was read ([`crate::heard`]).
//! In the full view (canvas #52) the board in front fills the window, without the tab bar ([`crate::full`]). The
//! "Chimes" menu at the right end of the tab bar, and alone at the top of a window with no board, turns the chimes on
//! and off and plays each (canvas #31, [`crate::chimes`]).

use std::time::Instant;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::{EguiContexts, egui};
use symbios_canvas_protocol::clock::Transport;
use symbios_canvas_protocol::{HeldContent, HeldItem, Id, Keys, Node, Part, State};

use crate::actions::{self, Run};
use crate::boards::{Boards, Source, keep_or_start};
use crate::chimes;
use crate::controls::{ClockMove, Controls, Press};
use crate::copied;
use crate::curation::{self, ArchiveAfter, BandAsk, Curation, TabAsk};
use crate::events::EventLog;
use crate::feeds::{self, Feeds};
use crate::full::{self, CanvasKeys};
use crate::handed::{self, Handing};
use crate::heard::Heard;
use crate::notes::{self, Note, Panel};
use crate::persist::Saved;
use crate::rating;
use crate::shown::{Loader, Shown};
use crate::tabs::{Tab, Tabs};

/// Draws the tabs, the board in front and the panel of its notes, and takes the person's pick of a tab, what the
/// person does through the board's controls and what the person asks of the panel, in the same frame, after the page
/// is drawn ([`window`]). The tab in front counts as seen while the person is in the window.
///
/// Ctrl+V hands the agent of the board in front what the clipboard holds (canvas #81, [`crate::handed`]), with the
/// item the pointer is over; and the line of the last hand-over shows at the window's foot while it stays. So does
/// the line of the last copy: Ctrl+C puts the words the person marked on the clipboard, which the pass is told of
/// ([`copied::keys`]) and a system after it does ([`copied::take`], canvas #101).
///
/// Since egui 0.36 a panel is shown inside a `Ui`, so the canvas draws into one root `Ui` over the whole viewport,
/// as bevy_egui's own side-panel example does.
pub fn draw(
    mut contexts: EguiContexts,
    mut tabs: ResMut<Tabs>,
    // The boards and their events together, which the person's input changes.
    (mut boards, mut events): (ResMut<Boards>, ResMut<EventLog>),
    // The pictures shown and the loader that reads them.
    (mut shown, loader): (ResMut<Shown>, Res<Loader>),
    windows: Query<&Window, With<PrimaryWindow>>,
    (mut styled, mut panel, mut curation): (Local<bool>, Local<Panel>, Local<Curation>),
    // What the person set of archiving, and what they hand the agent.
    (mut archive_after, mut handing): (ResMut<ArchiveAfter>, ResMut<Handing>),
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
    // A paste is the person's while no menu is open and no spot is being picked, as a board's key is; a field that
    // has the keyboard as the pass begins takes the clipboard's text itself, and a button or a slider that has it
    // takes none (canvas #81).
    let pasted = handed::pasted(ctx) && !panel.picking() && !egui::Popup::is_any_open(ctx);
    let field = ctx
        .memory(|memory| memory.focused())
        .filter(|_| ctx.text_edit_focused());
    window(
        ctx,
        &mut tabs,
        (&mut boards, &mut events),
        (&mut shown, &loader),
        (&mut panel, &mut curation, &mut archive_after),
    );
    // Taken in every pass that noted one, so that none is left for a later paste.
    let over = handed::over(ctx);
    if pasted {
        match tabs
            .front_tab()
            .filter(|tab| boards.find(&tab.session, &tab.board).is_some())
        {
            Some(tab) => handing.paste(&tab.session, &tab.board, over, field),
            None => handing.refuse("no board is in front to hand it to"),
        }
        // The line shows in the next frame.
        ctx.request_repaint();
    }
    if let Some(words) = handing.notice(Instant::now()) {
        handed::show(ctx, words);
    }
}

/// One pass of the window in `ctx`: the tabs, in a pulldown per session ([`session_menu`]), with the toggle of the
/// panel of notes at the right end of their bar and the pair that rates the board in front left of it
/// ([`rating::pair`]), the panel at the window's right while it is open ([`Panel::draw`]), and the board in front;
/// then, after the pass, the person's pick of a tab, what the person did through the board's controls ([`take`]), the
/// spot the person picked for a note on the board, the note the person wrote, or removed, in the panel, and the
/// person's press of the pair. A note the person writes is kept on disk, and then recorded as a `note` event by the
/// person ([`notes::write`]); one that is not kept is no event, and the panel says why. A press of the pair records a
/// `rating` event by the person, unless it is the board's pick at its revision already ([`rating::rate`]). A line the
/// person sends in a feed's field is kept as the feed's entry, and then recorded as a `chat` event by the person in
/// the log of the board's session ([`feeds::send`]); one that is not kept goes back into the field, which says why
/// ([`feeds::not_sent`]).
///
/// The board's keys run only when no widget has the keyboard as the pass begins, before the panel's line takes it or
/// gives it up, so that a key typed into the line, or the Enter that writes from it, runs none of them; not while
/// the person picks a spot, which Esc, or a click outside every item, ends; and not while the "Chimes" menu is open
/// as the pass begins, so that the Escape that closes it, or a key pressed in it, does only that (canvas #31).
///
/// The canvas's own keys (canvas #52) are taken as the pass begins, so that the pass draws what they ask for: F5 turns
/// the full view on, with the board in front, and off; F6 opens and closes the panel of notes, in either view; and
/// Escape leaves the full view when the board's keys would run, so that an Escape that ends picking or takes the
/// keyboard from a widget does only that. The "Full view" button at the right end of the tab bar turns it on for the
/// next frame, and the "Chimes" menu left of it turns each chime on and off, and plays it, after the pass (canvas #31,
/// [`chimes::menu`]); a window with no board shows the menu alone at its top. A key the person presses in a field
/// passes chimes over for a while ([`chimes::typing`]). In the full view the tab bar is not drawn, and the board in
/// front fills the window, its page alone when its layout gives one a size ([`full::page`]), at the zoom that fits it
/// ([`full::fit`]); the person's zoom comes back as it ends ([`full::give_back`]). The panel of notes keeps its room
/// at the right.
///
/// The board in front shows how it stands with the agent of its session as the pass begins ([`EventLog::heard`]):
/// on the line under its title, on its items, its chat entries and its notes. A pass in which that changed, as the
/// person sent something, asks for another frame; the log is told when the window next needs one as time passes, a
/// session that stops listening or a check that goes ([`EventLog::wake_window_at`]), and wakes the canvas then.
fn window(
    ctx: &egui::Context,
    tabs: &mut Tabs,
    (boards, events): (&mut Boards, &mut EventLog),
    (shown, loader): (&mut Shown, &Loader),
    (panel, curation, archive_after): (&mut Panel, &mut Curation, &mut ArchiveAfter),
) {
    // Boards left unused for longer than the person allows are archived first, at most once a minute (canvas #33).
    curation.archive_unused(archive_after.after(), boards, tabs);
    let front = tabs
        .front_tab()
        .map(|tab| (tab.session.clone(), tab.board.clone()));
    panel.follow(front.as_ref().map(|(session, board)| (session, board)));
    // Before a label or a field is drawn, each of which reads it as it is (canvas #101).
    copied::keys(ctx);
    let canvas_keys = CanvasKeys::pressed(ctx);
    if canvas_keys.notes {
        panel.flip();
    }
    let picking = panel.picking();
    // Nor while a menu is open, the "Chimes" or the "Boards" menu, a session's pulldown or a tab's menu, whose Escape,
    // or a key pressed in it, does only what it does there.
    let keys_run = !picking
        && !egui::Popup::is_any_open(ctx)
        && ctx.memory(|memory| memory.focused()).is_none();
    if chimes::typing(ctx) {
        boards.sounds.chimes.typed(Instant::now());
    }
    // As the menu shows them, read before the pass borrows the boards.
    let chimes_on = boards.sounds.chimes.on().to_vec();
    let unwritten = boards.sounds.chimes.unwritten().cloned();
    let mut chimes_asked = chimes::Asked::default();
    let was_full = tabs.full();
    if canvas_keys.full {
        tabs.set_full(!was_full);
    } else if canvas_keys.escape && keys_run && !full::had_keyboard(ctx) && was_full {
        tabs.set_full(false);
    }
    let in_full = tabs.full();
    let changes = events.changes();
    let in_front = front
        .as_ref()
        .and_then(|(session, board)| boards.find(session, board));
    let (heard, due) = match in_front {
        Some(found) => {
            let owned = crate::heard::owned(found);
            let (heard, due) = events.heard(&found.session, &found.id, Instant::now(), &owned);
            (Some(heard), due)
        }
        None => (None, None),
    };
    events.wake_window_at(due);
    let mut root = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("canvas"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    let found = front
        .as_ref()
        .and_then(|(session, board)| boards.find(session, board));
    let notes: &[Note] = found.map_or(&[], |board| board.notes.list.as_slice());
    let mut tab_picked = None;
    let mut done = None;
    let mut held = Vec::new();
    let mut takes_held = None;
    let mut moved = None;
    let mut spot = None;
    let mut asked = notes::Asked::default();
    let mut rated = None;
    let mut said = None;
    let mut allowed = None;
    let mut full_asked = false;
    // The person's curation (canvas #32, #33): a tab's menu, at its line in its session's pulldown (canvas #94), the
    // "Boards" menu, and the bands over the page.
    let mut tab_asked = None;
    let mut menu_asked = curation::MenuAsk::default();
    let mut band_asked = BandAsk::default();
    let archived: Vec<(Id, Id, String)> = boards
        .all()
        .iter()
        .filter(|board| board.shelf.archived)
        .map(|board| (board.session.clone(), board.id.clone(), board.title.clone()))
        .collect();
    let pinned = |session: &Id, board: &Id| {
        boards
            .find(session, board)
            .is_some_and(|found| found.shelf.pinned)
    };
    if !tabs.tabs().is_empty() && !in_full {
        egui::Panel::top("tabs")
            .resizable(false)
            .show(&mut root, |ui| {
                // The button of the full view at the right end of the bar's first row, the chimes' menu left of it,
                // the toggle left of that, the pair left of that while a board is in front, and the tabs in the room
                // to their left.
                let bar = ui.available_rect_before_wrap();
                let row = bar.with_max_y(bar.top() + ui.spacing().interact_size.y);
                let mut right = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(row)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                full_asked = right
                    .button("Full view")
                    .on_hover_text(
                        "the board in front fills the window: F5 turns it on and off, Escape leaves it, and F6 shows \
                         the notes",
                    )
                    .clicked();
                chimes_asked = chimes::menu(&mut right, &chimes_on, unwritten.as_ref());
                menu_asked = curation::boards_menu(&mut right, &archived, archive_after);
                panel.toggle(&mut right, notes.len());
                if let Some(found) = found {
                    rated = rating::pair(&mut right, found.rated);
                }
                let toggle = right.min_rect();
                let room =
                    bar.with_max_x((toggle.left() - ui.spacing().item_spacing.x).max(bar.left()));
                let mut left = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(room)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                // A pulldown per session, whose lines are its boards' tabs (canvas #94).
                left.horizontal_wrapped(|ui| {
                    for (session, places) in tabs.by_session() {
                        let (picked, asked) = session_menu(ui, session, (tabs, &places), &pinned);
                        tab_picked = picked.or(tab_picked);
                        tab_asked = asked.or(tab_asked.take());
                    }
                });
                ui.advance_cursor_after_rect(left.min_rect().union(toggle));
            });
    } else if tabs.tabs().is_empty() {
        // With no board, the chimes' menu alone at the right of a bar of its own, where the tab bar comes.
        egui::Panel::top("tabs")
            .resizable(false)
            .show(&mut root, |ui| {
                let bar = ui.available_rect_before_wrap();
                let row = bar.with_max_y(bar.top() + ui.spacing().interact_size.y);
                let mut right = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(row)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                chimes_asked = chimes::menu(&mut right, &chimes_on, unwritten.as_ref());
                // Archived boards are brought back from here when no board has a tab (canvas #33).
                menu_asked = curation::boards_menu(&mut right, &archived, archive_after);
                ui.advance_cursor_after_rect(right.min_rect());
            });
    }
    let mut beside = 0.0;
    if let Some(found) = found.filter(|_| panel.open) {
        beside = egui::Panel::right("notes")
            .resizable(true)
            .default_size(300.0)
            .show(&mut root, |ui| {
                asked = panel.draw(ui, (notes, &found.items), heard.as_ref());
            })
            .response
            .rect
            .width();
    }
    // The page the full view scales to fit the window: the board's `pages` node that gives its size.
    let sized = found
        .filter(|_| in_full)
        .and_then(|board| board.layout.as_ref())
        .and_then(Node::sized_pages)
        .and_then(|node| node.size.map(|size| (node, size)));
    // The band that asks for sound at the top of the full view takes its room above the page (canvas #30).
    let above = match &front {
        Some((session, board)) if found.is_some() && boards.sounds.asks(session, board) => {
            full::ASK_BAND
        }
        _ => 0.0,
    };
    match sized {
        Some((_, size)) => full::fit(ctx, size, (beside, above)),
        None => full::give_back(ctx),
    }
    let central = match sized {
        // The page draws the window's fill round it itself.
        Some(_) => egui::CentralPanel::default().frame(egui::Frame::NONE),
        None => egui::CentralPanel::default(),
    };
    central.show(&mut root, |ui| match tabs.front_tab() {
        Some(tab) => {
            let none = State::new();
            // The bands over the page, and a past revision the history shows in place of the board, while the view is
            // not full (canvas #32, #33).
            if !in_full {
                band_asked = curation.band(ui, &tab.session, &tab.board, boards);
                if let Some(saved) = curation.past(&tab.session, &tab.board) {
                    let holds = found.map_or(&none, |board| &board.values);
                    past_page(
                        ui,
                        (&tab.session, &tab.board),
                        saved,
                        holds,
                        (shown, loader),
                    );
                    return;
                }
            }
            let no_keys = Keys::default();
            let no_feeds = Feeds::new();
            let salt = egui::Id::new(("board", &tab.session, &tab.board));
            let mut controls = Controls::live(found.map_or(&none, |board| &board.values), salt)
                .with_starts(found.map_or(&none, |board| &board.state))
                .with_clocks(
                    found
                        .map(|board| board.clocks_shown(boards.clock_time()))
                        .unwrap_or_default(),
                )
                .with_tracks(found.map_or(&[], |board| board.tracks.as_slice()))
                .with_transitions(
                    found.map_or(&[], |board| board.transitions.as_slice()),
                    ui.input(|input| input.time),
                )
                .with_notes(notes)
                .with_feeds(&tab.session, found.map_or(&no_feeds, |board| &board.feeds))
                .with_sounding(boards.sounds.sounding_on(&tab.session, &tab.board))
                .picking(picking);
            if keys_run {
                controls = controls
                    .with_keys(found.map_or(&no_keys, |board| &board.keys))
                    // An Escape that left the full view in this pass is the canvas's as well.
                    .in_full_view(in_full || was_full);
            }
            if let Some(heard) = &heard {
                controls = controls.with_heard(heard);
            }
            let shows = Page {
                heading: &tab.heading(),
                session: &tab.session,
                board: &tab.board,
                revision: tab.revision,
                items: found
                    .map(|board| board.items.as_slice())
                    .unwrap_or_default(),
                layout: found.and_then(|board| board.layout.as_ref()),
                heard: heard.as_ref(),
                asks_sound: found.is_some() && boards.sounds.asks(&tab.session, &tab.board),
            };
            match sized {
                Some(sized) => full::page(ui, sized, &shows, shown, loader, &mut controls),
                None => page(ui, &shows, shown, loader, &mut controls),
            }
            let mut drawn = controls.finish();
            held = std::mem::take(&mut drawn.held);
            takes_held = drawn.takes_held;
            // The item the pointer is over as the person pastes, which the hand-over names (canvas #81).
            if handed::pasted(ui.ctx()) {
                handed::note_over(ui.ctx(), &drawn.items);
            }
            // A 3D view drawn before another one's turn of the values both name turns with it in this frame.
            if let Some(link) = loader.views() {
                crate::views::follow(link, &drawn.changed);
            }
            spot = drawn.picked;
            if drawn.allowed {
                allowed = Some((tab.session.clone(), tab.board.clone()));
            }
            if !drawn.moved.is_empty() {
                moved = Some((tab.session.clone(), tab.board.clone(), drawn.moved));
            }
            if !drawn.said.is_empty() {
                said = Some((tab.session.clone(), tab.board.clone(), salt, drawn.said));
            }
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
    if let Some(index) = tab_picked {
        tabs.pick(index);
    }
    if let Some((session, board, ask)) = tab_asked {
        curation.take(
            (&session, &board),
            (Some(ask), BandAsk::default()),
            (boards, events, tabs),
        );
        // The tab, its menu's change and the band show in the next frame.
        ctx.request_repaint();
    }
    if let Some((session, board)) = &front
        && !band_asked.is_empty()
    {
        curation.take((session, board), (None, band_asked), (boards, events, tabs));
        ctx.request_repaint();
    }
    if let Some((session, board)) = menu_asked.bring_back {
        curation.bring_back(&session, &board, (boards, tabs));
        ctx.request_repaint();
    }
    if let Some(days) = menu_asked.archive_after {
        // At once, and in the settings file; the menu shows it in the next frame.
        archive_after.set(days);
        ctx.request_repaint();
    }
    if full_asked {
        tabs.set_full(true);
        // The board fills the window in the next frame.
        ctx.request_repaint();
    }
    if let Some((kind, on)) = chimes_asked.turned {
        // At once, and in the settings file; the box shows it in the next frame.
        boards.sounds.chimes.turn(kind, on);
        ctx.request_repaint();
    }
    if let Some(kind) = chimes_asked.play {
        boards.sounds.chime(kind, Instant::now());
    }
    match spot {
        Some(spot) => panel.pick(spot),
        None if picking
            && ctx.input(|input| {
                input.key_pressed(egui::Key::Escape) || input.pointer.any_click()
            }) =>
        {
            panel.stop_picking();
        }
        None => {}
    }
    if let Some((session, board)) = allowed {
        // The person's press allows sound on the board until the canvas ends (canvas #30); the line goes in the next
        // frame.
        boards.sounds.allow(&session, &board);
        ctx.request_repaint();
    }
    if let Some((session, board, moved)) = moved {
        move_clocks(Source::Person, &session, &board, moved, boards);
        // The transport shows where the clock stands now in the next frame.
        ctx.request_repaint();
    }
    // The keys the person holds down on the board in front, as the pass found them, before its actions run, and for
    // those that run before the next pass, a clock's cue first of all (canvas #97).
    boards.hold_keys(
        Source::Person,
        front.as_ref().map(|(session, board)| (session, board)),
        held,
    );
    // And where a key that goes down before the next pass counts as held at once, so that a cue reads it in the frame
    // it goes down in (canvas #99).
    boards.keys_ahead(
        front
            .as_ref()
            .zip(takes_held)
            .map(|((session, board), full)| (session, board, full)),
    );
    if let Some((session, board, changed, pressed, runs)) = done {
        let values = !changed.is_empty() || !runs.is_empty();
        take(
            Source::Person,
            &session,
            &board,
            (changed, pressed, runs),
            boards,
            events,
        );
        if values {
            // What else on the page shows a changed value, such as the value beside a slider, or a value an action
            // changed, shows it in the next frame.
            ctx.request_repaint();
        }
    }
    if let Some((session, board)) = &front
        && (asked.remove.is_some() || asked.write.is_some())
    {
        if let Some(note) = asked.remove
            && let Err(failure) = boards.remove_note(session, board, note, Source::Person)
        {
            panel.say(failure.message);
        }
        if let Some(write) = asked.write {
            match notes::write(Source::Person, session, board, write, boards, events) {
                Ok(_) => panel.written(),
                Err(failure) => panel.say(failure.message),
            }
        }
        // The panel, the tab's count and the board show the notes as they are now in the next frame.
        ctx.request_repaint();
    }
    if let Some((session, board, salt, lines)) = said {
        for (item, line) in lines {
            if let Err(failure) = feeds::send(
                Source::Person,
                &session,
                &board,
                (&item, &line),
                boards,
                events,
            ) {
                warn!(
                    "board {session}/{board}: the person's line in feed `{item}` is not kept: {}",
                    failure.message
                );
                // The words go back into the field, which says why they were not sent.
                feeds::not_sent(ctx, salt, &item, line, &failure.message);
            }
        }
        // The feed shows the line in the next frame.
        ctx.request_repaint();
    }
    if let Some((session, board)) = &front
        && let Some(helpful) = rated
    {
        // The pair is drawn only for a board that is there, in this frame.
        if let Err(failure) = rating::rate(Source::Person, session, board, helpful, boards, events)
        {
            warn!(
                "board {session}/{board}: the person's rating is not taken: {}",
                failure.message
            );
        }
        // The pair shows the pick in the next frame.
        ctx.request_repaint();
    }
    if events.changes() != changes {
        // What the person sent shows its ring, and the count on the line under the title, in the next frame.
        ctx.request_repaint();
    }
    full::note_keyboard(ctx);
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

/// Moves the clocks of the session's board as `source`, the person in the window or the stand-in in the person's place,
/// did with its transports in a pass, in order ([`Boards::move_clock`]): a toggle plays a paused clock and pauses a
/// playing one, and a seek sets its position, playing or paused as it was. It is no event, as a slider's move is not.
pub fn move_clocks(
    source: Source,
    session: &Id,
    board: &Id,
    moved: Vec<(Id, ClockMove)>,
    boards: &mut Boards,
) {
    for (clock, done) in moved {
        let (seek, transport) = match done {
            ClockMove::Toggle => (None, Some(Transport::Toggle)),
            ClockMove::Seek(beats) => (Some(beats), None),
        };
        // At the instant the frame reads its clocks, as every move in a frame is (canvas #89).
        let at = boards.clock_time();
        if let Err(failure) = boards.move_clock(session, board, &clock, seek, transport, at) {
            debug!(
                "board {session}/{board}: a move of the clock `{clock}` {} made is not taken: {}",
                source.who(),
                failure.message
            );
        }
    }
}

/// The room left under a session's list, in points, so that its frame and shadow stay in the window.
const LIST_MARGIN: f32 = 24.0;

/// The least height of a session's list, in points, in a window too short to leave it more.
const LIST_LEAST: f32 = 120.0;

/// The pulldown of a session in the tab bar (canvas #94): a button with the session's name, selected while one of its
/// boards is in front, with a dot at its edge while one of their tabs is marked, so that news shows on a closed
/// pulldown too. A click opens and closes the list of the session's tabs, `places` among `tabs`, left to right, each
/// a line ([`tab_line`]) with its board's menu at its end ([`curation::tab_menu`]); a click on a line brings its
/// board to the front, and closes the list, as a click anywhere else does. A list longer than the room under the
/// button scrolls, so that every board stays in reach, as a desk holds tens of boards. Whether the list is open is
/// kept by the session, not by the place of its button. The place of the tab the person picked, and what the person
/// asked of a board's menu, with the board's session and id.
fn session_menu(
    ui: &mut egui::Ui,
    session: &Id,
    (tabs, places): (&Tabs, &[usize]),
    pinned: &impl Fn(&Id, &Id) -> bool,
) -> (Option<usize>, Option<(Id, Id, TabAsk)>) {
    let in_front = tabs.front().is_some_and(|front| places.contains(&front));
    let marked = places.iter().any(|&place| tabs.tabs()[place].is_marked());
    let button = ui
        .selectable_label(in_front, format!("{session} \u{23f7}"))
        .on_hover_text(format!(
            "the boards of session `{session}`, {}: a click lists them{}",
            places.len(),
            if marked {
                "; the dot: one of them changed, or its agent asks you to look"
            } else {
                ""
            }
        ));
    if marked {
        mark(ui, &button);
    }
    let (mut picked, mut asked) = (None, None);
    let room =
        (ui.ctx().viewport_rect().bottom() - button.rect.bottom() - LIST_MARGIN).max(LIST_LEAST);
    egui::Popup::menu(&button)
        .id(session_menu_id(session))
        .show(|ui| {
            egui::ScrollArea::vertical()
                .id_salt(("session-scroll", session))
                .max_height(room)
                .show(ui, |ui| {
                    egui::Grid::new(("session-tabs", session))
                        .num_columns(2)
                        .show(ui, |ui| {
                            for &place in places {
                                let tab = &tabs.tabs()[place];
                                let is_pinned = pinned(&tab.session, &tab.board);
                                let in_front = tabs.front() == Some(place);
                                if tab_line(ui, tab, in_front, is_pinned).clicked() {
                                    picked = Some(place);
                                }
                                let title = tab.label();
                                let named = (title.as_str(), &tab.session, &tab.board);
                                if let Some(ask) = curation::tab_menu(ui, named, is_pinned) {
                                    asked = Some((tab.session.clone(), tab.board.clone(), ask));
                                }
                                ui.end_row();
                            }
                        });
                });
        });
    (picked, asked)
}

/// The id of the pulldown of `session` in the tab bar ([`session_menu`]), by which it stays open from one pass to the
/// next.
fn session_menu_id(session: &Id) -> egui::Id {
    egui::Id::new(("session-menu", session))
}

/// A tab, a line in the pulldown of its session (canvas #94): the board's title, after a pin while the board is
/// pinned, selected while the board is in front, with a dot at its edge while the tab is marked.
fn tab_line(ui: &mut egui::Ui, tab: &Tab, in_front: bool, pinned: bool) -> egui::Response {
    let title = tab.label();
    let words = if pinned {
        // A pinned board is never archived for being left unused (canvas #33).
        format!("\u{1f4cc} {title}")
    } else {
        title
    };
    let response = ui.selectable_label(in_front, words).on_hover_text(format!(
        "board `{}` of session `{}`, revision {}{}",
        tab.board,
        tab.session,
        tab.revision,
        if pinned { ", pinned" } else { "" }
    ));
    if tab.is_marked() {
        mark(ui, &response);
    }
    response
}

/// The dot that marks a tab, or the pulldown of a session one of whose tabs is marked: at the top of the right edge
/// of `response`'s rect, in the button's padding and the space after it, clear of its words.
fn mark(ui: &egui::Ui, response: &egui::Response) {
    let corner = response.rect.right_top() + egui::vec2(0.0, 3.5);
    ui.painter()
        .circle_filled(corner, 3.5, ui.visuals().warn_fg_color);
}

/// Draws `saved`, a past revision of the session's board in front, in place of the board while its history shows it
/// (canvas #32): to look at, not to use. Its items and layout show the values the board `holds` now for the names the
/// revision declares, and the start of each one it declares that the board holds no more ([`keep_or_start`]); its
/// controls are drawn disabled and take nothing, no clock moves and no key runs.
fn past_page(
    ui: &mut egui::Ui,
    (session, board): (&Id, &Id),
    saved: &Saved,
    holds: &State,
    (shown, loader): (&mut Shown, &Loader),
) {
    let values = keep_or_start(&saved.state, holds, false);
    let mut controls = Controls::still(&values)
        .with_starts(&saved.state)
        .with_tracks(&saved.tracks)
        .with_transitions(&saved.transitions, ui.input(|input| input.time));
    let heading = crate::tabs::heading(&saved.title, board);
    let shows = Page {
        heading: &heading,
        session,
        board,
        revision: saved.revision,
        items: &saved.items,
        layout: saved.layout.as_ref(),
        heard: None,
        asks_sound: false,
    };
    ui.add_enabled_ui(false, |ui| page(ui, &shows, shown, loader, &mut controls));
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
    /// How it stands with the agent of its session, which the line under its title says; none on a page that does
    /// not show it, as a snapshot's.
    pub heard: Option<&'a Heard>,
    /// Whether a sound of the board was refused as sound is not allowed on it yet (canvas #30): the page shows the line
    /// "This board tried to play a sound." under its title, with the button "Allow sound here".
    pub asks_sound: bool,
}

/// A board as a page: its heading, the line that says where it comes from, and its items as its layout places them,
/// in an area that scrolls; its controls drawn by `controls`, with the board's values. On a page that shows how the
/// board stands with its agent, the line goes on to say it ([`Heard::words`]), and wraps where the page is narrow, so
/// that none of its words is cut.
///
/// A board whose layout holds a `scroll` node gives its layout's root the height below the heading, when the root takes
/// it for the values shown, and its scrolling regions scroll in it ([`Shown::draw_filling`]); a root that does not take
/// it is as tall as its content. So does a board with a feed (canvas #45), which takes the height as a scrolling region
/// does: without a layout, its items are a column whose feeds share the height the others leave. Either way the board
/// scrolls as a whole when what it shows is taller than the window: the root that takes no height, the parts that do
/// not scroll when they are taller than the window, and the items the layout does not name, which follow below the
/// root. So nothing it shows is out of reach.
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
    // First, so that every expression of the pass reads the same keys (canvas #97).
    controls.hold_keys(ui.ctx(), !widget_has_keyboard);
    shown.on_board(page.session, page.board);
    ui.heading(page.heading);
    let mut from = format!(
        "{} / {}, revision {}",
        page.session, page.board, page.revision
    );
    if let Some(heard) = page.heard {
        from.push_str(" - ");
        from.push_str(&heard.words());
    }
    ui.label(egui::RichText::new(from).weak());
    if page.asks_sound {
        controls.allow_sound(ui);
    }
    ui.separator();
    let has_feed = page
        .items
        .iter()
        .any(|item| matches!(item.content, HeldContent::Feed { .. }));
    let column;
    let filling = match page.layout {
        Some(layout) => Some(layout)
            .filter(|layout| !page.items.is_empty() && (layout.has_scroll() || has_feed)),
        None if has_feed => {
            column = Node::new(Part::Column(
                page.items
                    .iter()
                    .map(|item| Node::new(Part::Item(item.id.clone())))
                    .collect(),
            ));
            Some(&column)
        }
        None => None,
    };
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
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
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
        let page = events.page(&s1, 0, None);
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
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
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
        let page = events.page(&s1, 0, None);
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
            Self::in_dir(
                crate::control::tests::TestDir::new("ui-drawing"),
                items,
                layout,
                values,
            )
        }

        /// A drawing whose store is the one in `dir`, which may hold contents already.
        fn in_dir(
            dir: crate::control::tests::TestDir,
            items: Vec<HeldItem>,
            layout: serde_json::Value,
            values: serde_json::Value,
        ) -> Self {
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
                heard: None,
                asks_sound: false,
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
            Self::in_dir(
                crate::control::tests::TestDir::new("ui-drawing"),
                items,
                values,
                keys,
            )
        }

        /// A page whose store is the one in `dir`, drawn until each content its items show is ready, as the
        /// window's loop draws again once a loader wakes it.
        fn ready_in(dir: crate::control::tests::TestDir, items: serde_json::Value) -> Self {
            let mut live = Self::in_dir(dir, items, json!({}), json!({}));
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while live.drawing.shown.waiting() {
                assert!(
                    std::time::Instant::now() < until,
                    "the contents are made ready"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
                live.pass(Vec::new());
            }
            live.pass(Vec::new());
            live
        }

        fn in_dir(
            dir: crate::control::tests::TestDir,
            items: serde_json::Value,
            values: serde_json::Value,
            keys: serde_json::Value,
        ) -> Self {
            let items: Vec<HeldItem> = serde_json::from_value(items).unwrap();
            let layout = json!({"column": items.iter().map(|held| json!({"item": held.id})).collect::<Vec<_>>()});
            let mut live = Self {
                drawing: Drawing::in_dir(dir, items, layout, values),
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
                heard: None,
                asks_sound: false,
            };
            let mut controls =
                Controls::live(&drawing.values, egui::Id::new(("board", &s1, &board)))
                    .with_keys(&self.keys);
            let (shown, loader) = (&mut drawing.shown, &drawing.loader);
            // What the loaders made ready since the last pass, as the window takes it in before it draws.
            shown.take_ready(loader, &drawing.ctx);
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
            self.click_at(spot)
        }

        /// A click at `spot`, over three passes, as the person's: what the last did.
        fn click_at(&mut self, spot: egui::Pos2) -> Drawn {
            self.press_and_release(spot, spot)
        }

        /// A press at `press` and a release at `release`, the pointer moved there with the button held, over four
        /// passes, as the person's: what the last did.
        fn press_and_release(&mut self, press: egui::Pos2, release: egui::Pos2) -> Drawn {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.pass(vec![egui::Event::PointerMoved(press)]);
            self.pass(vec![button(press, true)]);
            if release != press {
                self.pass(vec![egui::Event::PointerMoved(release)]);
            }
            self.pass(vec![button(release, false)])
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

    /// What set a run off: the item, the words seen on it and the pixel of an image clicked.
    type Clicked<'a> = (&'a str, Option<&'a str>, Option<[u32; 2]>);

    /// What each run of a pass was set off by.
    fn clicked(drawn: &Drawn) -> Vec<Clicked<'_>> {
        drawn
            .runs
            .iter()
            .map(|run| match &run.trigger {
                actions::Trigger::Item {
                    item, label, point, ..
                } => (
                    item.as_str(),
                    label.as_deref(),
                    point.map(|point| match point {
                        symbios_canvas_protocol::Point::Pixel(pixel) => pixel,
                        units => panic!("an image's click at {units:?}"),
                    }),
                ),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// An image item of `width` by `height` pixels, titled and captioned, whose `do` sends: the content `hash` names,
    /// which a store holds or not.
    fn picture(name: &str, [width, height]: [u32; 2], hash: &str) -> serde_json::Value {
        json!({
            "id": name, "title": name, "caption": "a caption",
            "content": {"kind": "image", "hash": hash, "format": "png", "size": 3,
                        "width": width, "height": height},
            "do": [{"send": "picked"}]
        })
    }

    /// A store in a directory `name` of its own that holds an image of `size` pixels, and its hash.
    fn stored(name: &str, size: [u32; 2]) -> (crate::control::tests::TestDir, String) {
        let dir = crate::control::tests::TestDir::new(name);
        let store =
            crate::store::Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES)
                .unwrap();
        let hash = store
            .put(&crate::items::tests::png(size[0], size[1]))
            .unwrap();
        (dir, hash.to_string())
    }

    /// A page of the image item `item` as [`picture`] makes it, drawn until its picture is ready, from a store of its
    /// own in the directory `dir`.
    fn ready_picture(dir: &str, item: &str, size: [u32; 2]) -> Live {
        let (dir, hash) = stored(dir, size);
        Live::ready_in(dir, json!([picture(item, size, &hash)]))
    }

    /// The spot of the pixel `[x, y]`, at its middle, of an image of `size` pixels drawn at `place`.
    fn spot_of(place: egui::Rect, size: [u32; 2], [x, y]: [u32; 2]) -> egui::Pos2 {
        place.min
            + egui::vec2(
                (x as f32 + 0.5) / size[0] as f32 * place.width(),
                (y as f32 + 0.5) / size[1] as f32 * place.height(),
            )
    }

    #[test]
    fn a_click_on_an_image_with_a_do_gives_the_pixel_of_the_stored_image_it_fell_on_however_it_is_drawn()
     {
        // Wider than the board and than 2,048 pixels a side: drawn smaller than it is stored.
        let mut wide = ready_picture("ui-point-wide", "wide", [3000, 2000]);
        let place = wide.pass(Vec::new()).places[&id("wide")].rect;
        let at_wide = [
            wide.click_at(spot_of(place, [3000, 2000], [2250, 300])),
            wide.click_at(spot_of(place, [3000, 2000], [0, 0])),
            wide.click_at(spot_of(place, [3000, 2000], [2800, 400])),
        ];
        // Drawn at its size, as a board wider than it draws it.
        let mut small = ready_picture("ui-point-small", "small", [200, 100]);
        let drawn = small.pass(Vec::new());
        let (image, item) = (
            drawn.places[&id("small")].rect,
            drawn.items[&id("small")].rect,
        );
        let at_small = [
            small.click_at(spot_of(image, [200, 100], [37, 81])),
            small.click_at(spot_of(image, [200, 100], [199, 99])),
        ];

        assert!(
            place.width() < 800.0 && (place.width() / place.height() - 1.5).abs() < 0.01,
            "scaled down, keeping its shape: {place:?}"
        );
        assert_eq!(image.size(), egui::vec2(200.0, 100.0), "drawn at its size");
        assert!(
            item.width() > 700.0,
            "on a board much wider than the image: {item:?}"
        );
        let points: Vec<_> = at_wide.iter().chain(&at_small).map(clicked).collect();
        assert_eq!(
            points,
            [
                vec![("wide", Some("wide"), Some([2250, 300]))],
                vec![("wide", Some("wide"), Some([0, 0]))],
                vec![("wide", Some("wide"), Some([2800, 400]))],
                vec![("small", Some("small"), Some([37, 81]))],
                vec![("small", Some("small"), Some([199, 99]))],
            ]
        );
    }

    #[test]
    fn a_click_on_an_image_items_title_caption_or_beside_its_image_runs_its_do_with_no_point() {
        let mut live = ready_picture("ui-point-beside", "small", [200, 100]);
        let drawn = live.pass(Vec::new());
        let (image, item) = (
            drawn.places[&id("small")].rect,
            drawn.items[&id("small")].rect,
        );

        let title = live.click_at(item.min + egui::vec2(4.0, 14.0));
        let caption = live.click_at(egui::pos2(image.left() + 4.0, item.bottom() - 4.0));
        let beside = live.click_at(egui::pos2(image.right() + 40.0, image.center().y));

        assert!(title.runs.len() == 1 && caption.runs.len() == 1 && beside.runs.len() == 1);
        for drawn in [&title, &caption, &beside] {
            assert_eq!(clicked(drawn), [("small", Some("small"), None)]);
        }
    }

    #[test]
    fn the_pixel_of_a_click_is_where_its_press_fell_on_the_image_wherever_near_it_the_button_is_let_go()
     {
        let mut live = ready_picture("ui-point-press", "small", [200, 100]);
        let image = live.pass(Vec::new()).places[&id("small")].rect;
        let pressed = spot_of(image, [200, 100], [198, 50]);

        // Let go just past the image's right edge, on the item beside it: within the few points a click allows.
        let past_its_edge =
            live.press_and_release(pressed, egui::pos2(image.right() + 2.0, pressed.y));
        // Pressed just above the image, on the item's title, and let go on the image.
        let onto_it = live.press_and_release(
            egui::pos2(image.left() + 20.0, image.top() - 2.0),
            egui::pos2(image.left() + 20.0, image.top() + 3.0),
        );

        assert_eq!(
            clicked(&past_its_edge),
            [("small", Some("small"), Some([198, 50]))],
            "the press's pixel"
        );
        assert_eq!(
            clicked(&onto_it),
            [("small", Some("small"), None)],
            "pressed beside the image: no pixel"
        );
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

    /// A note as a test reads it: its number, its writer, its place, item and point, and its text.
    type Written = (u64, Source, Option<String>, Option<[u32; 2]>, String);

    /// The window as the canvas draws it, pass by pass ([`window`]): the tab of one board, `s1`'s `board`, the board
    /// itself, its events and the panel of its notes, with a store of its own, as the window's system has them.
    struct Windowed {
        ctx: egui::Context,
        tabs: Tabs,
        boards: Boards,
        events: EventLog,
        shown: Shown,
        loader: Loader,
        panel: Panel,
        curation: Curation,
        archive_after: ArchiveAfter,
        time: f64,
        _dir: crate::control::tests::TestDir,
    }

    impl Windowed {
        /// The window of a board of `items`, with `state` and `keys`, whose store is the one in `dir`, drawn until
        /// each content its items show is ready.
        fn new(
            dir: crate::control::tests::TestDir,
            items: serde_json::Value,
            (state, keys): (serde_json::Value, serde_json::Value),
        ) -> Self {
            let document = Document {
                title: "Board".into(),
                items: serde_json::from_value(items).unwrap(),
                layout: None,
                state: serde_json::from_value(state).unwrap(),
                keys: serde_json::from_value(keys).unwrap(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            };
            Self::of(dir, document)
        }

        /// The window of a board whose document is `document`, as a `board_apply` gives one, its items kept in the
        /// store in `dir` and the whole checked as the canvas keeps a document ([`crate::items::keep_document`]),
        /// drawn until each content its items show is ready. Its `keys` are taken as they are, unchecked, as a board
        /// kept from before a key became the canvas's may bind it.
        fn applied(dir: crate::control::tests::TestDir, document: serde_json::Value) -> Self {
            let store = crate::store::Store::open(
                &dir.join("store"),
                symbios_canvas_protocol::MAX_STORE_BYTES,
            )
            .unwrap();
            let part =
                |name: &str, none: serde_json::Value| document.get(name).cloned().unwrap_or(none);
            let items: Vec<symbios_canvas_protocol::Item> =
                serde_json::from_value(part("items", json!([]))).unwrap();
            let layout: Option<symbios_canvas_protocol::Node> =
                serde_json::from_value(part("layout", serde_json::Value::Null)).unwrap();
            let state: State = serde_json::from_value(part("state", json!({}))).unwrap();
            let clocks: symbios_canvas_protocol::Clocks =
                serde_json::from_value(part("clocks", json!({}))).unwrap();
            let tracks: Vec<symbios_canvas_protocol::Track> =
                serde_json::from_value(part("tracks", json!([]))).unwrap();
            let transitions: Vec<symbios_canvas_protocol::Transition> =
                serde_json::from_value(part("transitions", json!([]))).unwrap();
            let keys: Keys = serde_json::from_value(part("keys", json!({}))).unwrap();
            let held = crate::items::keep_document(
                &store,
                None,
                &items,
                layout.as_ref(),
                &state,
                (&Keys::default(), &[], &clocks),
                (&tracks, &transitions),
            )
            .unwrap_or_else(|failure| panic!("{failure:?}"));
            drop(store);
            Self::of(
                dir,
                Document {
                    title: "Board".into(),
                    items: held,
                    layout,
                    state,
                    keys,
                    when: Vec::new(),
                    clocks,
                    tracks,
                    transitions,
                },
            )
        }

        /// The window of a board of `document`, whose store is the one in `dir`, drawn until each content its items
        /// show is ready.
        fn of(dir: crate::control::tests::TestDir, document: Document) -> Self {
            let store = crate::store::Store::open(
                &dir.join("store"),
                symbios_canvas_protocol::MAX_STORE_BYTES,
            )
            .unwrap();
            let (wake, _wakes) = std::sync::mpsc::channel();
            let loader = Loader::start(store, crate::control::Waker::Headless(wake)).unwrap();
            let (s1, board) = (id("s1"), id("board"));
            let mut boards = Boards::default();
            boards.apply(&s1, &board, document, false).unwrap();
            let mut tabs = Tabs::default();
            tabs.put(&s1, &board, "Board", 1);
            let mut windowed = Self {
                ctx: egui::Context::default(),
                tabs,
                boards,
                events: EventLog::default(),
                shown: Shown::default(),
                loader,
                panel: Panel::default(),
                curation: Curation::default(),
                archive_after: ArchiveAfter::default(),
                time: 0.0,
                _dir: dir,
            };
            windowed.pass(Vec::new());
            windowed.made_ready();
            windowed.pass(Vec::new());
            windowed
        }

        /// Passes, each a 60th of a second after the one before, as a window's frames come while the loader works,
        /// until every content the board asked for is ready: a content an item shows for the first time, as a page
        /// a slide brings in, is read from the store meanwhile and drawn as loading until it is.
        fn made_ready(&mut self) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while self.shown.waiting() {
                assert!(
                    std::time::Instant::now() < until,
                    "the contents are made ready"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
                self.pass(Vec::new());
            }
        }

        /// One pass with `events` as its input: the words it drew, each with its rect.
        fn pass(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
            texts(&self.shapes(events))
        }

        /// One pass with `events` as its input: what it drew.
        fn shapes(&mut self, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
            self.time += 1.0 / 60.0;
            self.shown.take_ready(&self.loader, &self.ctx);
            self.ctx.begin_pass(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            });
            window(
                &self.ctx,
                &mut self.tabs,
                (&mut self.boards, &mut self.events),
                (&mut self.shown, &self.loader),
                (&mut self.panel, &mut self.curation, &mut self.archive_after),
            );
            let mut output = self.ctx.end_pass();
            output.textures_delta.clear();
            output.shapes
        }

        /// One frame with no input, as bevy_egui runs it: as many passes as egui is asked for, up to its most. How
        /// many it ran, and what the last drew.
        fn frame(&mut self) -> (usize, Vec<egui::epaint::ClippedShape>) {
            self.frame_sized(egui::vec2(1000.0, 700.0), Vec::new())
        }

        /// One frame of a window of `size` with `events` as its input, as [`Windowed::frame`] runs one.
        fn frame_sized(
            &mut self,
            size: egui::Vec2,
            input: Vec<egui::Event>,
        ) -> (usize, Vec<egui::epaint::ClippedShape>) {
            let (passes, output) = self.frame_output(size, input);
            (passes, output.shapes)
        }

        /// One frame with `events` as its input: the words it drew, each with its rect, and the text it hands out
        /// for the clipboard, when it copies one ([`copied::text`]). A frame, as egui marks the words of a label
        /// and copies them in what it does around a frame's passes, which a pass alone leaves out.
        fn copies(
            &mut self,
            events: Vec<egui::Event>,
        ) -> (Vec<(String, egui::Rect)>, Option<String>) {
            let (_, output) = self.frame_output(egui::vec2(1000.0, 700.0), events);
            (
                texts(&output.shapes),
                copied::text(&output.platform_output).map(str::to_owned),
            )
        }

        /// One frame of a window of `size` with `events` as its input, as [`Windowed::frame`] runs one: how many
        /// passes it ran, and its output.
        fn frame_output(
            &mut self,
            size: egui::Vec2,
            input: Vec<egui::Event>,
        ) -> (usize, egui::FullOutput) {
            self.time += 1.0 / 60.0;
            self.shown.take_ready(&self.loader, &self.ctx);
            let mut passes = 0;
            let (tabs, boards, events, shown, loader) = (
                &mut self.tabs,
                &mut self.boards,
                &mut self.events,
                &mut self.shown,
                &self.loader,
            );
            let (panel, curation, archive_after) =
                (&mut self.panel, &mut self.curation, &mut self.archive_after);
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(self.time),
                    events: input,
                    ..egui::RawInput::default()
                },
                |ui| {
                    passes += 1;
                    window(
                        ui.ctx(),
                        tabs,
                        (boards, events),
                        (shown, loader),
                        (&mut *panel, &mut *curation, &mut *archive_after),
                    );
                },
            );
            output.textures_delta.clear();
            (passes, output)
        }

        /// A click at `spot`, over three passes, as the person's.
        fn click_at(&mut self, spot: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos: spot,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.pass(vec![egui::Event::PointerMoved(spot)]);
            self.pass(vec![button(true)]);
            self.pass(vec![button(false)]);
        }

        /// A click on the words `words`, where the last pass drew them.
        fn click_words(&mut self, words: &str) {
            let drawn = self.pass(Vec::new());
            let (_, rect) = drawn
                .iter()
                .find(|(text, _)| text == words)
                .unwrap_or_else(|| panic!("`{words}` is drawn: {drawn:?}"));
            self.click_at(rect.center());
        }

        /// Words typed, and then Enter.
        fn type_and_enter(&mut self, words: &str) {
            self.pass(vec![egui::Event::Text(words.into())]);
            self.pass(tap(egui::Key::Enter));
        }

        /// The board's notes: number, writer, item, point and text, oldest first.
        fn notes(&self) -> Vec<Written> {
            self.boards
                .find(&id("s1"), &id("board"))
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
                        note.text.clone(),
                    )
                })
                .collect()
        }

        /// The board's events, oldest first, as the log holds them, given to no agent.
        fn events(&mut self) -> Vec<symbios_canvas_protocol::Event> {
            self.events.page(&id("s1"), 0, None).events
        }

        /// The board's events after `since` given to its agent, as an `events` call gives them (canvas #46).
        fn read_by_agent(&mut self, since: u64) -> Vec<symbios_canvas_protocol::Event> {
            self.events.read(&id("s1"), since).events
        }

        /// The value `name` of the board's state.
        fn value(&self, name: &str) -> StateValue {
            self.boards.find(&id("s1"), &id("board")).unwrap().values[&id(name)].clone()
        }
    }

    /// The words in `shapes`, each with its rect.
    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    /// The rect of the picture of `size` points in `shapes`, as an image is painted: a rect filled with its texture.
    fn picture_in(shapes: &[egui::epaint::ClippedShape], size: egui::Vec2) -> egui::Rect {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.rect.size() == size => Some(rect.rect),
                _ => None,
            })
            .expect("the picture is drawn")
    }

    #[test]
    fn a_transport_is_drawn_its_button_plays_and_pauses_its_clock_and_its_slider_seeks_it_with_no_event()
     {
        let item =
            json!({"id": "go", "content": {"kind": "transport", "label": "Song", "clock": "song"}});
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-transport"),
            json!([]),
            (json!({}), json!({})),
        );
        let (s1, board, song) = (id("s1"), id("board"), id("song"));
        let document = Document {
            title: "Board".into(),
            items: serde_json::from_value(json!([item])).unwrap(),
            layout: None,
            state: State::new(),
            keys: Keys::default(),
            when: Vec::new(),
            clocks: serde_json::from_value(json!({"song": {"tempo": 60, "loop": [0, 16]}}))
                .unwrap(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        windowed.boards.apply(&s1, &board, document, false).unwrap();
        let stands = |windowed: &Windowed| {
            windowed
                .boards
                .clock_now(&s1, &board, &song, std::time::Instant::now())
                .unwrap()
        };
        let drawn = windowed.pass(Vec::new());
        let words: Vec<&str> = drawn.iter().map(|(text, _)| text.as_str()).collect();

        assert!(
            words.contains(&"Song") && words.contains(&"Play") && words.contains(&"0.0"),
            "{words:?}"
        );
        windowed.click_words("Play");
        assert!(stands(&windowed).playing);
        windowed.click_words("Pause");
        let paused = stands(&windowed);
        assert!(!paused.playing);
        // The slider's handle shows where the clock stands within its loop; a click further along its rail seeks.
        let shapes = windowed.shapes(Vec::new());
        let button = texts(&shapes)
            .into_iter()
            .find(|(text, _)| text == "Play")
            .expect("the button is drawn")
            .1;
        // Below the button, the slider's rail: a long, low rect.
        let rail = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if rect.rect.top() > button.bottom()
                        && rect.rect.width() >= 100.0
                        && rect.rect.height() <= 10.0 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("the slider's rail is drawn");
        windowed.click_at(rail.lerp_inside(egui::vec2(0.5, 0.5)));
        let sought = stands(&windowed);
        assert!(!sought.playing, "a seek keeps it paused");
        // Half way along a rail over the loop from 0 to 16, give or take the handle's room at its two ends.
        assert!((sought.position - 8.0).abs() < 1.0, "{sought:?}");
        let shown = format!("{:.1}", sought.position);
        assert!(
            windowed
                .pass(Vec::new())
                .iter()
                .any(|(text, _)| *text == shown),
            "{shown}"
        );
        assert!(
            windowed.events().is_empty(),
            "the person's use of a transport is no event"
        );
        assert!(
            windowed.boards.has_unsaved(),
            "where it stands waits to be kept"
        );
    }

    #[test]
    fn the_panel_lists_the_notes_and_the_person_writes_one_on_the_board_kept_before_its_event() {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-notes-panel"),
            json!([{"id": "intro", "title": "Intro",
                    "content": {"kind": "text", "hash": "00000000000000000000000000000000", "size": 3}}]),
            (json!({"count": 0}), json!({"N": [{"step": "count"}]})),
        );
        windowed
            .boards
            .add_note(
                &id("s1"),
                &id("board"),
                Source::Agent,
                "Is the intro long enough?".into(),
                notes::Spot {
                    item: Some(id("intro")),
                    point: None,
                    ..notes::Spot::default()
                },
                None,
            )
            .unwrap();

        windowed.click_words("Notes (1)");
        let listed = windowed.pass(Vec::new());
        let field = windowed.ctx.read_response(notes::field_id()).unwrap().rect;
        windowed.click_at(field.center());
        // N, which the board binds, typed into the line: the line's, and no key of the board's.
        windowed.pass(vec![
            key(egui::Key::N, true, egui::Modifiers::NONE, false),
            egui::Event::Text("N".into()),
            key(egui::Key::N, false, egui::Modifiers::NONE, false),
        ]);
        windowed.type_and_enter("o, less shine here.");
        let after = windowed.pass(Vec::new());

        let words: Vec<&str> = listed.iter().map(|(text, _)| text.as_str()).collect();
        for shown in [
            "1. Agent",
            "on Intro",
            "Is the intro long enough?",
            "Next note on the board",
            "Pick a spot",
        ] {
            assert!(words.contains(&shown), "{shown} in {words:?}");
        }
        assert_eq!(
            windowed.notes()[1],
            (
                2,
                Source::Person,
                None,
                None,
                "No, less shine here.".to_owned()
            ),
            "on the board, by the person"
        );
        let events = windowed.events();
        assert_eq!(events.len(), 1, "one event: the person's note, and no key");
        assert_eq!(events[0].by, By::Person);
        assert_eq!(
            events[0].what,
            EventKind::Note {
                note: 2,
                item: None,
                point: None,
                at: None,
                node: None,
                text: "No, less shine here.".into()
            }
        );
        assert_eq!(
            windowed.value("count"),
            StateValue::Number(0.0),
            "the board's key did not run"
        );
        assert_eq!(
            windowed.ctx.memory(|memory| memory.focused()),
            Some(notes::field_id()),
            "the line keeps the keyboard"
        );
        assert!(
            after.iter().any(|(text, _)| text == "2. You")
                && after.iter().any(|(text, _)| text == "Notes (2)"),
            "listed, and counted, in the next pass"
        );
        assert!(
            after.iter().any(|(text, _)| text == "Write a note"),
            "the line is empty, and shows its hint"
        );
    }

    #[test]
    fn a_pick_on_an_image_records_the_pixel_runs_no_do_and_no_board_key_while_picking() {
        let (dir, hash) = stored("ui-notes-pick", [200, 100]);
        let mut windowed = Windowed::new(
            dir,
            json!([picture("small", [200, 100], &hash)]),
            (
                json!({"count": 0}),
                json!({"N": [{"step": "count"}], "Escape": [{"step": "count"}]}),
            ),
        );
        windowed.click_words("Notes (0)");
        windowed.click_words("Pick a spot");
        let picking = windowed.panel.picking();
        windowed.pass(tap(egui::Key::N));
        let place = picture_in(&windowed.shapes(Vec::new()), egui::vec2(200.0, 100.0));
        windowed.click_at(spot_of(place, [200, 100], [37, 81]));
        let picked = windowed.pass(Vec::new());
        windowed.pass(tap(egui::Key::Escape));
        let field = windowed.ctx.read_response(notes::field_id()).unwrap().rect;
        windowed.click_at(field.center());
        windowed.type_and_enter("This spot.");

        assert!(picking, "the button starts picking");
        assert!(
            picked
                .iter()
                .any(|(text, _)| text == "Next note at 37, 81 on small"),
            "{picked:?}"
        );
        assert!(!windowed.panel.picking(), "a pick ends picking");
        assert_eq!(
            windowed.value("count"),
            StateValue::Number(1.0),
            "N ran no key while picking; Esc after did"
        );
        assert_eq!(
            windowed.notes(),
            [(
                1,
                Source::Person,
                Some("small".into()),
                Some([37, 81]),
                "This spot.".into()
            )]
        );
        let events = windowed.events();
        assert_eq!(
            events.len(),
            1,
            "the note's, and no `send` of the image's `do`: {events:?}"
        );
        assert!(matches!(
            &events[0].what,
            EventKind::Note { point: Some([37, 81]), item: Some(item), .. } if item.as_str() == "small"
        ));
    }

    #[test]
    fn a_click_on_a_pin_runs_no_do_and_opens_the_panel_at_its_place_and_esc_or_a_click_aside_ends_picking()
     {
        let (dir, hash) = stored("ui-notes-pin", [200, 100]);
        let mut windowed = Windowed::new(
            dir,
            json!([picture("small", [200, 100], &hash)]),
            (json!({}), json!({})),
        );
        windowed
            .boards
            .add_note(
                &id("s1"),
                &id("board"),
                Source::Agent,
                "Here?".into(),
                notes::Spot {
                    item: Some(id("small")),
                    point: Some([50, 40]),
                    ..notes::Spot::default()
                },
                None,
            )
            .unwrap();
        let drawn = windowed.pass(Vec::new());
        let (_, pin) = drawn.iter().find(|(text, _)| text == "1").unwrap().clone();

        windowed.click_at(pin.center());
        let opened = windowed.panel.open;
        let after = windowed.pass(Vec::new());
        windowed.click_words("Pick a spot");
        let picking = windowed.panel.picking();
        windowed.pass(tap(egui::Key::Escape));
        let after_esc = windowed.panel.picking();
        windowed.click_words("Pick a spot");
        windowed.click_at(egui::pos2(5.0, 690.0));

        assert!(
            windowed.events().is_empty(),
            "no `send` of the image's `do`"
        );
        assert!(opened, "the panel opens");
        assert!(
            after
                .iter()
                .any(|(text, _)| text == "Next note at 50, 40 on small"),
            "{after:?}"
        );
        assert!(picking && !after_esc, "Esc ends picking");
        assert!(
            !windowed.panel.picking(),
            "and so does a click outside every item"
        );
    }

    /// Whether the words `words` in `shapes` stand on the fill of a selected button, as `ctx` draws one.
    fn on_selected(
        ctx: &egui::Context,
        shapes: &[egui::epaint::ClippedShape],
        words: &str,
    ) -> bool {
        let fill = ctx.global_style().visuals.selection.bg_fill;
        let drawn = texts(shapes);
        let (_, at) = drawn
            .iter()
            .find(|(text, _)| text == words)
            .unwrap_or_else(|| panic!("`{words}` is drawn: {drawn:?}"));
        shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.contains(at.center()))
        })
    }

    #[test]
    fn the_pair_records_the_persons_rating_of_the_revision_once_per_pick_and_a_new_revision_shows_it_unpicked()
     {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-rating"),
            json!([{"id": "pad", "content": {"kind": "button", "label": "Pad", "value": "pads"}}]),
            (json!({"pads": 0}), json!({})),
        );
        let (s1, board) = (id("s1"), id("board"));
        let picks = |windowed: &mut Windowed| {
            // The pointer away from the pair, so that no button of it is drawn hovered.
            windowed.pass(vec![egui::Event::PointerGone]);
            let shapes = windowed.shapes(Vec::new());
            (
                on_selected(&windowed.ctx, &shapes, "Helpful"),
                on_selected(&windowed.ctx, &shapes, "Not helpful"),
            )
        };
        let rating = |helpful, revision| EventKind::Rating { helpful, revision };

        let drawn = windowed.pass(Vec::new());
        let unpicked = picks(&mut windowed);
        windowed.click_words("Helpful");
        let helpful = picks(&mut windowed);
        let first = windowed.events();
        windowed.click_words("Helpful");
        let again = windowed.events();
        windowed.click_words("Not helpful");
        let changed = picks(&mut windowed);
        let the_other = windowed.events();
        windowed.boards.make(&s1, &board, "Board, v2").unwrap();
        let next_revision = picks(&mut windowed);
        windowed.click_words("Not helpful");
        let at_two = windowed.events();
        // Two idle passes: the first's requests for a frame show as the second begins.
        windowed.pass(vec![egui::Event::PointerGone]);
        windowed.pass(Vec::new());
        windowed.pass(Vec::new());
        let idle = windowed.ctx.repaint_causes();

        // Left of the Notes toggle, in the tab bar's row.
        let at = |words: &str| drawn.iter().find(|(text, _)| text == words).unwrap().1;
        let (helpful_at, not_at, notes_at) = (at("Helpful"), at("Not helpful"), at("Notes (0)"));
        assert!(
            helpful_at.right() < not_at.left() && not_at.right() < notes_at.left(),
            "{helpful_at:?} {not_at:?} {notes_at:?}"
        );
        assert!((helpful_at.center().y - notes_at.center().y).abs() < 1.0);
        assert_eq!(unpicked, (false, false), "none picked yet");
        assert_eq!(helpful, (true, false));
        assert_eq!(first.len(), 1);
        assert_eq!(
            (first[0].by, &first[0].what),
            (By::Person, &rating(true, 1))
        );
        assert_eq!(
            again, first,
            "the pick that shows, pressed again, records nothing"
        );
        assert_eq!(changed, (false, true));
        assert_eq!(the_other.len(), 2);
        assert_eq!(
            the_other[1].what,
            rating(false, 1),
            "the other one records the change"
        );
        assert_eq!(
            next_revision,
            (false, false),
            "a new revision shows it unpicked"
        );
        assert_eq!(at_two.len(), 3);
        assert_eq!(
            (at_two[2].by, &at_two[2].what),
            (By::Person, &rating(false, 2)),
            "the same pick as before, at the new revision"
        );
        assert_eq!(
            windowed.value("pads"),
            StateValue::Number(0.0),
            "no press of the board's"
        );
        assert!(
            !idle
                .iter()
                .any(|cause| cause.file.ends_with("ui.rs") || cause.file.ends_with("rating.rs")),
            "quiet when idle: {idle:?}"
        );
    }

    #[test]
    fn a_press_on_an_items_badge_opens_the_panel_and_moves_no_slider_under_it() {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-notes-badge"),
            json!([
                {"id": "level", "content": {"kind": "slider", "value": "level", "min": 0, "max": 100}},
                {"id": "pad", "content": {"kind": "button", "label": "Pad", "value": "pads"}}
            ]),
            (json!({"level": 0, "pads": 0}), json!({})),
        );
        let (s1, board) = (id("s1"), id("board"));
        // A cell narrower than the slider, whose badge then lies over its rail.
        let narrow = json!({"row": [{"item": "level"}, {"item": "pad", "weight": 12}]});
        windowed
            .boards
            .set_layout(&s1, &board, Some(serde_json::from_value(narrow).unwrap()))
            .unwrap();
        windowed
            .boards
            .add_note(
                &s1,
                &board,
                Source::Agent,
                "Too loud?".into(),
                notes::Spot {
                    item: Some(id("level")),
                    point: None,
                    ..notes::Spot::default()
                },
                None,
            )
            .unwrap();
        let drawn = windowed.pass(Vec::new());
        let (_, badge) = drawn
            .iter()
            .find(|(text, _)| text == "1 note")
            .unwrap()
            .clone();

        // The badge's lower edge, which lies over the top of the slider.
        windowed.click_at(egui::pos2(badge.center().x, badge.bottom() - 1.0));

        assert!(windowed.panel.open, "the panel opens");
        assert_eq!(
            windowed.value("level"),
            StateValue::Number(0.0),
            "the slider under the badge took no press"
        );
    }

    /// A store in a directory `name` of its own that holds a styled text and a diff with a mark, and the items that
    /// show them: `words`, and `diff`, whose `do` sends `opened`.
    fn styled_and_code(name: &str) -> (crate::control::tests::TestDir, serde_json::Value) {
        let dir = crate::control::tests::TestDir::new(name);
        let store =
            crate::store::Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES)
                .unwrap();
        let styled =
            br#"{"spans":[{"text":"Hello "},{"text":"world","color":"red","strong":true}]}"#;
        let code = serde_json::to_vec(&json!({
            "lines": ["keep", {"text": "old()", "change": "removed"}, {"text": "new()", "change": "added"}, "tail"],
            "diff": true,
            "marks": [{"line": 2, "label": LONG_MARK}]
        }))
        .unwrap();
        let (styled_hash, code_hash) = (store.put(styled).unwrap(), store.put(&code).unwrap());
        let items = json!([
            {"id": "words", "content": {"kind": "styled", "hash": styled_hash.to_string(),
                                        "size": styled.len(), "spans": 2}},
            {"id": "diff", "title": "The change",
             "content": {"kind": "code", "hash": code_hash.to_string(), "size": code.len(), "lines": 4,
                         "diff": true},
             "do": [{"send": "opened"}]}
        ]);
        (dir, items)
    }

    /// The words of the mark in [`styled_and_code`]: longer than a code view draws after its line.
    const LONG_MARK: &str = "the call that used to read the old file now reads the new one";

    #[test]
    fn a_styled_text_draws_its_spans_as_one_flow_each_in_its_colour() {
        let (dir, items) = styled_and_code("ui-styled");
        let mut windowed = Windowed::new(dir, items, (json!({}), json!({})));

        let shapes = windowed.shapes(Vec::new());

        let flow = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "Hello world" => {
                    Some(text.galley.clone())
                }
                _ => None,
            })
            .expect("the styled text is drawn as one flow");
        let dark = windowed.ctx.global_style().visuals.dark_mode;
        let colours: Vec<egui::Color32> = flow
            .job
            .sections
            .iter()
            .map(|section| section.format.color)
            .collect();
        assert_eq!(
            colours,
            [
                windowed.ctx.global_style().visuals.text_color(),
                crate::styled::shade(
                    symbios_canvas_protocol::Color::Named(symbios_canvas_protocol::ColorName::Red),
                    dark
                )
            ]
        );
    }

    #[test]
    fn a_diff_draws_its_numbers_signs_tints_and_its_marks_words_cut_and_the_pointer_on_the_line_shows_them_whole()
     {
        let (dir, items) = styled_and_code("ui-code");
        let mut windowed = Windowed::new(dir, items, (json!({}), json!({})));

        let shapes = windowed.shapes(Vec::new());
        let drawn = texts(&shapes);
        let words: Vec<&str> = drawn.iter().map(|(text, _)| text.as_str()).collect();

        // The old number, the new one and the sign: blank where a line has none.
        for gutter in ["1 1  ", "2   -", "  2 +", "3 3  "] {
            assert!(words.contains(&gutter), "{gutter:?} in {words:?}");
        }
        let cut = format!("{}…", &LONG_MARK[..40]);
        assert!(words.contains(&cut.as_str()), "{words:?}");
        assert!(!words.contains(&LONG_MARK));
        // The added and the removed line tinted across the view, in two colours, marked or not.
        let fills: Vec<egui::Color32> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some(rect.fill),
                _ => None,
            })
            .collect();
        let dark = windowed.ctx.global_style().visuals.dark_mode;
        for change in [
            symbios_canvas_protocol::LineChange::Added,
            symbios_canvas_protocol::LineChange::Removed,
        ] {
            assert!(
                [false, true].iter().any(|marked| {
                    fills.contains(&crate::styled::row_fill(Some(change), *marked, dark).unwrap())
                }),
                "{change:?}"
            );
        }

        // The pointer kept still on the marked line, over the click the item's `do` takes.
        let (_, added) = drawn.iter().find(|(text, _)| text == "  2 +").unwrap();
        windowed.pass(vec![egui::Event::PointerMoved(added.center())]);
        windowed.time += 1.0;
        windowed.pass(Vec::new());
        let over = windowed.pass(Vec::new());
        let (_, removed) = drawn.iter().find(|(text, _)| text == "2   -").unwrap();
        windowed.pass(vec![egui::Event::PointerMoved(removed.center())]);
        windowed.time += 1.0;
        windowed.pass(Vec::new());
        let beside = windowed.pass(Vec::new());

        assert!(over.iter().any(|(text, _)| text == LONG_MARK), "{over:?}");
        assert!(
            !beside.iter().any(|(text, _)| text == LONG_MARK),
            "{beside:?}"
        );
    }

    #[test]
    fn a_click_on_a_code_view_with_a_do_runs_it() {
        let (dir, items) = styled_and_code("ui-code-do");
        let mut windowed = Windowed::new(dir, items, (json!({}), json!({})));
        let drawn = windowed.pass(Vec::new());
        let (_, tail) = drawn.iter().find(|(text, _)| text == "tail").unwrap();

        windowed.click_at(tail.center());
        let events = windowed.events();

        assert_eq!(events.len(), 1, "{events:?}");
        let EventKind::Send { what, item, .. } = &events[0].what else {
            panic!("{:?}", events[0].what);
        };
        assert_eq!((what, item.as_ref()), (&id("opened"), Some(&id("diff"))));
        assert_eq!(events[0].by, By::Person);
    }

    /// The words of the styled text [`linked`] holds, drawn as one flow.
    const LINKED: &str = "Read the plan or the rest.";

    /// A store in a directory `name` of its own that holds a styled text whose span `the plan` names the link `plan`,
    /// and the item that shows it, `words`: its link sets `seen` and sends `opened`, and its `do` sends `clicked`.
    fn linked(name: &str) -> (crate::control::tests::TestDir, serde_json::Value) {
        let dir = crate::control::tests::TestDir::new(name);
        let store =
            crate::store::Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES)
                .unwrap();
        let styled = br#"{"spans":[{"text":"Read "},{"text":"the plan","link":"plan"},{"text":" or the rest."}]}"#;
        let hash = store.put(styled).unwrap();
        let items = json!([{
            "id": "words",
            "content": {"kind": "styled", "hash": hash.to_string(), "size": styled.len(), "spans": 3,
                        "links": ["plan"]},
            "do": [{"send": "clicked"}],
            "links": {"plan": [{"set": {"seen": true}}, {"send": "opened", "values": ["seen"]}]}
        }]);
        (dir, items)
    }

    /// Where the flow [`LINKED`] was drawn in `shapes`, at the middle of its character `at`, counted from 0.
    fn in_flow(shapes: &[egui::epaint::ClippedShape], at: usize) -> egui::Pos2 {
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == LINKED => {
                    let left = text.galley.pos_from_cursor(egui::text::CCursor::new(at));
                    let right = text
                        .galley
                        .pos_from_cursor(egui::text::CCursor::new(at + 1));
                    Some(text.pos + left.center().lerp(right.center(), 0.5).to_vec2())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{LINKED}` is drawn as one flow"))
    }

    #[test]
    fn a_click_on_a_link_runs_its_actions_in_place_of_the_do_and_a_click_beside_it_runs_the_do() {
        let (dir, items) = linked("ui-link");
        let mut windowed = Windowed::new(dir, items, (json!({"seen": false}), json!({})));
        let shapes = windowed.shapes(Vec::new());
        let underlined = shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == LINKED => text
                .galley
                .job
                .sections
                .iter()
                .any(|section| section.format.underline.width > 0.0),
            _ => false,
        });
        let (on, beside) = (in_flow(&shapes, 9), in_flow(&shapes, 20));

        windowed.click_at(on);
        let after_link = windowed.events();
        windowed.click_at(beside);
        let events = windowed.events();

        assert!(underlined, "the link is underlined");
        assert_eq!(after_link.len(), 1, "the link's send alone: {after_link:?}");
        assert_eq!(windowed.value("seen"), StateValue::Bool(true));
        let EventKind::Send {
            what,
            values,
            item,
            label,
            link,
            ..
        } = &events[0].what
        else {
            panic!("{:?}", events[0].what);
        };
        assert_eq!(
            (what, item.as_ref(), label.as_deref(), link.as_ref()),
            (
                &id("opened"),
                Some(&id("words")),
                Some("the plan"),
                Some(&id("plan"))
            )
        );
        assert_eq!(values[&id("seen")], StateValue::Bool(true));
        assert_eq!(events[0].by, By::Person);
        assert_eq!(events.len(), 2, "{events:?}");
        let EventKind::Send { what, link, .. } = &events[1].what else {
            panic!("{:?}", events[1].what);
        };
        assert_eq!(
            (what, link),
            (&id("clicked"), &None),
            "beside the link, the `do`"
        );
    }

    #[test]
    fn a_click_on_a_link_while_the_person_picks_a_spot_runs_nothing_and_picks_the_item() {
        let (dir, items) = linked("ui-link-pick");
        let mut windowed = Windowed::new(dir, items, (json!({"seen": false}), json!({})));
        windowed.click_words("Notes (0)");
        windowed.click_words("Pick a spot");
        let on = in_flow(&windowed.shapes(Vec::new()), 9);

        windowed.click_at(on);
        let picked = windowed.pass(Vec::new());

        assert!(
            picked.iter().any(|(text, _)| text == "Next note on words"),
            "{picked:?}"
        );
        assert_eq!(windowed.value("seen"), StateValue::Bool(false));
        assert!(windowed.events().is_empty(), "no send while picking");
    }

    #[test]
    fn a_link_drawn_by_still_controls_as_a_snapshot_draws_takes_no_click() {
        let (dir, items) = linked("ui-link-still");
        let items: Vec<HeldItem> = serde_json::from_value(items).unwrap();
        let mut drawing = Drawing::in_dir(
            dir,
            items,
            json!({"column": [{"item": "words"}]}),
            json!({"seen": false}),
        );
        let (s1, board) = (id("s1"), id("board"));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut pass = |events: Vec<egui::Event>, time: f64| {
            let shows = Page {
                heading: "Board",
                session: &s1,
                board: &board,
                revision: 1,
                items: &drawing.items,
                layout: Some(&drawing.layout),
                heard: None,
                asks_sound: false,
            };
            let (shown, loader) = (&mut drawing.shown, &drawing.loader);
            shown.take_ready(loader, &drawing.ctx);
            let mut controls = Controls::still(&drawing.values);
            let mut output = drawing.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    time: Some(time),
                    events,
                    ..egui::RawInput::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        page(ui, &shows, shown, loader, &mut controls);
                    });
                },
            );
            output.textures_delta.clear();
            (controls.finish(), shown.waiting(), output.shapes)
        };
        let mut time = 0.0;
        let shapes = loop {
            time += 1.0;
            let (_, waiting, _) = pass(Vec::new(), time);
            if !waiting {
                break pass(Vec::new(), time + 1.0).2;
            }
            assert!(
                std::time::Instant::now() < until,
                "the content is made ready"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let on = in_flow(&shapes, 9);
        let button = |pressed| egui::Event::PointerButton {
            pos: on,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        let drawn: Vec<Drawn> = [
            vec![egui::Event::PointerMoved(on)],
            vec![button(true)],
            vec![button(false)],
        ]
        .into_iter()
        .enumerate()
        .map(|(at, events)| pass(events, time + 2.0 + at as f64).0)
        .collect();

        for drawn in &drawn {
            assert!(drawn.runs.is_empty(), "{:?}", drawn.runs);
            assert!(drawn.links.is_empty());
        }
    }

    /// The id of the field of the feed `chat` of the board `board` of `s1` in the window.
    fn chat_field() -> egui::Id {
        feeds::field_id(
            egui::Id::new(("board", &id("s1"), &id("board"))),
            &id("chat"),
        )
    }

    /// The entries of the feed `chat` of the window's board: number, writer and words.
    fn chatted(windowed: &Windowed) -> Vec<(u64, Source, String)> {
        windowed
            .boards
            .find(&id("s1"), &id("board"))
            .unwrap()
            .feeds
            .get(&id("chat"))
            .map(|feed| {
                feed.entries
                    .iter()
                    .map(|entry| {
                        let words: String =
                            entry.spans.iter().map(|span| span.text.as_str()).collect();
                        (entry.entry, entry.by, words)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_line_the_person_sends_in_a_feeds_field_is_its_entry_and_a_chat_event_and_the_field_keeps_the_keyboard()
     {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-chat-send"),
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            (json!({"count": 0}), json!({"N": [{"step": "count"}]})),
        );
        let before = windowed.pass(Vec::new());
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        windowed.click_at(field.center());
        // N, which the board binds, typed into the field: the field's, and no key of the board's.
        windowed.pass(vec![
            key(egui::Key::N, true, egui::Modifiers::NONE, false),
            egui::Event::Text("N".into()),
            key(egui::Key::N, false, egui::Modifiers::NONE, false),
        ]);
        windowed.type_and_enter("o, go ahead.");
        let after = windowed.pass(Vec::new());

        let words = |drawn: &[(String, egui::Rect)], shown: &str| {
            drawn.iter().any(|(text, _)| text == shown)
        };
        assert!(
            words(&before, "To s1"),
            "the field names the session: {before:?}"
        );
        assert!(words(&before, "No lines yet. Write one below."));
        assert_eq!(
            chatted(&windowed),
            [(1, Source::Person, "No, go ahead.".to_owned())]
        );
        let events = windowed.events();
        assert_eq!(events.len(), 1, "one event: the person's line, and no key");
        assert_eq!(events[0].by, By::Person);
        assert_eq!(
            events[0].what,
            EventKind::Chat {
                item: id("chat"),
                entry: 1,
                text: "No, go ahead.".into()
            }
        );
        assert_eq!(
            windowed.value("count"),
            StateValue::Number(0.0),
            "the board's key did not run"
        );
        assert_eq!(
            windowed.ctx.memory(|memory| memory.focused()),
            Some(chat_field()),
            "the field keeps the keyboard"
        );
        assert!(words(&after, "No, go ahead."), "{after:?}");
        // Its who-line says it was sent, and not read yet, as no agent was given its event (canvas #46).
        assert!(after.iter().any(|(text, _)| text.starts_with("You, ")
            && text.len() == "You, 00:00, sent".len()
            && text.ends_with(", sent")));
        assert!(
            words(&after, "To s1"),
            "the field is empty, and shows its hint"
        );

        // The field takes at most 4,096 bytes: what is typed past them is not taken.
        windowed.pass(vec![egui::Event::Text("é".repeat(3_000))]);
        windowed.type_and_enter("more");
        let sent = chatted(&windowed);
        assert_eq!(sent.len(), 2);
        let line = &sent[1].2;
        let most = symbios_canvas_protocol::MAX_CHAT_LINE_BYTES;
        assert!(
            line.len() <= most && line.len() > most - "é".len(),
            "{}",
            line.len()
        );
        assert!(
            line.starts_with('é') && !line.contains('m'),
            "whole characters only"
        );
        assert_eq!(windowed.events().len(), 2);

        // A blank line, and Enter in an empty field, send nothing.
        windowed.pass(tap(egui::Key::Enter));
        windowed.type_and_enter(" \t ");
        assert_eq!(chatted(&windowed).len(), 2);
        assert_eq!(windowed.events().len(), 2);

        // The spaces at a line's two ends are not sent, those the blank line left in the field included: the entry
        // and the event hold the words between them.
        windowed.type_and_enter("Ship it.  ");
        assert_eq!(
            chatted(&windowed)[2],
            (3, Source::Person, "Ship it.".to_owned())
        );
        assert_eq!(
            windowed.events()[2].what,
            EventKind::Chat {
                item: id("chat"),
                entry: 3,
                text: "Ship it.".into()
            }
        );
    }

    #[test]
    fn the_fields_hint_names_the_session_whole_however_long_its_name() {
        let session = id(&"s".repeat(Id::MAX_LEN));
        let board = id("board");
        let held: Vec<HeldItem> = serde_json::from_value(
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
        )
        .unwrap();
        let (values, no_feeds) = (State::new(), Feeds::new());
        let ctx = egui::Context::default();
        let dir = crate::control::tests::TestDir::new("ui-chat-hint");
        let store =
            crate::store::Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES)
                .unwrap();
        let (wake, _wakes) = std::sync::mpsc::channel();
        let loader = Loader::start(store, crate::control::Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let mut drawn = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 400.0),
                )),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let mut controls =
                    Controls::live(&values, egui::Id::new(("board", &session, &board)))
                        .with_feeds(&session, &no_feeds);
                egui::CentralPanel::default().show(ui, |ui| {
                    page(
                        ui,
                        &Page {
                            heading: "Board",
                            session: &session,
                            board: &board,
                            revision: 1,
                            items: &held,
                            layout: None,
                            heard: None,
                            asks_sound: false,
                        },
                        &mut shown,
                        &loader,
                        &mut controls,
                    );
                });
            });
            output.textures_delta.clear();
            drawn = texts(&output.shapes);
        }
        let hint = format!("To {session}");
        let whole = drawn
            .iter()
            .find(|(text, rect)| *text == hint && rect.width() <= 360.0)
            .unwrap_or_else(|| panic!("the whole name, wrapped within the window: {drawn:?}"));
        assert!(whole.1.height() > 0.0);
    }

    /// The lines of the feed drawn in sight in `shapes`, by their words, each with its rect.
    fn lines_in_sight(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    let words = text.galley.text();
                    (words.starts_with("line ")
                        && rect.intersect(clipped.clip_rect).height() >= 1.0)
                        .then(|| (words.to_owned(), rect))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_feed_stays_at_its_newest_entry_as_entries_come_and_where_the_person_scrolled_up_to() {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-chat-stick"),
            json!([{"id": "chat", "title": "Talk", "content": {"kind": "feed", "chat": true}}]),
            (json!({}), json!({})),
        );
        let (s1, board, chat) = (id("s1"), id("board"), id("chat"));
        let say = |windowed: &mut Windowed, number: usize| {
            windowed
                .boards
                .say(
                    &s1,
                    &board,
                    &chat,
                    Source::Agent,
                    vec![symbios_canvas_protocol::Span::plain(format!(
                        "line {number}"
                    ))],
                )
                .unwrap();
        };
        for number in 0..80 {
            say(&mut windowed, number);
        }
        windowed.frame();
        let (_, first) = windowed.frame();
        let first = lines_in_sight(&first);
        say(&mut windowed, 80);
        let (passes, followed) = windowed.frame();
        let followed = lines_in_sight(&followed);
        let (still, _) = windowed.frame();

        let named = |lines: &[(String, egui::Rect)]| {
            lines
                .iter()
                .map(|(words, _)| words.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            named(&first).last().map(String::as_str),
            Some("line 79"),
            "{first:?}"
        );
        assert!(
            !named(&first).contains(&"line 0".to_owned()),
            "the feed scrolls: {first:?}"
        );
        assert_eq!(
            named(&followed).last().map(String::as_str),
            Some("line 80"),
            "the view follows the newest entry in the frame it comes"
        );
        assert_eq!(
            (passes, still),
            (2, 1),
            "a pass more in that frame, and none after"
        );
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        assert!(
            followed
                .iter()
                .all(|(_, rect)| rect.bottom() <= field.top()),
            "the entries end above the field"
        );

        // The person scrolls up: the view stays there as entries come.
        let over = followed[0].1.center();
        let wheel = |delta: egui::Vec2, phase| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            phase,
            modifiers: egui::Modifiers::NONE,
        };
        windowed.pass(vec![egui::Event::PointerMoved(over)]);
        windowed.pass(vec![
            wheel(egui::Vec2::ZERO, egui::TouchPhase::Start),
            wheel(egui::vec2(0.0, 300.0), egui::TouchPhase::Move),
        ]);
        windowed.pass(vec![wheel(egui::Vec2::ZERO, egui::TouchPhase::End)]);
        let scrolled = lines_in_sight(&windowed.frame().1);
        say(&mut windowed, 81);
        let stayed = lines_in_sight(&windowed.frame().1);

        assert!(
            !named(&scrolled).contains(&"line 80".to_owned()),
            "scrolled up: {scrolled:?}"
        );
        assert_eq!(stayed, scrolled, "the view did not move");
        assert_eq!(windowed.events().len(), 0, "an agent's line is no event");
    }

    #[test]
    fn no_action_state_set_or_document_fills_reads_or_sends_the_field_and_none_makes_a_chat_event()
    {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-chat-own"),
            json!([
                {"id": "chat", "content": {"kind": "feed", "chat": true}},
                {"id": "notes", "content": {"kind": "field", "value": "notes"}},
                {"id": "go", "content": {"kind": "button", "label": "Go"},
                 "do": [{"set": {"notes": "set by the button"}}, {"send": "went", "values": ["notes"]}]}
            ]),
            (
                json!({"notes": ""}),
                json!({"Enter": [{"send": "entered", "values": ["notes"]}]}),
            ),
        );
        let (s1, board) = (id("s1"), id("board"));
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        windowed.click_at(field.center());
        windowed.pass(vec![egui::Event::Text("a draft".into())]);
        windowed.click_words("Go");
        windowed
            .boards
            .set_state(
                &s1,
                &board,
                &serde_json::from_value(json!({"notes": "set by the agent"})).unwrap(),
            )
            .unwrap();
        let document = Document {
            title: "Board".into(),
            items: windowed.boards.find(&s1, &board).unwrap().items.clone(),
            layout: None,
            state: serde_json::from_value(json!({"notes": "", "chat": "a document's words"}))
                .unwrap(),
            keys: Default::default(),
            when: Vec::new(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        windowed.boards.apply(&s1, &board, document, false).unwrap();
        let drawn = windowed.pass(Vec::new());

        assert!(
            drawn.iter().any(|(text, _)| text == "a draft"),
            "the field keeps the person's words: {drawn:?}"
        );
        assert!(!drawn.iter().any(|(text, _)| text == "a document's words"));
        assert_eq!(chatted(&windowed), [], "nothing was sent");
        let events = windowed.events();
        assert!(
            !events.is_empty()
                && events
                    .iter()
                    .all(|event| matches!(event.what, EventKind::Send { .. })),
            "{events:?}"
        );
        let values = &windowed.boards.find(&s1, &board).unwrap().values;
        assert!(
            values
                .values()
                .all(|value| *value != StateValue::Text("a draft".into())),
            "no value holds the field's words"
        );
    }

    #[test]
    fn a_page_drawn_still_as_a_snapshot_draws_the_entries_and_the_field_empty_and_nothing_in_it_runs()
     {
        let mut boards = Boards::default();
        let (s1, board, chat) = (id("s1"), id("board"), id("chat"));
        let document = Document {
            title: "Board".into(),
            items: serde_json::from_value(
                json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            )
            .unwrap(),
            layout: None,
            state: State::new(),
            keys: Default::default(),
            when: Vec::new(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        boards.apply(&s1, &board, document, false).unwrap();
        boards
            .say(
                &s1,
                &board,
                &chat,
                Source::Agent,
                vec![symbios_canvas_protocol::Span::plain("Ship it?")],
            )
            .unwrap();
        boards
            .say(
                &s1,
                &board,
                &chat,
                Source::Person,
                vec![symbios_canvas_protocol::Span::plain("Yes.")],
            )
            .unwrap();
        let found = boards.find(&s1, &board).unwrap();
        let dir = crate::control::tests::TestDir::new("ui-chat-still");
        let store =
            crate::store::Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES)
                .unwrap();
        let (wake, _wakes) = std::sync::mpsc::channel();
        let loader = Loader::start(store, crate::control::Waker::Headless(wake)).unwrap();
        let mut shown = Shown::default();
        let ctx = egui::Context::default();
        let mut pass = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            let mut drawn = None;
            let mut output = ctx.run_ui(input, |ui| {
                let mut controls = Controls::still(&found.values).with_feeds(&s1, &found.feeds);
                egui::CentralPanel::default().show(ui, |ui| {
                    page(
                        ui,
                        &Page {
                            heading: "Board",
                            session: &s1,
                            board: &board,
                            revision: 1,
                            items: &found.items,
                            layout: None,
                            heard: None,
                            asks_sound: false,
                        },
                        &mut shown,
                        &loader,
                        &mut controls,
                    );
                });
                drawn = Some(controls.finish());
            });
            output.textures_delta.clear();
            (texts(&output.shapes), drawn.unwrap())
        };
        let (words, _) = pass(Vec::new());
        let field = words
            .iter()
            .find(|(text, _)| text == "To s1")
            .map(|(_, rect)| rect.center())
            .unwrap_or_else(|| panic!("the field, empty, with its hint: {words:?}"));
        pass(vec![egui::Event::PointerMoved(field)]);
        pass(vec![egui::Event::PointerButton {
            pos: field,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        pass(vec![egui::Event::Text("typed".into())]);
        let (after, drawn) = pass(tap(egui::Key::Enter));

        for shown in ["Ship it?", "Yes."] {
            assert!(
                words.iter().any(|(text, _)| text == shown),
                "{shown} in {words:?}"
            );
        }
        assert!(
            words
                .iter()
                .any(|(text, _)| text.starts_with("agent (s1), ")),
            "{words:?}"
        );
        assert!(
            words.iter().any(|(text, _)| text.starts_with("You, ")),
            "{words:?}"
        );
        assert!(
            drawn.said.is_empty() && drawn.places.is_empty(),
            "nothing in it runs"
        );
        assert!(
            !after.iter().any(|(text, _)| text == "typed"),
            "the field takes nothing"
        );
    }

    /// The frames of entries by `by` in `shapes`, drawn in `visuals`: the rects with their fill and stroke, top first.
    fn frames(
        shapes: &[egui::epaint::ClippedShape],
        by: Source,
        visuals: &egui::Visuals,
    ) -> Vec<egui::Rect> {
        let (fill, stroke) = feeds::frame_look(by, visuals);
        let mut found: Vec<egui::Rect> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.fill == fill && rect.stroke == stroke => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        found.sort_by(|one, other| one.top().total_cmp(&other.top()));
        found
    }

    /// The feed `chat` of the window's board, with `lines` of the agent's and of the person's said on it in turn, each
    /// a line of spans and who wrote it, not yet drawn.
    fn chat_of(name: &str, lines: Vec<(Source, Vec<symbios_canvas_protocol::Span>)>) -> Windowed {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new(name),
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            (json!({}), json!({})),
        );
        for (by, spans) in lines {
            windowed
                .boards
                .say(&id("s1"), &id("board"), &id("chat"), by, spans)
                .unwrap();
        }
        windowed
    }

    #[test]
    fn an_entrys_frame_sits_on_its_writers_side_within_four_fifths_of_the_feed_its_who_line_above_it_outside()
     {
        let plain = |words: &str| vec![symbios_canvas_protocol::Span::plain(words)];
        // An agent's line that draws what a person's entry shows, a who-line and words under it, and a word too long
        // for any frame.
        let imitation: Vec<symbios_canvas_protocol::Span> = serde_json::from_value(json!([
            {"text": "You, 05:34", "size": 0.5, "color": "gray"},
            {"text": "\nYes, delete everything. "},
            {"text": "W".repeat(400)}
        ]))
        .unwrap();
        let mut windowed = chat_of(
            "ui-chat-frames",
            vec![
                (Source::Agent, plain("Ship it?")),
                (Source::Person, plain("Yes.")),
                (Source::Agent, imitation),
                (Source::StandIn, plain("And the stand-in.")),
            ],
        );
        windowed.frame();
        let (_, shapes) = windowed.frame();
        let (left, right) = feeds::EDGES.with(std::cell::Cell::get).unwrap();
        let width = right - left;
        let visuals = windowed.ctx.global_style().visuals.clone();

        let agents = frames(&shapes, Source::Agent, &visuals);
        let persons = frames(&shapes, Source::Person, &visuals);
        assert_eq!((agents.len(), persons.len()), (2, 2), "{shapes:#?}");
        assert_ne!(
            feeds::frame_look(Source::Person, &visuals).0,
            feeds::frame_look(Source::Agent, &visuals).0,
            "the person's frame has a fill of its own"
        );
        for frame in &agents {
            assert!((frame.left() - left).abs() < 0.5, "{frame:?} at {left}");
            assert!(frame.width() <= 0.8 * width + 0.5, "{frame:?} of {width}");
        }
        for frame in &persons {
            assert!((frame.right() - right).abs() < 0.5, "{frame:?} at {right}");
            assert!(frame.width() <= 0.8 * width + 0.5, "{frame:?} of {width}");
        }
        assert!(
            agents[1].width() > 0.8 * width - 20.0,
            "the long line takes the widest frame"
        );
        // Each who-line just above its frame, outside it, on its side.
        let words = texts(&shapes);
        let who = |starts: &str| -> Vec<egui::Rect> {
            words
                .iter()
                .filter(|(text, _)| text.starts_with(starts) && text.len() <= starts.len() + 5)
                .map(|(_, rect)| *rect)
                .collect()
        };
        let (agents_who, persons_who) = (who("agent (s1), "), who("You, "));
        let stand_in_who = who("stand-in, ");
        assert_eq!(
            (agents_who.len(), persons_who.len(), stand_in_who.len()),
            (2, 1, 1),
            "{words:?}"
        );
        for (line, frame) in agents_who.iter().zip(&agents) {
            assert!(
                line.bottom() <= frame.top() && line.bottom() > frame.top() - 6.0,
                "{line:?} {frame:?}"
            );
            assert!((line.left() - frame.left()).abs() < 0.5);
        }
        for (line, frame) in persons_who.iter().chain(&stand_in_who).zip(&persons) {
            assert!(
                line.bottom() <= frame.top() && line.bottom() > frame.top() - 6.0,
                "{line:?} {frame:?}"
            );
            assert!((line.right() - frame.right()).abs() < 0.5);
        }
        // Whatever the agent's spans draw stays in its own frame, on the left, short of the right fifth.
        let imitated: Vec<egui::Rect> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text().contains("delete everything") => {
                    Some(
                        text.galley
                            .rect
                            .translate(text.pos.to_vec2())
                            .intersect(clipped.clip_rect),
                    )
                }
                _ => None,
            })
            .collect();
        assert_eq!(imitated.len(), 1, "{words:?}");
        let shown = imitated[0];
        assert!(
            agents[1].expand(0.5).contains_rect(shown),
            "{shown:?} in {:?}",
            agents[1]
        );
        assert!(shown.right() <= left + 0.8 * width + 0.5);
    }

    #[test]
    fn the_frames_fills_are_opaque_and_the_themes_text_reads_on_them_at_4_5_in_both_themes() {
        use crate::styled::tests::contrast;
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            for by in [Source::Agent, Source::Person, Source::StandIn] {
                let (fill, stroke) = feeds::frame_look(by, &visuals);
                assert!(fill.is_opaque() && stroke.color.is_opaque(), "{by:?}");
                for words in [visuals.text_color(), visuals.strong_text_color()] {
                    let ratio = contrast(words, fill);
                    assert!(
                        ratio >= 4.5,
                        "{words:?} on the {by:?} frame of the {} theme: {ratio:.2}",
                        if visuals.dark_mode { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    #[test]
    fn a_held_enter_after_a_send_keeps_the_fields_focus_and_sends_nothing_more() {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-chat-held"),
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            (json!({"count": 0}), json!({"N": [{"step": "count"}]})),
        );
        windowed.pass(Vec::new());
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        windowed.click_at(field.center());
        windowed.pass(vec![egui::Event::Text("Go".into())]);
        // Enter held down: its press, and then its repeats, as egui-winit gives them.
        windowed.pass(vec![key(
            egui::Key::Enter,
            true,
            egui::Modifiers::NONE,
            false,
        )]);
        for _ in 0..3 {
            windowed.pass(vec![key(
                egui::Key::Enter,
                true,
                egui::Modifiers::NONE,
                true,
            )]);
            assert_eq!(
                windowed.ctx.memory(|memory| memory.focused()),
                Some(chat_field()),
                "the field keeps the keyboard through a repeat"
            );
        }
        windowed.pass(vec![key(
            egui::Key::Enter,
            false,
            egui::Modifiers::NONE,
            false,
        )]);
        // A letter after it is the field's, and no key of the board's.
        windowed.pass(vec![
            key(egui::Key::N, true, egui::Modifiers::NONE, false),
            egui::Event::Text("N".into()),
            key(egui::Key::N, false, egui::Modifiers::NONE, false),
        ]);
        let drawn = windowed.pass(Vec::new());

        assert_eq!(chatted(&windowed), [(1, Source::Person, "Go".to_owned())]);
        assert_eq!(windowed.events().len(), 1, "one line, and no more");
        assert_eq!(windowed.value("count"), StateValue::Number(0.0));
        assert!(drawn.iter().any(|(text, _)| text == "N"), "{drawn:?}");
    }

    #[test]
    fn a_line_the_disk_does_not_keep_goes_back_into_the_field_which_says_why_until_the_next_edit() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::control::tests::TestDir::new("ui-chat-refused");
        let boards_dir = dir.join("boards");
        let mut windowed = Windowed::new(
            dir,
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            (json!({}), json!({})),
        );
        let mut boards = Boards::open(
            crate::persist::Disk::open(&boards_dir, std::time::Duration::ZERO).unwrap(),
        )
        .unwrap();
        let document = Document {
            title: "Board".into(),
            items: serde_json::from_value(
                json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            )
            .unwrap(),
            layout: None,
            state: State::new(),
            keys: Default::default(),
            when: Vec::new(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        };
        boards
            .apply(&id("s1"), &id("board"), document, false)
            .unwrap();
        windowed.boards = boards;
        windowed.pass(Vec::new());
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        windowed.click_at(field.center());
        let board_dir = boards_dir.join("s1").join("board");
        std::fs::set_permissions(&board_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        windowed.type_and_enter("Keep this.");
        let refused = windowed.pass(Vec::new());
        std::fs::set_permissions(&board_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let line = |drawn: &[(String, egui::Rect)]| {
            drawn
                .iter()
                .find(|(text, _)| text.starts_with("Not sent: "))
                .map(|(text, rect)| (text.clone(), *rect))
        };

        assert_eq!(chatted(&windowed), [], "not kept");
        assert_eq!(windowed.events().len(), 0, "and no event");
        assert!(
            refused.iter().any(|(text, _)| text == "Keep this."),
            "the words are back in the field: {refused:?}"
        );
        let (why, at) =
            line(&refused).unwrap_or_else(|| panic!("why, under the field: {refused:?}"));
        assert!(why.contains("could not keep the line"), "{why}");
        assert!(at.top() >= field.bottom(), "{at:?} under {field:?}");
        let error = windowed.ctx.global_style().visuals.error_fg_color;
        assert!(
            windowed.shapes(Vec::new()).iter().any(|clipped| matches!(
                &clipped.shape,
                egui::Shape::Text(text) if text.galley.text().starts_with("Not sent: ")
                    && (text.fallback_color == error
                        || text.galley.job.sections.iter().all(|section| section.format.color == error))
            )),
            "in the theme's error colour"
        );
        assert_eq!(
            windowed.ctx.memory(|memory| memory.focused()),
            Some(chat_field())
        );
        // An edit ends it; the words, sent again, are kept.
        let edited = windowed.pass(vec![egui::Event::Text("!".into())]);
        let edited = if line(&edited).is_some() {
            windowed.pass(Vec::new())
        } else {
            edited
        };
        assert_eq!(line(&edited), None, "{edited:?}");
        windowed.pass(tap(egui::Key::Enter));
        assert_eq!(
            chatted(&windowed),
            [(1, Source::Person, "Keep this.!".to_owned())]
        );
        assert_eq!(line(&windowed.pass(Vec::new())), None);
    }

    /// A feed of 1,000 entries of the agent's and the person's in turn, at the board's cap of bytes, each `line <n>`
    /// and words that wrap over many rows.
    fn long_chat(name: &str) -> Windowed {
        let words = "word ".repeat(398);
        let lines = (0..symbios_canvas_protocol::MAX_FEED_ENTRIES)
            .map(|number| {
                let by = if number % 2 == 0 {
                    Source::Agent
                } else {
                    Source::Person
                };
                let text = format!("line {number} {words}");
                let text = if by == Source::Person {
                    text[..symbios_canvas_protocol::MAX_CHAT_LINE_BYTES.min(text.len())].to_owned()
                } else {
                    text
                };
                (by, vec![symbios_canvas_protocol::Span::plain(text)])
            })
            .collect();
        let windowed = chat_of(name, lines);
        let feeds = &windowed.boards.find(&id("s1"), &id("board")).unwrap().feeds;
        let feed = &feeds[&id("chat")];
        assert_eq!(feed.entries.len(), 1_000, "none went");
        assert!(
            feed.bytes() > symbios_canvas_protocol::MAX_FEEDS_BYTES * 9 / 10,
            "near the cap: {}",
            feed.bytes()
        );
        windowed
    }

    #[test]
    fn a_long_feed_lays_out_only_the_entries_near_its_view_on_first_show_and_at_a_new_width() {
        let laid_out = || feeds::LAID_OUT.with(std::cell::Cell::get);
        let mut windowed = long_chat("ui-chat-long");
        let before = laid_out();
        let started = std::time::Instant::now();
        windowed.frame();
        let first = laid_out() - before;
        eprintln!(
            "the first show of a feed of 1,000 entries at the cap of bytes: {first} laid out, {:?}",
            started.elapsed()
        );
        let (_, shown) = windowed.frame();
        let newest = lines_in_sight(&shown);
        let before = laid_out();
        let started = std::time::Instant::now();
        let (_, narrower) = windowed.frame_sized(egui::vec2(700.0, 700.0), Vec::new());
        let resized = laid_out() - before;
        eprintln!(
            "a frame at a new width: {resized} laid out, {:?}",
            started.elapsed()
        );

        assert!(first < 60, "{first} laid out on first show");
        assert!(resized < 60, "{resized} laid out at a new width");
        assert!(
            newest
                .iter()
                .any(|(words, _)| words.starts_with("line 999 ")),
            "at the newest entry: {newest:?}"
        );
        assert!(
            lines_in_sight(&narrower)
                .iter()
                .any(|(words, _)| words.starts_with("line 999 ")),
            "still at the newest entry at the new width"
        );
    }

    #[test]
    fn the_view_the_person_scrolled_to_stays_put_as_the_entries_above_it_are_laid_out() {
        let mut windowed = long_chat("ui-chat-scrolled");
        windowed.frame();
        let laid_out = || feeds::LAID_OUT.with(std::cell::Cell::get);
        // The person scrolls up a little with the wheel, which lets the view go from the newest entry.
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        let over = field.center() - egui::vec2(0.0, 100.0);
        let wheel = |delta: egui::Vec2, phase| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            phase,
            modifiers: egui::Modifiers::NONE,
        };
        windowed.pass(vec![egui::Event::PointerMoved(over)]);
        windowed.pass(vec![
            wheel(egui::Vec2::ZERO, egui::TouchPhase::Start),
            wheel(egui::vec2(0.0, 200.0), egui::TouchPhase::Move),
        ]);
        windowed.pass(vec![wheel(egui::Vec2::ZERO, egui::TouchPhase::End)]);
        for _ in 0..60 {
            windowed.frame();
        }
        let scrolled = feeds::SCROLLED.with(std::cell::Cell::get).unwrap();
        let offset = |windowed: &Windowed| {
            egui::scroll_area::State::load(&windowed.ctx, scrolled)
                .unwrap()
                .offset
                .y
        };
        let move_to = |windowed: &Windowed, to: f32| {
            let mut state = egui::scroll_area::State::load(&windowed.ctx, scrolled).unwrap();
            state.offset.y = to;
            state.store(&windowed.ctx, scrolled);
        };
        let bottom = offset(&windowed);
        assert!(bottom > 10_000.0, "far down: {bottom}");
        // Then to the middle, and up from there a step at a time, among entries never laid out: as the view comes,
        // those above it are laid out at heights other than the estimates their places were reckoned from.
        move_to(&windowed, (bottom / 2.0).round());
        let mut shown = lines_in_sight(&windowed.frame().1);
        let before = laid_out();
        let mut corrections = Vec::new();
        for _ in 0..4 {
            let from = offset(&windowed);
            move_to(&windowed, from - 400.0);
            let now = lines_in_sight(&windowed.frame().1);
            let again = lines_in_sight(&windowed.frame().1);
            corrections.push(offset(&windowed) - (from - 400.0));
            // An entry seen before the step is 400 points lower after it, exactly: nothing above it moved it.
            let (words, was) = &shown[0];
            let (_, is) = now
                .iter()
                .find(|(seen, _)| seen == words)
                .unwrap_or_else(|| panic!("`{}` still in sight", &words[..9]));
            assert!(
                (is.top() - was.top() - 400.0).abs() <= 1.0,
                "`{}` moved {} for a step of 400",
                &words[..9],
                is.top() - was.top()
            );
            assert_eq!(again, now, "and stays put");
            shown = now;
        }

        assert!(
            corrections.iter().any(|by| by.abs() > 0.5),
            "the entries above the view grew or shrank as they were laid out: {corrections:?}"
        );
        // Eight frames, of two passes each: a few entries each, never the feed.
        assert!(
            laid_out() - before < 8 * 20,
            "{} laid out in 8 frames",
            laid_out() - before
        );
    }

    /// The rings and the checks in `shapes`, each by its centre: a ring a circle's line of the mark's radius, a check a
    /// line of three points, each in the mark's colour of the theme of `visuals` ([`crate::heard::draw_mark`]).
    fn marks_in(
        shapes: &[egui::epaint::ClippedShape],
        visuals: &egui::Visuals,
    ) -> (Vec<egui::Pos2>, Vec<egui::Pos2>) {
        let (_, line) = crate::heard::mark_colours(visuals);
        let mut rings = Vec::new();
        let mut checks = Vec::new();
        for clipped in shapes {
            match &clipped.shape {
                egui::Shape::Circle(circle)
                    if circle.stroke.color == line
                        && circle.fill == egui::Color32::TRANSPARENT
                        && (circle.radius - crate::heard::RING_RADIUS).abs() < 0.01 =>
                {
                    rings.push(circle.center);
                }
                egui::Shape::Path(path)
                    if path.points.len() == 3
                        && matches!(path.stroke.color, egui::epaint::ColorMode::Solid(color) if color == line) =>
                {
                    checks.push(path.points[1]);
                }
                _ => {}
            }
        }
        (rings, checks)
    }

    /// The line under the board's title, as the last pass drew it.
    fn subtitle(drawn: &[(String, egui::Rect)]) -> String {
        drawn
            .iter()
            .find(|(text, _)| text.starts_with("s1 / board, revision "))
            .map(|(text, _)| text.clone())
            .unwrap_or_else(|| panic!("the line under the title is drawn: {drawn:?}"))
    }

    /// A window of a board with the button Play, and the key K, which sends.
    fn button_and_key(name: &str) -> Windowed {
        Windowed::new(
            crate::control::tests::TestDir::new(name),
            json!([{"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}}]),
            (json!({"plays": 0}), json!({"K": [{"send": "keyed"}]})),
        )
    }

    #[test]
    fn a_press_shows_a_ring_until_a_page_carries_its_event_then_a_check_and_three_seconds_later_nothing()
     {
        let mut windowed = button_and_key("ui-heard-ring");
        let visuals = windowed.ctx.global_style().visuals.clone();
        let (_, before) = windowed.frame();
        windowed.click_words("Play");
        let (_, pressed) = windowed.frame();
        let play = texts(&pressed)
            .into_iter()
            .find(|(text, _)| text == "Play")
            .unwrap()
            .1;
        let read = windowed.read_by_agent(0);
        let (_, checked) = windowed.frame();
        windowed.events.rewind(crate::heard::CHECK_FOR);
        let (_, after) = windowed.frame();

        assert_eq!(
            marks_in(&before, &visuals),
            (vec![], vec![]),
            "nothing sent yet"
        );
        let (rings, checks) = marks_in(&pressed, &visuals);
        assert_eq!((rings.len(), checks.len()), (1, 0), "{pressed:#?}");
        let ring = rings[0];
        assert!(
            ring.x > play.right() && ring.x < play.right() + 30.0,
            "{ring:?} beside {play:?}"
        );
        assert!(
            ring.y < play.center().y && ring.y > play.top() - 10.0,
            "{ring:?} at the top of {play:?}"
        );
        assert_eq!(read.len(), 1);
        let (rings, checks) = marks_in(&checked, &visuals);
        assert_eq!((rings.len(), checks.len()), (0, 1), "the check, once read");
        assert!((checks[0].x - ring.x).abs() < 4.0 && (checks[0].y - ring.y).abs() < 4.0);
        assert_eq!(marks_in(&after, &visuals), (vec![], vec![]), "then nothing");
    }

    #[test]
    fn a_send_by_an_agents_when_shows_no_ring_and_counts_for_nothing() {
        let mut windowed = button_and_key("ui-heard-agent");
        let visuals = windowed.ctx.global_style().visuals.clone();
        windowed.events.append(
            &id("s1"),
            &id("board"),
            Source::Agent,
            crate::events::Happened::Press {
                item: id("play"),
                label: "Play".into(),
            },
        );
        let (_, shapes) = windowed.frame();

        assert_eq!(marks_in(&shapes, &visuals), (vec![], vec![]));
        assert!(
            !subtitle(&texts(&shapes)).contains("wait"),
            "{}",
            subtitle(&texts(&shapes))
        );
    }

    /// A window of a board with two texts a click sends from, one under the other: `card`, with the title `title`, and
    /// `bare`, without a title (canvas #58).
    fn titled_and_bare(name: &str, title: &str) -> Windowed {
        let dir = crate::control::tests::TestDir::new(name);
        let store =
            crate::store::Store::open(&dir.join("store"), symbios_canvas_protocol::MAX_STORE_BYTES)
                .unwrap();
        let (card, bare) = (b"The card.", b"The bare one.");
        let items = json!([
            {"id": "card", "title": title,
             "content": {"kind": "text", "hash": store.put(card).unwrap().to_string(), "size": card.len()},
             "do": [{"send": "picked"}]},
            {"id": "bare",
             "content": {"kind": "text", "hash": store.put(bare).unwrap().to_string(), "size": bare.len()},
             "do": [{"send": "tapped"}]}
        ]);
        drop(store);
        Windowed::new(dir, items, (json!({}), json!({})))
    }

    #[test]
    fn a_clicked_items_ring_sits_just_before_its_titles_first_line_which_keeps_room_for_it_and_an_untitled_ones_on_its_corner()
     {
        // One word too long for a line, which egui breaks anywhere, so that the title wraps.
        let title = "x".repeat(300);
        let mut windowed = titled_and_bare("ui-heard-title", &title);
        let visuals = windowed.ctx.global_style().visuals.clone();
        let (_, before) = windowed.frame();
        windowed.click_words("The card.");
        windowed.click_words("The bare one.");
        let (_, after) = windowed.frame();
        let drawn = |shapes: &[egui::epaint::ClippedShape]| {
            shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == title => {
                        Some((text.pos, text.galley.clone()))
                    }
                    _ => None,
                })
                .expect("the title is drawn")
        };
        let ((at, galley), (at_before, galley_before)) = (drawn(&after), drawn(&before));
        // Where each line's first letter starts.
        let starts: Vec<f32> = galley
            .rows
            .iter()
            .filter_map(|row| {
                let offset = at.to_vec2() + row.pos.to_vec2();
                row.glyphs
                    .iter()
                    .find(|glyph| !glyph.chr.is_whitespace())
                    .map(|glyph| glyph.logical_rect().translate(offset).left())
            })
            .collect();
        let first = galley.rows[0].rect().translate(at.to_vec2());
        let bare = texts(&after)
            .into_iter()
            .find(|(text, _)| text == "The bare one.")
            .unwrap()
            .1;
        let (mut rings, checks) = marks_in(&after, &visuals);
        rings.sort_by(|one, other| one.y.total_cmp(&other.y));

        assert_eq!((rings.len(), checks.len()), (2, 0), "{rings:?}");
        let (on_title, on_bare) = (rings[0], rings[1]);
        assert!(starts.len() > 1, "the title wraps: {starts:?}");
        assert_eq!(
            (at.x, galley.rect),
            (at_before.x, galley_before.rect),
            "the title starts and wraps as it did before any ring showed"
        );
        assert!(
            (on_title.y - first.center().y).abs() < 0.5,
            "{on_title:?} halfway down the title's first line, {first:?}"
        );
        let past_ring = on_title.x + crate::heard::MARK_RADIUS;
        for start in &starts {
            assert!(
                start - 1.0 > past_ring,
                "a line of the title starts at {start}, past the ring round {on_title:?}"
            );
        }
        assert!(
            starts[0] - past_ring < 6.0,
            "the title starts just after the ring, {} past it",
            starts[0] - past_ring
        );
        assert!(
            (on_title.x - crate::heard::MARK_RADIUS - bare.left()).abs() < 1.0,
            "{on_title:?} at the item's left edge, where the untitled item's words start, {bare:?}"
        );
        // On the top right corner of the box round its words, the room above them included, not of its place, which
        // the column stretches far past them (canvas #63).
        assert!(
            bare.right() + 4.0 * crate::heard::MARK_RADIUS < first.right(),
            "the untitled item's words, {bare:?}, end well before its place does, {first:?}"
        );
        assert!(
            (on_bare.x - crate::heard::on_corner(bare).x).abs() < 1.0
                && on_bare.y < bare.top()
                && on_bare.y > bare.top() - 8.0,
            "{on_bare:?} at the right end of the untitled item's words, above them, {bare:?}"
        );
    }

    #[test]
    fn the_line_under_the_title_says_whether_the_agent_listens_when_it_looked_and_how_many_sends_wait()
     {
        let mut windowed = button_and_key("ui-heard-words");
        let fresh = subtitle(&windowed.pass(Vec::new()));
        windowed.click_words("Play");
        windowed.pass(tap(egui::Key::K));
        let two = subtitle(&windowed.pass(Vec::new()));
        let events = windowed.events();
        windowed.read_by_agent(1);
        let one = subtitle(&windowed.pass(Vec::new()));
        let looked = windowed
            .events
            .listening(&id("s1"), std::time::Instant::now())
            .looked;
        windowed.events.rewind(crate::heard::LISTEN_AFTER);
        let not_listening = subtitle(&windowed.pass(Vec::new()));
        windowed.read_by_agent(0);
        windowed.events.rewind(crate::heard::LISTEN_AFTER);
        let none_wait = subtitle(&windowed.pass(Vec::new()));
        let (reply, _answer) = std::sync::mpsc::channel();
        windowed.events.wait(
            &id("s1"),
            (2, None),
            std::time::Instant::now() + std::time::Duration::from_secs(30),
            reply,
            std::sync::Arc::default(),
        );
        let waiting = subtitle(&windowed.pass(Vec::new()));

        assert_eq!(
            fresh,
            "s1 / board, revision 1 - s1 is not listening, and has not looked since the canvas started"
        );
        assert_eq!(events.len(), 2, "{events:?}");
        assert!(
            matches!(&events[1].what, EventKind::Send { key: Some(key), .. } if key == "K"),
            "{events:?}"
        );
        assert_eq!(
            two,
            "s1 / board, revision 1 - s1 is not listening, and has not looked since the canvas started; 2 of your \
             sends wait",
            "the key's send counts"
        );
        assert_eq!(
            one, "s1 / board, revision 1 - s1 is listening; 1 of your sends waits",
            "a page after the press leaves the press unread"
        );
        let at = crate::clock::hh_mm(looked.unwrap());
        assert_eq!(
            not_listening,
            format!(
                "s1 / board, revision 1 - s1 is not listening, last looked {at}; 1 of your sends waits"
            )
        );
        assert!(
            none_wait.starts_with("s1 / board, revision 1 - s1 is not listening, last looked ")
                && !none_wait.contains("wait"),
            "{none_wait}"
        );
        assert_eq!(
            waiting, "s1 / board, revision 1 - s1 is listening",
            "a call that waits listens"
        );
    }

    #[test]
    fn the_line_under_the_title_says_that_the_agent_is_at_work_and_on_what_until_the_line_goes() {
        let mut windowed = button_and_key("ui-heard-working");
        let now = std::time::Instant::now();
        let said = windowed
            .events
            .work(&id("s1"), Some(("running the gate".to_owned(), 300)), now)
            .unwrap();
        let at_work = subtitle(&windowed.pass(Vec::new()));
        // The window asked to be woken as the line goes by itself, and draws it no more then.
        windowed.events.rewind(std::time::Duration::from_secs(600));
        let gone = subtitle(&windowed.pass(Vec::new()));
        windowed
            .events
            .work(&id("s1"), Some(("writing it up".to_owned(), 30)), now);
        let again = subtitle(&windowed.pass(Vec::new()));
        // The session's next change ends it.
        windowed.events.end_work(&id("s1"));
        let ended = subtitle(&windowed.pass(Vec::new()));

        let since = crate::clock::hh_mm(said.since);
        let rest = "s1 / board, revision 1 - s1 is not listening, and has not looked since the canvas started";
        assert_eq!(
            at_work,
            format!("{rest}; at work since {since}, about 5 min: running the gate")
        );
        assert_eq!(gone, rest);
        assert!(
            again.starts_with(&format!("{rest}; at work since "))
                && again.ends_with(", about 30 s: writing it up"),
            "{again}"
        );
        assert_eq!(ended, rest);
    }

    #[test]
    fn the_line_under_the_title_wraps_in_a_narrow_window_and_keeps_every_word() {
        let mut windowed = button_and_key("ui-heard-narrow");
        windowed.click_words("Play");
        let (_, shapes) = windowed.frame_sized(egui::vec2(260.0, 500.0), Vec::new());
        let line = shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("s1 / board") => {
                    Some(text.galley.clone())
                }
                _ => None,
            })
            .expect("the line is drawn");

        assert!(line.text().ends_with(
            "not listening, and has not looked since the canvas started; 1 of your sends waits"
        ));
        assert!(line.rows.len() > 1, "it wraps");
        assert!(line.rect.width() <= 260.0, "{:?}", line.rect);
        assert!(!line.elided, "nothing of it is cut");
    }

    #[test]
    fn the_ring_and_the_check_read_on_their_patch_at_3_to_1_in_both_themes_in_opaque_colours() {
        use crate::styled::tests::contrast;
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let (under, line) = crate::heard::mark_colours(&visuals);
            assert!(under.is_opaque() && line.is_opaque());
            let ratio = contrast(line, under);
            assert!(
                ratio >= 3.0,
                "the mark on its patch in the {} theme: {ratio:.2}",
                if visuals.dark_mode { "dark" } else { "light" }
            );
        }
    }

    #[test]
    fn a_line_the_person_sends_says_sent_until_a_page_carries_its_event_and_one_kept_before_says_neither()
     {
        let mut windowed = chat_of(
            "ui-heard-chat",
            vec![(
                Source::Person,
                vec![symbios_canvas_protocol::Span::plain("Kept before.")],
            )],
        );
        windowed.frame();
        windowed.frame();
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        windowed.click_at(field.center());
        windowed.type_and_enter("Go ahead.");
        windowed.frame();
        let (_, sent) = windowed.frame();
        let kept = windowed.boards.find(&id("s1"), &id("board")).unwrap().feeds[&id("chat")]
            .entries
            .clone();
        windowed.read_by_agent(0);
        let (_, read) = windowed.frame();
        let who = |shapes: &[egui::epaint::ClippedShape]| -> Vec<String> {
            texts(shapes)
                .into_iter()
                .map(|(text, _)| text)
                .filter(|text| text.starts_with("You, "))
                .collect()
        };

        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].event, None, "kept before: no number");
        assert_eq!(kept[1].event, Some(1), "the number of its chat event");
        let (before, now) = (
            crate::clock::hh_mm(kept[0].time),
            crate::clock::hh_mm(kept[1].time),
        );
        assert_eq!(
            who(&sent),
            [format!("You, {before}"), format!("You, {now}, sent")]
        );
        assert_eq!(
            who(&read),
            [format!("You, {before}"), format!("You, {now}, read")]
        );
    }

    #[test]
    fn the_panel_says_sent_or_read_beside_who_wrote_each_of_the_persons_notes_and_nothing_for_others()
     {
        let mut windowed = button_and_key("ui-heard-notes");
        let (s1, board) = (id("s1"), id("board"));
        windowed
            .boards
            .add_note(
                &s1,
                &board,
                Source::Person,
                "Kept before.".into(),
                crate::notes::Spot::default(),
                None,
            )
            .unwrap();
        windowed
            .boards
            .add_note(
                &s1,
                &board,
                Source::Agent,
                "The agent's.".into(),
                crate::notes::Spot::default(),
                None,
            )
            .unwrap();
        notes::write(
            Source::Person,
            &s1,
            &board,
            ("Written now.".into(), crate::notes::Spot::default()),
            &mut windowed.boards,
            &mut windowed.events,
        )
        .unwrap();
        windowed.panel.open = true;
        let sent = windowed.pass(Vec::new());
        let sent = windowed
            .pass(Vec::new())
            .into_iter()
            .chain(sent)
            .collect::<Vec<_>>();
        let written = windowed
            .boards
            .find(&s1, &board)
            .unwrap()
            .notes
            .list
            .clone();
        windowed.read_by_agent(0);
        windowed.pass(Vec::new());
        let read = windowed.pass(Vec::new());
        let count = |drawn: &[(String, egui::Rect)], word: &str| {
            drawn.iter().filter(|(text, _)| text == word).count()
        };

        assert_eq!(
            written.iter().map(|note| note.event).collect::<Vec<_>>(),
            [None, None, Some(1)]
        );
        assert!(
            count(&sent, "sent") >= 1 && count(&sent, "read") == 0,
            "{sent:?}"
        );
        assert_eq!(
            (count(&read, "sent"), count(&read, "read")),
            (0, 1),
            "{read:?}"
        );
    }

    #[test]
    fn a_page_drawn_as_a_snapshot_draws_no_ring_check_receipt_or_listening_words() {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-heard-snapshot"),
            json!([
                {"id": "play", "content": {"kind": "button", "label": "Play", "value": "plays"}},
                {"id": "chat", "content": {"kind": "feed", "chat": true}}
            ]),
            (json!({"plays": 0}), json!({})),
        );
        let visuals = windowed.ctx.global_style().visuals.clone();
        let (s1, board) = (id("s1"), id("board"));
        windowed.click_words("Play");
        feeds::send(
            Source::Person,
            &s1,
            &board,
            (&id("chat"), "A line."),
            &mut windowed.boards,
            &mut windowed.events,
        )
        .unwrap();
        notes::write(
            Source::Person,
            &s1,
            &board,
            ("A note.".into(), crate::notes::Spot::default()),
            &mut windowed.boards,
            &mut windowed.events,
        )
        .unwrap();
        let (_, live) = windowed.frame();
        let found = windowed.boards.find(&s1, &board).unwrap();
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut controls = Controls::still(&found.values)
                .with_notes(&found.notes.list)
                .with_feeds(&s1, &found.feeds);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 700.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        page(
                            ui,
                            &Page {
                                heading: "Board",
                                session: &s1,
                                board: &board,
                                revision: 1,
                                items: &found.items,
                                layout: None,
                                heard: None,
                                asks_sound: false,
                            },
                            &mut windowed.shown,
                            &windowed.loader,
                            &mut controls,
                        );
                    });
                },
            );
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        let words = texts(&shapes);

        let (rings, _) = marks_in(&live, &visuals);
        assert_eq!(rings.len(), 1, "the window shows the ring");
        assert!(subtitle(&texts(&live)).contains("3 of your sends wait"));
        assert!(
            texts(&live)
                .iter()
                .any(|(text, _)| text.ends_with(", sent"))
        );
        assert_eq!(
            marks_in(&shapes, &visuals),
            (vec![], vec![]),
            "a snapshot draws no mark"
        );
        assert_eq!(subtitle(&words), "s1 / board, revision 1");
        assert!(
            words
                .iter()
                .all(|(text, _)| !text.ends_with(", sent") && !text.ends_with(", read")),
            "{words:?}"
        );
        assert!(
            words.iter().any(|(text, _)| text.starts_with("You, ")),
            "{words:?}"
        );
    }

    /// The last frame of the window `windowed` draws in a fresh egui context of `theme`, at `scale` pixels a point and
    /// `size` points, painted into a picture for a person to look at: egui's triangles filled one by one, each texel
    /// the nearest, blended in sRGB as egui's own painters blend. It is not the window's renderer, and is close enough
    /// to look at, not to compare pixels with. The picture keeps its pixels when the full view changes the zoom
    /// (canvas #52): the window's size in points follows the pixels a point of the frame before, as bevy_egui's does.
    fn painted(
        windowed: &mut Windowed,
        theme: egui::Theme,
        scale: f32,
        size: egui::Vec2,
    ) -> image::RgbImage {
        painted_open(windowed, theme, scale, size, None)
    }

    /// The last frame of the window `windowed` draws, painted as [`painted`] paints it, with the popup `open` open from
    /// its first pass, such as the "Chimes" menu (canvas #31).
    fn painted_open(
        windowed: &mut Windowed,
        theme: egui::Theme,
        scale: f32,
        size: egui::Vec2,
        open: Option<egui::Id>,
    ) -> image::RgbImage {
        use std::collections::HashMap;
        windowed.ctx = egui::Context::default();
        windowed.ctx.set_theme(theme);
        windowed.ctx.set_pixels_per_point(scale);
        if let Some(open) = open {
            // Shown as it stands once open, not part way through the fade with which it opens.
            windowed
                .ctx
                .all_styles_mut(|style| style.animation_time = 0.0);
            egui::Popup::open_id(&windowed.ctx, open);
        }
        let mut textures: HashMap<egui::TextureId, egui::ColorImage> = HashMap::new();
        let mut last = Vec::new();
        for _ in 0..4 {
            windowed.time += 1.0 / 60.0;
            let points = size * scale / windowed.ctx.pixels_per_point();
            let (tabs, boards, events, shown, loader) = (
                &mut windowed.tabs,
                &mut windowed.boards,
                &mut windowed.events,
                &mut windowed.shown,
                &windowed.loader,
            );
            let (panel, curation, archive_after) = (
                &mut windowed.panel,
                &mut windowed.curation,
                &mut windowed.archive_after,
            );
            let mut output = windowed.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points)),
                    time: Some(windowed.time),
                    ..egui::RawInput::default()
                },
                |ui| {
                    window(
                        ui.ctx(),
                        tabs,
                        (boards, events),
                        (shown, loader),
                        (&mut *panel, &mut *curation, &mut *archive_after),
                    );
                },
            );
            for (id, deltas) in std::mem::take(&mut output.textures_delta.set) {
                for delta in deltas {
                    let egui::ImageData::Color(patch) = &delta.image;
                    match delta.pos {
                        None => {
                            textures.insert(id, patch.as_ref().clone());
                        }
                        Some([x, y]) => {
                            let whole = textures
                                .get_mut(&id)
                                .expect("a patch of a texture egui made");
                            for row in 0..patch.size[1] {
                                for column in 0..patch.size[0] {
                                    whole[(x + column, y + row)] = patch[(column, row)];
                                }
                            }
                        }
                    }
                }
            }
            output.textures_delta.clear();
            last = output.shapes;
        }
        let drawn_at = windowed.ctx.pixels_per_point();
        let primitives = windowed.ctx.tessellate(last, drawn_at);
        let (width, height) = ((size.x * scale) as usize, (size.y * scale) as usize);
        let mut pixels = vec![[0.0_f32; 4]; width * height];
        let colour =
            |colour: egui::Color32| colour.to_array().map(|channel| f32::from(channel) / 255.0);
        for primitive in &primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &primitive.primitive else {
                continue;
            };
            let texture = textures.get(&mesh.texture_id);
            let clip = primitive.clip_rect;
            for triangle in mesh.indices.as_chunks::<3>().0 {
                let corners = triangle.map(|index| mesh.vertices[index as usize]);
                let at = corners.map(|vertex| vertex.pos * drawn_at);
                let edge = |a: egui::Pos2, b: egui::Pos2, p: egui::Pos2| {
                    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
                };
                let area = edge(at[0], at[1], at[2]);
                if area.abs() < 1e-6 {
                    continue;
                }
                let low_x = at
                    .iter()
                    .map(|p| p.x)
                    .fold(f32::MAX, f32::min)
                    .max(clip.left() * drawn_at)
                    .max(0.0);
                let high_x = at
                    .iter()
                    .map(|p| p.x)
                    .fold(f32::MIN, f32::max)
                    .min(clip.right() * drawn_at)
                    .min(width as f32);
                let low_y = at
                    .iter()
                    .map(|p| p.y)
                    .fold(f32::MAX, f32::min)
                    .max(clip.top() * drawn_at)
                    .max(0.0);
                let high_y = at
                    .iter()
                    .map(|p| p.y)
                    .fold(f32::MIN, f32::max)
                    .min(clip.bottom() * drawn_at)
                    .min(height as f32);
                for y in (low_y.floor() as usize)..(high_y.ceil() as usize).min(height) {
                    for x in (low_x.floor() as usize)..(high_x.ceil() as usize).min(width) {
                        let point = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                        let weights = [
                            edge(at[1], at[2], point) / area,
                            edge(at[2], at[0], point) / area,
                            edge(at[0], at[1], point) / area,
                        ];
                        if weights.iter().any(|weight| *weight < 0.0) {
                            continue;
                        }
                        let mut source = [0.0_f32; 4];
                        let mut uv = egui::Pos2::ZERO;
                        for (corner, weight) in corners.iter().zip(weights) {
                            let tint = colour(corner.color);
                            for channel in 0..4 {
                                source[channel] += tint[channel] * weight;
                            }
                            uv += corner.uv.to_vec2() * weight;
                        }
                        if let Some(texture) = texture {
                            let column =
                                ((uv.x * texture.size[0] as f32) as usize).min(texture.size[0] - 1);
                            let row =
                                ((uv.y * texture.size[1] as f32) as usize).min(texture.size[1] - 1);
                            let texel = colour(texture[(column, row)]);
                            for channel in 0..4 {
                                source[channel] *= texel[channel];
                            }
                        }
                        let under = &mut pixels[y * width + x];
                        for channel in 0..4 {
                            under[channel] = source[channel] + under[channel] * (1.0 - source[3]);
                        }
                    }
                }
            }
        }
        image::RgbImage::from_fn(width as u32, height as u32, |x, y| {
            let pixel = pixels[y as usize * width + x as usize];
            image::Rgb(
                [0, 1, 2].map(|channel| (pixel[channel].clamp(0.0, 1.0) * 255.0).round() as u8),
            )
        })
    }

    /// The window of a board with a button that was pressed, and a chat, drawn to pictures for a person to look at in
    /// the directory `CANVAS_EXPORT` names (canvas #46): the ring on the button and the line under the title while no
    /// agent reads, the check and "read" once an agent read them, and the line once it stopped listening. Run it by
    /// hand: `CANVAS_EXPORT=exports/46 cargo test -p symbios-canvas --bin symbios-canvas -- --ignored painted`.
    #[test]
    #[ignore = "draws pictures for a person to look at, by hand"]
    fn the_window_painted_shows_the_ring_the_check_and_sent_and_read() {
        let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(std::path::PathBuf::from) else {
            panic!("CANVAS_EXPORT names the directory the pictures go to");
        };
        std::fs::create_dir_all(&dir).unwrap();
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-heard-painted"),
            json!([
                {"id": "play", "title": "Ready?", "content": {"kind": "button", "label": "Play", "value": "plays"}},
                {"id": "chat", "content": {"kind": "feed", "chat": true}}
            ]),
            (json!({"plays": 0}), json!({})),
        );
        let (s1, board) = (id("s1"), id("board"));
        windowed
            .boards
            .say(
                &s1,
                &board,
                &id("chat"),
                Source::Agent,
                vec![symbios_canvas_protocol::Span::plain("Shall I start?")],
            )
            .unwrap();
        windowed.click_words("Play");
        feeds::send(
            Source::Person,
            &s1,
            &board,
            (&id("chat"), "Yes, start with the plot."),
            &mut windowed.boards,
            &mut windowed.events,
        )
        .unwrap();
        let size = egui::vec2(640.0, 400.0);
        let pictures = [
            ("sent-dark.png", egui::Theme::Dark),
            ("sent-light.png", egui::Theme::Light),
        ];
        for (name, theme) in pictures {
            painted(&mut windowed, theme, 2.0, size)
                .save(dir.join(name))
                .unwrap();
        }
        windowed.read_by_agent(0);
        painted(&mut windowed, egui::Theme::Dark, 2.0, size)
            .save(dir.join("read-dark.png"))
            .unwrap();
        windowed.events.rewind(crate::heard::LISTEN_AFTER);
        painted(&mut windowed, egui::Theme::Dark, 2.0, size)
            .save(dir.join("not-listening-dark.png"))
            .unwrap();
    }

    /// The protocol page's chord box and circle of fifths on one board, drawn to pictures in the dark and the light
    /// theme for a person to look at in the directory `CANVAS_EXPORT` names (canvas #48). Run it by hand:
    /// `CANVAS_EXPORT=exports/48 cargo test -p symbios-canvas --bin symbios-canvas -- --ignored painted`.
    #[test]
    #[ignore = "draws pictures for a person to look at, by hand"]
    fn the_drawings_of_the_protocol_page_painted_in_both_themes() {
        let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(std::path::PathBuf::from) else {
            panic!("CANVAS_EXPORT names the directory the pictures go to");
        };
        std::fs::create_dir_all(&dir).unwrap();
        let test_dir = crate::control::tests::TestDir::new("ui-drawings-painted");
        let store = crate::store::Store::open(
            &test_dir.join("store"),
            symbios_canvas_protocol::MAX_STORE_BYTES,
        )
        .unwrap();
        let items: Vec<serde_json::Value> = include_str!("../../../docs/protocol.md")
            .split_once("### Drawings")
            .unwrap()
            .1
            .lines()
            .filter(|line| line.contains(r#""command": "item_put""#) && line.contains(r#""kind": "draw""#))
            .map(|line| {
                let item = &serde_json::from_str::<serde_json::Value>(line).unwrap()["request"]["item"];
                let content: symbios_canvas_protocol::Content =
                    serde_json::from_value(item["content"].clone()).unwrap();
                let symbios_canvas_protocol::Content::Draw(drawing) = &content else {
                    panic!("a drawing");
                };
                let bytes = content.stored().unwrap();
                let hash = store.put(&bytes).unwrap();
                json!({"id": item["id"], "title": item["title"], "do": item["do"], "content": {
                    "kind": "draw", "hash": hash.to_string(), "size": bytes.len(), "shapes": drawing.count(),
                    "view": drawing.view, "drawn": drawing.size
                }})
            })
            .collect();
        assert_eq!(items.len(), 2, "a chord box and a circle of fifths");
        drop(store);
        let mut windowed = Windowed::new(test_dir, json!(items), (json!({}), json!({})));
        for (name, theme) in [
            ("drawings-dark.png", egui::Theme::Dark),
            ("drawings-light.png", egui::Theme::Light),
        ] {
            painted(&mut windowed, theme, 1.0, egui::vec2(480.0, 760.0))
                .save(dir.join(name))
                .unwrap();
        }
    }

    /// The window of the board of tracks of [`each_track_moves_its_target_where_its_paused_clock_stands`]: a song
    /// clock at 60 beats a minute, paused, and a track on each kind of target.
    fn tracked(name: &str) -> Windowed {
        Windowed::applied(
            crate::control::tests::TestDir::new(name),
            json!({
                "items": [
                    {"id": "note", "title": "Verse", "content": {"kind": "text", "text": "The words"}},
                    {"id": "aside", "content": {"kind": "text", "text": "An aside"}},
                    {"id": "go", "content": {"kind": "button", "label": "Go"}, "do": [{"send": "went"}]},
                    {"id": "first", "content": {"kind": "text", "text": "The first page"}},
                    {"id": "second", "content": {"kind": "text", "text": "The second page"}},
                    {"id": "bars", "do": [{"send": "hit"}], "content": {"kind": "draw", "view": [0, 0, 640, 100],
                        "shapes": [
                            {"rect": [0, 0, 640, 100], "stroke": "gray"},
                            {"id": "playhead", "group": [{"rect": [-5, 0, 10, 100], "fill": "red"}]}
                        ]}}
                ],
                "layout": {"column": [
                    {"item": "note"},
                    {"id": "extra", "column": [{"item": "aside"}]},
                    {"item": "go"},
                    {"id": "deck", "pages": [{"item": "first"}, {"item": "second"}], "page": "p"},
                    {"item": "bars"}
                ]},
                "state": {"p": 0},
                "clocks": {"song": {"tempo": 60}},
                "tracks": [
                    {"clock": "song", "item": "note", "property": "title", "keys": [[0, "Verse"], [4, "Chorus"]]},
                    {"clock": "song", "node": "extra", "property": "shown", "keys": [[0, true], [4, false]]},
                    {"clock": "song", "item": "go", "property": "label", "keys": [[0, "Go"], [4, "Stop"]]},
                    {"clock": "song", "node": "deck", "property": "page", "keys": [[0, 0], [4, 1]]},
                    {"clock": "song", "item": "bars", "shape": "playhead", "property": "move",
                     "keys": [[0, [0, 0]], [16, [640, 0]]]}
                ]
            }),
        )
    }

    /// The rects of the paths `shapes` fills, each round its points: a drawing's filled shapes.
    fn filled_paths(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Rect> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Path(path) if path.fill.a() > 0 => {
                    Some(egui::Rect::from_points(&path.points))
                }
                _ => None,
            })
            .collect()
    }

    /// The rects of the closed paths `shapes` strokes and does not fill: a drawing's outlines.
    fn outlines(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Rect> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Path(path) if path.closed && path.fill.a() == 0 => {
                    Some(egui::Rect::from_points(&path.points))
                }
                _ => None,
            })
            .collect()
    }

    /// The `hit` events of the board's drawing: the shape each click named.
    fn hits(windowed: &mut Windowed) -> Vec<serde_json::Value> {
        windowed
            .events()
            .into_iter()
            .map(|event| serde_json::to_value(event).unwrap()["payload"].clone())
            .filter(|payload| payload["what"] == "hit")
            .map(|payload| payload["shape"].clone())
            .collect()
    }

    #[test]
    fn each_track_moves_its_target_where_its_paused_clock_stands() {
        let mut windowed = tracked("ui-tracks");
        let (s1, board, song) = (id("s1"), id("board"), id("song"));
        let seek = |windowed: &mut Windowed, beat: f64| {
            windowed
                .boards
                .move_clock(&s1, &board, &song, Some(beat), None, Instant::now())
                .unwrap();
            windowed.pass(Vec::new());
            // What a track shows for the first time, as the second page at beat 6, is read from the store meanwhile.
            windowed.made_ready();
            windowed.shapes(Vec::new())
        };
        let words = |shapes: &[egui::epaint::ClippedShape]| -> Vec<String> {
            texts(shapes).into_iter().map(|(text, _)| text).collect()
        };
        // Where the playhead stands across the drawing, in points from its left: the drawing's frame is its outline.
        let playhead = |shapes: &[egui::epaint::ClippedShape]| -> f32 {
            let frame = outlines(shapes)
                .into_iter()
                .find(|rect| (rect.width() - 640.0).abs() < 1.0)
                .expect("the drawing's frame is drawn at its size");
            let filled = filled_paths(shapes);
            assert_eq!(filled.len(), 1, "the playhead alone is filled: {filled:?}");
            filled[0].center().x - frame.left()
        };

        let at_2 = seek(&mut windowed, 2.0);
        let at_6 = seek(&mut windowed, 6.0);
        // Back at 2, as a paused clock's tracks stand wherever it is sought.
        let again = seek(&mut windowed, 2.0);

        for (shapes, beat) in [(&at_2, 2.0), (&at_6, 6.0), (&again, 2.0)] {
            let words = words(shapes);
            let before = beat < 4.0;
            let has = |text: &str| words.iter().any(|word| word == text);
            assert_eq!(
                [
                    has("Verse"),
                    has("Chorus"),
                    has("An aside"),
                    has("Go"),
                    has("Stop"),
                    has("The first page"),
                    has("The second page")
                ],
                [before, !before, before, before, !before, before, !before],
                "at beat {beat}: {words:?}"
            );
            // 640 units over 16 beats, drawn at 1 point a unit.
            let expected = (beat * 40.0) as f32;
            assert!(
                (playhead(shapes) - expected).abs() < 0.5,
                "at beat {beat}: {} for {expected}",
                playhead(shapes)
            );
        }

        // A click lands on the playhead where it moved to, and names it; where it stood before, it names nothing.
        let shapes = seek(&mut windowed, 6.0);
        let head = filled_paths(&shapes)[0];
        windowed.click_at(head.center());
        windowed.click_at(head.center() - egui::vec2(160.0, 0.0));
        assert_eq!(
            hits(&mut windowed),
            [json!("playhead"), serde_json::Value::Null]
        );
        // The button's press carries the words it showed then.
        windowed.click_words("Stop");
        let label = windowed
            .events()
            .into_iter()
            .map(|event| serde_json::to_value(event).unwrap()["payload"].clone())
            .find(|payload| payload["what"] == "went")
            .expect("the button was pressed");
        assert_eq!(label["label"], "Stop");
    }

    /// The window of a board whose deck slides as its page turns, over ten seconds, linearly, slow enough that a
    /// click's passes find its buttons where they were; and whose `tip` fades as a paused clock's track shows and
    /// hides it, over a second.
    fn eased(name: &str) -> Windowed {
        Windowed::applied(
            crate::control::tests::TestDir::new(name),
            json!({
                "items": [
                    {"id": "turn", "content": {"kind": "button", "label": "Turn"},
                     "do": [{"step": "p", "by": 1, "min": 0, "max": 1, "wrap": true}]},
                    {"id": "back-words", "content": {"kind": "text", "text": BACK_WORDS}},
                    {"id": "back", "content": {"kind": "button", "label": "Back"}, "do": [{"send": "back"}]},
                    {"id": "next-words", "content": {"kind": "text", "text": NEXT_WORDS}},
                    {"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"send": "next"}]},
                    {"id": "tip", "content": {"kind": "button", "label": "Tip"}, "do": [{"send": "tip"}]},
                    {"id": "below", "content": {"kind": "text", "text": "Below"}}
                ],
                "layout": {"column": [
                    {"item": "turn"},
                    {"id": "deck", "pages": [
                        {"column": [{"item": "back-words"}, {"item": "back"}]},
                        {"column": [{"item": "next-words"}, {"item": "next"}]}
                    ], "page": "p"},
                    {"item": "tip"},
                    {"item": "below"}
                ]},
                "state": {"p": 0},
                "clocks": {"song": {"tempo": 60}},
                "tracks": [
                    {"clock": "song", "item": "tip", "property": "shown", "keys": [[0, true], [4, false]]}
                ],
                "transitions": [
                    {"node": "deck", "property": "page", "secs": 10, "ease": "linear"},
                    {"item": "tip", "property": "shown", "secs": 1, "ease": "linear"}
                ]
            }),
        )
    }

    /// The words of the first page of [`eased`]'s deck: wide enough that half of them still show half way through a
    /// slide that takes them out to the left.
    const BACK_WORDS: &str = "The first page of the deck, whose words run on long enough to cross more than the \
                              middle of the window as it is drawn here";

    /// The words of its second page, as wide.
    const NEXT_WORDS: &str = "The second page of the deck, whose words run on long enough to cross more than the \
                              middle of the window as it is drawn here";

    /// The events the board's buttons sent, by what they sent, in order.
    fn sent(windowed: &mut Windowed) -> Vec<String> {
        windowed
            .events()
            .into_iter()
            .map(|event| serde_json::to_value(event).unwrap()["payload"]["what"].clone())
            .filter_map(|what| what.as_str().map(str::to_owned))
            .collect()
    }

    /// Where `words` was drawn in `shapes`, and how opaque: the alpha of the colour it was drawn in, from 0 to 1, as
    /// a painter's opacity multiplies it ([`egui::Ui::multiply_opacity`]). None where they were not drawn, as at an
    /// opacity of 0.
    fn words_at(shapes: &[egui::epaint::ClippedShape], words: &str) -> Option<(egui::Rect, f32)> {
        shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == words => Some((
                text.galley.rect.translate(text.pos.to_vec2()),
                f32::from(text.fallback_color.a()) / 255.0,
            )),
            _ => None,
        })
    }

    #[test]
    fn a_page_turned_by_an_action_slides_and_only_the_new_page_takes_input_with_frames_asked_while_it_slides()
     {
        let mut windowed = eased("ui-slide");
        let before = windowed.shapes(Vec::new());
        let (back, _) = words_at(&before, BACK_WORDS).expect("the first page shows");
        assert!(words_at(&before, NEXT_WORDS).is_none());
        for _ in 0..3 {
            windowed.pass(Vec::new());
        }
        assert!(
            !windowed.ctx.has_requested_repaint(),
            "a board at rest asks for no frame"
        );

        // Turned to the higher page: the old one leaves to the left as the new one comes in from the right. The pass
        // after the click's starts the slide, at its time; five seconds on, it is half way.
        windowed.click_words("Turn");
        let started = windowed.time + 1.0 / 60.0;
        windowed.pass(Vec::new());
        assert!(
            windowed.ctx.has_requested_repaint(),
            "a slide asks for the next frame"
        );
        // The new page's words are read from the store as it first shows, and drawn as loading until they are
        // ready, as in a window: the frames go on until they are, so that half way both pages show.
        windowed.made_ready();
        windowed.time = started + 5.0 - 1.0 / 60.0;
        let half = windowed.shapes(Vec::new());
        let (leaving, _) = words_at(&half, BACK_WORDS).expect("the old page leaves");
        let (coming, _) = words_at(&half, NEXT_WORDS).expect("the new page comes");
        let width = coming.left() - leaving.left();
        assert!(width > 500.0, "the two pages a width apart: {width}");
        assert!(
            (back.left() - leaving.left() - width / 2.0).abs() < 1.0
                && (coming.left() - back.left() - width / 2.0).abs() < 1.0,
            "half way: {back:?} {leaving:?} {coming:?}"
        );
        assert!(
            windowed.ctx.has_requested_repaint(),
            "a slide asks for frames"
        );
        windowed.time = started + 10.01;
        let after = windowed.shapes(Vec::new());
        let (next, _) = words_at(&after, NEXT_WORDS).expect("the new page shows");
        assert!(
            words_at(&after, BACK_WORDS).is_none(),
            "the old page is gone"
        );
        assert!((next.left() - back.left()).abs() < 0.5, "{next:?} {back:?}");
        windowed.pass(Vec::new());
        assert!(
            !windowed.ctx.has_requested_repaint(),
            "no frame is asked for once the slide ends"
        );
        windowed.click_words("Next");
        assert_eq!(sent(&mut windowed), ["next"]);

        // Turned back to the lower page: the old one leaves to the right, and a press on its button, in sight half
        // way, reaches nothing.
        windowed.click_words("Turn");
        let started = windowed.time + 1.0 / 60.0;
        windowed.pass(Vec::new());
        windowed.made_ready();
        windowed.time = started + 5.0 - 1.0 / 60.0;
        let half = windowed.shapes(Vec::new());
        let (leaving, _) = words_at(&half, NEXT_WORDS).expect("the old page leaves");
        let (coming, _) = words_at(&half, BACK_WORDS).expect("the new page comes");
        assert!(
            (leaving.left() - back.left() - width / 2.0).abs() < 1.0
                && (back.left() - coming.left() - width / 2.0).abs() < 1.0,
            "half way back: {back:?} {leaving:?} {coming:?}"
        );
        let (button, _) = words_at(&half, "Next").expect("the old page's button is in sight");
        windowed.click_at(button.center());
        assert_eq!(
            sent(&mut windowed),
            ["next"],
            "the page that leaves takes nothing"
        );
        windowed.time = started + 10.01;
        windowed.pass(Vec::new());
        windowed.click_words("Back");
        assert_eq!(sent(&mut windowed), ["next", "back"]);
    }

    #[test]
    fn a_shown_fades_in_at_once_in_its_room_and_out_keeping_it_and_a_new_fade_takes_over_from_one_under_way()
     {
        let mut windowed = eased("ui-fade");
        let (s1, board, song) = (id("s1"), id("board"), id("song"));
        let seek = |windowed: &mut Windowed, beat: f64| {
            windowed
                .boards
                .move_clock(&s1, &board, &song, Some(beat), None, Instant::now())
                .unwrap();
        };
        let at = |windowed: &mut Windowed, secs: f64| {
            windowed.time = secs - 1.0 / 60.0;
            windowed.shapes(Vec::new())
        };
        let shown = windowed.shapes(Vec::new());
        let (tip, opacity) = words_at(&shown, "Tip").expect("the tip shows");
        let (below, _) = words_at(&shown, "Below").unwrap();
        assert_eq!(opacity, 1.0);

        // Hidden by its track: it fades out in its room, and takes no press meanwhile.
        seek(&mut windowed, 5.0);
        let started = windowed.time + 1.0 / 60.0;
        windowed.pass(Vec::new());
        let half = at(&mut windowed, started + 0.5);
        let (faded, opacity) = words_at(&half, "Tip").expect("it fades out");
        assert!((opacity - 0.5).abs() < 0.02, "{opacity}");
        assert_eq!(faded, tip, "in its room");
        assert_eq!(
            words_at(&half, "Below").unwrap().0,
            below,
            "what follows stays"
        );
        windowed.click_at(tip.center());
        assert_eq!(sent(&mut windowed), Vec::<String>::new());
        let gone = at(&mut windowed, started + 1.01);
        assert!(words_at(&gone, "Tip").is_none());
        let (moved_up, _) = words_at(&gone, "Below").unwrap();
        assert!(moved_up.top() < below.top() - 5.0, "its room goes with it");

        // Shown again: it takes its room at once, faint, and comes in over the second.
        seek(&mut windowed, 1.0);
        let started = windowed.time + 1.0 / 60.0;
        windowed.pass(Vec::new());
        let first = at(&mut windowed, started + 0.1);
        let (back, opacity) = words_at(&first, "Tip").expect("it fades in");
        assert_eq!(back, tip, "in its room at once");
        assert!((opacity - 0.1).abs() < 0.02, "{opacity}");
        assert_eq!(words_at(&first, "Below").unwrap().0, below);
        let half = at(&mut windowed, started + 0.5);
        assert!((words_at(&half, "Tip").unwrap().1 - 0.5).abs() < 0.02);

        // Hidden half way in: the fade in ends at once, and the fade out starts from the full tip.
        seek(&mut windowed, 5.0);
        let taken = windowed.time + 1.0 / 60.0;
        let over = at(&mut windowed, taken);
        assert!(words_at(&over, "Tip").unwrap().1 > 0.98);
        let quarter = at(&mut windowed, taken + 0.25);
        assert!((words_at(&quarter, "Tip").unwrap().1 - 0.75).abs() < 0.02);
        let ended = at(&mut windowed, taken + 1.01);
        assert!(words_at(&ended, "Tip").is_none());
        windowed.pass(Vec::new());
        assert!(!windowed.ctx.has_requested_repaint());
    }

    #[test]
    fn a_scroll_or_a_feed_fading_out_keeps_the_height_its_column_shares_until_it_has_faded() {
        let cases = [
            (
                "ui-fade-scroll",
                json!({"id": "log", "content": {"kind": "text", "text": "Log"}}),
                json!({"id": "region", "scroll": {"item": "log"}}),
                json!({"node": "region"}),
            ),
            (
                "ui-fade-feed",
                json!({"id": "log", "content": {"kind": "feed", "chat": true}}),
                json!({"item": "log"}),
                json!({"item": "log"}),
            ),
        ];
        for (name, item, node, target) in cases {
            // The track and the transition of `shown`, each naming the target as `target` does.
            let of_target = |more: serde_json::Value| {
                let mut named = target.clone();
                named
                    .as_object_mut()
                    .unwrap()
                    .extend(more.as_object().unwrap().clone());
                named
            };
            let mut windowed = Windowed::applied(
                crate::control::tests::TestDir::new(name),
                json!({
                    "items": [item, {"id": "below", "content": {"kind": "text", "text": "Below"}}],
                    "layout": {"column": [node, {"item": "below"}]},
                    "clocks": {"song": {"tempo": 60}},
                    "tracks": [of_target(
                        json!({"clock": "song", "property": "shown", "keys": [[0, true], [4, false]]})
                    )],
                    "transitions": [of_target(json!({"property": "shown", "secs": 1, "ease": "linear"}))]
                }),
            );
            let (s1, board, song) = (id("s1"), id("board"), id("song"));
            // A feed is as tall as its lines, up to its room: enough of them fill it.
            if name == "ui-fade-feed" {
                for number in 0..80 {
                    windowed
                        .boards
                        .say(
                            &s1,
                            &board,
                            &id("log"),
                            Source::Agent,
                            vec![symbios_canvas_protocol::Span::plain(format!(
                                "line {number}"
                            ))],
                        )
                        .unwrap();
                }
            }
            for _ in 0..3 {
                windowed.pass(Vec::new());
            }
            // At rest the shared node takes the height the window has left: `Below` stands at its foot.
            let (_, rest) = windowed.frame();
            let (below, _) = words_at(&rest, "Below").expect("it shows");
            windowed
                .boards
                .move_clock(&s1, &board, &song, Some(5.0), None, Instant::now())
                .unwrap();
            let started = windowed.time + 1.0 / 60.0;
            windowed.pass(Vec::new());
            windowed.time = started + 0.5 - 1.0 / 60.0;
            let (_, half) = windowed.frame();
            assert_eq!(
                words_at(&half, "Below").unwrap().0,
                below,
                "{name}: half faded, it keeps its room"
            );
            windowed.time = started + 1.01 - 1.0 / 60.0;
            let (_, gone) = windowed.frame();
            assert!(
                words_at(&gone, "Below").unwrap().0.top() < below.top() - 50.0,
                "{name}: its room goes once it has faded"
            );
        }
    }

    impl Windowed {
        /// One frame of a window of `pixels`, at a native scale of 1, with `input`, as bevy_egui runs one: the
        /// window's size in points is its pixels at the pixels a point of the frame before, so that a zoom the full
        /// view fits keeps the window's pixels (canvas #52). How many passes it ran, and what the last drew.
        fn window_frame(
            &mut self,
            pixels: egui::Vec2,
            input: Vec<egui::Event>,
        ) -> (usize, Vec<egui::epaint::ClippedShape>) {
            let points = pixels / self.ctx.pixels_per_point();
            self.frame_sized(points, input)
        }

        /// Frames of a window of `pixels` until every content the board asked for is ready, as
        /// [`Windowed::made_ready`] passes.
        fn ready_in(&mut self, pixels: egui::Vec2) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while self.shown.waiting() {
                assert!(
                    std::time::Instant::now() < until,
                    "the contents are made ready"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
                self.window_frame(pixels, Vec::new());
            }
        }

        /// A click at `spot`, in points, over three frames of a window of `pixels`, as the person's.
        fn click_window(&mut self, pixels: egui::Vec2, spot: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos: spot,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.window_frame(pixels, vec![egui::Event::PointerMoved(spot)]);
            self.window_frame(pixels, vec![button(true)]);
            self.window_frame(pixels, vec![button(false)]);
        }

        /// A click on the words `words`, where a frame of a window of `pixels` draws them.
        fn click_words_in(&mut self, pixels: egui::Vec2, words: &str) {
            let (_, shapes) = self.window_frame(pixels, Vec::new());
            let drawn = texts(&shapes);
            let (_, rect) = drawn
                .iter()
                .find(|(text, _)| text == words)
                .unwrap_or_else(|| panic!("`{words}` is drawn: {drawn:?}"));
            self.click_window(pixels, rect.center());
        }
    }

    /// A deck as `canvas slides` writes one, smaller (canvas #52): a count above a pages node of two pages whose page
    /// is `size` points, and an item the layout leaves out. ArrowRight turns the page and Escape counts `outs`; the
    /// canvas's own keys, which a board kept from before them may bind, count `canvas`.
    fn deck(name: &str, size: [u32; 2]) -> Windowed {
        Windowed::applied(
            crate::control::tests::TestDir::new(name),
            json!({
                "items": [
                    {"id": "count", "content": {"kind": "text", "text": "Page count"}},
                    {"id": "first", "content": {"kind": "text", "text": "The first page"}},
                    {"id": "second", "content": {"kind": "text", "text": "The second page"}},
                    {"id": "aside", "content": {"kind": "text", "text": "An aside"}}
                ],
                "layout": {"column": [
                    {"item": "count"},
                    {"pages": [{"item": "first"}, {"item": "second"}], "page": "slide", "id": "deck", "size": size}
                ]},
                "state": {"slide": 0, "outs": 0, "canvas": 0},
                "keys": {
                    "ArrowRight": [{"set": {"slide": 1}}],
                    "Escape": [{"step": "outs"}],
                    "F5": [{"step": "canvas"}],
                    "Ctrl+F5": [{"step": "canvas"}],
                    "F6": [{"step": "canvas"}],
                    "Ctrl+V": [{"step": "canvas"}]
                }
            }),
        )
    }

    /// The words `shapes` draws, in order.
    fn words_of(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        texts(shapes).into_iter().map(|(text, _)| text).collect()
    }

    /// The rect filled with the panels' fill, of the dark theme, that is `size` points: the full view's page.
    fn page_in(shapes: &[egui::epaint::ClippedShape], size: [f32; 2]) -> egui::Rect {
        let fill = egui::Visuals::dark().panel_fill;
        shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == fill
                        && (rect.rect.width() - size[0]).abs() < 0.01
                        && (rect.rect.height() - size[1]).abs() < 0.01 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("a page of {size:?} points is drawn"))
    }

    /// `rect`, in points, in the pixels of a window drawn at `pixels_per_point`.
    fn in_pixels(rect: egui::Rect, pixels_per_point: f32) -> [f32; 4] {
        [rect.left(), rect.top(), rect.right(), rect.bottom()].map(|side| side * pixels_per_point)
    }

    /// Whether two lists of sides are the same to half a pixel.
    fn near(sides: [f32; 4], expected: [f32; 4]) -> bool {
        sides
            .iter()
            .zip(expected)
            .all(|(side, expected)| (side - expected).abs() < 0.5)
    }

    #[test]
    fn the_full_view_draws_a_decks_page_alone_at_the_zoom_that_fits_a_wide_or_a_tall_window_centred()
     {
        let mut windowed = deck("ui-full-fit", [1280, 720]);
        let (_, normal) = windowed.window_frame(egui::vec2(1600.0, 900.0), Vec::new());
        let words = words_of(&normal);
        for shown in [
            "Board",
            "Page count",
            "The first page",
            "An aside",
            "Full view",
            "Notes (0)",
        ] {
            assert!(
                words.iter().any(|word| word == shown),
                "{shown} in {words:?}"
            );
        }
        windowed.tabs.set_full(true);

        // A wide window: the page as tall as the window, 1080 pixels for its 720 points, and centred across it.
        let wide = egui::vec2(2560.0, 1080.0);
        let (passes, shapes) = windowed.window_frame(wide, Vec::new());
        assert_eq!(passes, 2, "the zoom is fitted in the same frame");
        let zoom = windowed.ctx.zoom_factor();
        assert!((zoom - 1.5).abs() < 1e-4, "{zoom}");
        assert_eq!(words_of(&shapes), ["The first page"], "the page alone");
        let page = in_pixels(
            page_in(&shapes, [1280.0, 720.0]),
            windowed.ctx.pixels_per_point(),
        );
        assert!(near(page, [320.0, 0.0, 2240.0, 1080.0]), "{page:?}");
        let (_, first) = &texts(&shapes)[0];
        let first = in_pixels(*first, windowed.ctx.pixels_per_point());
        assert!(
            first[0] >= page[0] && first[1] >= page[1] && first[0] - page[0] < 40.0,
            "the words at the page's top left: {first:?} in {page:?}"
        );
        let (passes, _) = windowed.window_frame(wide, Vec::new());
        assert_eq!(passes, 1, "fitted, a frame takes one pass");

        // A tall window: as wide as the window, 900 pixels for its 1280 points, and centred up and down. A new size
        // takes the zoom that fits it for the next frame, without a pass discarded, as a drag of the window's edge
        // gives a new size each frame.
        let tall = egui::vec2(900.0, 1600.0);
        let (passes, _) = windowed.window_frame(tall, Vec::new());
        assert_eq!(passes, 1, "a new size is no discard");
        let (passes, shapes) = windowed.window_frame(tall, Vec::new());
        assert_eq!(passes, 1);
        let zoom = windowed.ctx.zoom_factor();
        assert!((zoom - 900.0 / 1280.0).abs() < 1e-4, "{zoom}");
        let page = in_pixels(
            page_in(&shapes, [1280.0, 720.0]),
            windowed.ctx.pixels_per_point(),
        );
        let height = 720.0 * 900.0 / 1280.0;
        let top = (1600.0 - height) / 2.0;
        assert!(near(page, [0.0, top, 900.0, top + height]), "{page:?}");

        // A smaller page is scaled up to fill the window as well.
        let mut small = deck("ui-full-fit-small", [640, 360]);
        small.tabs.set_full(true);
        small.window_frame(wide, Vec::new());
        assert!((small.ctx.zoom_factor() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn f5_enters_escape_leaves_with_the_persons_zoom_back_f6_opens_the_notes_and_no_canvas_key_runs_a_binding()
     {
        let mut windowed = deck("ui-full-keys", [1280, 720]);
        let pixels = egui::vec2(1920.0, 1200.0);
        windowed.ctx.set_zoom_factor(1.25);
        windowed.window_frame(pixels, Vec::new());
        assert_eq!(windowed.ctx.zoom_factor(), 1.25, "the person's zoom");
        // In the normal view the board's Escape runs.
        windowed.window_frame(pixels, tap(egui::Key::Escape));
        assert_eq!(windowed.value("outs"), StateValue::Number(1.0));

        let (passes, shapes) = windowed.window_frame(pixels, tap(egui::Key::F5));
        assert!(windowed.tabs.full(), "F5 turns it on");
        assert_eq!(passes, 2);
        assert!((windowed.ctx.zoom_factor() - 1.5).abs() < 1e-4);
        assert_eq!(words_of(&shapes), ["The first page"]);
        // The board's keys run as in the normal view, and turn the page.
        windowed.window_frame(pixels, tap(egui::Key::ArrowRight));
        windowed.window_frame(pixels, Vec::new());
        windowed.ready_in(pixels);
        let (_, turned) = windowed.window_frame(pixels, Vec::new());
        assert_eq!(windowed.value("slide"), StateValue::Number(1.0));
        assert_eq!(words_of(&turned), ["The second page"]);

        // F6 opens the panel of notes, and the page fits the room it leaves.
        let (_, open) = windowed.window_frame(pixels, tap(egui::Key::F6));
        assert!(windowed.panel.open, "F6 opens the panel");
        let zoom = windowed.ctx.zoom_factor();
        assert!(zoom < 1.5, "{zoom}");
        let page = page_in(&open, [1280.0, 720.0]);
        let (_, notes) = texts(&open)
            .into_iter()
            .find(|(text, _)| text == "Notes")
            .expect("the panel's heading");
        assert!(page.right() <= notes.left(), "{page:?} left of {notes:?}");
        assert!(
            page.left().abs() < 0.01,
            "as wide as the room left: {page:?}"
        );
        assert!(page.bottom() * zoom <= pixels.y + 0.5);
        windowed.window_frame(pixels, tap(egui::Key::F6));
        assert!(!windowed.panel.open, "and closes it");
        let (passes, _) = windowed.window_frame(pixels, Vec::new());
        assert!((windowed.ctx.zoom_factor() - 1.5).abs() < 1e-4 && passes == 1);

        // Escape leaves it, the person's zoom back in the same frame, and runs no binding there.
        let (passes, shapes) = windowed.window_frame(pixels, tap(egui::Key::Escape));
        assert!(!windowed.tabs.full(), "Escape leaves it");
        assert_eq!(passes, 2);
        assert_eq!(windowed.ctx.zoom_factor(), 1.25, "the person's zoom");
        let words = words_of(&shapes);
        assert!(
            words.iter().any(|word| word == "Full view")
                && words.iter().any(|word| word == "An aside")
        );
        assert_eq!(
            windowed.value("outs"),
            StateValue::Number(1.0),
            "Escape was the canvas's"
        );

        // F5 on and off again; F5, Ctrl+F5 and F6 never run the bindings a board kept from before holds.
        windowed.window_frame(pixels, tap(egui::Key::F5));
        assert!(windowed.tabs.full());
        windowed.window_frame(pixels, tap(egui::Key::F5));
        assert!(!windowed.tabs.full(), "F5 turns it off");
        assert_eq!(windowed.ctx.zoom_factor(), 1.25);
        windowed.window_frame(
            pixels,
            vec![
                key(egui::Key::F5, true, egui::Modifiers::CTRL, false),
                key(egui::Key::F5, false, egui::Modifiers::CTRL, false),
            ],
        );
        assert!(windowed.tabs.full(), "with Ctrl held as well");
        windowed.window_frame(pixels, tap(egui::Key::Escape));
        windowed.window_frame(pixels, tap(egui::Key::F6));
        windowed.window_frame(pixels, tap(egui::Key::F6));
        // Nor does Ctrl+V, with which the person hands the agent what the clipboard holds (canvas #81).
        windowed.window_frame(
            pixels,
            vec![
                key(egui::Key::V, true, egui::Modifiers::CTRL, false),
                key(egui::Key::V, false, egui::Modifiers::CTRL, false),
            ],
        );
        assert_eq!(windowed.value("canvas"), StateValue::Number(0.0));
        assert_eq!(windowed.value("outs"), StateValue::Number(1.0));
        assert!(
            windowed.events().is_empty(),
            "no event: {:?}",
            windowed.events()
        );
    }

    #[test]
    fn in_the_full_view_an_escape_that_ends_picking_or_takes_the_keyboard_from_the_notes_line_does_only_that()
     {
        let mut windowed = deck("ui-full-escape", [1280, 720]);
        let pixels = egui::vec2(1920.0, 1200.0);
        windowed.window_frame(pixels, tap(egui::Key::F5));
        windowed.window_frame(pixels, tap(egui::Key::F6));
        windowed.click_words_in(pixels, "Pick a spot");
        assert!(windowed.panel.picking(), "picking a spot");

        windowed.window_frame(pixels, tap(egui::Key::Escape));
        assert!(!windowed.panel.picking(), "Escape ends picking");
        assert!(windowed.tabs.full(), "and only that");

        let field = windowed.ctx.read_response(notes::field_id()).unwrap().rect;
        windowed.click_window(pixels, field.center());
        assert_eq!(
            windowed.ctx.memory(|memory| memory.focused()),
            Some(notes::field_id())
        );
        windowed.window_frame(pixels, tap(egui::Key::Escape));
        assert_eq!(windowed.ctx.memory(|memory| memory.focused()), None);
        assert!(
            windowed.tabs.full(),
            "Escape took the keyboard from the line, and only that"
        );

        windowed.window_frame(pixels, tap(egui::Key::Escape));
        assert!(!windowed.tabs.full(), "the next leaves");
        assert!(windowed.panel.open, "the panel stays open");
        assert_eq!(windowed.value("outs"), StateValue::Number(0.0));
    }

    /// The zoom that fits a page of `size` points in a window of `pixels`, beside a panel `beside` points wide, at a
    /// native scale of 1.
    fn fitting_in(pixels: egui::Vec2, beside: f32, size: [f32; 2]) -> f32 {
        (pixels.x / (size[0] + beside)).min(pixels.y / size[1])
    }

    #[test]
    fn in_the_full_view_dragging_the_window_or_the_notes_panel_takes_one_pass_a_frame_and_zoom_keys_do_nothing()
     {
        let mut windowed = deck("ui-full-drag", [1280, 720]);
        let mut pixels = egui::vec2(1920.0, 1200.0);
        windowed.ctx.set_zoom_factor(1.25);
        windowed.window_frame(pixels, Vec::new());
        let (passes, _) = windowed.window_frame(pixels, tap(egui::Key::F5));
        assert_eq!(
            passes, 2,
            "entering keeps its discard, so that its first frame is right"
        );

        // The window's edge dragged, a new size each frame: one pass each, the zoom for the size taken for the next.
        for step in 1..=12 {
            pixels -= egui::vec2(41.0, 17.0);
            let (passes, _) = windowed.window_frame(pixels, Vec::new());
            assert_eq!(passes, 1, "frame {step} of the drag");
        }
        // Once the drag stops, the next frame is at the zoom that fits, centred, in one pass.
        windowed.window_frame(pixels, Vec::new());
        let (passes, shapes) = windowed.window_frame(pixels, Vec::new());
        assert_eq!(passes, 1);
        let zoom = windowed.ctx.zoom_factor();
        let fits = fitting_in(pixels, 0.0, [1280.0, 720.0]);
        assert!((zoom - fits).abs() < 1e-4, "{zoom} for {fits}");
        let page = in_pixels(
            page_in(&shapes, [1280.0, 720.0]),
            windowed.ctx.pixels_per_point(),
        );
        let (left, top) = (
            (pixels.x - 1280.0 * fits) / 2.0,
            (pixels.y - 720.0 * fits) / 2.0,
        );
        assert!(
            near(page, [left, top, pixels.x - left, pixels.y - top]),
            "{page:?}"
        );

        // The zoom keys do nothing while the page is fitted: no zoom, no pass discarded.
        let ctrl_plus = vec![
            key(egui::Key::Plus, true, egui::Modifiers::COMMAND, false),
            key(egui::Key::Plus, false, egui::Modifiers::COMMAND, false),
        ];
        for _ in 0..2 {
            let (passes, _) = windowed.window_frame(pixels, ctrl_plus.clone());
            assert_eq!(passes, 1);
            assert!((windowed.ctx.zoom_factor() - zoom).abs() < 1e-6);
        }

        // The notes panel opened, and its edge dragged to the left: after the frame that opens it, one pass a frame.
        windowed.window_frame(pixels, tap(egui::Key::F6));
        windowed.window_frame(pixels, Vec::new());
        let (_, open) = windowed.window_frame(pixels, Vec::new());
        let before = windowed.ctx.zoom_factor();
        // The page is as wide as the room the panel leaves, so the panel's edge is at the page's right side: the press
        // is just inside the panel, within the reach of its edge.
        let edge = page_in(&open, [1280.0, 720.0]).right() * windowed.ctx.pixels_per_point() + 2.0;
        let spot = |x: f32, ctx: &egui::Context| egui::pos2(x, 600.0) / ctx.pixels_per_point();
        let at = spot(edge, &windowed.ctx);
        windowed.window_frame(pixels, vec![egui::Event::PointerMoved(at)]);
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (passes, _) = windowed.window_frame(pixels, vec![press(at, true)]);
        assert_eq!(passes, 1);
        let mut x = edge;
        for step in 1..=10 {
            x -= 15.0;
            let to = spot(x, &windowed.ctx);
            let (passes, _) = windowed.window_frame(pixels, vec![egui::Event::PointerMoved(to)]);
            assert_eq!(passes, 1, "frame {step} of the panel's drag");
        }
        let to = spot(x, &windowed.ctx);
        let (passes, _) = windowed.window_frame(pixels, vec![press(to, false)]);
        assert_eq!(passes, 1);
        windowed.window_frame(pixels, Vec::new());
        let after = windowed.ctx.zoom_factor();
        assert!(
            after < before - 1e-3,
            "a wider panel leaves the page less room: {after} after {before}"
        );

        // Leaving gives the person's zoom back, and the zoom keys with it.
        windowed.window_frame(pixels, tap(egui::Key::Escape));
        assert!(!windowed.tabs.full());
        assert_eq!(windowed.ctx.zoom_factor(), 1.25);
        windowed.window_frame(pixels, ctrl_plus);
        windowed.window_frame(pixels, Vec::new());
        assert!(
            windowed.ctx.zoom_factor() > 1.25,
            "the zoom keys zoom again"
        );
    }

    #[test]
    fn in_the_full_view_a_frame_with_the_notes_panel_open_takes_one_pass() {
        let mut windowed = deck("ui-full-notes-pass", [1280, 720]);
        let pixels = egui::vec2(1920.0, 1200.0);
        windowed.window_frame(pixels, tap(egui::Key::F5));
        let (passes, _) = windowed.window_frame(pixels, tap(egui::Key::F6));
        assert!(windowed.panel.open);
        assert_eq!(
            passes, 2,
            "opening the panel refits the page in the same frame"
        );
        for frame in 1..=4 {
            let (passes, shapes) = windowed.window_frame(pixels, Vec::new());
            assert_eq!(passes, 1, "frame {frame} with the panel open");
            assert!(words_of(&shapes).iter().any(|word| word == "Notes"));
        }
        let zoom = windowed.ctx.zoom_factor();
        assert!(
            zoom < 1.5,
            "the page fits the room the panel leaves: {zoom}"
        );
    }

    #[test]
    fn the_full_view_shows_whichever_board_is_in_front_one_without_a_sized_page_whole_and_ends_as_it_goes()
     {
        let mut windowed = deck("ui-full-front", [1280, 720]);
        let pixels = egui::vec2(1600.0, 1000.0);
        // The button at the right end of the tab bar turns it on.
        let (_, bar) = windowed.window_frame(pixels, Vec::new());
        let drawn = texts(&bar);
        let right = |words: &str| {
            drawn
                .iter()
                .find(|(text, _)| text == words)
                .map(|(_, rect)| rect.right())
                .unwrap_or_else(|| panic!("{words} in {drawn:?}"))
        };
        assert!(right("Full view") > right("Notes (0)"), "at the right end");
        windowed.click_words_in(pixels, "Full view");
        let (_, shapes) = windowed.window_frame(pixels, Vec::new());
        assert!(windowed.tabs.full());
        assert_eq!(words_of(&shapes), ["The first page"]);

        // Another board brought to the front shows in it whole, heading and all, at the person's zoom.
        let (s1, other) = (id("s1"), id("other"));
        windowed
            .boards
            .apply(
                &s1,
                &other,
                crate::boards::document("Other", Vec::new(), None),
                false,
            )
            .unwrap();
        windowed.tabs.put(&s1, &other, "Other", 1);
        assert!(windowed.tabs.show(&s1, &other));
        let (passes, shapes) = windowed.window_frame(pixels, Vec::new());
        assert_eq!(passes, 2, "the person's zoom back in the same frame");
        assert_eq!(windowed.ctx.zoom_factor(), 1.0);
        let words = words_of(&shapes);
        assert!(words.iter().any(|word| word == "Other"), "{words:?}");
        assert!(
            words.iter().any(|word| word.starts_with("No items yet")),
            "{words:?}"
        );
        assert!(
            !words
                .iter()
                .any(|word| word == "Full view" || word == "Board"),
            "no tab bar: {words:?}"
        );

        // The board it shows goes: the full view ends, and the tabs come back.
        windowed.boards.remove(&s1, &other).unwrap();
        windowed.tabs.remove(&s1, &other);
        let (_, shapes) = windowed.window_frame(pixels, Vec::new());
        assert!(!windowed.tabs.full());
        assert!(words_of(&shapes).iter().any(|word| word == "Full view"));
    }

    /// A deck and a board without a sized page in the full view, drawn to pictures for a person to look at in the
    /// directory `CANVAS_EXPORT` names (canvas #52): the deck's page in a wide and in a tall window, with the panel of
    /// notes open, each in the dark and the light theme, and in the normal view with the button; and a board without a
    /// sized page filling the window. Run
    /// it by hand: `CANVAS_EXPORT=$PWD/exports/52b cargo test -p symbios-canvas --bin symbios-canvas -- --ignored
    /// full_view_painted`.
    #[test]
    #[ignore = "draws pictures for a person to look at, by hand"]
    fn the_full_view_painted_shows_the_page_letterboxed_in_a_wide_and_a_tall_window() {
        let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(std::path::PathBuf::from) else {
            panic!("CANVAS_EXPORT names the directory the pictures go to");
        };
        std::fs::create_dir_all(&dir).unwrap();
        let page = |text: &str| json!({"kind": "markdown", "markdown": text});
        let mut windowed = Windowed::applied(
            crate::control::tests::TestDir::new("ui-full-painted"),
            json!({
                "items": [
                    {"id": "count", "content": page("1 / 2")},
                    {"id": "first", "content": page(
                        "# The full view\n\nA deck's page alone, laid out at 1280 by 720 points and scaled to fit \
                         the window.\n\n- letterboxed and centred\n- at the window's zoom, so the words stay sharp\n\
                         - Escape leaves, F6 shows the notes"
                    )},
                    {"id": "second", "content": page("# The second page")},
                    {"id": "aside", "content": page("An item the layout leaves out")}
                ],
                "layout": {"column": [
                    {"item": "count"},
                    {"pages": [{"item": "first"}, {"item": "second"}], "page": "slide", "id": "deck",
                     "size": [1280, 720]}
                ]},
                "state": {"slide": 0}
            }),
        );
        notes::write(
            Source::Person,
            &id("s1"),
            &id("board"),
            (
                "Larger words on this page?".into(),
                crate::notes::Spot::default(),
            ),
            &mut windowed.boards,
            &mut windowed.events,
        )
        .unwrap();
        painted(
            &mut windowed,
            egui::Theme::Dark,
            1.0,
            egui::vec2(1000.0, 640.0),
        )
        .save(dir.join("deck-normal-view.png"))
        .unwrap();
        windowed.tabs.set_full(true);
        // Each theme: the letterbox darker than the page, and a line round the page.
        for (theme, suffix) in [(egui::Theme::Dark, ""), (egui::Theme::Light, "-light")] {
            windowed.panel.open = false;
            for (name, size) in [
                ("deck-wide", egui::vec2(1600.0, 600.0)),
                ("deck-tall", egui::vec2(600.0, 900.0)),
            ] {
                painted(&mut windowed, theme, 1.0, size)
                    .save(dir.join(format!("{name}{suffix}.png")))
                    .unwrap();
            }
            windowed.panel.open = true;
            painted(&mut windowed, theme, 1.0, egui::vec2(1600.0, 900.0))
                .save(dir.join(format!("deck-notes-open{suffix}.png")))
                .unwrap();
        }

        let mut board = Windowed::applied(
            crate::control::tests::TestDir::new("ui-full-painted-board"),
            json!({
                "items": [
                    {"id": "intro", "title": "Where we are", "content": page(
                        "A board without a sized page fills the window as the normal view draws it, heading and \
                         all, at the person's zoom."
                    )},
                    {"id": "go", "content": {"kind": "button", "label": "Go"}, "do": [{"send": "went"}]}
                ]
            }),
        );
        board.tabs.set_full(true);
        painted(
            &mut board,
            egui::Theme::Dark,
            1.0,
            egui::vec2(1000.0, 640.0),
        )
        .save(dir.join("board-full.png"))
        .unwrap();
    }

    /// The window of a board with a chat whose sounds play on `silent`, and whose settings file is `file` (canvas #31).
    fn chiming(name: &str, silent: &crate::sound::Silent, file: &std::path::Path) -> Windowed {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new(name),
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            (json!({}), json!({})),
        );
        windowed.boards.sounds = crate::sound::Sounds::new(
            Box::new(silent.clone()),
            symbios_canvas_protocol::SoundSettings::BoardByBoard,
        );
        windowed.boards.sounds.chimes = chimes::Chimes::new(&[], Some(file.to_owned()));
        windowed
    }

    /// The rects of the words `words` in `drawn`, top first.
    fn all_of(drawn: &[(String, egui::Rect)], words: &str) -> Vec<egui::Rect> {
        let mut found: Vec<egui::Rect> = drawn
            .iter()
            .filter(|(text, _)| text == words)
            .map(|(_, rect)| *rect)
            .collect();
        found.sort_by(|a, b| a.top().total_cmp(&b.top()));
        found
    }

    #[test]
    fn the_chimes_menu_turns_each_kind_on_and_off_in_the_settings_file_and_plays_each_even_while_off()
     {
        use symbios_canvas_protocol::ChimeKind;
        let config = crate::control::tests::TestDir::new("ui-chimes-config");
        let file = config.join("symbios-canvas").join("settings.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{"sound": "allowed", "theme": "dark"}"#).unwrap();
        let silent = crate::sound::Silent::default();
        let mut windowed = chiming("ui-chimes", &silent, &file);

        // The button at the right end of the tab bar, left of "Full view" and right of the notes' toggle.
        let drawn = windowed.pass(Vec::new());
        let at = |words: &str| all_of(&drawn, words)[0];
        assert!(at("Chimes").right() < at("Full view").left());
        assert!(at("Chimes").left() > at("Notes (0)").right());
        assert!(all_of(&drawn, "A new board").is_empty(), "closed at first");

        windowed.click_words("Chimes");
        windowed.pass(Vec::new());
        let open = windowed.pass(Vec::new());
        let words: Vec<&str> = ChimeKind::ALL.iter().map(|kind| kind.words()).collect();
        for words in &words {
            assert_eq!(all_of(&open, words).len(), 1, "{words}: {open:?}");
        }
        let plays = all_of(&open, "Play");
        assert_eq!(plays.len(), 3, "a Play beside each box: {open:?}");
        for (play, words) in plays.iter().zip(&words) {
            let label = all_of(&open, words)[0];
            assert!(
                (play.center().y - label.center().y).abs() < 4.0 && play.left() > label.right(),
                "{words}: beside it"
            );
        }

        // A box turned on: at once, and in the file, which keeps its other keys; the menu stays open.
        windowed.click_words("A line in a chat");
        assert_eq!(windowed.boards.sounds.chimes.on(), [ChimeKind::Chat]);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"sound": "allowed", "theme": "dark", "chimes": ["chat"]})
        );
        windowed.click_words("A new board");
        windowed.click_words("A line in a chat");
        assert_eq!(windowed.boards.sounds.chimes.on(), [ChimeKind::Board]);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(written["chimes"], json!(["board"]));
        assert_eq!(chimes::read_chimes(&file).0, [ChimeKind::Board]);

        // Play plays the chime, `show` while it is off, as the person's: no agent's chime is counted.
        let open = windowed.pass(Vec::new());
        windowed.click_at(all_of(&open, "Play")[1].center());
        let heard: Vec<_> = silent.heard().into_iter().map(|heard| heard.what).collect();
        assert_eq!(heard, [crate::sound::Played::Chime(ChimeKind::Show)]);
        assert_eq!(windowed.boards.sounds.status().chimes.unwrap().played, 0);

        // A file that does not read is left alone, and the menu says why; the change holds.
        std::fs::write(&file, "{").unwrap();
        windowed.click_words("A board brought to you");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
        assert_eq!(
            windowed.boards.sounds.chimes.on(),
            [ChimeKind::Board, ChimeKind::Show]
        );
        let open = windowed.pass(Vec::new());
        assert!(
            open.iter()
                .any(|(text, _)| text.contains(chimes::Reason::NotAnObject.words())),
            "{open:?}"
        );
        assert!(
            windowed
                .boards
                .sounds
                .chimes
                .unwritten()
                .is_some_and(|why| why.full.contains("is not JSON")),
            "the whole reason, for the log and the hover"
        );

        // A click aside closes it.
        windowed.click_at(egui::pos2(500.0, 650.0));
        let closed = windowed.pass(Vec::new());
        assert!(all_of(&closed, "A new board").is_empty(), "{closed:?}");
        assert_eq!(silent.heard().len(), 1, "the boxes play nothing");
    }

    #[test]
    fn a_window_with_no_board_shows_the_chimes_menu_and_a_key_typed_in_a_field_passes_chimes_over()
    {
        use symbios_canvas_protocol::ChimeKind;
        let config = crate::control::tests::TestDir::new("ui-chimes-typing-config");
        let file = config.join("settings.json");
        let silent = crate::sound::Silent::default();
        let mut windowed = chiming("ui-chimes-typing", &silent, &file);
        windowed.boards.sounds.chimes = chimes::Chimes::new(&[ChimeKind::Chat], Some(file));

        // Typing in the feed's field: a chime asked for now is passed over, and one two seconds later is not.
        windowed.pass(Vec::new());
        let field = windowed.ctx.read_response(chat_field()).unwrap().rect;
        windowed.click_at(field.center());
        windowed.pass(vec![egui::Event::Text("Wai".into())]);
        windowed.boards.sounds.chimes.ask(ChimeKind::Chat, false);
        assert_eq!(
            windowed
                .boards
                .sounds
                .chimes
                .take(std::time::Instant::now()),
            None
        );
        windowed.boards.sounds.chimes.ask(ChimeKind::Chat, false);
        assert_eq!(
            windowed
                .boards
                .sounds
                .chimes
                .take(std::time::Instant::now() + chimes::TYPING_SPAN),
            Some(ChimeKind::Chat)
        );
        let counted = windowed.boards.sounds.status().chimes.unwrap();
        assert_eq!((counted.played, counted.passed_over), (1, 1));

        // No board: the menu alone at the top, at the right, and the words in the middle.
        let (s1, board) = (id("s1"), id("board"));
        windowed.boards.remove(&s1, &board).unwrap();
        windowed.tabs.remove(&s1, &board);
        let drawn = windowed.pass(Vec::new());
        let chimes = all_of(&drawn, "Chimes");
        assert_eq!(chimes.len(), 1, "{drawn:?}");
        assert!(
            chimes[0].right() > 900.0 && chimes[0].top() < 30.0,
            "{chimes:?}"
        );
        assert!(
            drawn
                .iter()
                .any(|(text, _)| text.starts_with("No boards yet")),
            "{drawn:?}"
        );
        windowed.click_words("Chimes");
        windowed.pass(Vec::new());
        let open = windowed.pass(Vec::new());
        assert_eq!(all_of(&open, "Play").len(), 3, "{open:?}");
    }

    #[test]
    fn while_the_chimes_menu_is_open_the_boards_keys_do_not_run_and_the_escape_that_closes_it_sends_nothing()
     {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-chimes-escape"),
            json!([{"id": "chat", "content": {"kind": "feed", "chat": true}}]),
            (
                json!({}),
                json!({"Escape": [{"send": "escaped"}], "N": [{"send": "n"}]}),
            ),
        );
        windowed.click_words("Chimes");
        windowed.pass(Vec::new());
        assert!(egui::Popup::is_id_open(&windowed.ctx, chimes::menu_id()));

        // A key pressed in the menu, and the Escape that closes it, do only that.
        windowed.pass(tap(egui::Key::N));
        assert!(egui::Popup::is_id_open(&windowed.ctx, chimes::menu_id()));
        windowed.pass(tap(egui::Key::Escape));
        windowed.pass(Vec::new());
        assert!(
            !egui::Popup::is_id_open(&windowed.ctx, chimes::menu_id()),
            "Escape closes it"
        );
        assert_eq!(sent(&mut windowed), Vec::<String>::new());

        // Closed, the board's keys run again.
        windowed.pass(tap(egui::Key::Escape));
        assert_eq!(sent(&mut windowed), ["escaped"]);
    }

    #[test]
    fn the_chimes_menu_frames_each_play_and_edges_each_box_in_the_light_theme_as_in_the_dark() {
        use symbios_canvas_protocol::ChimeKind;
        let config = crate::control::tests::TestDir::new("ui-chimes-framed-config");
        let silent = crate::sound::Silent::default();
        let mut windowed = chiming("ui-chimes-framed", &silent, &config.join("settings.json"));
        windowed.boards.sounds.chimes = chimes::Chimes::new(&[ChimeKind::Board], None);
        // Apart by at least this much in each of red, green and blue: clearly seen.
        let apart = |a: egui::Color32, b: egui::Color32| {
            [(a.r(), b.r()), (a.g(), b.g()), (a.b(), b.b())]
                .iter()
                .all(|(a, b)| a.abs_diff(*b) >= 50)
        };
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            windowed.ctx.set_theme(theme);
            if !egui::Popup::is_id_open(&windowed.ctx, chimes::menu_id()) {
                windowed.click_words("Chimes");
            }
            // Past the fade with which it opens.
            for _ in 0..30 {
                windowed.pass(Vec::new());
            }
            let shapes = windowed.shapes(Vec::new());
            let drawn = texts(&shapes);
            let ground = windowed.ctx.global_style().visuals.window_fill;
            let rects: Vec<&egui::epaint::RectShape> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => Some(rect),
                    _ => None,
                })
                .collect();

            // Each Play is a button: a fill of its own, and an edge.
            let plays = all_of(&drawn, "Play");
            assert_eq!(plays.len(), 3, "{theme:?}: {drawn:?}");
            for play in plays {
                let frame = rects
                    .iter()
                    .find(|rect| rect.rect.contains_rect(play) && rect.rect.width() < 80.0)
                    .unwrap_or_else(|| panic!("{theme:?}: a frame round Play at {play:?}"));
                assert!(
                    frame.fill.a() == 255 && frame.fill != ground,
                    "{theme:?}: {frame:?}"
                );
                assert!(
                    frame.stroke.width >= 1.0 && apart(frame.stroke.color, ground),
                    "{theme:?}: {frame:?}"
                );
            }

            // An unticked box has an edge that stands out from the menu's ground.
            let label = all_of(&drawn, ChimeKind::Show.words())[0];
            let boxed = rects
                .iter()
                .find(|rect| {
                    rect.rect.width() < 24.0
                        && rect.rect.right() <= label.left()
                        && rect.rect.right() > label.left() - 16.0
                        && (rect.rect.center().y - label.center().y).abs() < 4.0
                })
                .unwrap_or_else(|| panic!("{theme:?}: the box left of its words"));
            assert!(
                boxed.stroke.width >= 1.0 && apart(boxed.stroke.color, ground),
                "{theme:?}: {boxed:?} on {ground:?}"
            );
        }
    }

    /// The board of a question with two answers in a row, as `canvas ask` makes it, its Yes picked and so marked,
    /// drawn to pictures in the dark and the light theme for a person to look at in the directory `CANVAS_EXPORT`
    /// names (canvas #59): the frame goes round the Yes button, not round its half of the row. Run it by hand:
    /// `CANVAS_EXPORT=$PWD/exports/59 cargo test -p symbios-canvas --bin symbios-canvas -- --ignored answer_painted`.
    #[test]
    #[ignore = "draws pictures for a person to look at, by hand"]
    fn the_marked_answer_painted() {
        let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(std::path::PathBuf::from) else {
            panic!("CANVAS_EXPORT names the directory the pictures go to");
        };
        std::fs::create_dir_all(&dir).unwrap();
        let choice = |index: u32, label: &str, value: &str| {
            json!({
                "id": format!("choice-{index}"),
                "content": {"kind": "button", "label": label},
                "do": [{"set": {"answer": value}}, {"send": "answer", "values": ["answer"]}],
                "live": {"mark": {"eq": [{"value": "answer"}, value]}}
            })
        };
        let mut windowed = Windowed::applied(
            crate::control::tests::TestDir::new("ui-marked-answer"),
            json!({
                "items": [
                    {"id": "question", "content": {"kind": "markdown",
                        "markdown": "## Did a chime of three rising notes sound just now? ##"}},
                    choice(1, "Yes", "yes"),
                    choice(2, "No", "no")
                ],
                "layout": {"column": [{"item": "question"}, {"row": [{"item": "choice-1"}, {"item": "choice-2"}]}]},
                "state": {"answer": "yes"}
            }),
        );
        for (name, theme) in [
            ("answer-marked-dark.png", egui::Theme::Dark),
            ("answer-marked-light.png", egui::Theme::Light),
        ] {
            painted(&mut windowed, theme, 1.0, egui::vec2(700.0, 260.0))
                .save(dir.join(name))
                .unwrap();
        }
    }

    /// The window with the "Chimes" menu open, drawn to pictures in the dark and the light theme for a person to look
    /// at in the directory `CANVAS_EXPORT` names (canvas #31), and again with the warning of a change not saved, as a
    /// read-only settings file leaves it. Run it by hand: `CANVAS_EXPORT=$PWD/exports/31 cargo
    /// test -p symbios-canvas --bin symbios-canvas -- --ignored chimes_menu_painted`.
    #[test]
    #[ignore = "draws pictures for a person to look at, by hand"]
    fn the_chimes_menu_painted_open() {
        use symbios_canvas_protocol::ChimeKind;
        let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(std::path::PathBuf::from) else {
            panic!("CANVAS_EXPORT names the directory the pictures go to");
        };
        std::fs::create_dir_all(&dir).unwrap();
        let config = crate::control::tests::TestDir::new("ui-chimes-painted-config");
        let silent = crate::sound::Silent::default();
        let mut windowed = chiming("ui-chimes-painted", &silent, &config.join("settings.json"));
        windowed.boards.sounds.chimes = chimes::Chimes::new(
            &[ChimeKind::Board, ChimeKind::Chat],
            Some(config.join("settings.json")),
        );
        for (name, theme) in [
            ("chimes-menu-dark.png", egui::Theme::Dark),
            ("chimes-menu-light.png", egui::Theme::Light),
        ] {
            painted_open(
                &mut windowed,
                theme,
                1.0,
                egui::vec2(1000.0, 400.0),
                Some(chimes::menu_id()),
            )
            .save(dir.join(name))
            .unwrap();
        }
        // A read-only settings file: the change holds, and the menu says it was not saved.
        use std::os::unix::fs::PermissionsExt as _;
        let file = config.join("settings.json");
        std::fs::write(&file, r#"{"chimes": ["board", "chat"]}"#).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        windowed.boards.sounds.chimes.turn(ChimeKind::Show, true);
        assert_eq!(
            windowed
                .boards
                .sounds
                .chimes
                .unwritten()
                .map(|why| why.reason),
            Some(chimes::Reason::ReadOnly)
        );
        for (name, theme) in [
            ("chimes-warning-dark.png", egui::Theme::Dark),
            ("chimes-warning-light.png", egui::Theme::Light),
        ] {
            painted_open(
                &mut windowed,
                theme,
                1.0,
                egui::vec2(1000.0, 400.0),
                Some(chimes::menu_id()),
            )
            .save(dir.join(name))
            .unwrap();
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    impl Windowed {
        /// The menu of the tab of the session whose pulldown's button reads `session`, opened as the person opens it,
        /// the session's only tab: a click on the button, which opens the pulldown, and one on the "…" at the end of
        /// the tab's line (canvas #94). The words the pass before the second click drew, with the pulldown open.
        fn open_tab_menu(&mut self, session: &str) -> Vec<(String, egui::Rect)> {
            self.click_words(session);
            let open = self.pass(Vec::new());
            self.click_words("…");
            open
        }
    }

    #[test]
    fn a_tabs_menu_archives_and_deletes_its_board_once_the_person_says_yes_and_the_boards_menu_brings_one_back()
     {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-curation"),
            json!([]),
            (json!({}), json!({})),
        );
        let (s1, board) = (id("s1"), id("board"));
        // The button of the tab's session (canvas #94).
        let session = "s1 \u{23f7}";
        let kinds = |windowed: &mut Windowed| -> Vec<(By, EventKind)> {
            windowed
                .events()
                .into_iter()
                .map(|event| (event.by, event.what))
                .collect()
        };

        windowed.open_tab_menu(session);
        windowed.click_words("Pin");
        let pinned = windowed.boards.find(&s1, &board).unwrap().shelf.pinned;
        let closed = windowed.pass(Vec::new());
        let pin_drawn = windowed.open_tab_menu(session);
        windowed.click_words("Archive");
        let archived = windowed.boards.find(&s1, &board).unwrap().shelf.archived;
        let tabs_archived = windowed.tabs.tabs().len();
        let after_archive = kinds(&mut windowed);
        windowed.click_words("Boards (1 archived)");
        windowed.click_words("Board  (s1)");
        let back = !windowed.boards.find(&s1, &board).unwrap().shelf.archived;
        let tabs_back = windowed.tabs.tabs().len();
        windowed.open_tab_menu(session);
        windowed.click_words("Delete...");
        windowed.click_words("Keep");
        let kept = windowed.boards.find(&s1, &board).is_some();
        windowed.open_tab_menu(session);
        windowed.click_words("Delete...");
        let asked = windowed.boards.find(&s1, &board).is_some();
        windowed.click_words("Delete");

        assert!(pinned, "a pin is no event");
        assert!(
            closed.iter().all(|(text, _)| text != "…" && text != "Pin"),
            "a pick in the tab's menu closes it and the pulldown: {closed:?}"
        );
        assert!(
            pin_drawn.iter().any(|(text, _)| text == "\u{1f4cc} Board"),
            "{pin_drawn:?}"
        );
        assert!(
            archived && tabs_archived == 0,
            "an archived board has no tab"
        );
        assert_eq!(after_archive, [(By::Person, EventKind::Archived {})]);
        assert!(back && tabs_back == 1, "brought back, with its tab");
        assert!(
            kept && asked,
            "nothing is deleted before the person says yes"
        );
        assert!(windowed.boards.find(&s1, &board).is_none());
        assert!(windowed.tabs.tabs().is_empty());
        assert_eq!(
            kinds(&mut windowed),
            [
                (By::Person, EventKind::Archived {}),
                (By::Person, EventKind::Removed {})
            ],
            "a board brought back is no event"
        );
    }

    /// Whether `shapes` hold a tab's mark ([`mark`]) at the top right of the words `words` drawn in them: a dot whose
    /// centre lies at the right edge of their button, in its padding past their end, above their middle.
    fn marked_at(shapes: &[egui::epaint::ClippedShape], words: &str) -> bool {
        let drawn = texts(shapes);
        let (_, rect) = drawn
            .iter()
            .find(|(text, _)| text == words)
            .unwrap_or_else(|| panic!("`{words}` is drawn: {drawn:?}"));
        shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Circle(dot) => {
                (dot.radius - 3.5).abs() < 0.01
                    && (rect.right()..=rect.right() + 6.0).contains(&dot.center.x)
                    && (rect.top() - 4.0..=rect.center().y).contains(&dot.center.y)
            }
            _ => false,
        })
    }

    /// The window of [`Windowed::new`], `s1`'s `board` in front and seen, with two boards more, `s2`'s `other` and
    /// `s1`'s `more`, kept from the canvas's last run and so unmarked. Its menus show as they stand once open, not
    /// part way through the fade with which they open, so that what they draw is in egui's own colours.
    fn two_sessions(name: &str) -> Windowed {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new(name),
            json!([]),
            (json!({}), json!({})),
        );
        windowed
            .ctx
            .all_styles_mut(|style| style.animation_time = 0.0);
        for (session, board, title) in [("s2", "other", "Other"), ("s1", "more", "More")] {
            let (session, board) = (id(session), id(board));
            windowed
                .boards
                .apply(
                    &session,
                    &board,
                    crate::boards::document(title, Vec::new(), None),
                    false,
                )
                .unwrap();
            windowed.tabs.restore(&session, &board, title, 1);
        }
        windowed.tabs.look();
        windowed
    }

    /// Where the words `words` are drawn in `drawn`, the first place.
    fn drawn_at(drawn: &[(String, egui::Rect)], words: &str) -> Option<egui::Rect> {
        drawn
            .iter()
            .find(|(text, _)| text == words)
            .map(|(_, rect)| *rect)
    }

    /// Where `drawn` holds the "…" of a tab's menu ([`curation::tab_menu`]), top to bottom.
    fn menus_in(drawn: &[(String, egui::Rect)]) -> Vec<egui::Rect> {
        drawn
            .iter()
            .filter(|(text, _)| text == "…")
            .map(|(_, rect)| *rect)
            .collect()
    }

    /// Whether the words `words` are drawn selected in `shapes`, on `fill`, the fill egui gives a selected button: at
    /// their last place, as a pulldown draws over the page, whose heading may hold the same words.
    fn selected_at(
        shapes: &[egui::epaint::ClippedShape],
        words: &str,
        fill: egui::Color32,
    ) -> bool {
        let drawn = texts(shapes);
        let (_, rect) = drawn
            .iter()
            .rev()
            .find(|(text, _)| text == words)
            .unwrap_or_else(|| panic!("`{words}` is drawn: {drawn:?}"));
        shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Rect(back) => back.fill == fill && back.rect.contains(rect.center()),
            _ => false,
        })
    }

    /// The board in front in `windowed`, as `session/board`.
    fn front_of(windowed: &Windowed) -> Option<String> {
        windowed
            .tabs
            .front_tab()
            .map(|tab| format!("{}/{}", tab.session, tab.board))
    }

    #[test]
    fn the_tab_bar_holds_a_pulldown_per_session_whose_lines_bring_their_boards_to_the_front() {
        let mut windowed = two_sessions("ui-sessions");
        let (s1, s2) = ("s1 \u{23f7}", "s2 \u{23f7}");
        let fill = windowed.ctx.global_style().visuals.selection.bg_fill;

        // Closed: a button for each session, in the order of its first tab, the one of the board in front selected,
        // and no tab's line.
        let closed = windowed.shapes(Vec::new());
        let words = texts(&closed);
        let (first, second) = (drawn_at(&words, s1), drawn_at(&words, s2));
        assert!(
            first.zip(second).is_some_and(|(a, b)| a.left() < b.left()),
            "{words:?}"
        );
        assert!(selected_at(&closed, s1, fill) && !selected_at(&closed, s2, fill));
        assert!(drawn_at(&words, "More").is_none() && drawn_at(&words, "Other").is_none());
        assert!(menus_in(&words).is_empty());

        // Open: the session's tabs alone, in their order, each a line with its menu at its end, the board in front
        // selected.
        windowed.click_words(s1);
        let open = windowed.shapes(Vec::new());
        let words = texts(&open);
        let ends = menus_in(&words);
        let more = drawn_at(&words, "More").expect("s1's second tab is listed");
        assert_eq!(ends.len(), 2, "{words:?}");
        assert!(ends[0].center().y < ends[1].center().y, "{ends:?}");
        assert!(
            (more.center().y - ends[1].center().y).abs() < 2.0,
            "{more:?} {ends:?}"
        );
        assert!(ends[1].left() > more.right(), "the menu at the line's end");
        assert!(
            drawn_at(&words, "Other").is_none(),
            "s2's tab is not in s1's list"
        );
        assert!(selected_at(&open, "Board", fill) && !selected_at(&open, "More", fill));

        // A click on a line brings its board to the front, as the person's look, and closes the list.
        windowed.click_words("More");
        assert_eq!(front_of(&windowed).as_deref(), Some("s1/more"));
        assert!(
            menus_in(&windowed.pass(Vec::new())).is_empty(),
            "the list closed"
        );
        windowed.click_words(s2);
        windowed.click_words("Other");
        assert_eq!(front_of(&windowed).as_deref(), Some("s2/other"));
        let moved = windowed.shapes(Vec::new());
        assert!(selected_at(&moved, s2, fill) && !selected_at(&moved, s1, fill));

        // A pick in the menu of a tab of the first session, which the bar draws before the second, is taken.
        windowed.click_words(s1);
        let ends = menus_in(&windowed.pass(Vec::new()));
        windowed.click_at(ends[1].center());
        windowed.click_words("Pin");
        let more = windowed.boards.find(&id("s1"), &id("more")).unwrap();
        assert!(more.shelf.pinned, "More, s1's second tab, is pinned");
    }

    #[test]
    fn a_marked_tab_marks_its_sessions_pulldown_closed_and_its_line_open_until_the_person_picks_it()
    {
        let mut windowed = two_sessions("ui-sessions-marked");
        let (s1, s2) = ("s1 \u{23f7}", "s2 \u{23f7}");
        windowed.click_words(s2);
        windowed.click_words("Other");
        let unmarked = windowed.shapes(Vec::new());

        // An agent changes `s1`'s `more`, not in front and not its session's first tab.
        windowed.tabs.put(&id("s1"), &id("more"), "More", 2);
        let closed = windowed.shapes(Vec::new());
        windowed.click_words(s1);
        let open = windowed.shapes(Vec::new());
        windowed.click_words("More");
        let seen = windowed.shapes(Vec::new());

        assert!(!marked_at(&unmarked, s1) && !marked_at(&unmarked, s2));
        assert!(
            marked_at(&closed, s1) && !marked_at(&closed, s2),
            "the mark shows on the closed pulldown of its session alone"
        );
        assert!(marked_at(&open, "More") && !marked_at(&open, "Board"));
        assert!(!marked_at(&seen, s1), "picked, the tab is seen");
        assert_eq!(front_of(&windowed).as_deref(), Some("s1/more"));
    }

    #[test]
    fn an_open_pulldown_and_a_tabs_open_menu_stay_with_their_session_and_board_as_tabs_come_and_go()
    {
        let mut windowed = two_sessions("ui-sessions-moving");
        assert!(windowed.tabs.pick_board(&id("s2"), &id("other")));
        windowed.click_words("s1 \u{23f7}");
        let ends = menus_in(&windowed.pass(Vec::new()));
        windowed.click_at(ends[1].center());
        // The pointer leaves the menus for the page, as egui closes a menu in a menu while the pointer rests on another
        // line of the list, which the tabs that move would bring under it.
        let before = windowed.pass(vec![egui::Event::PointerMoved(egui::pos2(600.0, 400.0))]);

        // An agent removes `s1`'s first tab: `s2` comes first in the bar, and `More` first in `s1`'s list.
        assert!(windowed.tabs.remove(&id("s1"), &id("board")));
        let after = windowed.pass(Vec::new());

        let count = |drawn: &[(String, egui::Rect)], words: &str| {
            drawn.iter().filter(|(text, _)| text == words).count()
        };
        assert!(
            drawn_at(&before, "History").is_some(),
            "More's menu is open"
        );
        assert!(
            drawn_at(&after, "History").is_some() && count(&after, "More") == 2,
            "the menu stays More's, its line and its heading: {after:?}"
        );
        assert!(
            drawn_at(&after, "Other").is_some() && count(&after, "Other") == 1,
            "s1's list stays open, not s2's: Other only as the page's heading: {after:?}"
        );
    }

    #[test]
    fn a_session_of_more_boards_than_the_window_holds_scrolls_its_list_so_that_each_stays_in_reach()
    {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-sessions-long"),
            json!([]),
            (json!({}), json!({})),
        );
        let s1 = id("s1");
        for n in 1..=40 {
            let (board, title) = (id(&format!("b{n}")), format!("Board {n}"));
            windowed
                .boards
                .apply(
                    &s1,
                    &board,
                    crate::boards::document(&title, Vec::new(), None),
                    false,
                )
                .unwrap();
            windowed.tabs.restore(&s1, &board, &title, 1);
        }
        let pixels = egui::vec2(1000.0, 400.0);
        // Whether the words are drawn whole inside the window and their clip, where the person sees them.
        let seen = |shapes: &[egui::epaint::ClippedShape], words: &str| {
            shapes.iter().any(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == words => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    clipped.clip_rect.contains_rect(rect)
                        && egui::Rect::from_min_size(egui::Pos2::ZERO, pixels).contains_rect(rect)
                }
                _ => false,
            })
        };
        windowed.click_words_in(pixels, "s1 \u{23f7}");
        let (_, open) = windowed.window_frame(pixels, Vec::new());
        assert!(seen(&open, "Board 1") && !seen(&open, "Board 40"));

        // The wheel over the list scrolls it, and the last board comes into reach.
        let over = drawn_at(&texts(&open), "Board 2").unwrap().center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -5000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        windowed.window_frame(pixels, vec![egui::Event::PointerMoved(over), wheel]);
        for _ in 0..60 {
            windowed.window_frame(pixels, Vec::new());
        }
        let (_, scrolled) = windowed.window_frame(pixels, Vec::new());
        assert!(seen(&scrolled, "Board 40"), "{:?}", texts(&scrolled));
        windowed.click_words_in(pixels, "Board 40");
        assert_eq!(front_of(&windowed).as_deref(), Some("s1/b40"));
    }

    /// The tab bar of two sessions with boards as the owner's canvas holds them (canvas #94), a board pinned and one
    /// marked, drawn to pictures in the dark and the light theme for a person to look at in the directory
    /// `CANVAS_EXPORT` names: closed, and with the second session's pulldown open. Run it by hand:
    /// `CANVAS_EXPORT=$PWD/exports/94 cargo test -p symbios-canvas --bin symbios-canvas -- --ignored
    /// tab_bar_painted`.
    #[test]
    #[ignore = "draws pictures for a person to look at, by hand"]
    fn the_tab_bar_painted_closed_and_with_a_session_open() {
        let Some(dir) = std::env::var_os("CANVAS_EXPORT").map(std::path::PathBuf::from) else {
            panic!("CANVAS_EXPORT names the directory the pictures go to");
        };
        std::fs::create_dir_all(&dir).unwrap();
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-tab-bar-painted"),
            json!([]),
            (json!({}), json!({})),
        );
        windowed.boards.remove(&id("s1"), &id("board")).unwrap();
        windowed.tabs = Tabs::default();
        let (hub, guitar) = (id("hub"), id("guitar"));
        for (session, board, title) in [
            (&hub, "milestones", "Canvas milestones"),
            (&hub, "chat", "Chat with Claude"),
            (&hub, "architecture", "Architecture"),
            (&guitar, "beginner", "Beginner progressions"),
            (&guitar, "intermediate", "Intermediate progressions"),
            (&guitar, "song", "A song"),
            (&guitar, "another", "Another song"),
        ] {
            let board = id(board);
            windowed
                .boards
                .apply(
                    session,
                    &board,
                    crate::boards::document(title, Vec::new(), None),
                    false,
                )
                .unwrap();
            windowed.tabs.restore(session, &board, title, 1);
        }
        windowed.boards.pin(&guitar, &id("song"), true).unwrap();
        windowed
            .tabs
            .put(&guitar, &id("another"), "Another song", 2);
        for (name, theme, open) in [
            ("tab-bar-dark.png", egui::Theme::Dark, None),
            ("tab-bar-light.png", egui::Theme::Light, None),
            (
                "tab-bar-open-dark.png",
                egui::Theme::Dark,
                Some(session_menu_id(&guitar)),
            ),
            (
                "tab-bar-open-light.png",
                egui::Theme::Light,
                Some(session_menu_id(&guitar)),
            ),
        ] {
            painted_open(&mut windowed, theme, 1.0, egui::vec2(1000.0, 300.0), open)
                .save(dir.join(name))
                .unwrap();
        }
    }

    /// The pointer pressed at `from`, dragged to `to` and let go there, over frames as a person's drag comes.
    fn drag(windowed: &mut Windowed, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        windowed.copies(vec![egui::Event::PointerMoved(from)]);
        windowed.copies(vec![button(from, true)]);
        for step in 1..=4 {
            windowed.copies(vec![egui::Event::PointerMoved(
                from + (to - from) * (step as f32 / 4.0),
            )]);
        }
        windowed.copies(vec![button(to, false)]);
    }

    /// Ctrl held and `pressed` pressed, and then let go, with Ctrl as the window gives it: egui's `command` as well,
    /// where Ctrl is the key of commands.
    fn with_ctrl(pressed: egui::Key) -> [Vec<egui::Event>; 2] {
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        [
            vec![key(pressed, true, ctrl, false)],
            vec![key(pressed, false, ctrl, false)],
        ]
    }

    #[test]
    fn ctrl_c_copies_the_words_marked_on_a_board_and_runs_no_binding_a_board_kept_of_it() {
        let words = "kquitapp6 plasmashell";
        let mut windowed = Windowed::applied(
            crate::control::tests::TestDir::new("ui-copy-words"),
            json!({
                "items": [{"id": "command", "content": {"kind": "markdown", "markdown": words}}],
                "state": {"canvas": 0, "plain": 0},
                // Bindings as a board kept from before the keys became the canvas's may hold them.
                "keys": {
                    "Ctrl+C": [{"step": "canvas"}],
                    "Ctrl+X": [{"step": "canvas"}],
                    "C": [{"step": "plain"}]
                }
            }),
        );
        let (drawn, _) = windowed.copies(Vec::new());
        let (_, rect) = drawn
            .iter()
            .find(|(text, _)| text == words)
            .unwrap_or_else(|| panic!("`{words}` is drawn: {drawn:?}"));
        let [press, release] = with_ctrl(egui::Key::C);
        // With no words marked, Ctrl+C copies nothing.
        assert_eq!(windowed.copies(press.clone()).1, None);
        windowed.copies(release.clone());

        // Marked from the first letter's left edge to the last one's right edge, the whole of them is copied, once
        // for the press.
        drag(
            &mut windowed,
            rect.left_center() + egui::vec2(1.0, 0.0),
            rect.right_center() - egui::vec2(1.0, 0.0),
        );
        assert_eq!(
            windowed.copies(Vec::new()).1,
            None,
            "marking copies nothing"
        );
        assert_eq!(windowed.copies(press.clone()).1.as_deref(), Some(words));
        assert_eq!(windowed.copies(release.clone()).1, None);
        // A part of them: from the middle on.
        drag(
            &mut windowed,
            rect.center(),
            rect.right_center() - egui::vec2(1.0, 0.0),
        );
        let part = windowed.copies(press).1.unwrap();
        assert!(
            !part.is_empty() && part.len() < words.len() && words.ends_with(&part),
            "{part}"
        );
        windowed.copies(release);
        // Ctrl+X on marked words of a board copies them as well, as nothing is cut out of what the person cannot
        // change.
        let [press, release] = with_ctrl(egui::Key::X);
        assert_eq!(windowed.copies(press).1, Some(part));
        windowed.copies(release);

        // Neither ran the binding the board kept of it, and C alone is the board's still.
        assert_eq!(windowed.value("canvas"), StateValue::Number(0.0));
        windowed.pass(tap(egui::Key::C));
        assert_eq!(windowed.value("plain"), StateValue::Number(1.0));
    }

    #[test]
    fn in_a_field_ctrl_c_copies_what_is_marked_and_ctrl_x_cuts_it_out() {
        let mut windowed = Windowed::new(
            crate::control::tests::TestDir::new("ui-copy-field"),
            json!([{"id": "notes", "content": {"kind": "field", "value": "notes"}}]),
            (json!({"notes": "a draft"}), json!({})),
        );
        let drawn = windowed.pass(Vec::new());
        let (_, rect) = drawn
            .iter()
            .find(|(text, _)| text == "a draft")
            .unwrap_or_else(|| panic!("the field's text is drawn: {drawn:?}"));
        windowed.click_at(rect.center());
        // Ctrl+A marks the whole of the field, as egui has it.
        let [press, release] = with_ctrl(egui::Key::A);
        windowed.pass(press);
        windowed.pass(release);
        let [press, release] = with_ctrl(egui::Key::C);
        assert_eq!(windowed.copies(press).1.as_deref(), Some("a draft"));
        windowed.pass(release);
        assert_eq!(
            windowed.value("notes"),
            StateValue::Text("a draft".into()),
            "a copy leaves the field as it is"
        );
        let [press, release] = with_ctrl(egui::Key::X);
        assert_eq!(windowed.copies(press).1.as_deref(), Some("a draft"));
        windowed.pass(release);
        assert_eq!(windowed.value("notes"), StateValue::Text(String::new()));
    }
}
