//! Helpful or not helpful (canvas #20): a pair of buttons in the window's tab bar, beside the toggle of the panel of
//! notes, with which the person tells the agent of the board in front whether the board helped, in one press.
//!
//! A press records a `rating` event by the person, with the board's revision ([`rate`]). The pair shows the person's
//! last pick while the board stays at that revision: pressing it again records nothing, and pressing the other one
//! records the change. The pick is kept in memory only ([`crate::boards::Board::rated`]): the next revision, and a
//! restart of the canvas, show the pair unpicked. Only the person presses the pair, and the stand-in's `rate` step in
//! the person's place on a canvas started for tests ([`crate::stand_in`]): no request, board, control or action sets
//! it, presses it, or makes a `rating`. A snapshot draws the page only, so never the pair.

use bevy_egui::egui;
use symbios_canvas_protocol::{Failure, Id};

use crate::boards::{Boards, Source};
use crate::events::{EventLog, Happened};

/// The pair, drawn into `ui` of the tab bar, whose layout runs right to left, so that it shows "Helpful" left of
/// "Not helpful": each selected while it is `rated`, the board's pick at its revision. Answers the one the person
/// pressed in this pass, `true` for Helpful. It asks for no frame of its own.
pub fn pair(ui: &mut egui::Ui, rated: Option<bool>) -> Option<bool> {
    let mut pressed = None;
    for (helpful, words, hover) in [
        (
            false,
            "Not helpful",
            "tell the agent of the board in front that it did not help",
        ),
        (
            true,
            "Helpful",
            "tell the agent of the board in front that it helped",
        ),
    ] {
        if ui
            .selectable_label(rated == Some(helpful), words)
            .on_hover_text(hover)
            .clicked()
        {
            pressed = Some(helpful);
        }
    }
    pressed
}

/// Rates the session's board, Helpful when `helpful` and Not helpful when not, for `by`: the person with the pair, or
/// the stand-in's `rate` step. A pick other than the board's at its latest revision becomes the board's, and is
/// recorded as a `rating` event by `by`, with that revision ([`Boards::rate`]); the same pick again records nothing.
/// Answers the event's number, or `None` when there was nothing to record. A board the session lacks fails.
pub fn rate(
    by: Source,
    session: &Id,
    board: &Id,
    helpful: bool,
    boards: &mut Boards,
    events: &mut EventLog,
) -> Result<Option<u64>, Failure> {
    let Some(revision) = boards.rate(session, board, helpful)? else {
        return Ok(None);
    };
    Ok(Some(events.append(
        session,
        board,
        by,
        Happened::Rating { helpful, revision },
    )))
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::{By, Code, EventKind};

    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn a_rating_is_recorded_once_per_pick_with_the_boards_revision() {
        let (s1, plan) = (id("s1"), id("plan"));
        let mut boards = Boards::default();
        let mut events = EventLog::default();
        boards.make(&s1, &plan, "The plan").unwrap();

        let mut rate_as = |by, helpful, boards: &mut Boards| {
            rate(by, &s1, &plan, helpful, boards, &mut events).unwrap()
        };
        let first = rate_as(Source::Person, true, &mut boards);
        let again = rate_as(Source::StandIn, true, &mut boards);
        let changed = rate_as(Source::StandIn, false, &mut boards);
        boards.make(&s1, &plan, "The plan, v2").unwrap();
        let next = rate_as(Source::Person, false, &mut boards);
        let missing = rate(
            Source::Person,
            &s1,
            &id("other"),
            true,
            &mut boards,
            &mut events,
        )
        .unwrap_err();

        assert_eq!(
            (first, again, changed, next),
            (Some(1), None, Some(2), Some(3))
        );
        let seen: Vec<(By, EventKind)> = events
            .page(&s1, 0, None)
            .events
            .into_iter()
            .map(|event| (event.by, event.what))
            .collect();
        let rating = |helpful, revision| EventKind::Rating { helpful, revision };
        assert_eq!(
            seen,
            [
                (By::Person, rating(true, 1)),
                (By::StandIn, rating(false, 1)),
                (By::Person, rating(false, 2))
            ]
        );
        assert_eq!(missing.code, Code::NoSuchBoard);
    }
}
