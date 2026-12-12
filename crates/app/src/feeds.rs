//! A board's feeds (canvas #45): the entries of each item of the kind `feed`, a conversation, which the agent of the
//! board's session adds to with `say` ([`crate::boards::Boards::say`]), and the person with the field under a feed
//! with `chat` ([`draw`]).
//!
//! A board's entries are kept beside it, in a file of their own in its directory, as its notes are, never in a revision
//! ([`crate::persist::Disk::save_feeds`]): an entry makes no revision, and a document applied or patched leaves the
//! entries alone, by the feed's id, so that applying a board's document again keeps its conversation. Removing the
//! board removes them. A feed holds at most [`MAX_FEED_ENTRIES`], and the oldest goes when another comes; a board at
//! most [`MAX_FEEDS_BYTES`] of entries over all its feeds, counted in memory as they come and go, and its oldest go
//! past that ([`add`]), so that the file each entry writes anew stays small. A file that holds more, or what the
//! canvas does not keep, is set aside as it is read ([`check_kept`]).
//!
//! Each entry is drawn in a frame the canvas draws and no span can, the person's at the feed's right edge and the
//! agent's at its left ([`frame_look`]), and only the entries near the view are laid out ([`draw`]).
//!
//! The person's words are theirs. The field's words are the canvas's own: kept in the page's egui memory, for each
//! board and feed, never in the board's state, and nothing but the person's typing, or the stand-in's `chat` step,
//! puts words in it or sends them. A line the person sends is the feed's entry, and reaches the agent as a `chat`
//! event of the board's session once it is kept ([`send`]); an agent's own line is no event.

use std::collections::BTreeMap;
use std::ops::Range;

use bevy_egui::egui;
use egui::text::CharIndex;
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::{
    Failure, HeldItem, Id, MAX_CHAT_LINE_BYTES, MAX_FEED_ENTRIES, MAX_FEEDS_BYTES, MAX_SAY_BYTES,
    Span, check_chat_line, check_say,
};

use crate::boards::{Boards, Source};
use crate::clock;
use crate::controls::Controls;
use crate::events::{EventLog, Happened};
use crate::styled::ShownStyled;

/// The least height of a feed's entries, in points, however little room its layout leaves it.
const LEAST_HEIGHT: f32 = 60.0;

/// The room the Send button takes beside the field, in points.
const SEND_ROOM: f32 = 64.0;

/// One entry of a feed, as the canvas keeps it, in memory and on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Its number in its feed: from 1, never given again while the board lasts.
    pub entry: u64,
    /// Who wrote it: the agent of the board's session, the person, or the stand-in.
    pub by: Source,
    /// When it was written, in seconds since the Unix epoch, to the millisecond.
    pub time: f64,
    /// Its words: the agent's spans, or the person's line as one plain span.
    pub spans: Vec<Span>,
    /// The number of its `chat` event in the log of the board's session, for a line of the person's or the
    /// stand-in's, so that its who-line says whether the agent was given it (canvas #46); none for an agent's line,
    /// and for a line kept before the canvas kept it, which says neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<u64>,
}

impl Entry {
    /// Who wrote it, as the feed says it to the person: "You" for the person, "stand-in" for the stand-in, and the
    /// agent with its session's name in brackets, a form a person's entry never takes, whatever the session is called.
    pub fn who(&self, session: &Id) -> String {
        match self.by {
            Source::Person => "You".to_owned(),
            Source::StandIn => "stand-in".to_owned(),
            Source::Agent => format!("agent ({session})"),
            // No clock writes an entry: a file that says one did does not read ([`check_kept`]).
            Source::Clock => "clock".to_owned(),
        }
    }
}

/// One feed's entries, oldest first, and the number the next one takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feed {
    /// The number the next entry takes: one more than every number given, those of entries gone included.
    pub next: u64,
    /// The entries, oldest first. Changed only through the feed's own methods, which keep [`Feed::bytes`].
    pub entries: Vec<Entry>,
    /// The bytes of its entries, each counted as the JSON it is kept in ([`entry_bytes`]): counted as the feed is read
    /// and as entries come and go, and never written.
    #[serde(skip)]
    bytes: usize,
}

impl Default for Feed {
    fn default() -> Self {
        Self::of(1, Vec::new())
    }
}

impl Feed {
    /// A feed of `entries`, oldest first, whose next entry takes the number `next`, with its bytes counted.
    pub fn of(next: u64, entries: Vec<Entry>) -> Self {
        let bytes = entries.iter().map(entry_bytes).sum();
        Self {
            next,
            entries,
            bytes,
        }
    }

    /// The bytes of its entries, each counted as the JSON it is kept in.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Adds `entry` as the newest.
    fn push(&mut self, entry: Entry) {
        self.bytes += entry_bytes(&entry);
        self.entries.push(entry);
    }

    /// Takes the newest entry away.
    fn pop(&mut self) -> Option<Entry> {
        let entry = self.entries.pop()?;
        self.bytes -= entry_bytes(&entry);
        Some(entry)
    }

    /// Lets the oldest entry go.
    fn pop_oldest(&mut self) -> Option<Entry> {
        if self.entries.is_empty() {
            return None;
        }
        let entry = self.entries.remove(0);
        self.bytes -= entry_bytes(&entry);
        Some(entry)
    }

    /// Puts `entry` back as the oldest.
    fn push_oldest(&mut self, entry: Entry) {
        self.bytes += entry_bytes(&entry);
        self.entries.insert(0, entry);
    }
}

/// A board's feeds, by the id of the feed item whose entries they are.
pub type Feeds = BTreeMap<Id, Feed>;

/// Counts the bytes written to it.
struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The bytes `entry` takes as the JSON it is kept in, which [`MAX_FEEDS_BYTES`] counts.
pub fn entry_bytes(entry: &Entry) -> usize {
    let mut counted = ByteCount(0);
    // INTENTIONAL: an entry always writes; a write that failed would count as what it wrote.
    let _ = serde_json::to_writer(&mut counted, entry);
    counted.0
}

/// Adds `entry` to the feed `item` of `feeds`, as its next number, and lets entries go past the caps: the feed's
/// oldest past [`MAX_FEED_ENTRIES`], and then the board's oldest past [`MAX_FEEDS_BYTES`] over all its feeds, by
/// when they were written, whichever feed holds them, but never the entry just added. A feed left with no entries
/// stays, with the number its next entry takes. Answers what changed, which [`Added::undo`] takes back.
pub fn add(
    feeds: &mut Feeds,
    item: &Id,
    by: Source,
    spans: Vec<Span>,
    event: Option<u64>,
) -> Added {
    let created = !feeds.contains_key(item);
    let feed = feeds.entry(item.clone()).or_default();
    let number = feed.next;
    feed.push(Entry {
        entry: number,
        by,
        time: crate::events::now(),
        spans,
        event,
    });
    feed.next += 1;
    let mut gone = Vec::new();
    while feed.entries.len() > MAX_FEED_ENTRIES {
        let Some(oldest) = feed.pop_oldest() else {
            break;
        };
        gone.push((item.clone(), oldest));
    }
    let mut total: usize = feeds.values().map(Feed::bytes).sum();
    while total > MAX_FEEDS_BYTES {
        let oldest = feeds
            .iter()
            .filter_map(|(id, feed)| {
                let first = feed.entries.first()?;
                (id != item || first.entry != number).then_some((first.time, id))
            })
            .min_by(|one, other| one.0.total_cmp(&other.0))
            .map(|(_, id)| id.clone());
        let Some(id) = oldest else {
            break;
        };
        let Some(entry) = feeds.get_mut(&id).and_then(Feed::pop_oldest) else {
            break;
        };
        total -= entry_bytes(&entry);
        gone.push((id, entry));
    }
    Added {
        item: item.clone(),
        number,
        created,
        gone,
    }
}

/// What [`add`] changed in a board's feeds: the entry it added, and those that went past the caps, in the order they
/// went.
#[derive(Debug)]
pub struct Added {
    /// The feed the entry went to.
    item: Id,
    /// The entry's number.
    pub number: u64,
    /// Whether the feed had no entry, nor any number given, before.
    created: bool,
    /// The entries that went, each with its feed's id.
    gone: Vec<(Id, Entry)>,
}

impl Added {
    /// Takes back what [`add`] changed in `feeds`, as for an entry the disk could not keep: the entry goes, its number
    /// is free again, and those that went come back, each feed's oldest first again.
    pub fn undo(self, feeds: &mut Feeds) {
        if let Some(feed) = feeds.get_mut(&self.item) {
            feed.pop();
            feed.next = self.number;
        }
        for (id, entry) in self.gone.into_iter().rev() {
            feeds.entry(id).or_default().push_oldest(entry);
        }
        if self.created {
            feeds.remove(&self.item);
        }
    }
}

/// Whether `feeds`, as a board's file of feeds holds them, are what the canvas keeps: at most [`MAX_FEED_ENTRIES`]
/// entries a feed and [`MAX_FEEDS_BYTES`] over all of them; each entry's `time` a finite number of seconds in the years
/// 0 to 9999 ([`clock::in_range`]); an agent's spans as `say` takes them ([`check_say`]); and a line of the person's
/// or the stand-in's one plain span of at most [`MAX_CHAT_LINE_BYTES`]. Says what is wrong with the first that is
/// not.
pub fn check_kept(feeds: &Feeds) -> Result<(), String> {
    for (id, feed) in feeds {
        if feed.entries.len() > MAX_FEED_ENTRIES {
            return Err(format!(
                "feed `{id}` holds {} entries, past the {MAX_FEED_ENTRIES} a feed keeps",
                feed.entries.len()
            ));
        }
        for entry in &feed.entries {
            let number = entry.entry;
            if !clock::in_range(entry.time) {
                return Err(format!(
                    "entry {number} of feed `{id}` gives a `time` of {}, not one of the years 0 to 9999",
                    entry.time
                ));
            }
            match entry.by {
                Source::Clock => {
                    return Err(format!(
                        "entry {number} of feed `{id}` is a clock's, and no clock writes an entry"
                    ));
                }
                Source::Agent => check_say(&entry.spans).map_err(|failure| {
                    format!(
                        "entry {number} of feed `{id}` holds spans a `say` refuses: {}",
                        failure.message
                    )
                })?,
                Source::Person | Source::StandIn => match entry.spans.as_slice() {
                    [span]
                        if *span == Span::plain(span.text.clone())
                            && span.text.len() <= MAX_CHAT_LINE_BYTES => {}
                    _ => {
                        return Err(format!(
                            "entry {number} of feed `{id}` is a line of the person's that is not one plain span of \
                             at most {MAX_CHAT_LINE_BYTES} bytes"
                        ));
                    }
                },
            }
        }
    }
    let bytes: usize = feeds.values().map(Feed::bytes).sum();
    if bytes > MAX_FEEDS_BYTES {
        return Err(format!(
            "its entries take {bytes} bytes, past the {MAX_FEEDS_BYTES} a board keeps"
        ));
    }
    Ok(())
}

/// Sends `line` in the field of the feed `item` of the session's board, as `by`, the person in the window or the
/// stand-in in the person's place: a line end in it is a space, and the spaces at its two ends are dropped; a line
/// that is blank then is not sent, and answers `None`. The line is kept as the feed's entry, one plain span
/// ([`Boards::say`]), and then recorded as a `chat` event by `by` in the session's log: a line that is not kept is no
/// event, and fails. The entry keeps the number its event takes, the session's next ([`EventLog::next_seq`]), as it
/// is kept, so that its who-line says whether the agent was given it (canvas #46): nothing comes between the two in
/// the frame. Answers the entry's number.
pub fn send(
    by: Source,
    session: &Id,
    board: &Id,
    (item, line): (&Id, &str),
    boards: &mut Boards,
    events: &mut EventLog,
) -> Result<Option<u64>, Failure> {
    let line = line.replace(['\r', '\n'], " ");
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    check_chat_line(line)?;
    let next = events.next_seq(session);
    let entry = boards.say_numbered(
        session,
        board,
        item,
        by,
        vec![Span::plain(line)],
        Some(next),
    )?;
    let seq = events.append(
        session,
        board,
        by,
        Happened::Chat {
            item: item.clone(),
            entry,
            text: line.to_owned(),
        },
    );
    debug_assert_eq!(seq, next, "the entry keeps the number of its event");
    Ok(Some(entry))
}

/// The words of a field that take at most `most` bytes: what is typed or pasted past that is cut at the last whole
/// character that fits, so the field takes no more.
struct Capped<'a> {
    text: &'a mut String,
    most: usize,
}

impl Capped<'_> {
    /// The byte where the character `index` starts, or the end.
    fn byte(&self, index: CharIndex) -> usize {
        self.text
            .char_indices()
            .nth(index.0)
            .map_or(self.text.len(), |(byte, _)| byte)
    }
}

impl egui::TextBuffer for Capped<'_> {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.text.as_str()
    }

    fn insert_text(&mut self, text: &str, char_index: CharIndex) -> usize {
        let room = self.most.saturating_sub(self.text.len());
        let mut fits = text.len().min(room);
        while !text.is_char_boundary(fits) {
            fits -= 1;
        }
        let at = self.byte(char_index);
        self.text.insert_str(at, &text[..fits]);
        text[..fits].chars().count()
    }

    fn delete_char_range(&mut self, char_range: Range<CharIndex>) {
        let (start, end) = (self.byte(char_range.start), self.byte(char_range.end));
        self.text.drain(start..end.max(start));
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Capped<'static>>()
    }
}

/// The id of the field of the feed `item` among a page's widgets, by its board's `salt`.
pub fn field_id(salt: egui::Id, item: &Id) -> egui::Id {
    salt.with(("chat field", item.as_str()))
}

/// The id under which a page's egui memory keeps the words of the field of the feed `item`, by its board's `salt`.
fn words_id(salt: egui::Id, item: &Id) -> egui::Id {
    salt.with(("chat words", item.as_str()))
}

/// The inner margin of an entry's frame, in points.
const FRAME_MARGIN: f32 = 6.0;

/// The rounding of an entry's frame's corners, in points.
const FRAME_ROUNDING: u8 = 4;

/// The most of the feed's width an entry's frame takes: so that the agent's, at the left edge, never reaches the right
/// edge, where the person's are.
const FRAME_SHARE: f32 = 0.8;

/// How far toward the theme's selection colour the fill of a person's frame is mixed from the field's background.
const PERSON_TINT: f32 = 0.3;

/// The room between a who-line and the frame under it, in points.
const WHO_GAP: f32 = 2.0;

/// The room under each entry, besides the spacing between widgets, in points.
const ENTRY_GAP: f32 = 4.0;

#[cfg(test)]
thread_local! {
    /// How many entries this thread laid out, for tests to count.
    pub static LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The left and the right edge of the entries of the last feed this thread drew, for tests to hold its frames to.
    pub static EDGES: std::cell::Cell<Option<(f32, f32)>> = const { std::cell::Cell::new(None) };
    /// The id of the scrolling area of the last feed this thread drew, for tests to move its view.
    pub static SCROLLED: std::cell::Cell<Option<egui::Id>> = const { std::cell::Cell::new(None) };
}

/// Whether `by` writes at the feed's right edge: the person, and the stand-in in the person's place.
fn persons(by: Source) -> bool {
    !matches!(by, Source::Agent)
}

/// The fill and the stroke of the frame of an entry by `by` in the theme of `visuals`, each opaque, as bevy_egui blends
/// a translucent colour in linear light, which washes a faint one out: the agent's on the field's background, which
/// the colours of a styled text's spans read on, with the quiet line of a separator; the person's, and the
/// stand-in's, a fill of its own, the field's background mixed toward the selection's colour, with the selection's
/// stroke. The theme's text reads on each at a contrast of 4.5 or more, in the dark and the light theme.
pub fn frame_look(by: Source, visuals: &egui::Visuals) -> (egui::Color32, egui::Stroke) {
    let under = visuals.text_edit_bg_color();
    if !persons(by) {
        return (under, visuals.widgets.noninteractive.bg_stroke);
    }
    let toward = visuals.selection.bg_fill;
    let mix = |from: u8, to: u8| {
        let mixed = f32::from(from) + (f32::from(to) - f32::from(from)) * PERSON_TINT;
        // INTENTIONAL: a mix of two bytes is a byte.
        mixed.round().clamp(0.0, 255.0) as u8
    };
    (
        egui::Color32::from_rgb(
            mix(under.r(), toward.r()),
            mix(under.g(), toward.g()),
            mix(under.b(), toward.b()),
        ),
        visuals.selection.stroke,
    )
}

/// The heights an entry was laid out at: the feed's width then, the entry's height in all, the width its words wrapped
/// at, the widest of their rows, and their height.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Measured {
    width: f32,
    height: f32,
    wrap: f32,
    widest: f32,
    words: f32,
}

/// What an entry holds for an estimate of its height before it is laid out: its characters, and its lines.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Counted {
    chars: usize,
    lines: usize,
}

impl Counted {
    /// The characters and the lines of `entry`'s words.
    fn of(entry: &Entry) -> Self {
        let mut chars = 0;
        let mut lines = 1;
        for span in &entry.spans {
            for character in span.text.chars() {
                chars += 1;
                lines += usize::from(character == '\n');
            }
        }
        Self { chars, lines }
    }
}

/// How the entries of a feed of a width are drawn in a pass: the feed's width, the widest an entry's frame is and the
/// width its words wrap at; and, for an estimate of the height of one not laid out, the body font's row height and
/// the width of one of its characters, and the height of all but its words.
struct Look {
    width: f32,
    most: f32,
    wrap: f32,
    row: f32,
    character: f32,
    besides: f32,
}

impl Look {
    /// The look of the entries of a feed as wide as `ui` leaves it.
    fn of(ui: &egui::Ui) -> Self {
        let width = ui.available_width();
        let most = (width * FRAME_SHARE).floor().max(2.0 * FRAME_MARGIN + 1.0);
        let body = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let (row, character, who) = ui.ctx().fonts_mut(|fonts| {
            (
                fonts.row_height(&body),
                fonts.glyph_width(&body, 'n'),
                fonts.row_height(&small),
            )
        });
        Self {
            width,
            most,
            wrap: most - 2.0 * FRAME_MARGIN,
            row,
            character,
            besides: who + WHO_GAP + 2.0 * FRAME_MARGIN + ENTRY_GAP + ui.spacing().item_spacing.y,
        }
    }

    /// The height of an entry: the one it was laid out at, at this width; or an estimate, from its height at another
    /// width with the part that wraps scaled to this one, or from its characters and lines when it was never laid out.
    fn height(&self, known: Option<Measured>, counted: Counted) -> f32 {
        let words = match known {
            Some(known) if (known.width - self.width).abs() < 0.5 => return known.height,
            Some(known) => {
                // Words that did not wrap keep their rows while they fit; those that wrapped take rows as the width
                // they wrap at shrinks or grows.
                let scale = if known.widest < known.wrap - 1.0 {
                    (known.widest / self.wrap).max(1.0)
                } else {
                    known.wrap / self.wrap
                };
                known.words * scale
            }
            None => {
                let rows = (counted.chars as f32 * self.character / self.wrap).ceil();
                rows.max(counted.lines as f32) * self.row
            }
        };
        self.besides + words.max(self.row)
    }
}

/// Draws one entry of a feed at the cursor of `ui`, across the feed's width, as `look` says, and answers the heights
/// it was laid out at: its who-line, `who` in the quieter colour, and under it its frame, the agent's at the feed's
/// left edge and the person's and the stand-in's at its right ([`frame_look`]), at most [`FRAME_SHARE`] of the
/// feed's width, its words wrapped inside it, drawn as a styled text's spans are and clipped to it, so that nothing
/// an agent's spans draw leaves its frame. The who-line stays above the frame, outside it, on its side.
fn draw_entry(ui: &mut egui::Ui, entry: &Entry, who: String, look: &Look) -> Measured {
    #[cfg(test)]
    LAID_OUT.with(|count| count.set(count.get() + 1));
    let top = ui.cursor().min.y;
    let mine = persons(entry.by);
    let (fill, stroke) = frame_look(entry.by, ui.visuals());
    let mut job = crate::styled::styled_job(ui, &ShownStyled::of(&entry.spans, MAX_SAY_BYTES));
    job.wrap.max_width = look.wrap;
    let words = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
    let who = egui::WidgetText::from(egui::RichText::new(who).weak().small()).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        look.width,
        egui::TextStyle::Small,
    );
    let size = words.size();
    let frame_size = egui::vec2(
        (size.x + 2.0 * FRAME_MARGIN).min(look.most),
        size.y + 2.0 * FRAME_MARGIN,
    );
    let who_height = who.size().y;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(look.width, who_height + WHO_GAP + frame_size.y + ENTRY_GAP),
        egui::Sense::hover(),
    );
    let frame = egui::Rect::from_min_size(
        egui::pos2(
            if mine {
                rect.right() - frame_size.x
            } else {
                rect.left()
            },
            rect.top() + who_height + WHO_GAP,
        ),
        frame_size,
    );
    if ui.is_rect_visible(rect) {
        let who_left = if mine {
            rect.right() - who.size().x
        } else {
            rect.left()
        };
        let weak = ui.visuals().weak_text_color();
        ui.painter()
            .galley(egui::pos2(who_left, rect.top()), who, weak);
        ui.painter().rect(
            frame,
            egui::CornerRadius::same(FRAME_ROUNDING),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(frame.shrink(FRAME_MARGIN)));
        inside.set_clip_rect(frame.intersect(ui.clip_rect()));
        inside.add(egui::Label::new(words));
    }
    Measured {
        width: look.width,
        height: ui.cursor().min.y - top,
        wrap: look.wrap,
        widest: size.x,
        words: size.y,
    }
}

/// Draws the feed `item`, with `chat` its field, on the page `controls` draws, in `room` points of height left of the
/// item when its layout gives it some, or at most the window's height, as a scrolling region is: its entries, oldest
/// first, each under a line in the quieter colour that says who wrote it ([`Entry::who`]) and when, in the canvas's
/// local time ([`clock::hh_mm`]), and for a line of the person's, on a page that shows it, whether the agent was given
/// it ([`receipt`]), in a frame on the side of who wrote it ([`draw_entry`]); as tall as they are, up to
/// the room, and scrolled past that, stuck to the newest entry while the person has not scrolled up.
///
/// Only the entries in sight, or within the view's height above or below it, are laid out. Every other entry takes
/// the height it was laid out at, at this width, or an estimate ([`Look::height`]), from which the positions and the
/// whole height follow: so that the first pass, a snapshot's fresh page and each pass of a resize lay out a few
/// entries, not all of them. An entry above the view whose height turns out other than taken moves the view by as
/// much, in a pass drawn again, so that what the person sees stays where it was.
///
/// Under them, for a feed with `chat`, the field and its Send button ([`draw_field`]). The page's controls note
/// where the field was drawn, as a control's place, for the stand-in.
pub fn draw(
    ui: &mut egui::Ui,
    controls: &mut Controls<'_>,
    item: &HeldItem,
    chat: bool,
    room: Option<f32>,
) {
    let salt = controls.salt();
    let spacing = ui.spacing().item_spacing.y;
    let line = ui.text_style_height(&egui::TextStyle::Body) + spacing;
    let refused = chat
        && controls.takes_input()
        && ui.data(|data| {
            data.get_temp::<String>(refused_id(salt, &item.id))
                .is_some()
        });
    // What the field, the line under it when a line was not sent, and the caption under the entries take, which the
    // entries leave them.
    let field = if chat {
        ui.spacing().interact_size.y.max(line) + spacing + line + if refused { line } else { 0.0 }
    } else {
        0.0
    };
    let caption = if item.caption.is_some()
        || item.live.caption.is_some()
        || controls.caption_of(item).is_some()
    {
        line
    } else {
        0.0
    };
    let room = room.unwrap_or_else(|| ui.ctx().content_rect().height());
    let height = (room - field - caption).max(LEAST_HEIGHT);
    let session = controls.session().cloned();
    let feed = controls.feed(&item.id);
    let count = feed.map_or(0, |feed| feed.entries.len());
    let newest = feed
        .and_then(|feed| feed.entries.last())
        .map(|entry| entry.entry);
    let shown = egui::ScrollArea::vertical()
        .id_salt(salt.with(("feed", item.id.as_str())))
        .auto_shrink([false, true])
        .max_height(height)
        .stick_to_bottom(true)
        .show_viewport(ui, |ui, viewport| {
            let Some(feed) = feed.filter(|feed| !feed.entries.is_empty()) else {
                ui.weak(if chat {
                    "No lines yet. Write one below."
                } else {
                    "No lines yet."
                });
                return (0.0, viewport.top());
            };
            let look = Look::of(ui);
            #[cfg(test)]
            EDGES.with(|edges| {
                let left = ui.cursor().min.x;
                edges.set(Some((left, left + look.width)));
            });
            let view = ui.clip_rect();
            let (near_top, near_bottom) =
                (view.top() - view.height(), view.bottom() + view.height());
            // How much the entries above the view grew, as they were laid out, past the height they were taken at.
            let mut above = 0.0;
            for entry in &feed.entries {
                let key = salt.with((
                    "feed entry",
                    item.id.as_str(),
                    entry.entry,
                    entry.time.to_bits(),
                ));
                let (known, counted) = ui.data_mut(|data| {
                    let known = data.get_temp::<Measured>(key.with("laid out"));
                    let counted = *data
                        .get_temp_mut_or_insert_with(key.with("counted"), || Counted::of(entry));
                    (known, counted)
                });
                let taken = look.height(known, counted);
                let top = ui.cursor().min.y;
                if top > near_bottom || top + taken < near_top {
                    ui.add_space(taken);
                    continue;
                }
                let who = session
                    .as_ref()
                    .map_or_else(|| "agent".to_owned(), |session| entry.who(session));
                let mut who = format!("{who}, {}", clock::hh_mm(entry.time));
                if let Some(receipt) = receipt(controls, &item.id, entry) {
                    who.push_str(", ");
                    who.push_str(receipt);
                }
                let measured = draw_entry(ui, entry, who, &look);
                if top + taken <= view.top() {
                    above += measured.height - taken;
                }
                ui.data_mut(|data| data.insert_temp(key.with("laid out"), measured));
            }
            (above, viewport.top())
        });
    let (above, drawn_at) = shown.inner;
    #[cfg(test)]
    SCROLLED.with(|scrolled| scrolled.set(Some(shown.id)));
    // The view moves by as much as the entries above it grew, unless it is held at the newest entry, which egui keeps
    // it at, and moves there only once the pass is drawn, as after a new entry, or as the entries' heights change.
    let bottom = (shown.content_size.y - shown.inner_rect.height()).max(0.0);
    let at_newest = shown.state.offset.y >= bottom - 0.5;
    let corrected = above.abs() > 0.5 && !at_newest;
    if corrected {
        let mut state = shown.state;
        state.offset.y = (state.offset.y + above).clamp(0.0, bottom);
        state.store(ui.ctx(), shown.id);
    }
    let followed = at_newest && (shown.state.offset.y - drawn_at).abs() > 0.5;
    // A new entry, the first pass, a view held at the newest entry that egui moved after the pass, and a correction of
    // the view take effect only in the next pass: so the pass is drawn again, in the same frame when egui has a pass
    // left, so that no frame shows the feed before it moved.
    let seen = salt.with(("feed seen", item.id.as_str()));
    let shows = (count, newest);
    let changed = ui.data(|data| data.get_temp::<(usize, Option<u64>)>(seen)) != Some(shows);
    if changed {
        ui.data_mut(|data| data.insert_temp(seen, shows));
    }
    if changed || corrected || followed {
        let ctx = ui.ctx();
        let passes = ctx.options(|options| options.max_passes.get());
        if ctx.current_pass_index() + 1 < passes {
            ctx.request_discard("a feed's entries changed");
        } else {
            ctx.request_repaint();
        }
    }
    if chat {
        draw_field(ui, controls, &item.id, session.as_ref());
    }
}

/// What the who-line of `entry`, of the feed `item`, says after when it was written, on a page that shows how the
/// board stands with its agent (canvas #46): "sent" or "read" for a line of the person's or the stand-in's that keeps
/// the number of its `chat` event, while the log keeps that event as the line's; nothing for an agent's line, for one
/// kept before the canvas kept that number, for one whose event the log let go or numbered anew, or on a snapshot's
/// page.
fn receipt(controls: &Controls<'_>, item: &Id, entry: &Entry) -> Option<&'static str> {
    let owned = crate::heard::Owned::Chat {
        item: item.clone(),
        entry: entry.entry,
    };
    entry
        .event
        .filter(|_| persons(entry.by))
        .and_then(|event| controls.receipt(event, &owned))
}

/// The id under which a page's egui memory keeps why the last line sent in the field of the feed `item` was not sent,
/// by its board's `salt`, until the next send or edit.
fn refused_id(salt: egui::Id, item: &Id) -> egui::Id {
    salt.with(("chat refused", item.as_str()))
}

/// Puts the words of `line`, which the person sent in the field of the feed `item` of the page of `salt` in `ctx` and
/// which the canvas did not keep, back into the field, and notes `why`, which the field shows under it in the theme's
/// error colour until the next send or edit ([`draw_field`]).
pub fn not_sent(ctx: &egui::Context, salt: egui::Id, item: &Id, line: String, why: &str) {
    ctx.data_mut(|data| {
        data.insert_temp(words_id(salt, item), line);
        data.insert_temp(refused_id(salt, item), why.to_owned());
    });
}

/// Draws the field of the feed `item` and its Send button: the field of one line, which takes at most
/// [`MAX_CHAT_LINE_BYTES`], with the hint `To <session>`, and the session's whole name above it when the hint does not
/// fit, so that the person sees which agent the line goes to; Send enabled while the field holds more than spaces.
/// Enter in the field as it is pressed, not as it repeats while held, or Send, sends the line ([`Controls::say`]),
/// which empties the field. The field keeps the keyboard after any Enter, a repeat included, as egui's field of one
/// line gives it up on each, so that the person's next letters never reach the board's keys. A line that was not
/// kept comes back into the field ([`not_sent`]), with why under it, in the theme's error colour, until the next send
/// or edit. On a page that takes no input, a snapshot's, the field is drawn empty with its hint, and nothing runs.
fn draw_field(ui: &mut egui::Ui, controls: &mut Controls<'_>, item: &Id, session: Option<&Id>) {
    let salt = controls.salt();
    let live = controls.takes_input();
    let key = words_id(salt, item);
    let mut words: String = if live {
        ui.data_mut(|data| data.get_temp(key)).unwrap_or_default()
    } else {
        String::new()
    };
    let hint = session.map_or_else(
        || "To the agent".to_owned(),
        |session| format!("To {session}"),
    );
    let width = (ui.available_width() - SEND_ROOM).max(40.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let margin = 8.0;
    let wide = ui
        .painter()
        .layout_no_wrap(hint.clone(), font, ui.visuals().weak_text_color())
        .size()
        .x;
    if wide + margin > width {
        // The hint is cut in the field: the whole name above it, wrapped.
        ui.add(egui::Label::new(egui::RichText::new(&hint).weak().small()).wrap());
    }
    let (field, button) = ui
        .horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut Capped {
                    text: &mut words,
                    most: MAX_CHAT_LINE_BYTES,
                })
                .id(field_id(salt, item))
                .hint_text(hint.as_str())
                .desired_width(width)
                .interactive(live),
            );
            let button =
                ui.add_enabled(live && !words.trim().is_empty(), egui::Button::new("Send"));
            (field, button)
        })
        .inner;
    if !live {
        return;
    }
    controls.field_placed(item, &field, ui.clip_rect());
    let refused = refused_id(salt, item);
    if field.changed() {
        ui.data_mut(|data| data.remove::<String>(refused));
    }
    // Enter as it is pressed, which sends; and any Enter, a repeat as well, which ends the field's input.
    let enter = |first: bool| {
        field.lost_focus()
            && ui.input(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            pressed: true,
                            repeat,
                            ..
                        } if !(first && *repeat)
                    )
                })
            })
    };
    if (enter(true) || button.clicked()) && !words.trim().is_empty() {
        ui.data_mut(|data| data.remove::<String>(refused));
        controls.say(item, std::mem::take(&mut words));
    }
    if enter(false) || button.clicked() {
        // The field keeps the keyboard, for the next line.
        field.request_focus();
    }
    ui.data_mut(|data| data.insert_temp(key, words));
    if let Some(why) = ui.data(|data| data.get_temp::<String>(refused)) {
        ui.label(
            egui::RichText::new(format!("Not sent: {why}")).color(ui.visuals().error_fg_color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_entry_reads_back_as_it_was_written_and_says_who_wrote_it() {
        let entry = Entry {
            entry: 3,
            by: Source::StandIn,
            time: 1_765_400_031.25,
            spans: vec![Span::plain("Yes, go ahead.")],
            event: None,
        };
        let kept = serde_json::to_string(&entry).unwrap();
        assert_eq!(
            kept,
            r#"{"entry":3,"by":"stand_in","time":1765400031.25,"spans":[{"text":"Yes, go ahead."}]}"#
        );
        assert_eq!(serde_json::from_str::<Entry>(&kept).unwrap(), entry);
        assert!(
            serde_json::from_str::<Entry>(r#"{"entry":1,"by":"agent","time":1,"spans":[],"x":1}"#)
                .is_err()
        );
        let you = Id::new("You").unwrap();
        let by = |by| Entry {
            by,
            ..entry.clone()
        };
        assert_eq!(by(Source::Person).who(&you), "You");
        assert_eq!(by(Source::StandIn).who(&you), "stand-in");
        assert_eq!(
            by(Source::Agent).who(&you),
            "agent (You)",
            "never taken for the person"
        );
        assert_eq!(Feed::default().next, 1, "the first entry is number 1");
    }

    #[test]
    fn a_capped_field_takes_no_more_than_its_bytes_and_cuts_at_a_whole_character() {
        use egui::TextBuffer as _;
        let mut text = String::from("ab");
        let mut capped = Capped {
            text: &mut text,
            most: 6,
        };
        assert_eq!(capped.insert_text("é", CharIndex(1)), 1);
        assert_eq!(capped.as_str(), "aéb");
        // Two bytes are left: "ü" fits, and "ö" after it does not, nor any part of it.
        assert_eq!(capped.insert_text("üö", CharIndex(3)), 1);
        assert_eq!(capped.as_str(), "aébü");
        assert_eq!(capped.insert_text("x", CharIndex(0)), 0);
        capped.delete_char_range(CharIndex(1)..CharIndex(2));
        assert_eq!(capped.as_str(), "abü");
        assert_eq!(
            capped.insert_text("xyz", CharIndex(9)),
            2,
            "past the end inserts at the end"
        );
        assert_eq!(text, "abüxy");
    }

    #[test]
    fn a_line_sent_keeps_the_number_of_its_chat_event_across_a_restart_and_an_agents_line_none() {
        use std::time::Duration;

        use crate::persist::Disk;

        let dir = crate::control::tests::TestDir::new("feeds-event-number");
        let path = dir.join("boards");
        let (s1, talk, chat) = (
            Id::new("s1").unwrap(),
            Id::new("talk").unwrap(),
            Id::new("chat").unwrap(),
        );
        let open =
            || crate::boards::Boards::open(Disk::open(&path, Duration::ZERO).unwrap()).unwrap();
        let mut events = EventLog::default();
        events.append(
            &s1,
            &talk,
            Source::Person,
            Happened::Rating {
                helpful: true,
                revision: 1,
            },
        );
        {
            let mut boards = open();
            let feed: HeldItem = serde_json::from_value(
                serde_json::json!({"id": "chat", "content": {"kind": "feed", "chat": true}}),
            )
            .unwrap();
            boards
                .apply(
                    &s1,
                    &talk,
                    crate::boards::document("Talk", vec![feed], None),
                    false,
                )
                .unwrap();
            boards
                .say(
                    &s1,
                    &talk,
                    &chat,
                    Source::Agent,
                    vec![Span::plain("Shall I?")],
                )
                .unwrap();
            send(
                Source::StandIn,
                &s1,
                &talk,
                (&chat, "Yes."),
                &mut boards,
                &mut events,
            )
            .unwrap();
        }
        let back = open();
        let entries = &back.find(&s1, &talk).unwrap().feeds[&chat].entries;

        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.by, entry.event))
                .collect::<Vec<_>>(),
            [(Source::Agent, None), (Source::StandIn, Some(2))],
            "the line keeps the number of its event, the session's second"
        );
        assert_eq!(events.page(&s1, 1, None).events[0].seq, 2);
    }
}
