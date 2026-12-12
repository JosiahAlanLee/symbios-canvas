//! Chat (canvas #45): a conversation on a board, as a `feed` item shows it. The agent of the board's session adds its
//! lines with `say`, as styled text ([`check_say`]); the person writes theirs in the feed's own field, which only the
//! person fills and sends, and each line of theirs reaches the session as a `chat` event, never as an answer. A
//! feed's entries are kept beside its board, never in a revision, as notes are, by the feed's id.
//!
//! A feed holds no content, as a control holds none: it travels in the document as it is put, and `board_get` answers
//! it so, with how many entries it has now ([`HeldContent::Feed`](crate::HeldContent::Feed)).

use serde::{Deserialize, Serialize};

use crate::{Code, Failure, MAX_CHAT_LINE_BYTES, MAX_SAY_BYTES, MAX_SAY_SPANS, Span, check_styled};

/// A feed, as an item's content carries it: `{"kind": "feed", "chat": true}`. It shows a conversation's entries,
/// oldest first, each with who wrote it and when, at most [`MAX_FEED_ENTRIES`](crate::MAX_FEED_ENTRIES) of them, the
/// oldest going as a new one comes past that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feed {
    /// Whether the person writes into it: a feed with `chat` draws under its entries a field of one line and a Send
    /// button, the canvas's own, which no request, document, control or action sets, fills, reads or sends. False
    /// when not given, and written as none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
}

/// Checks the spans of a `say`, the agent's line, before the board or the feed is looked at: 1 to [`MAX_SAY_SPANS`]
/// spans ([`Code::BadContent`] for none, [`Code::TooLarge`] past it), at most [`MAX_SAY_BYTES`] of words together
/// ([`Code::TooLarge`]), not blank ([`Code::BadContent`]), and each span as a styled text's takes it
/// ([`check_styled`]), but without `link`, as a feed's entry runs nothing ([`Code::BadContent`] at its place, such as
/// `spans[2].link`). The canvas checks so first; the command line checks so before it sends the call.
pub fn check_say(spans: &[Span]) -> Result<(), Failure> {
    if spans.is_empty() {
        return Err(Failure::new(
            Code::BadContent,
            "a `say` carries no spans, and a line has 1 to 1,000",
            "give the line's words as spans, such as [{\"text\": \"Done.\"}]",
        ));
    }
    if spans.len() > MAX_SAY_SPANS {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "a `say` carries {} spans, past the cap of {MAX_SAY_SPANS}",
                spans.len()
            ),
            "say less in one line, or in fewer spans: join the spans of one style",
        ));
    }
    let bytes: usize = spans.iter().map(|span| span.text.len()).sum();
    if bytes > MAX_SAY_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("a `say` holds {bytes} bytes of words, past the cap of {MAX_SAY_BYTES}"),
            "say less in one line: a longer text goes on an item of the board, which the line can name",
        ));
    }
    if spans.iter().all(|span| span.text.trim().is_empty()) {
        return Err(Failure::new(
            Code::BadContent,
            "a `say` carries no words: its spans are blank",
            "write what the line says: at least one character that is not a space",
        ));
    }
    if let Some(index) = spans.iter().position(|span| span.link.is_some()) {
        return Err(Failure::new(
            Code::BadContent,
            format!("`spans[{index}].link` names a link, and a feed's entry has none"),
            "leave `link` out of a line's spans: a line runs nothing, and a link belongs to a styled text's item",
        ));
    }
    check_styled(spans)
}

/// Checks a line of the person's for a feed's field, as the stand-in's `chat` step carries it: at most
/// [`MAX_CHAT_LINE_BYTES`] bytes ([`Code::TooLarge`]), which is as much as the field takes. A blank line is no
/// failure: the field sends none, as it sends none for the person.
pub fn check_chat_line(text: &str) -> Result<(), Failure> {
    if text.len() > MAX_CHAT_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "a chat line holds {} bytes, past the {MAX_CHAT_LINE_BYTES} a feed's field takes",
                text.len()
            ),
            "write a shorter line",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn spans(value: serde_json::Value) -> Vec<Span> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_feed_reads_and_writes_chat_only_when_true_and_refuses_any_other_field() {
        for (wire, feed) in [
            (json!({}), Feed { chat: false }),
            (json!({"chat": false}), Feed { chat: false }),
            (json!({"chat": true}), Feed { chat: true }),
        ] {
            assert_eq!(serde_json::from_value::<Feed>(wire).unwrap(), feed);
        }
        assert_eq!(
            serde_json::to_value(Feed { chat: false }).unwrap(),
            json!({})
        );
        assert_eq!(
            serde_json::to_value(Feed { chat: true }).unwrap(),
            json!({"chat": true})
        );
        assert!(serde_json::from_value::<Feed>(json!({"chat": "yes"})).is_err());
        assert!(serde_json::from_value::<Feed>(json!({"chat": true, "value": "x"})).is_err());
    }

    #[test]
    fn a_say_takes_1_to_1000_spans_of_at_most_16_kib_of_words_without_links() {
        check_say(&spans(
            json!([{"text": "Done: "}, {"text": "3 files", "strong": true}]),
        ))
        .unwrap();
        let most: Vec<Span> = (0..MAX_SAY_SPANS).map(|_| Span::plain("a")).collect();
        check_say(&most).unwrap();
        check_say(&[Span::plain("a".repeat(MAX_SAY_BYTES))]).unwrap();

        let code = |spans: &[Span]| check_say(spans).unwrap_err();
        assert_eq!(code(&[]).code, Code::BadContent);
        let past: Vec<Span> = (0..=MAX_SAY_SPANS).map(|_| Span::plain("a")).collect();
        assert_eq!(code(&past).code, Code::TooLarge);
        let long = code(&[Span::plain("a".repeat(MAX_SAY_BYTES)), Span::plain("b")]);
        assert_eq!(long.code, Code::TooLarge);
        assert!(long.message.contains("16385 bytes"), "{long:?}");
        assert_eq!(code(&[Span::plain(" \n\t")]).code, Code::BadContent);
        let linked = code(&spans(
            json!([{"text": "a"}, {"text": "b", "link": "open"}]),
        ));
        assert_eq!(linked.code, Code::BadContent);
        assert!(linked.message.contains("`spans[1].link`"), "{linked:?}");
        let colour = code(&spans(json!([{"text": "a", "color": "mauve"}])));
        assert_eq!(colour.code, Code::BadContent);
        assert!(colour.message.contains("`spans[0].color`"), "{colour:?}");
        let size = code(&spans(json!([{"text": "a"}, {"text": "b", "size": 9}])));
        assert!(size.message.contains("`spans[1].size`"), "{size:?}");
    }

    #[test]
    fn a_chat_line_holds_at_most_4096_bytes_and_a_blank_one_is_no_failure() {
        check_chat_line("").unwrap();
        check_chat_line("   ").unwrap();
        check_chat_line(&"é".repeat(MAX_CHAT_LINE_BYTES / 2)).unwrap();
        let past = check_chat_line(&"a".repeat(MAX_CHAT_LINE_BYTES + 1)).unwrap_err();
        assert_eq!(past.code, Code::TooLarge);
    }
}
