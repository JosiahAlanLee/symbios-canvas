//! A board's notes (canvas #19): remarks fixed to the board, to one of its items, to a pixel of an image item, or to
//! a point of a scene item (canvas #23), written by the person in the window, by the stand-in in the person's place,
//! or by the agent of the board's session with `note_add` ([`crate::boards::Boards::add_note`]).
//!
//! A board's notes are kept beside it, in a file of their own in its directory, never in a revision
//! ([`crate::persist::Disk::save_notes`]): a note makes no revision, and a document applied or patched leaves the notes
//! alone, those on an item it drops among them, which show again on an item of that id that comes back. Removing the
//! board removes them. The person's words are theirs: a note of the person's, or of the stand-in's, reaches the agent
//! as a `note` event once it is kept ([`write()`]), and only the person removes it, in the window.
//!
//! The window lists the notes of the board in front in a panel at its right, which a toggle at the right end of the
//! tab bar opens, and the person writes a note there, on the board or on a spot picked on it ([`Panel`]): an item, a
//! pixel of an image, or a point of a 3D view, which the click's ray hits ([`crate::picks`]). On the board, a note at
//! a pixel is a pin over the image, one at a point of a scene a pin over the view where the point shows, and an item's
//! other notes a badge with their count ([`crate::shown`]); a snapshot draws them, but not the panel.

use bevy_egui::egui;
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::{Failure, HeldContent, HeldItem, Id, MAX_NOTES};

use crate::boards::{Boards, Source};
use crate::events::{EventLog, Happened};
use crate::heard::Heard;
use crate::shown::cut;

/// The most characters the panel's line takes: some 4,000 bytes at most, within a note's cap of
/// [`MAX_NOTE_BYTES`](symbios_canvas_protocol::MAX_NOTE_BYTES).
pub const FIELD_CHARS: usize = 1_000;

/// The most characters of an item's title the panel shows to say where a note is.
const PLACE_TITLE_CHARS: usize = 60;

/// The room the panel leaves under its list of notes for the line the person writes and what goes with it, in points.
const WRITING_ROOM: f32 = 150.0;

/// One note, as the canvas keeps it, in memory and on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// Its number on its board: from 1, never given again while the board lasts.
    pub note: u64,
    /// Who wrote it: the person, the stand-in, or the agent of the board's session.
    pub by: Source,
    /// When it was written, in seconds since the Unix epoch, to the millisecond.
    pub time: f64,
    /// The item it is on; none for a note on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Id>,
    /// The pixel of the item's image it is at, in the stored image's pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<[u32; 2]>,
    /// The point of the item's scene it is at, in the space of `node`, or in the scene's own without one (canvas #23).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 3]>,
    /// The node of the item's scene whose space `at` is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<Id>,
    /// The note it answers, whose place it took: an agent's only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<u64>,
    /// What it says.
    pub text: String,
    /// The number of its `note` event in the log of the board's session, for a note of the person's or the
    /// stand-in's, so that the panel says whether the agent was given it (canvas #46); none for an agent's note, and
    /// for a note kept before the canvas kept it, which says neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<u64>,
}

impl Note {
    /// The note as `note_list` answers it.
    pub fn wire(&self) -> symbios_canvas_protocol::Note {
        symbios_canvas_protocol::Note {
            note: self.note,
            by: self.by.by(),
            time: self.time,
            item: self.item.clone(),
            point: self.point,
            at: self.at,
            node: self.node.clone(),
            to: self.to,
            text: self.text.clone(),
        }
    }

    /// Who wrote it, as the window says it to the person.
    pub fn who(&self) -> &'static str {
        match self.by {
            Source::Person => "You",
            Source::StandIn => "Stand-in",
            Source::Agent => "Agent",
            Source::Clock => "Clock",
        }
    }

    /// Where it is.
    pub fn spot(&self) -> Spot {
        Spot {
            item: self.item.clone(),
            point: self.point,
            at: self.at,
            node: self.node.clone(),
        }
    }
}

/// A board's notes, oldest first, and the number the next one takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Notes {
    /// The notes, oldest first.
    pub list: Vec<Note>,
    /// The number the next note takes: one more than every number given, removed ones included.
    pub next: u64,
}

impl Default for Notes {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            next: 1,
        }
    }
}

/// Where a note is, or goes: on the board, on an item, at a pixel of an image item, or at a point of a scene item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spot {
    /// The item; none for the board.
    pub item: Option<Id>,
    /// With an item, an image: the pixel, in the stored image's pixels.
    pub point: Option<[u32; 2]>,
    /// With an item, a scene: the point, in the space of `node`, or in the scene's own without one.
    pub at: Option<[f64; 3]>,
    /// With `at`: the node of the scene whose space it is in.
    pub node: Option<Id>,
}

impl Spot {
    /// On `item`, or on the board for none.
    pub fn on(item: Option<Id>) -> Self {
        Self {
            item,
            ..Self::default()
        }
    }
}

/// Writes a note of `by`, the person in the window or the stand-in in the person's place, with `text` at `spot` on
/// the session's board, and records its `note` event by `by` once the note is kept ([`Boards::add_note`]): a note that
/// is not kept is no event, and fails. The note keeps the number its event takes, as a chat entry does
/// ([`crate::feeds::send`]). Answers the note's number.
pub fn write(
    by: Source,
    session: &Id,
    board: &Id,
    (text, spot): (String, Spot),
    boards: &mut Boards,
    events: &mut EventLog,
) -> Result<u64, Failure> {
    let next = events.next_seq(session);
    let note = boards.add_note_numbered(session, board, by, (text, spot, None), Some(next))?;
    let number = note.note;
    let seq = events.append(
        session,
        board,
        by,
        Happened::Note {
            note: number,
            item: note.item,
            point: note.point,
            at: note.at,
            node: note.node,
            text: note.text,
        },
    );
    debug_assert_eq!(seq, next, "the note keeps the number of its event");
    Ok(number)
}

/// Where a note is, as the panel says it: on the board; on an item, by its title, or by its id when it has none; at a
/// pixel of one, or at a point of a scene, of its node when it names one, saying so when the scene holds that node no
/// more, as the badge that shows such a note says nothing of why; or on an item the board lacks now, by its id, saying
/// so.
pub fn place_words(spot: &Spot, items: &[HeldItem]) -> String {
    let Some(item) = &spot.item else {
        return "on the board".to_owned();
    };
    let held = items.iter().find(|held| held.id == *item);
    let name = match held {
        Some(held) => {
            let title = held
                .title
                .as_deref()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if title.is_empty() {
                item.to_string()
            } else {
                cut(&title, PLACE_TITLE_CHARS).into_owned()
            }
        }
        None => format!("{item} (not on the board now)"),
    };
    match (spot.point, spot.at, &spot.node) {
        (Some([x, y]), ..) => format!("at {x}, {y} on {name}"),
        (None, Some([x, y, z]), Some(node)) => {
            // An item the board lacks says so already, for all it held.
            let gone = if held.is_some_and(|held| !holds_node(held, node)) {
                " (not in the scene now)"
            } else {
                ""
            };
            format!("at {x}, {y}, {z} of {node}{gone} on {name}")
        }
        (None, Some([x, y, z]), None) => format!("at {x}, {y}, {z} on {name}"),
        (None, None, _) => format!("on {name}"),
    }
}

/// Whether `item` is a scene that holds a node of the id `node`, in a group's nodes too.
fn holds_node(item: &HeldItem, node: &Id) -> bool {
    let HeldContent::Scene { nodes, .. } = &item.content else {
        return false;
    };
    let mut holds = false;
    symbios_canvas_protocol::scene::walk_nodes(nodes, &mut |held| {
        holds |= held.id.as_ref() == Some(node);
    });
    holds
}

/// What the person asked for in the panel in a pass, which the window does after it ([`crate::ui::draw`]).
#[derive(Debug, Default, PartialEq)]
pub struct Asked {
    /// A note to write: its text, and where it goes.
    pub write: Option<(String, Spot)>,
    /// A note to remove, by its number: the person removes any.
    pub remove: Option<u64>,
}

/// The window's panel of notes, for the board in front: whether it is open, the line the person writes, where the
/// note goes, and whether the person is picking that spot on the board ([`crate::controls::Controls::picking`]).
#[derive(Debug, Default)]
pub struct Panel {
    /// Whether it is open.
    pub open: bool,
    /// The line the person writes, which only the person fills: nothing else ever puts words in it.
    text: String,
    /// Where the next note goes.
    spot: Spot,
    /// Whether the person is picking the spot on the board.
    picking: bool,
    /// Why the last note could not be written, or removed; none once one is.
    said: Option<String>,
    /// The board the spot is for, by session and id: another board in front starts on the board, not picking.
    board: Option<(Id, Id)>,
}

/// The id of the panel's line, which keeps the keyboard focus from one note to the next.
pub fn field_id() -> egui::Id {
    egui::Id::new("notes field")
}

impl Panel {
    /// Follows the board in front, `front`, by session and id: when another comes to the front, the next note goes on
    /// the board, picking stops, and what the panel said of the board before goes. The line keeps what the person
    /// wrote in it.
    pub fn follow(&mut self, front: Option<(&Id, &Id)>) {
        let now = front.map(|(session, board)| (session.clone(), board.clone()));
        if self.board != now {
            self.board = now;
            self.spot = Spot::default();
            self.picking = false;
            self.said = None;
        }
    }

    /// Whether the person is picking a spot for the next note on the board in front.
    pub fn picking(&self) -> bool {
        self.picking
    }

    /// The person picked `spot` on the board, or clicked a pin or a badge there: the panel opens, the next note goes
    /// there, and picking stops.
    pub fn pick(&mut self, spot: Spot) {
        self.open = true;
        self.spot = spot;
        self.picking = false;
    }

    /// Stops picking, as Esc or a click outside every item does.
    pub fn stop_picking(&mut self) {
        self.picking = false;
    }

    /// The note asked for was written: the line empties, and keeps the keyboard focus.
    pub fn written(&mut self) {
        self.text.clear();
        self.said = None;
    }

    /// Says why what the person asked for could not be done, until a note is written.
    pub fn say(&mut self, why: String) {
        self.said = Some(why);
    }

    /// The toggle at the right end of the tab bar, with `count`, the notes of the board in front: a click opens the
    /// panel, or closes it.
    pub fn toggle(&mut self, ui: &mut egui::Ui, count: usize) {
        let response = ui
            .selectable_label(self.open, format!("Notes ({count})"))
            .on_hover_text("the notes of the board in front: yours, and its agent's");
        if response.clicked() {
            self.flip();
        }
    }

    /// Opens the panel, or closes it, as its toggle and F6 do (canvas #52): closing it stops picking.
    pub fn flip(&mut self) {
        self.open = !self.open;
        if !self.open {
            self.picking = false;
        }
    }

    /// Draws the panel: the board's `notes`, oldest first, each with who wrote it, for a note of the person's or the
    /// stand-in's that keeps the number of its `note` event whether the agent was given it, "sent" or "read", as
    /// `heard` says (canvas #46), where it is among `items`, the note an agent's answers, its words and a button that
    /// removes it; under them, where the next note goes, a button that starts picking a spot for it, and the line the
    /// person writes it in, written with Enter or the Note button. A board that holds [`MAX_NOTES`] takes no more, and
    /// the line says so. No time of day is shown, so that the panel asks for no frame as time passes.
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        (notes, items): (&[Note], &[HeldItem]),
        heard: Option<&Heard>,
    ) -> Asked {
        let mut asked = Asked::default();
        ui.heading("Notes");
        let room = (ui.available_height() - WRITING_ROOM).max(60.0);
        egui::ScrollArea::vertical()
            .id_salt("notes list")
            .max_height(room)
            .auto_shrink([false, true])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if notes.is_empty() {
                    ui.weak("No notes yet. Write one below, on the board or on a spot you pick.");
                }
                for note in notes {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(format!("{}. {}", note.note, note.who()));
                        if let Some(heard) = heard
                            && let Some(event) = note
                                .event
                                .filter(|_| matches!(note.by, Source::Person | Source::StandIn))
                            && let Some(receipt) =
                                heard.receipt(event, &crate::heard::Owned::Note(note.note))
                        {
                            ui.weak(receipt);
                        }
                        ui.weak(place_words(&note.spot(), items));
                        if let Some(to) = note.to {
                            ui.weak(format!("answers note {to}"));
                        }
                        if ui
                            .small_button("Remove")
                            .on_hover_text("removes the note for good")
                            .clicked()
                        {
                            asked.remove = Some(note.note);
                        }
                    });
                    ui.add(egui::Label::new(note.text.trim_end()).wrap());
                    ui.separator();
                }
            });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Next note {}", place_words(&self.spot, items)));
            if self.spot != Spot::default() && ui.small_button("On the board").clicked() {
                self.spot = Spot::default();
            }
        });
        let pick = if self.picking {
            "Picking: click an item, a spot of an image or of a 3D view, or Esc"
        } else {
            "Pick a spot"
        };
        if ui.selectable_label(self.picking, pick).clicked() {
            self.picking = !self.picking;
        }
        let full = notes.len() >= MAX_NOTES;
        if full {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "This board holds {MAX_NOTES} notes, as many as it keeps: remove one to write another."
                ),
            );
        }
        let (field, button) = ui
            .horizontal(|ui| {
                let button_room = 60.0;
                let field = ui.add_enabled(
                    !full,
                    egui::TextEdit::singleline(&mut self.text)
                        .id(field_id())
                        .char_limit(FIELD_CHARS)
                        .hint_text("Write a note")
                        .desired_width((ui.available_width() - button_room).max(40.0)),
                );
                let button = ui.add_enabled(
                    !full && !self.text.trim().is_empty(),
                    egui::Button::new("Note"),
                );
                (field, button)
            })
            .inner;
        // Enter as it is pressed, not as it repeats while held, which ends the line's input.
        let entered = field.lost_focus()
            && ui.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                })
            });
        if (entered || button.clicked()) && !full && !self.text.trim().is_empty() {
            asked.write = Some((self.text.clone(), self.spot.clone()));
        }
        if entered || button.clicked() {
            // The line keeps the keyboard, for the next note.
            field.request_focus();
        }
        if let Some(said) = &self.said {
            ui.colored_label(ui.visuals().error_fg_color, said);
        }
        asked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn a_note_says_where_it_is_by_the_items_title_or_its_id_and_an_item_the_board_lacks_says_so() {
        let items: Vec<HeldItem> = serde_json::from_value(serde_json::json!([
            {"id": "after", "title": "After,\n  toned", "content": {"kind": "text", "hash": "00", "size": 1}},
            {"id": "plain", "content": {"kind": "text", "hash": "00", "size": 1}}
        ]))
        .unwrap();
        let spot = |item: Option<&str>, point| Spot {
            item: item.map(id),
            point,
            ..Spot::default()
        };

        assert_eq!(place_words(&spot(None, None), &items), "on the board");
        assert_eq!(
            place_words(&spot(Some("after"), None), &items),
            "on After, toned"
        );
        assert_eq!(
            place_words(&spot(Some("after"), Some([240, 160])), &items),
            "at 240, 160 on After, toned"
        );
        assert_eq!(place_words(&spot(Some("plain"), None), &items), "on plain");
        assert_eq!(
            place_words(&spot(Some("gone"), Some([1, 2])), &items),
            "at 1, 2 on gone (not on the board now)"
        );
        let mut scene = spot(Some("plain"), None);
        scene.at = Some([0.25, 1.0, -0.5]);
        assert_eq!(place_words(&scene, &items), "at 0.25, 1, -0.5 on plain");
    }

    #[test]
    fn a_note_at_a_point_of_a_scene_names_its_node_and_says_so_when_the_scene_holds_it_no_more() {
        let items: Vec<HeldItem> = serde_json::from_value(serde_json::json!([
            {"id": "stand", "title": "The stand", "content": {"kind": "scene", "size": [320, 200], "models": {},
                "bounds": [[-0.5, -0.5, -0.5], [0.5, 1.0, 0.5]],
                "camera": {"yaw": 0, "pitch": 0, "distance": 5, "target": [0, 0, 0]},
                "nodes": [{"id": "stack", "group": [{"id": "low", "box": [1, 0.5, 1]}]}]}},
            {"id": "plain", "content": {"kind": "text", "hash": "00", "size": 1}}
        ]))
        .unwrap();
        let at = |item: &str, node: &str| Spot {
            item: Some(id(item)),
            at: Some([0.25, 1.0, -0.5]),
            node: Some(id(node)),
            ..Spot::default()
        };

        // A node the scene holds, in a group too.
        assert_eq!(
            place_words(&at("stand", "stack"), &items),
            "at 0.25, 1, -0.5 of stack on The stand"
        );
        assert_eq!(
            place_words(&at("stand", "low"), &items),
            "at 0.25, 1, -0.5 of low on The stand"
        );
        // One it holds no more, as after a patch that took its group out, and one on an item that shows no scene now.
        assert_eq!(
            place_words(&at("stand", "lamp"), &items),
            "at 0.25, 1, -0.5 of lamp (not in the scene now) on The stand"
        );
        assert_eq!(
            place_words(&at("plain", "low"), &items),
            "at 0.25, 1, -0.5 of low (not in the scene now) on plain"
        );
        // On an item the board lacks, which says so for all it held.
        assert_eq!(
            place_words(&at("gone", "low"), &items),
            "at 0.25, 1, -0.5 of low on gone (not on the board now)"
        );
    }

    #[test]
    fn a_kept_note_reads_back_as_it_was_written_and_answers_as_the_wire_says() {
        let note = Note {
            note: 2,
            by: Source::Agent,
            time: 1_765_400_031.25,
            item: Some(id("after")),
            point: Some([240, 160]),
            at: None,
            node: None,
            to: Some(1),
            text: "Toned down.".into(),
            event: None,
        };

        let kept = serde_json::to_string(&note).unwrap();
        let wire = serde_json::to_value(note.wire()).unwrap();

        assert_eq!(
            kept,
            r#"{"note":2,"by":"agent","time":1765400031.25,"item":"after","point":[240,160],"to":1,"text":"Toned down."}"#
        );
        assert_eq!(serde_json::from_str::<Note>(&kept).unwrap(), note);
        assert_eq!(
            wire,
            serde_json::from_str::<serde_json::Value>(&kept).unwrap()
        );
        assert!(
            serde_json::from_str::<Note>(r#"{"note":1,"by":"person","time":1,"text":"a","x":1}"#)
                .is_err()
        );
        assert_eq!(Notes::default().next, 1, "the first note is number 1");
    }

    #[test]
    fn a_note_written_keeps_the_number_of_its_note_event_across_a_restart_and_an_agents_note_none()
    {
        use std::time::Duration;

        use crate::persist::Disk;

        let dir = crate::control::tests::TestDir::new("notes-event-number");
        let path = dir.join("boards");
        let (s1, plan) = (id("s1"), id("plan"));
        let open = || Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let mut events = EventLog::default();
        {
            let mut boards = open();
            boards
                .apply(
                    &s1,
                    &plan,
                    crate::boards::document("Plan", Vec::new(), None),
                    false,
                )
                .unwrap();
            write(
                Source::Person,
                &s1,
                &plan,
                ("Mine.".into(), Spot::default()),
                &mut boards,
                &mut events,
            )
            .unwrap();
            boards
                .add_note(
                    &s1,
                    &plan,
                    Source::Agent,
                    "Theirs.".into(),
                    Spot::default(),
                    None,
                )
                .unwrap();
        }
        let back = open();
        let notes = &back.find(&s1, &plan).unwrap().notes.list;

        assert_eq!(
            notes
                .iter()
                .map(|note| (note.by, note.event))
                .collect::<Vec<_>>(),
            [(Source::Person, Some(1)), (Source::Agent, None)]
        );
        let kept = serde_json::to_value(&notes[0]).unwrap();
        assert_eq!(kept["event"], 1);
        assert!(
            serde_json::to_value(&notes[1])
                .unwrap()
                .get("event")
                .is_none(),
            "a note without one leaves it out, as a note kept before it did"
        );
    }
}
