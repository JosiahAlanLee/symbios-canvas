//! What the person does with boards in the window beyond looking at them (canvas #32, #33): pins a board, archives it,
//! deletes it, steps through its history and restores a revision, and sets how long an unpinned board may be left
//! unused before it is archived.
//!
//! A tab's menu, "…" at the end of the tab's line in the pulldown of its session (canvas #94), pins or unpins its
//! board, opens its history, archives it, or deletes it after the person says yes in a band over the page
//! ([`tab_menu`]). The "Boards" menu in the tab bar lists the archived boards, each brought back with a click, and the
//! time after which an unpinned board left unused is archived, kept in the settings file as `archive_after_days`,
//! never when it leaves it out ([`boards_menu`]). The band of a board's history, over its page, steps through the
//! revisions its agent authored, the latest last, and shows the one picked in place of the board, to look at, not to
//! use; "Restore" makes it the board's new revision ([`Curation::band`]).
//!
//! What the person does to the board itself is told to its agent, as only the agent changes what a board is otherwise:
//! a restore is a `restored` event, an archive an `archived` one and a delete a `removed` one, each by the person. A
//! pin is no event, nor is a board archived for being left unused, nor one brought back.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use bevy::log::warn;
use bevy::prelude::Resource;
use bevy_egui::egui;
use symbios_canvas_protocol::Id;

use crate::boards::{Boards, Source};
use crate::chimes::{Reason, UNSAVED_HOLDS, Unwritten, write_settings};
use crate::events::{EventLog, Happened};
use crate::persist::Saved;
use crate::tabs::Tabs;

/// The key of the settings file that gives the days after which an unpinned board left unused is archived.
const ARCHIVE_KEY: &str = "archive_after_days";

/// The choices of the "Boards" menu for that time, in days, with their words; never is none of them.
pub const ARCHIVE_DAYS: [(u32, &str); 3] = [(1, "A day"), (7, "A week"), (30, "A month")];

/// The most days the settings file may give.
const MOST_DAYS: u64 = 3650;

/// How often, at most, the boards left unused are looked for.
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// The time after which an unpinned board left unused is archived, as the settings file gives it and the person sets
/// it in the "Boards" menu (canvas #33), with the file and why the last change was not kept in it.
#[derive(Resource, Debug, Default)]
pub struct ArchiveAfter {
    /// The days; none for never.
    pub days: Option<u32>,
    /// The settings file; none when there is no place for one.
    pub file: Option<PathBuf>,
    /// Why the last change of the menu was not kept in the file; none once one is.
    pub unwritten: Option<Unwritten>,
}

impl ArchiveAfter {
    /// The time as the settings file at `file` gives it, read as the canvas starts ([`read_days`]).
    pub fn read(file: Option<PathBuf>) -> Self {
        Self {
            days: file.as_deref().and_then(read_days),
            file,
            unwritten: None,
        }
    }

    /// The time as a duration; none for never.
    pub fn after(&self) -> Option<Duration> {
        self.days
            .map(|days| Duration::from_secs(u64::from(days) * 24 * 60 * 60))
    }

    /// Sets the time, at once and in the settings file, whose failure is said in the menu while the change holds.
    pub fn set(&mut self, days: Option<u32>) {
        self.days = days;
        self.unwritten = match &self.file {
            Some(file) => write_days(file, days).err(),
            None => Some(Unwritten {
                reason: Reason::NoPlace,
                full: "there is no place for the settings file: neither XDG_CONFIG_HOME nor HOME is set to an absolute \
                       path"
                    .to_owned(),
            }),
        };
        if let Some(why) = &self.unwritten {
            warn!(
                "the time after which a board left unused is archived is not kept: {}",
                why.full
            );
        }
    }
}

/// The days the settings file at `path` gives in `archive_after_days`: a whole number from 1 to 3,650. None when the
/// file leaves it out, gives anything else, does not read, or is not there: no board is archived for being unused.
pub fn read_days(path: &Path) -> Option<u32> {
    let bytes = std::fs::read(path).ok()?;
    let settings: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let days = settings.get(ARCHIVE_KEY)?.as_u64()?;
    if (1..=MOST_DAYS).contains(&days) {
        u32::try_from(days).ok()
    } else {
        warn!(
            "the settings file {} gives `{ARCHIVE_KEY}` as {days}, past 1 to {MOST_DAYS}: no board is archived for \
             being unused",
            path.display()
        );
        None
    }
}

/// Writes `days` into the settings file at `path` as `archive_after_days`, or takes it out for never, every other
/// key kept, as the "Chimes" menu writes the file ([`write_settings`]).
pub fn write_days(path: &Path, days: Option<u32>) -> Result<(), Unwritten> {
    write_settings(path, |settings, _| {
        match days {
            Some(days) => {
                settings.insert(ARCHIVE_KEY.to_owned(), serde_json::Value::from(days));
            }
            None => {
                settings.remove(ARCHIVE_KEY);
            }
        }
        Ok(())
    })
}

/// What the person asked of a tab's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAsk {
    /// Pin the board, or unpin it.
    Pin(bool),
    /// Open its history.
    History,
    /// Archive it.
    Archive,
    /// Delete it, once the person says yes.
    Delete,
}

/// The menu of the tab of the session's board titled `title`, in `ui`, the line of the tab in the pulldown of its
/// session (canvas #94): "…", which opens as the pointer rests on it, as a menu in a menu does, with the board's title
/// and session at its head, then "Pin" or "Unpin" as the board is `pinned`, "History", "Archive" and "Delete...". A
/// right click on the line would close the pulldown, and the line's own click brings its board to the front. Whether
/// it is open is kept by the board it is of, not by the place of its tab, so that a menu open as tabs come and go
/// stays the menu of its board: the button is drawn in a `Ui` whose id is the board's alone, as an id salt would still
/// give the widgets in it ids by their place among the parent's. What the person picked.
pub fn tab_menu(
    ui: &mut egui::Ui,
    (title, session, board): (&str, &Id, &Id),
    pinned: bool,
) -> Option<TabAsk> {
    let mut asked = None;
    let of_the_board = egui::UiBuilder::new().id(egui::Id::new(("tab-menu", session, board)));
    ui.scope_builder(of_the_board, |ui| {
        ui.menu_button("…", |ui| {
            menu_of(ui, (title, session), pinned, &mut asked)
        })
    });
    asked
}

/// The items of a tab's menu ([`tab_menu`]), in `ui`, for the board titled `title` of `session`, `pinned` or not;
/// what the person picked goes into `asked`.
fn menu_of(
    ui: &mut egui::Ui,
    (title, session): (&str, &Id),
    pinned: bool,
    asked: &mut Option<TabAsk>,
) {
    ui.horizontal(|ui| {
        ui.strong(title);
        ui.weak(session.as_str());
    });
    ui.separator();
    let (words, hover) = if pinned {
        (
            "Unpin",
            "let the board be archived once it is left unused for the time set in \"Boards\"",
        )
    } else {
        (
            "Pin",
            "keep the board from being archived, however long it is left unused",
        )
    };
    if ui.button(words).on_hover_text(hover).clicked() {
        *asked = Some(TabAsk::Pin(!pinned));
    }
    if ui
        .button("History")
        .on_hover_text("step through the revisions of the board its agent made, and restore one")
        .clicked()
    {
        *asked = Some(TabAsk::History);
    }
    if ui
        .button("Archive")
        .on_hover_text("put the board away: its tab goes, and \"Boards\" brings it back")
        .clicked()
    {
        *asked = Some(TabAsk::Archive);
    }
    if ui
        .button("Delete...")
        .on_hover_text("delete the board for good, once you say yes")
        .clicked()
    {
        *asked = Some(TabAsk::Delete);
    }
}

/// What the person did in the "Boards" menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuAsk {
    /// An archived board to bring back, by session and id.
    pub bring_back: Option<(Id, Id)>,
    /// A new time after which an unpinned board left unused is archived, in days; `Some(None)` for never.
    pub archive_after: Option<Option<u32>>,
}

/// The id of the "Boards" menu's popup, by which it stays open from one pass to the next.
pub fn menu_id() -> egui::Id {
    egui::Id::new("boards-menu")
}

/// The "Boards" button and its menu, in `ui`: the `archived` boards, each its session, id and title, a button that
/// brings it back; and the time after which an unpinned board left unused is archived, `setting`, with a warning when
/// the last change was not kept in the settings file. What the person did, for the caller to do after the pass.
pub fn boards_menu(
    ui: &mut egui::Ui,
    archived: &[(Id, Id, String)],
    setting: &ArchiveAfter,
) -> MenuAsk {
    let mut asked = MenuAsk::default();
    let words = if archived.is_empty() {
        "Boards".to_owned()
    } else {
        format!("Boards ({} archived)", archived.len())
    };
    let button = ui
        .button(words)
        .on_hover_text("the archived boards, and when a board left unused is archived");
    egui::Popup::menu(&button)
        .id(menu_id())
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.label("Archived");
            if archived.is_empty() {
                ui.weak("None. A board's \"…\", in the pulldown of its session, archives it.");
            }
            for (session, board, title) in archived {
                let title = crate::tabs::heading(title, board);
                if ui
                    .button(format!("{title}  ({session})"))
                    .on_hover_text(format!("bring board `{board}` of session `{session}` back"))
                    .clicked()
                {
                    asked.bring_back = Some((session.clone(), board.clone()));
                }
            }
            ui.separator();
            ui.label("Archive a board left unused for");
            let mut picked = setting.days;
            ui.radio_value(&mut picked, None, "Never");
            for (days, words) in ARCHIVE_DAYS {
                ui.radio_value(&mut picked, Some(days), words);
            }
            if picked != setting.days {
                asked.archive_after = Some(picked);
            }
            ui.weak("A pinned board is never archived.");
            if let Some(why) = &setting.unwritten {
                ui.separator();
                let warning = format!("\u{26a0} {}\n{UNSAVED_HOLDS}", why.reason.words());
                ui.label(egui::RichText::new(warning).color(ui.visuals().warn_fg_color))
                    .on_hover_text(&why.full);
            }
        });
    asked
}

/// The window's curation, for the board in front: its history while the person steps through it, the board waiting
/// for the person's yes to be deleted, why the last change was not made, and when boards left unused were last looked
/// for.
#[derive(Debug, Default)]
pub struct Curation {
    /// The history the band shows.
    history: Option<History>,
    /// The board the person asked to delete, by session and id, until they say yes or no.
    deleting: Option<(Id, Id)>,
    /// Why the last change the person asked for was not made.
    said: Option<String>,
    /// When boards left unused are next looked for.
    next_check: Option<Instant>,
}

/// A board's history as its band shows it.
#[derive(Debug)]
struct History {
    /// The board, by session and id.
    session: Id,
    board: Id,
    /// Its revisions, oldest first, its latest last ([`Boards::history`]).
    revisions: Vec<u64>,
    /// Where the band stands among them.
    at: usize,
    /// The revision shown, read from the disk, or why it does not read; none for the latest, which the board shows.
    shown: Option<(u64, Result<Box<Saved>, String>)>,
}

/// What the person asked of the bands over the page.
#[derive(Debug, Default)]
pub struct BandAsk {
    /// Restore this revision.
    restore: Option<u64>,
    /// Delete the board, as they said yes.
    delete: bool,
}

impl BandAsk {
    /// Whether the person asked nothing.
    pub fn is_empty(&self) -> bool {
        self.restore.is_none() && !self.delete
    }
}

impl Curation {
    /// The revision of the board in front that its history shows in place of the board, while the band shows one that
    /// reads and is not the latest.
    pub fn past(&self, session: &Id, board: &Id) -> Option<&Saved> {
        let history = self.history.as_ref()?;
        if history.session != *session || history.board != *board {
            return None;
        }
        match &history.shown {
            Some((_, Ok(saved))) => Some(saved),
            _ => None,
        }
    }

    /// Draws the bands over the page of the board in front, `session`'s `board` titled `title`, into `ui`: the one that
    /// asks the person's yes to delete it, and the one of its history, each while it is open, and why the last change
    /// the person asked for was not made. A band of another board closes. What the person asked.
    pub fn band(
        &mut self,
        ui: &mut egui::Ui,
        session: &Id,
        board: &Id,
        boards: &Boards,
    ) -> BandAsk {
        let mut asked = BandAsk::default();
        let ours = |of: &(Id, Id)| of.0 == *session && of.1 == *board;
        if self.deleting.as_ref().is_some_and(|of| !ours(of)) {
            self.deleting = None;
        }
        if self
            .history
            .as_ref()
            .is_some_and(|history| history.session != *session || history.board != *board)
        {
            self.history = None;
        }
        if let Some(said) = self.said.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, said);
                if ui.small_button("OK").clicked() {
                    self.said = None;
                }
            });
        }
        if self.deleting.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!(
                        "Delete board `{board}` for good? Its revisions, values, notes and feeds go with it, and its \
                         agent is told."
                    ),
                );
                if ui.button("Delete").clicked() {
                    asked.delete = true;
                    self.deleting = None;
                }
                if ui.button("Keep").clicked() {
                    self.deleting = None;
                }
            });
            ui.separator();
        }
        let Some(history) = &mut self.history else {
            return asked;
        };
        // The board may have moved on while the band is open: its latest stays the last stop.
        let latest = boards
            .find(session, board)
            .map_or(0, |found| found.revision);
        if history.revisions.last().is_some_and(|last| *last != latest) {
            let at_latest = history.at + 1 == history.revisions.len();
            history.revisions = boards.history(session, board);
            if at_latest || history.at >= history.revisions.len() {
                history.at = history.revisions.len().saturating_sub(1);
            }
        }
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            let last = history.revisions.len().saturating_sub(1);
            ui.label("History");
            if history.revisions.len() > 1 {
                let revisions = history.revisions.clone();
                ui.add(
                    egui::Slider::new(&mut history.at, 0..=last)
                        .show_value(false)
                        .step_by(1.0),
                );
                if ui
                    .small_button("<")
                    .on_hover_text("the revision before")
                    .clicked()
                {
                    history.at = history.at.saturating_sub(1);
                }
                if ui
                    .small_button(">")
                    .on_hover_text("the revision after")
                    .clicked()
                {
                    history.at = (history.at + 1).min(last);
                }
                let revision = revisions[history.at.min(last)];
                if history.at < last {
                    ui.label(format!(
                        "revision {revision}, {} of {}: as it was, to look at",
                        history.at + 1,
                        revisions.len()
                    ));
                    if ui
                        .button("Restore")
                        .on_hover_text("make this revision the board's new one; its agent is told")
                        .clicked()
                    {
                        asked.restore = Some(revision);
                    }
                } else {
                    ui.label(format!("revision {revision}, the latest"));
                }
            } else {
                ui.label("This board has one revision: nothing to step through yet.");
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        ui.separator();
        if close {
            self.history = None;
            return asked;
        }
        // The revision picked, read once from the disk; the latest is the board itself.
        let picked = history.revisions.get(history.at).copied();
        let wanted = picked.filter(|revision| *revision != latest);
        if history.shown.as_ref().map(|(revision, _)| *revision) != wanted {
            history.shown = wanted.map(|revision| {
                (
                    revision,
                    boards
                        .at_revision(session, board, revision)
                        .map(Box::new)
                        .map_err(|failure| failure.message),
                )
            });
        }
        if let Some((_, Err(why))) = &history.shown {
            ui.colored_label(ui.visuals().warn_fg_color, why.as_str());
        }
        asked
    }

    /// Does what the person asked of a tab's menu for the session's `board`, after the pass, or of the bands over its
    /// page. Each change is kept on disk before it holds; one that cannot be made is said in a band over the page.
    pub fn take(
        &mut self,
        (session, board): (&Id, &Id),
        (tab, band): (Option<TabAsk>, BandAsk),
        (boards, events, tabs): (&mut Boards, &mut EventLog, &mut Tabs),
    ) {
        match tab {
            Some(TabAsk::Pin(pinned)) => {
                if let Err(failure) = boards.pin(session, board, pinned) {
                    self.said = Some(failure.message);
                }
            }
            Some(TabAsk::History) => {
                tabs.pick_board(session, board);
                let revisions = boards.history(session, board);
                self.history = Some(History {
                    session: session.clone(),
                    board: board.clone(),
                    at: revisions.len().saturating_sub(1),
                    revisions,
                    shown: None,
                });
            }
            Some(TabAsk::Archive) => match boards.archive(session, board, true) {
                Ok(true) => {
                    tabs.remove(session, board);
                    events.append(session, board, Source::Person, Happened::Archived {});
                }
                Ok(false) => {}
                Err(failure) => self.said = Some(failure.message),
            },
            Some(TabAsk::Delete) => {
                tabs.pick_board(session, board);
                self.deleting = Some((session.clone(), board.clone()));
            }
            None => {}
        }
        if let Some(from) = band.restore {
            match boards.restore(session, board, from) {
                Ok(applied) if applied.changed => {
                    events.append(
                        session,
                        board,
                        Source::Person,
                        Happened::Restored {
                            from,
                            revision: applied.revision,
                        },
                    );
                    if let Some(found) = boards.find(session, board) {
                        tabs.put(session, board, &found.title, found.revision);
                        tabs.look();
                    }
                    // The band stands at the latest, the revision restored.
                    if let Some(history) = &mut self.history {
                        history.revisions = boards.history(session, board);
                        history.at = history.revisions.len().saturating_sub(1);
                        history.shown = None;
                    }
                }
                Ok(_) => {}
                Err(failure) => self.said = Some(failure.message),
            }
        }
        if band.delete {
            match boards.remove(session, board) {
                Ok(_) => {
                    tabs.remove(session, board);
                    events.append(session, board, Source::Person, Happened::Removed {});
                    self.history = None;
                }
                Err(failure) => self.said = Some(failure.message),
            }
        }
    }

    /// Brings the session's archived board back, as the person asked in the "Boards" menu, with its tab in front.
    pub fn bring_back(
        &mut self,
        session: &Id,
        board: &Id,
        (boards, tabs): (&mut Boards, &mut Tabs),
    ) {
        match boards.archive(session, board, false) {
            Ok(_) => {
                if let Some(found) = boards.find(session, board) {
                    tabs.restore(session, board, &found.title, found.revision);
                    tabs.pick_board(session, board);
                }
            }
            Err(failure) => self.said = Some(failure.message),
        }
    }

    /// Archives the boards left unused for longer than `after`, at most once a minute, the board in front counting as
    /// in use ([`Boards::archive_unused`]); their tabs close.
    pub fn archive_unused(
        &mut self,
        after: Option<Duration>,
        boards: &mut Boards,
        tabs: &mut Tabs,
    ) {
        let now = Instant::now();
        if self.next_check.is_some_and(|next| now < next) {
            return;
        }
        self.next_check = Some(now + CHECK_EVERY);
        let front = tabs
            .front_tab()
            .map(|tab| (tab.session.clone(), tab.board.clone()));
        let archived = boards.archive_unused(
            after,
            front.as_ref().map(|(session, board)| (session, board)),
            SystemTime::now(),
        );
        for (session, board) in archived {
            tabs.remove(&session, &board);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::tests::TestDir;

    #[test]
    fn the_time_after_which_an_unused_board_is_archived_is_read_from_the_settings_file_and_written_into_it_every_other_key_kept()
     {
        let dir = TestDir::new("curation-settings");
        let path = dir.join("settings.json");
        let read = |path: &Path| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        let none = read_days(&path);
        std::fs::write(&path, r#"{"sound": "always", "chimes": ["chat"]}"#).unwrap();
        let left_out = read_days(&path);

        write_days(&path, Some(7)).unwrap();
        let week = (read_days(&path), read(&path));
        write_days(&path, None).unwrap();
        let never = (read_days(&path), read(&path));

        assert_eq!((none, left_out), (None, None), "never");
        assert_eq!(
            week,
            (
                Some(7),
                serde_json::json!({"sound": "always", "chimes": ["chat"], "archive_after_days": 7})
            )
        );
        assert_eq!(
            never,
            (
                None,
                serde_json::json!({"sound": "always", "chimes": ["chat"]})
            )
        );
        for (text, days) in [
            (r#"{"archive_after_days": 30}"#, Some(30)),
            (r#"{"archive_after_days": 3650}"#, Some(3650)),
            (r#"{"archive_after_days": 0}"#, None),
            (r#"{"archive_after_days": 3651}"#, None),
            (r#"{"archive_after_days": 1.5}"#, None),
            (r#"{"archive_after_days": "7"}"#, None),
            (r#"{"archive_after_days": -1}"#, None),
            ("not json", None),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(read_days(&path), days, "{text}");
        }
    }

    #[test]
    fn a_time_set_in_the_menu_holds_at_once_and_says_why_when_it_is_not_kept() {
        let dir = TestDir::new("curation-set");
        let path = dir.join("settings.json");
        let mut kept = ArchiveAfter::read(Some(path.clone()));
        let mut nowhere = ArchiveAfter::read(None);

        kept.set(Some(30));
        nowhere.set(Some(1));

        assert_eq!(kept.after(), Some(Duration::from_secs(30 * 24 * 60 * 60)));
        assert!(kept.unwritten.is_none());
        assert_eq!(ArchiveAfter::read(Some(path)).days, Some(30));
        assert_eq!(nowhere.after(), Some(Duration::from_secs(24 * 60 * 60)));
        assert!(nowhere.unwritten.is_some());
    }
}
