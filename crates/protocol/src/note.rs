//! Notes (canvas #19): remarks fixed to a board, to one of its items, to a pixel of an image item or, since 0.1.0, to
//! a point of a scene item (canvas #23), by the person in the canvas's window or by the board's agent, kept beside the
//! board and never in a revision of it.

use serde::Serialize;

use crate::{By, Code, Failure, Id, MAX_NOTE_BYTES};

/// A note on a board, as `note_list` answers it.
///
/// ```json
/// {"note": 3, "by": "person", "time": 1765400000.125, "item": "photo", "point": [240, 160], "text": "Less shine."}
/// ```
///
/// Its place is the board when it gives no `item`, the item when it gives one, the pixel `point` of an image item when
/// it gives both, and the point `at` of a scene item, in the space of its `node` or in the scene's own, when it gives
/// `item` and `at`. A board's notes are kept beside it, never in a revision: a note makes no revision, `board_apply`
/// and `board_patch` leave the notes alone, those on an item the board no longer has among them, which show on an
/// item of that id again when one comes back, and `board_remove` takes them along.
///
/// Like an [`Event`](crate::Event), a note serializes and never deserializes: a client writes one only with `note_add`,
/// which makes it the agent's, and no request can carry a note that says it is the person's. The person's words are
/// theirs: a note of the person's, or of the stand-in in the person's place, reaches the agent as a `note` event, and
/// only the person removes it, in the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Note {
    /// Its number on its board: from 1, one more for each note, never given again while the board lasts, across
    /// restarts, so that a number removed names no other note.
    pub note: u64,
    /// Who wrote it: [`By::Person`] in the canvas's window, [`By::StandIn`] in the person's place on a canvas started
    /// for tests, or [`By::Agent`], the agent of the board's session, with `note_add`.
    pub by: By,
    /// When it was written, in seconds since the Unix epoch, to the millisecond.
    pub time: f64,
    /// The item it is on; on the board when not given. The board may not have the item now: the note stays, and shows
    /// on an item of that id again when one comes back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<Id>,
    /// With `item`, an image: the pixel it is at, `[x, y]` in the stored image's own pixels from its top left, as a
    /// `send` event's `point` gives one. One past the pixels the image has now, as when a smaller image took its
    /// place, shows as the item's note.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point: Option<[u32; 2]>,
    /// Since 0.1.0 (canvas #23): with `item`, a scene, the point it is at, `[x, y, z]`: in the space of `node`, its
    /// `move`, `turn` and `scale` undone, as a `send` event's `at` gives one, or in the scene's own space, in metres,
    /// without `node`, as a `send` event's `point` gives one. A note whose node the scene no longer has shows as the
    /// item's note.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[f64; 3]>,
    /// Since 0.1.0 (canvas #23): with `at`, the node of the scene whose space `at` is in, by its id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<Id>,
    /// The note it answers, whose `item`, `point`, `at` and `node` it takes. Only an agent's note has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<u64>,
    /// What it says: from 1 to [`MAX_NOTE_BYTES`] bytes, not blank.
    pub text: String,
}

/// Where a note is put, as `note_add` carries it: its `item`, its `point` on an image and its `at` and `node` on a
/// scene ([`check_note`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NotePlace<'a> {
    /// The item it is on; on the board when not given.
    pub item: Option<&'a Id>,
    /// With `item`, an image: the pixel it is at.
    pub point: Option<[u32; 2]>,
    /// With `item`, a scene: the point it is at, in the space of `node`, or in the scene's own without one.
    pub at: Option<[f64; 3]>,
    /// With `at`: the node whose space `at` is in.
    pub node: Option<&'a Id>,
}

/// Checks a note's own shape, as `note_add` carries it, before the board or anything the note names is looked at:
/// its `text` is not blank ([`Code::BadContent`]) and holds at most [`MAX_NOTE_BYTES`] bytes ([`Code::TooLarge`]); a
/// `point` and an `at` each come with the `item` it is on, a `node` with the `at` in its space, and a `point`, a pixel
/// of an image, never with an `at`, a point of a scene; and a note that answers another, `to`, gives no place of its
/// own, as it takes the place of the note it answers ([`Code::BadRequest`]). The canvas checks so first, then the
/// board, then what the note names, then the board's cap of notes; the command line checks so before it sends the
/// call.
pub fn check_note(text: &str, place: NotePlace<'_>, to: Option<u64>) -> Result<(), Failure> {
    let NotePlace {
        item,
        point,
        at,
        node,
    } = place;
    if text.trim().is_empty() {
        return Err(Failure::new(
            Code::BadContent,
            "a note's text is blank",
            "write what the note says: at least one character that is not a space",
        ));
    }
    if text.len() > MAX_NOTE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "a note's text holds {} bytes, past the cap of {MAX_NOTE_BYTES}",
                text.len()
            ),
            "write a shorter note: a note is a remark, and a longer text is an item of the board",
        ));
    }
    if point.is_some() && item.is_none() {
        return Err(Failure::new(
            Code::BadRequest,
            "a note's `point` is a pixel of an image item, and the note names no `item`",
            "name the image the point is on with `item`, or leave `point` out for a note on the board",
        ));
    }
    if at.is_some() && item.is_none() {
        return Err(Failure::new(
            Code::BadRequest,
            "a note's `at` is a point of a scene item, and the note names no `item`",
            "name the scene the point is on with `item`, or leave `at` out for a note on the board",
        ));
    }
    if node.is_some() && at.is_none() {
        return Err(Failure::new(
            Code::BadRequest,
            "a note's `node` names the node whose space its `at` is in, and the note gives no `at`",
            "give the point on the node with `at`, [x, y, z] in the node's own space, or leave `node` out",
        ));
    }
    if point.is_some() && at.is_some() {
        return Err(Failure::new(
            Code::BadRequest,
            "a note gives both `point`, a pixel of an image, and `at`, a point of a scene, and its item is one or the \
             other",
            "give `point` for a note on an image, or `at` for a note on a scene",
        ));
    }
    // A `point`, an `at` and a `node` come with an `item` by now, so that an `item` is all a place of its own needs.
    if let Some(to) = to
        && item.is_some()
    {
        return Err(Failure::new(
            Code::BadRequest,
            format!(
                "a note that answers note {to} takes that note's place, and gives no `item`, `point` or `at` of its own"
            ),
            "leave `item`, `point`, `at` and `node` out of a note with `to`, or leave `to` out of a note with a place \
             of its own",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Answer, MAX_LINE_BYTES, MAX_NOTES, NoteList};

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn note(item: Option<&str>, point: Option<[u32; 2]>, to: Option<u64>) -> Note {
        Note {
            note: 3,
            by: By::Person,
            time: 1_765_400_000.125,
            item: item.map(id),
            point,
            at: None,
            node: None,
            to,
            text: "Less shine here.".into(),
        }
    }

    #[test]
    fn a_note_is_flat_and_gives_only_the_place_it_has() {
        let head = json!({"note": 3, "by": "person", "time": 1_765_400_000.125, "text": "Less shine here."});
        let with = |pairs: &[(&str, serde_json::Value)]| {
            let mut wire = head.clone();
            for (key, value) in pairs {
                wire[*key] = value.clone();
            }
            wire
        };
        for (note, wire) in [
            (note(None, None, None), head.clone()),
            (
                note(Some("photo"), None, None),
                with(&[("item", json!("photo"))]),
            ),
            (
                note(Some("photo"), Some([240, 160]), None),
                with(&[("item", json!("photo")), ("point", json!([240, 160]))]),
            ),
            (
                Note {
                    by: By::Agent,
                    ..note(Some("photo"), Some([240, 160]), Some(2))
                },
                with(&[
                    ("by", json!("agent")),
                    ("item", json!("photo")),
                    ("point", json!([240, 160])),
                    ("to", json!(2)),
                ]),
            ),
            (
                Note {
                    by: By::StandIn,
                    ..note(None, None, Some(1))
                },
                with(&[("by", json!("stand_in")), ("to", json!(1))]),
            ),
            (
                Note {
                    at: Some([0.25, 1.0, -0.5]),
                    node: Some(id("seat")),
                    ..note(Some("chair"), None, None)
                },
                with(&[
                    ("item", json!("chair")),
                    ("at", json!([0.25, 1.0, -0.5])),
                    ("node", json!("seat")),
                ]),
            ),
            (
                Note {
                    at: Some([1.5, 0.0, 2.0]),
                    ..note(Some("chair"), None, None)
                },
                with(&[("item", json!("chair")), ("at", json!([1.5, 0.0, 2.0]))]),
            ),
        ] {
            assert_eq!(serde_json::to_value(&note).unwrap(), wire);
        }
        // In the order the protocol page writes it.
        assert_eq!(
            serde_json::to_string(&note(Some("photo"), Some([240, 160]), Some(2))).unwrap(),
            r#"{"note":3,"by":"person","time":1765400000.125,"item":"photo","point":[240,160],"to":2,"text":"Less shine here."}"#
        );
        let on_a_scene = Note {
            at: Some([0.25, 1.0, -0.5]),
            node: Some(id("seat")),
            ..note(Some("chair"), None, None)
        };
        assert_eq!(
            serde_json::to_string(&on_a_scene).unwrap(),
            r#"{"note":3,"by":"person","time":1765400000.125,"item":"chair","at":[0.25,1.0,-0.5],"node":"seat","text":"Less shine here."}"#
        );
    }

    /// The place of a note on `item`, at the pixel `point` or at the point `at` of `node`.
    fn place<'a>(
        item: Option<&'a Id>,
        point: Option<[u32; 2]>,
        at: Option<[f64; 3]>,
        node: Option<&'a Id>,
    ) -> NotePlace<'a> {
        NotePlace {
            item,
            point,
            at,
            node,
        }
    }

    #[test]
    fn a_notes_shape_is_checked_in_order_text_first() {
        let photo = id("photo");
        let seat = id("seat");
        let pixel = Some([3, 4]);
        let spot = Some([0.5, 1.0, -2.0]);
        let long = "a".repeat(MAX_NOTE_BYTES + 1);
        let blank_and_long = " ".repeat(MAX_NOTE_BYTES + 1);
        for (text, place, to, code, says) in [
            (
                "",
                place(None, None, None, None),
                None,
                Code::BadContent,
                "blank",
            ),
            (
                " \n\t",
                place(Some(&photo), pixel, None, None),
                None,
                Code::BadContent,
                "blank",
            ),
            // Blank before too long, and before a place it cannot have.
            (
                blank_and_long.as_str(),
                place(None, pixel, spot, Some(&seat)),
                Some(1),
                Code::BadContent,
                "blank",
            ),
            (
                long.as_str(),
                place(None, None, None, None),
                None,
                Code::TooLarge,
                "4097 bytes",
            ),
            (
                long.as_str(),
                place(None, pixel, None, None),
                None,
                Code::TooLarge,
                "past the cap of 4096",
            ),
            (
                "here",
                place(None, pixel, None, None),
                None,
                Code::BadRequest,
                "`point` is a pixel of an image item, and the note names no `item`",
            ),
            (
                "here",
                place(Some(&photo), None, None, None),
                Some(2),
                Code::BadRequest,
                "answers note 2",
            ),
            (
                "here",
                place(Some(&photo), pixel, None, None),
                Some(2),
                Code::BadRequest,
                "gives no `item`, `point` or `at`",
            ),
            // A point without an item, before a `to` that would take a place.
            (
                "here",
                place(None, pixel, None, None),
                Some(2),
                Code::BadRequest,
                "names no `item`",
            ),
            // A scene's point comes with its item, a node with the point in its space, and never with a pixel.
            (
                "here",
                place(None, None, spot, None),
                None,
                Code::BadRequest,
                "`at` is a point of a scene item, and the note names no `item`",
            ),
            (
                "here",
                place(None, None, spot, Some(&seat)),
                None,
                Code::BadRequest,
                "`at` is a point of a scene item, and the note names no `item`",
            ),
            (
                "here",
                place(Some(&photo), None, None, Some(&seat)),
                None,
                Code::BadRequest,
                "`node` names the node whose space its `at` is in",
            ),
            (
                "here",
                place(Some(&photo), pixel, spot, None),
                None,
                Code::BadRequest,
                "both `point`",
            ),
            (
                "here",
                place(Some(&photo), None, spot, Some(&seat)),
                Some(2),
                Code::BadRequest,
                "gives no `item`, `point` or `at`",
            ),
            (
                "here",
                place(None, None, None, Some(&seat)),
                Some(2),
                Code::BadRequest,
                "`node` names the node",
            ),
        ] {
            let failure = check_note(text, place, to).unwrap_err();
            assert_eq!(failure.code, code, "{text:?} {place:?} {to:?}");
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(!failure.hint.is_empty());
        }
        let most = "é".repeat(MAX_NOTE_BYTES / 2);
        for (text, place, to) in [
            ("here", place(None, None, None, None), None),
            ("here", place(Some(&photo), None, None, None), None),
            ("here", place(Some(&photo), pixel, None, None), None),
            ("here", place(Some(&photo), None, spot, None), None),
            ("here", place(Some(&photo), None, spot, Some(&seat)), None),
            ("here", place(None, None, None, None), Some(1)),
            (most.as_str(), place(None, None, None, None), None),
            (" a ", place(None, None, None, None), None),
        ] {
            assert_eq!(check_note(text, place, to), Ok(()), "{text:?} {place:?}");
        }
    }

    #[test]
    fn a_full_boards_notes_fit_an_answers_line_with_every_byte_escaped() {
        // Each byte a control character, which JSON writes as six: the longest a note's text can be written.
        let text = "\u{1}".repeat(MAX_NOTE_BYTES);
        let long_id = id(&"i".repeat(Id::MAX_LEN));
        let notes: Vec<Note> = (1..=MAX_NOTES as u64)
            .map(|number| Note {
                note: u64::MAX - number,
                by: By::StandIn,
                time: 1_765_400_000.125,
                item: Some(long_id.clone()),
                point: Some([u32::MAX, u32::MAX]),
                at: Some([-f64::MAX, -f64::MAX, -f64::MAX]),
                node: Some(long_id.clone()),
                to: Some(u64::MAX),
                text: text.clone(),
            })
            .collect();
        let answer = Answer::done(NoteList {
            board: long_id.clone(),
            notes,
        });
        let line = serde_json::to_string(&answer).unwrap();
        assert!(
            line.len() > MAX_NOTES * MAX_NOTE_BYTES * 6,
            "{}",
            line.len()
        );
        assert!(
            line.len() < MAX_LINE_BYTES / 4,
            "{} bytes and its newline, well within the {MAX_LINE_BYTES} a client reads",
            line.len()
        );
    }
}
