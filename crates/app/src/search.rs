//! The search of `board_list` (canvas #34): which boards hold every word an agent looks for, so that a later agent
//! session finds a board of its desk, or of another desk, by what it shows rather than by its id.

use symbios_canvas_protocol::HeldContent;

use crate::boards::Board;
use crate::store::Store;

/// Whether `board` holds each of `words`, lowercased as [`symbios_canvas_protocol::search_words`] gives them, case
/// aside: in its session's name, its id or its title; in an item's id, title or caption, an image's words or a
/// table's columns; in a note's text; or, read from `store`, in a text, a Markdown source, a styled text or a code
/// view, as the store keeps it. What is cheap is looked through first, and a content is read only for a word not found
/// yet. No words match every board.
pub fn matches(board: &Board, words: &[String], store: Option<&Store>) -> bool {
    let mut left: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut cheap = vec![
        board.session.as_str(),
        board.id.as_str(),
        board.title.as_str(),
    ];
    for item in &board.items {
        cheap.push(item.id.as_str());
        cheap.extend(item.title.as_deref());
        cheap.extend(item.caption.as_deref());
        match &item.content {
            HeldContent::Image { alt: Some(alt), .. } => cheap.push(alt),
            HeldContent::Table { columns, .. } => cheap.extend(columns.iter().map(String::as_str)),
            _ => {}
        }
    }
    cheap.extend(board.notes.list.iter().map(|note| note.text.as_str()));
    for text in cheap {
        if found(&mut left, text) {
            return true;
        }
    }
    let Some(store) = store else {
        return left.is_empty();
    };
    for item in &board.items {
        let (HeldContent::Text { hash, .. }
        | HeldContent::Markdown { hash, .. }
        | HeldContent::Styled { hash, .. }
        | HeldContent::Code { hash, .. }) = &item.content
        else {
            continue;
        };
        // A content the store no longer reads holds no word.
        if let Ok(bytes) = store.get(hash)
            && found(&mut left, &String::from_utf8_lossy(&bytes))
        {
            return true;
        }
    }
    left.is_empty()
}

/// Takes out of `left` each word that `text` holds, case aside; whether none is left.
fn found(left: &mut Vec<&str>, text: &str) -> bool {
    if !left.is_empty() {
        let text = text.to_lowercase();
        left.retain(|word| !text.contains(word));
    }
    left.is_empty()
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::{HeldItem, Id, search_words};

    use super::*;
    use crate::boards::{Boards, Source, document};
    use crate::control::tests::TestDir;
    use crate::notes::Spot;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn a_board_matches_when_it_holds_every_word_in_its_names_its_items_its_notes_or_its_texts() {
        let dir = TestDir::new("search");
        let store = Store::open(&dir.join("store"), u64::MAX).unwrap();
        let words = "The new hair loses its SHINE at the back.";
        let hash = store.put(words.as_bytes()).unwrap();
        let shown = HeldItem {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("finding"),
            title: Some("Review of 0.26.2".into()),
            caption: None,
            content: HeldContent::Markdown {
                hash: hash.as_str().to_owned(),
                size: words.len() as u64,
            },
        };
        let (s1, plan) = (id("hub"), id("hair-plan"));
        let mut boards = Boards::default();
        boards
            .apply(
                &s1,
                &plan,
                document("Avatar work", vec![shown], None),
                false,
            )
            .unwrap();
        boards
            .add_note(
                &s1,
                &plan,
                Source::Person,
                "Darker roots, please.".into(),
                Spot::default(),
                None,
            )
            .unwrap();
        let board = boards.find(&s1, &plan).unwrap();
        let search = |search: &str, store: Option<&Store>| {
            matches(board, &search_words(search).unwrap(), store)
        };

        for hit in [
            "hub",
            "HAIR-plan avatar",
            "review 0.26.2",
            "finding",
            "darker roots",
            "shine back",
            "",
        ] {
            assert!(search(hit, Some(&store)), "{hit}");
        }
        for miss in ["shine fur", "notes", "roots beard"] {
            assert!(!search(miss, Some(&store)), "{miss}");
        }
        assert!(!search("shine", None), "a text is read from the store");
        assert!(search("avatar", None));
    }
}
