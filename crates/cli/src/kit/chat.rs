//! `canvas chat`: a board of one feed the person writes in, for a conversation with the agent: the agent adds its
//! lines with `canvas say`, and the person's come as `chat` events.

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{Failure, Id};

use super::Written;
use crate::commands::{SESSION, SNAPSHOT};
use crate::words::{Takes, Words, id};

/// What `canvas chat` takes.
pub const TAKES: Takes = Takes {
    name: "chat",
    usage: "canvas chat <board> [--title <title>] [--show] [--snapshot <path>] [--session <session>]",
    arguments: &["<board>"],
    values: &["title", SNAPSHOT, SESSION],
    flags: &["show"],
    repeats: &[],
};

/// What `canvas chat` does, as `canvas help` says it.
pub const DOES: &str = "make a board a chat: one feed, the item `chat`, with a field under its lines where the \
                        person writes to this session, its hint \"To <session>\". The board becomes this one item \
                        and nothing else, as `board apply` makes a board what a document says, with the title \
                        \"Chat\" unless --title gives one; --show brings its tab to the front inside the canvas, and \
                        with --snapshot <path> the board is drawn to that file once it is applied, as for `board \
                        apply`. The lines are kept beside the board, as notes are, so the same command again keeps \
                        the conversation and makes no revision. The answer adds `feed`, the item's id. The agent \
                        adds its lines with `canvas say`; each line the person sends comes as a `chat` event (`canvas \
                        events`), and `canvas say --wait` waits for the next one";

/// An example of `canvas chat`, as a shell takes it.
pub const EXAMPLE: &str = "canvas chat talk --show";

/// The id of the feed `canvas chat` puts on its board.
pub const FEED: &str = "chat";

/// The title of the board `canvas chat` applies when `--title` gives none.
pub const TITLE: &str = "Chat";

/// The board `canvas chat` applies: the one its words name.
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.argument(0))
}

/// What `canvas chat` writes from its words: the board as one feed with `chat`, the item [`FEED`], under `--title`
/// or [`TITLE`]; its tab brought to the front with `--show`; and `feed` added to the answer.
pub fn write(words: &Words) -> Result<Written, Failure> {
    let document = json!({
        "title": words.value("title").unwrap_or(TITLE),
        "items": [{"id": FEED, "content": {"kind": "feed", "chat": true}}],
    });
    Ok(Written {
        document,
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("feed".to_owned(), Value::from(FEED))]),
    })
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::Code;

    use super::*;
    use crate::Env;
    use crate::document;

    /// `line` as `canvas chat` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    #[test]
    fn a_chat_is_a_board_of_one_feed_the_person_writes_in_titled_chat() {
        let line = words(&["talk"]);
        let written = write(&line).unwrap();

        assert_eq!(board(&line), Ok(Id::new("talk").unwrap()));
        assert_eq!(
            written.document,
            json!({"title": "Chat", "items": [{"id": "chat", "content": {"kind": "feed", "chat": true}}]})
        );
        assert!(!written.show && !written.reset_state && written.wait.is_none());
        assert_eq!(Value::Object(written.adds), json!({"feed": "chat"}));
        // The document reads as `board apply` reads a file's, and names no file.
        let read = document::read_text(&written.document.to_string(), &Env::default()).unwrap();
        assert!(read.files.is_empty());
    }

    #[test]
    fn the_title_and_show_are_the_words_and_a_board_that_is_no_id_is_refused() {
        let written = write(&words(&["talk", "--title", "Review chat", "--show"])).unwrap();
        let refused = board(&words(&["a/b"])).unwrap_err();

        assert_eq!(written.document["title"], "Review chat");
        assert!(written.show);
        assert_eq!(refused.code, Code::BadId);
    }
}
