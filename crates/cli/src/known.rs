//! What the running canvas knows, from its answer to `describe`, against what this command line knows and sends: so
//! that a call the canvas refuses for something it lacks is answered with what it lacks and how to get a canvas that
//! has it, and so that `canvas kinds` can say what only the command line knows.
//!
//! The command line is often newer than the canvas that runs, as the kit grows while the canvas stays up. An
//! addition never raises the protocol number, so such a canvas reads every call it knows the shape of, and refuses
//! one that uses what it lacks as it refuses any call it cannot read, or a request it does not answer yet; and a long
//! call of a request that carries content, which it does not know, as too large.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use symbios_canvas_protocol::describe::{self, Description, FieldInfo};
use symbios_canvas_protocol::{
    Answer, Call, Change, Code, Failure, Item, ItemSet, Node, Request, StateValue,
};

use crate::client;

/// What the running canvas says it knows.
#[derive(Debug, Clone, PartialEq)]
pub enum Described {
    /// Its answer to `describe`, boxed, as it is far larger than the others.
    Canvas(Box<Description>),
    /// No canvas answers on the socket.
    NoCanvas,
    /// A canvas that cannot read `describe`: one of a build from before it, older than this command line.
    Older,
    /// Asking failed otherwise: the failure.
    Failed(Failure),
}

/// The longest the command line waits for a description. A canvas answers `describe` within a frame; one that keeps
/// it waiting longer is stuck, and after a refusal it has just made the command line wait for that.
const ASK_WITHIN: Duration = Duration::from_secs(5);

/// What the canvas on `socket` knows, as it answers `describe`, waited for at most a few seconds.
pub fn describe(socket: &Path) -> Described {
    describe_within(socket, ASK_WITHIN)
}

/// What the canvas on `socket` knows, waiting for its answer at most `within`.
fn describe_within(socket: &Path, within: Duration) -> Described {
    let reply = match client::call_within(socket, &Call::new(None, Request::Describe), within) {
        Ok(reply) => reply,
        Err(failure) if failure.code == Code::NotRunning => return Described::NoCanvas,
        Err(failure) => return Described::Failed(failure),
    };
    match reply.answer {
        Answer::Done(result) => match serde_json::from_value(result) {
            Ok(description) => Described::Canvas(Box::new(description)),
            Err(error) => Described::Failed(Failure::new(
                Code::Internal,
                format!("the canvas's description does not read: {error}"),
                "this is a bug in the canvas or in this command line: report it with the command",
            )),
        },
        // A canvas refuses a request it does not know as a call it cannot read.
        Answer::Failed(failure) if failure.code == Code::BadRequest => Described::Older,
        Answer::Failed(failure) => Described::Failed(failure),
    }
}

/// What `call` uses that `canvas` does not have, each named once for a message: its request; for an `item_put`, the
/// item's fields, its content's kind, that kind's fields and the live properties it gives the kind; for a
/// `board_apply`, its own fields, the same of each item, the keys its layout's nodes use, and the types of its state's
/// starting values; for a `board_patch`, each change's key, the same of each item it puts and each layout it sets, the
/// fields each `set` gives, and the types of the starting values it declares; for a `layout_set`, the keys its nodes
/// use; for a `state_set`, the types of its values; for a `snapshot` with `moments`, those, which a canvas that
/// describes no `snapshot_moments` among its limits lacks (canvas #51), and its `full`, which a canvas that answers
/// requests but describes no `full` among the fields of a `snapshot` lacks (canvas #57); and the full view (canvas
/// #52), which a canvas that describes no `page_points` among its limits lacks: a `board_show`'s `full`, and a
/// layout's `pages` node that gives the size of its page ([`Node::sized_pages`]); and a `board_list`'s `search`,
/// which a canvas that describes no `search_bytes` among its limits lacks (canvas #34); and, first of all, the
/// operators its expressions use that the canvas does not list among its own (canvas #85). Each is read from
/// the call as it goes out, so nothing the canvas reads goes unchecked. A list the description leaves empty says
/// nothing, as a description of another build may lack it, and is not checked against.
///
/// A canvas from before a board's state describes neither the fields of a `board_apply` nor the changes of a
/// `board_patch`, so where its requests lack `state_set`, which came with the state, a `board_apply`'s `state` and
/// `reset_state` and a patch's `state` change are what it lacks.
pub fn missing(call: &Call, canvas: &Description) -> Vec<String> {
    let command = call.request.command();
    if !canvas.requests.is_empty() && !canvas.requests.iter().any(|known| known == command) {
        return vec![format!("the request `{command}`")];
    }
    let stateless =
        !canvas.requests.is_empty() && !canvas.requests.iter().any(|known| known == "state_set");
    let mut lacks = Vec::new();
    operators_lack(&call.request, canvas, &mut lacks);
    match &call.request {
        Request::ItemPut { item, .. } => item_lacks(item, canvas, &mut lacks),
        Request::BoardApply {
            items,
            layout,
            state,
            reset_state,
            ..
        } => {
            fields_lack(
                &call.request,
                &canvas.apply,
                "field",
                "board_apply",
                &mut lacks,
            );
            if stateless {
                for (field, sent) in [("reset_state", *reset_state), ("state", !state.is_empty())] {
                    if sent {
                        push_once(&mut lacks, format!("the field `{field}` of `board_apply`"));
                    }
                }
            }
            for item in items {
                item_lacks(item, canvas, &mut lacks);
            }
            if let Some(layout) = layout {
                layout_lacks(layout, canvas, &mut lacks);
            }
            values_lack(state.values(), canvas, &mut lacks);
        }
        Request::BoardPatch { changes, .. } => {
            for change in changes {
                fields_lack(change, &canvas.changes, "change", "board_patch", &mut lacks);
                if stateless && matches!(change, Change::State(_)) {
                    push_once(&mut lacks, "the change `state` of `board_patch`".to_owned());
                }
                match change {
                    Change::Put(item) => item_lacks(item, canvas, &mut lacks),
                    Change::Set(set) => set_lacks(set, canvas, &mut lacks),
                    Change::Layout(Some(layout)) => layout_lacks(layout, canvas, &mut lacks),
                    Change::State(names) => {
                        values_lack(names.values().flatten(), canvas, &mut lacks)
                    }
                    _ => {}
                }
            }
        }
        Request::StateSet { values, .. } => values_lack(values.values(), canvas, &mut lacks),
        // A canvas from before the search of a board list describes no `search_bytes` among its limits (canvas #34).
        Request::BoardList {
            search: Some(_), ..
        } if !canvas.limits.is_empty() && !canvas.limits.contains_key("search_bytes") => {
            push_once(&mut lacks, "the field `search` of `board_list`".to_owned());
        }
        Request::BoardShow { full: Some(_), .. } if lacks_full_view(canvas) => {
            push_once(&mut lacks, "the field `full` of `board_show`".to_owned());
        }
        Request::Snapshot {
            moments,
            full,
            look,
            ..
        } => {
            if moments.is_some()
                && !canvas.limits.is_empty()
                && !canvas.limits.contains_key("snapshot_moments")
            {
                push_once(&mut lacks, "the field `moments` of `snapshot`".to_owned());
            }
            // A canvas from before a snapshot drawn as the full view describes no fields of a `snapshot` (canvas #57).
            if *full
                && !canvas.requests.is_empty()
                && !canvas.snapshot.iter().any(|field| field.name == "full")
            {
                push_once(&mut lacks, "the field `full` of `snapshot`".to_owned());
            }
            // A canvas from before the look in words describes no `look` among a snapshot's fields (canvas #82).
            if *look
                && !canvas.requests.is_empty()
                && !canvas.snapshot.iter().any(|field| field.name == "look")
            {
                push_once(&mut lacks, "the field `look` of `snapshot`".to_owned());
            }
        }
        Request::LayoutSet {
            layout: Some(layout),
            ..
        } => layout_lacks(layout, canvas, &mut lacks),
        _ => {}
    }
    lacks
}

/// The operators the expressions of `request` use that `canvas` does not list among its own, added to `lacks`
/// (canvas #85): those of an item's `do`, of its links, of a scene's nodes and of its live properties, in an
/// `item_put`, a `board_apply` and a patch's put; of a layout's nodes; and of a document's keys, its `when`s and its
/// clocks. A canvas of the same build number from before an operator cannot read the call, and says only that.
fn operators_lack(request: &Request, canvas: &Description, lacks: &mut Vec<String>) {
    use symbios_canvas_protocol::expression::Holder;

    if canvas.operators.is_empty() {
        return;
    }
    let of_item = |item: &'_ Item| -> Vec<&'static str> {
        Holder::Item(&item.actions, item.lists(), &item.live).operators()
    };
    let of_layout = |layout: &Node| Holder::Layout(layout).operators();
    let mut used = Vec::new();
    match request {
        Request::ItemPut { item, .. } => used.extend(of_item(item)),
        Request::BoardApply {
            items,
            layout,
            keys,
            when,
            clocks,
            ..
        } => {
            used.extend(items.iter().flat_map(of_item));
            used.extend(layout.iter().flat_map(of_layout));
            for (_, actions) in &keys.0 {
                used.extend(Holder::Actions(actions).operators());
            }
            for follows in when {
                used.extend(Holder::Actions(&follows.actions).operators());
            }
            for (_, clock) in &clocks.0 {
                used.extend(Holder::Clock(clock).operators());
            }
        }
        Request::BoardPatch { changes, .. } => {
            for change in changes {
                match change {
                    Change::Put(item) => used.extend(of_item(item)),
                    Change::Layout(Some(layout)) => used.extend(of_layout(layout)),
                    _ => {}
                }
            }
        }
        Request::LayoutSet {
            layout: Some(layout),
            ..
        } => used.extend(of_layout(layout)),
        _ => {}
    }
    for operator in used {
        if !canvas.operators.iter().any(|known| known.name == operator) {
            push_once(lacks, format!("the operator `{operator}`"));
        }
    }
}

/// What `item` uses that `canvas` lacks, added to `lacks`: its fields, its content's kind, that kind's fields, and the
/// live properties it gives, as the canvas lists the kind's.
fn item_lacks(item: &Item, canvas: &Description, lacks: &mut Vec<String>) {
    let Ok(Value::Object(sent)) = serde_json::to_value(item) else {
        return;
    };
    for key in sent.keys().filter(|key| *key != "content") {
        if lacks_field(&canvas.item, key) {
            push_once(lacks, format!("the item's field `{key}`"));
        }
    }
    let Some(Value::Object(content)) = sent.get("content") else {
        return;
    };
    let kind = content
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match canvas.kinds.iter().find(|info| info.kind == kind) {
        Some(info) => {
            for key in content.keys().filter(|key| *key != "kind") {
                if lacks_field(&info.fields, key) {
                    push_once(lacks, format!("the field `{key}` of the kind `{kind}`"));
                }
            }
            for (property, _) in item.live.given() {
                if lacks_field(&info.live, property) {
                    push_once(
                        lacks,
                        format!("the live property `{property}` of the kind `{kind}`"),
                    );
                }
            }
        }
        None if !canvas.kinds.is_empty() => push_once(lacks, format!("the kind `{kind}`")),
        None => {}
    }
}

/// What `set`, a patch's `set` change, gives that `canvas` lacks, added to `lacks`: each field it gives, an item's as
/// the canvas lists an item's fields, and `alt` as it lists an image's.
fn set_lacks(set: &ItemSet, canvas: &Description, lacks: &mut Vec<String>) {
    let Ok(Value::Object(sent)) = serde_json::to_value(set) else {
        return;
    };
    for key in sent.keys().filter(|key| *key != "item") {
        if key == "alt" {
            if let Some(image) = canvas.kinds.iter().find(|info| info.kind == "image")
                && lacks_field(&image.fields, key)
            {
                push_once(lacks, format!("the field `{key}` of the kind `image`"));
            }
        } else if lacks_field(&canvas.item, key) {
            push_once(lacks, format!("the item's field `{key}`"));
        }
    }
}

/// The keys of `sent`, a request of `command` or one of its changes, as `what` names them, that `fields`, the canvas's
/// list of them, lacks, added to `lacks`: `command` and `board`, which every request has, are not looked up.
fn fields_lack(
    sent: &impl serde::Serialize,
    fields: &[FieldInfo],
    what: &str,
    command: &str,
    lacks: &mut Vec<String>,
) {
    let Ok(Value::Object(sent)) = serde_json::to_value(sent) else {
        return;
    };
    for key in sent
        .keys()
        .filter(|key| !matches!(key.as_str(), "command" | "board"))
    {
        if lacks_field(fields, key) {
            push_once(lacks, format!("the {what} `{key}` of `{command}`"));
        }
    }
}

/// The types of `values`, values of a board's state, that `canvas` lacks, added to `lacks`.
fn values_lack<'v>(
    values: impl IntoIterator<Item = &'v StateValue>,
    canvas: &Description,
    lacks: &mut Vec<String>,
) {
    for value in values {
        let name = value.type_of().name();
        if lacks_field(&canvas.values, name) {
            push_once(lacks, format!("the type `{name}` of a state value"));
        }
    }
}

/// The keys of `layout`'s nodes that `canvas` lacks, added to `lacks`.
fn layout_lacks(layout: &Node, canvas: &Description, lacks: &mut Vec<String>) {
    if layout.sized_pages().is_some() && lacks_full_view(canvas) {
        push_once(lacks, PAGE_SIZE_LACKED.to_owned());
    }
    let Ok(sent) = serde_json::to_value(layout) else {
        return;
    };
    let mut keys = BTreeSet::new();
    node_keys(&sent, &mut keys);
    for key in keys {
        if lacks_field(&canvas.layout, &key) {
            push_once(lacks, format!("the layout's key `{key}`"));
        }
    }
}

/// How [`missing`] names a layout's `pages` node that gives the size of its page, which a canvas without the full view
/// reads as the `size` of a child of layers, and refuses as `bad_layout`.
const PAGE_SIZE_LACKED: &str = "a `pages` node's `size` (the full view)";

/// Whether `canvas` says that it lacks the full view (canvas #52): it describes limits, and `page_points`, the most
/// points of a side of a page in the full view, is not among them. A description without limits says nothing.
fn lacks_full_view(canvas: &Description) -> bool {
    !canvas.limits.is_empty() && !canvas.limits.contains_key("page_points")
}

/// Whether `call` uses the full view (canvas #52): a `board_show` that gives `full`, a `snapshot` drawn as the full
/// view draws it (canvas #57), or a layout with a `pages` node that gives the size of its page, in a `board_apply`, a
/// `board_patch` or a `layout_set`. A canvas from before it
/// refuses the first as a call it cannot read, but the second as a bad layout, as it reads such a `size` as a child of
/// layers' ([`older_before`]).
fn uses_full_view(request: &Request) -> bool {
    let sized = |layout: &Option<Node>| {
        layout
            .as_ref()
            .is_some_and(|node| node.sized_pages().is_some())
    };
    match request {
        Request::BoardShow { full, .. } => full.is_some(),
        Request::Snapshot { full, .. } => *full,
        Request::BoardApply { layout, .. } | Request::LayoutSet { layout, .. } => sized(layout),
        Request::BoardPatch { changes, .. } => changes
            .iter()
            .any(|change| matches!(change, Change::Layout(layout) if sized(layout))),
        _ => false,
    }
}

/// Before `call` is sent to the canvas on `socket`, when it uses the full view ([`uses_full_view`]), the failure that
/// says that the canvas is too old for it, with what it lacks ([`missing`]) and how to get a canvas that has it; so
/// that `canvas slides` and `canvas board show --full` say so, and send nothing, rather than pass on a refusal that
/// names something else, such as a layout's `size` on a node outside `layers`. `None`, and the canvas is not asked,
/// for any other call; and when the canvas has the full view, or no canvas answers, or asking fails, so that the call
/// goes and its answer stands. The description is waited for at most a few seconds.
pub fn older_before(socket: &Path, call: &Call) -> Option<Failure> {
    if !uses_full_view(&call.request) {
        return None;
    }
    let said = match describe(socket) {
        Described::Canvas(canvas) => {
            let lacks = missing(call, &canvas);
            if lacks.is_empty() {
                return None;
            }
            format!(
                "the running canvas, build {}, lacks what this call uses: {}",
                canvas.build,
                lacks.join(", ")
            )
        }
        Described::Older => {
            "the running canvas is of a build from before `describe`, and lacks what this call \
                             uses: the full view"
                .to_owned()
        }
        Described::NoCanvas | Described::Failed(_) => return None,
    };
    Some(Failure::new(
        Code::OlderCanvas,
        format!("{said}; nothing was sent"),
        restart_hint(),
    ))
}

/// Adds `lack` to `lacks` unless it is there: a document of many items names what they lack once.
fn push_once(lacks: &mut Vec<String>, lack: String) {
    if !lacks.contains(&lack) {
        lacks.push(lack);
    }
}

/// What this command line's build knows that `canvas` lacks, each named as [`missing`] names it: the requests its
/// canvas answers, the fields of an item, the kinds and each kind's fields, the keys of a layout's node, the fields of
/// a `board_apply`, the changes of a `board_patch`, the types of a state value, the fields of an event, and the kinds
/// of event it sends with their payloads' fields. A list the description leaves
/// empty is not checked against, as there.
pub fn known_only_here(canvas: &Description) -> Vec<String> {
    let own = describe::description();
    let mut lacks = Vec::new();
    if !canvas.requests.is_empty() {
        for command in own
            .requests
            .iter()
            .filter(|command| !canvas.requests.contains(command))
        {
            lacks.push(format!("the request `{command}`"));
        }
    }
    for field in &own.item {
        if lacks_field(&canvas.item, &field.name) {
            lacks.push(format!("the item's field `{}`", field.name));
        }
    }
    for info in &own.kinds {
        match canvas.kinds.iter().find(|known| known.kind == info.kind) {
            Some(known) => {
                for field in &info.fields {
                    if lacks_field(&known.fields, &field.name) {
                        lacks.push(format!(
                            "the field `{}` of the kind `{}`",
                            field.name, info.kind
                        ));
                    }
                }
            }
            None if !canvas.kinds.is_empty() => lacks.push(format!("the kind `{}`", info.kind)),
            None => {}
        }
    }
    for field in &own.layout {
        if lacks_field(&canvas.layout, &field.name) {
            lacks.push(format!("the layout's key `{}`", field.name));
        }
    }
    for (own, theirs, what, command) in [
        (&own.apply, &canvas.apply, "field", "board_apply"),
        (&own.changes, &canvas.changes, "change", "board_patch"),
    ] {
        for field in own {
            if lacks_field(theirs, &field.name) {
                lacks.push(format!("the {what} `{}` of `{command}`", field.name));
            }
        }
    }
    // A canvas that answers requests but describes no fields of a `snapshot` is from before they were described, and
    // lacks the one they came with (canvas #57).
    let snapshot_described = !canvas.snapshot.is_empty() || canvas.requests.is_empty();
    for field in &own.snapshot {
        let lacked = if snapshot_described {
            lacks_field(&canvas.snapshot, &field.name)
        } else {
            // And the one that came after it (canvas #82).
            matches!(field.name.as_str(), "full" | "look")
        };
        if lacked {
            lacks.push(format!("the field `{}` of `snapshot`", field.name));
        }
    }
    for field in &own.values {
        if lacks_field(&canvas.values, &field.name) {
            lacks.push(format!("the type `{}` of a state value", field.name));
        }
    }
    for field in &own.event {
        if lacks_field(&canvas.event, &field.name) {
            lacks.push(format!("the event's field `{}`", field.name));
        }
    }
    if !canvas.events.is_empty() {
        for info in &own.events {
            match canvas.events.iter().find(|known| known.kind == info.kind) {
                Some(known) => {
                    for field in &info.payload {
                        if lacks_field(&known.payload, &field.name) {
                            lacks.push(format!(
                                "the field `{}` of the event `{}`",
                                field.name, info.kind
                            ));
                        }
                    }
                }
                None => lacks.push(format!("the event `{}`", info.kind)),
            }
        }
    }
    lacks
}

/// Whether `fields` says something and has no field named `name`.
fn lacks_field(fields: &[FieldInfo], name: &str) -> bool {
    !fields.is_empty() && !fields.iter().any(|field| field.name == name)
}

/// Every key that `node`, and each node inside it, uses.
fn node_keys(node: &Value, keys: &mut BTreeSet<String>) {
    let Value::Object(fields) = node else {
        return;
    };
    for (key, value) in fields {
        keys.insert(key.clone());
        if let Value::Array(children) = value {
            for child in children {
                node_keys(child, keys);
            }
        }
    }
}

/// When the canvas on `socket` refused `call` with `refusal`, as a call it could not read or a request it does not
/// answer (`bad_request` or `internal`), or as a long call it did not read ([`too_long_for_an_older`]), the failure
/// that says that the canvas is older than this command line: with what the call uses that the canvas lacks, where
/// its description shows it, the canvas's own refusal, and how to get a canvas that has it. `None` when the canvas
/// has all the call uses and is not older, or cannot say, and its refusal stands.
///
/// A canvas reads every call that a command line of its own build or an older one writes. So one that could not read
/// this call, with nothing missing that its description shows, such as a request's own new field, which it does not
/// describe, may still lack something when its build is older; and so may a canvas from before `describe`, which
/// cannot say. The description is waited for at most a few seconds.
pub fn lacking(socket: &Path, call: &Call, refusal: &Failure) -> Option<Failure> {
    lacking_within(socket, call, refusal, ASK_WITHIN)
}

/// [`lacking`], waiting for the description at most `within`.
fn lacking_within(
    socket: &Path,
    call: &Call,
    refusal: &Failure,
    within: Duration,
) -> Option<Failure> {
    let unread = match refusal.code {
        Code::BadRequest => true,
        Code::Internal => false,
        Code::TooLarge if too_long_for_an_older(call.request.command()) => true,
        _ => return None,
    };
    let said = match describe_within(socket, within) {
        Described::Canvas(canvas) => {
            let lacks = missing(call, &canvas);
            if !lacks.is_empty() {
                format!(
                    "the running canvas, build {}, lacks what this call uses: {}",
                    canvas.build,
                    lacks.join(", ")
                )
            } else if unread && older(&canvas.build, describe::BUILD) {
                format!(
                    "the running canvas, build {}, is older than this command line and may lack what this call uses",
                    canvas.build
                )
            } else {
                return None;
            }
        }
        Described::Older if unread => {
            "the running canvas is of a build from before `describe`, older than this \
                                       command line, and may lack what this call uses"
                .to_owned()
        }
        _ => return None,
    };
    Some(Failure::new(
        Code::OlderCanvas,
        format!("{said}; it answered: {}", refusal.message),
        restart_hint(),
    ))
}

/// Whether a canvas from before the request `command` refuses a long call of it as too large, without reading it: a
/// canvas reads a call past the small line cap only for a request it knows to carry content, and every canvas knows
/// `item_put`, so this is a request that carries content other than that one.
fn too_long_for_an_older(command: &str) -> bool {
    Request::carries_content(command) && command != "item_put"
}

/// One part of a version's pre-release, as versions order them: a number before a word.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Number(u64),
    Word(String),
}

/// A build's version, which orders as versions do: by its three numbers, then a pre-release such as `0.2.0-dev`
/// before its release, then by the parts of its pre-release. Build metadata, after a `+`, does not count.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    numbers: (u64, u64, u64),
    release: bool,
    pre: Vec<Ident>,
}

/// The version `text` names, or `None` when it names none.
fn version(text: &str) -> Option<Version> {
    let text = text.split('+').next().unwrap_or_default();
    let (release, pre) = match text.split_once('-') {
        Some((release, pre)) => (release, Some(pre)),
        None => (text, None),
    };
    let numbers: Vec<u64> = release
        .split('.')
        .map(|number| {
            number
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| number.parse().ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    let [major, minor, patch] = numbers[..] else {
        return None;
    };
    let parts = pre
        .map(|pre| {
            pre.split('.')
                .map(|part| {
                    part.parse()
                        .map_or_else(|_| Ident::Word(part.to_owned()), Ident::Number)
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Version {
        numbers: (major, minor, patch),
        release: pre.is_none(),
        pre: parts,
    })
}

/// Whether the build `canvas` is older than the build `own`. A build that is no version is not older.
fn older(canvas: &str, own: &str) -> bool {
    matches!((version(canvas), version(own)), (Some(canvas), Some(own)) if canvas < own)
}

/// What to do about a canvas older than this command line.
pub fn restart_hint() -> String {
    format!(
        "`canvas restart` starts the canvas that came with this command line, build {}, which has all it sends; \
         while boards are in use, a restart is the person's call: ask them first",
        describe::BUILD
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::net::UnixListener;
    use std::thread;

    use serde_json::json;
    use symbios_canvas_protocol::{Content, Id, Item, Node, Part};

    use super::*;
    use crate::client::tests::{TestDir, accept};

    /// A stand-in canvas on `socket` that answers `connections` calls, one a connection, each with what `answer`
    /// gives for it, and hands back the calls it read. A call that does not come fails the test ([`accept`]).
    pub(crate) fn canvas_by_command(
        socket: &Path,
        connections: usize,
        answer: impl Fn(&Value) -> String + Send + 'static,
    ) -> thread::JoinHandle<Vec<Value>> {
        let listener = UnixListener::bind(socket).unwrap();
        thread::spawn(move || {
            let mut calls = Vec::new();
            for _ in 0..connections {
                let stream = accept(&listener);
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let call: Value = serde_json::from_str(&line).unwrap();
                let reply = format!("{}\n", answer(&call));
                (&stream).write_all(reply.as_bytes()).unwrap();
                calls.push(call);
            }
            calls
        })
    }

    /// The description of a canvas that knows less than this build: without the kind `table`, the field `alt` of
    /// an image, the key `weight` of a layout's node, and the request `board_show`.
    pub(crate) fn lesser() -> Description {
        let mut canvas = describe::description();
        canvas.build = "0.0.9".into();
        canvas.requests.retain(|command| command != "board_show");
        canvas.kinds.retain(|info| info.kind != "table");
        for info in &mut canvas.kinds {
            info.fields.retain(|field| field.name != "alt");
        }
        canvas.layout.retain(|field| field.name != "weight");
        canvas
    }

    /// The line a canvas answers `description` with.
    pub(crate) fn described(description: &Description) -> String {
        serde_json::to_string(&Answer::done(description)).unwrap()
    }

    fn put(content: Content, title: Option<&str>) -> Call {
        Call::new(
            Some(Id::new("s1").unwrap()),
            Request::ItemPut {
                board: Id::new("plan").unwrap(),
                item: Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: Id::new("intro").unwrap(),
                    title: title.map(str::to_owned),
                    caption: None,
                    content,
                },
                transient: false,
            },
        )
    }

    fn item(name: &str, weight: f64) -> Node {
        Node {
            weight,
            ..Node::new(Part::Item(Id::new(name).unwrap()))
        }
    }

    #[test]
    fn board_state_used_on_a_canvas_that_lacks_it_is_named_and_one_from_before_its_lists_lacks_it_by_its_requests()
     {
        use symbios_canvas_protocol::{State, StateValue};

        let id = |name: &str| Id::new(name).unwrap();
        // A canvas that has the lists, without what board state adds to them, and one from before the lists.
        let mut without = describe::description();
        without.build = "0.0.9".into();
        without
            .requests
            .retain(|command| !command.starts_with("state_"));
        without.apply.retain(|field| !field.name.contains("state"));
        without.changes.retain(|field| field.name != "state");
        without.values.retain(|info| info.name != "text");
        let mut before = without.clone();
        before.apply.clear();
        before.changes.clear();
        before.values.clear();
        let call = |request| Call::new(Some(id("s1")), request);
        let apply = call(Request::BoardApply {
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
            keys: Default::default(),
            when: Vec::new(),
            board: id("song"),
            title: None,
            items: vec![],
            layout: None,
            state: State::from([
                (id("bpm"), StateValue::Number(90.0)),
                (id("key"), StateValue::Text("Am".into())),
            ]),
            show: false,
            reset_state: true,
            transient: false,
        });
        let patch = call(Request::BoardPatch {
            board: id("song"),
            changes: vec![Change::State(std::collections::BTreeMap::from([(
                id("key"),
                Some(StateValue::Text("C".into())),
            )]))],
            show: false,
            transient: false,
        });
        let set = call(Request::StateSet {
            board: id("song"),
            values: State::from([(id("bpm"), StateValue::Number(120.0))]),
        });
        let get = call(Request::StateGet {
            board: id("song"),
            names: vec![],
        });

        // A request's fields are named in the order of their keys.
        assert_eq!(
            missing(&apply, &without),
            [
                "the field `reset_state` of `board_apply`",
                "the field `state` of `board_apply`",
                "the type `text` of a state value"
            ]
        );
        assert_eq!(
            missing(&patch, &without),
            [
                "the change `state` of `board_patch`",
                "the type `text` of a state value"
            ]
        );
        assert_eq!(missing(&set, &without), ["the request `state_set`"]);
        assert_eq!(missing(&get, &without), ["the request `state_get`"]);
        // Its requests without `state_set` say that it has no state, which its lists cannot.
        assert_eq!(
            missing(&apply, &before),
            [
                "the field `reset_state` of `board_apply`",
                "the field `state` of `board_apply`"
            ]
        );
        assert_eq!(
            missing(&patch, &before),
            ["the change `state` of `board_patch`"]
        );
        assert_eq!(missing(&get, &before), ["the request `state_get`"]);
        let mut plain = before.clone();
        plain.requests.clear();
        assert!(
            missing(&apply, &plain).is_empty(),
            "a description without requests says nothing"
        );
        let own = describe::description();
        for call in [&apply, &patch, &set, &get] {
            assert!(missing(call, &own).is_empty(), "{call:?}");
        }
        assert_eq!(
            known_only_here(&without),
            [
                "the request `state_get`",
                "the request `state_set`",
                "the field `state` of `board_apply`",
                "the field `reset_state` of `board_apply`",
                "the change `state` of `board_patch`",
                "the type `text` of a state value"
            ]
        );
        assert_eq!(
            known_only_here(&before),
            ["the request `state_get`", "the request `state_set`"]
        );
    }

    #[test]
    fn what_a_call_uses_that_the_canvas_lacks_is_named_from_the_call_as_it_goes_out() {
        let canvas = lesser();
        let table = put(
            Content::Table {
                columns: vec!["a".into()],
                rows: vec![],
            },
            None,
        );
        let image = put(
            Content::Image {
                image: vec![1, 2, 3].into(),
                alt: Some("a bridge".into()),
            },
            Some("Before"),
        );
        let text = put(Content::Text { text: "t".into() }, Some("Intro"));
        let layout = |weight| {
            Call::new(
                Some(Id::new("s1").unwrap()),
                Request::LayoutSet {
                    board: Id::new("plan").unwrap(),
                    layout: Some(Node::new(Part::Row(vec![
                        item("a", 1.0),
                        item("b", weight),
                    ]))),
                },
            )
        };
        let show = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::BoardShow {
                board: Id::new("plan").unwrap(),
                full: None,
            },
        );

        assert_eq!(missing(&table, &canvas), ["the kind `table`"]);
        assert_eq!(
            missing(&image, &canvas),
            ["the field `alt` of the kind `image`"]
        );
        assert!(missing(&text, &canvas).is_empty());
        assert_eq!(
            missing(&layout(2.0), &canvas),
            ["the layout's key `weight`"]
        );
        // A weight of 1 is what an absent one means, and does not go out.
        assert!(missing(&layout(1.0), &canvas).is_empty());
        assert_eq!(missing(&show, &canvas), ["the request `board_show`"]);
        // This build's own canvas has all of it.
        let own = describe::description();
        for call in [&table, &image, &text, &layout(2.0), &show] {
            assert!(missing(call, &own).is_empty(), "{call:?}");
        }
    }

    #[test]
    fn a_content_named_by_its_hash_or_put_to_a_canvas_from_before_them_is_named_as_lacking() {
        // A canvas from before content by hash: no `hash` in any kind, and no request of the store.
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before
            .requests
            .retain(|command| !command.starts_with("content_"));
        for info in &mut before.kinds {
            info.fields.retain(|field| field.name != "hash");
        }
        let hash = symbios_canvas_protocol::ContentHash::of(b"a bridge");
        let named = put(
            Content::Stored {
                kind: symbios_canvas_protocol::Kind::Image,
                hash: hash.clone(),
                alt: Some("a bridge".into()),
            },
            None,
        );
        let content_put = Call::new(
            None,
            Request::ContentPut {
                bytes: vec![1, 2, 3].into(),
            },
        );
        let content_part = Call::new(
            None,
            Request::ContentPart {
                hash: hash.clone(),
                size: 3,
                offset: 0,
                bytes: vec![1, 2, 3].into(),
            },
        );
        let content_has = Call::new(
            None,
            Request::ContentHas {
                hashes: vec![hash.clone()],
            },
        );
        let content_get = Call::new(None, Request::ContentGet { hash, offset: None });

        assert_eq!(
            missing(&named, &before),
            ["the field `hash` of the kind `image`"]
        );
        assert_eq!(
            missing(&content_put, &before),
            ["the request `content_put`"]
        );
        assert_eq!(
            missing(&content_part, &before),
            ["the request `content_part`"]
        );
        assert_eq!(
            missing(&content_has, &before),
            ["the request `content_has`"]
        );
        assert_eq!(
            missing(&content_get, &before),
            ["the request `content_get`"]
        );
        let own = describe::description();
        for call in [
            &named,
            &content_put,
            &content_part,
            &content_has,
            &content_get,
        ] {
            assert!(missing(call, &own).is_empty(), "{call:?}");
        }
        assert_eq!(
            known_only_here(&before),
            [
                "the request `content_put`",
                "the request `content_part`",
                "the request `content_has`",
                "the request `content_get`",
                "the field `hash` of the kind `text`",
                "the field `hash` of the kind `markdown`",
                "the field `hash` of the kind `image`",
                "the field `hash` of the kind `table`",
                "the field `hash` of the kind `styled`",
                "the field `hash` of the kind `code`",
                "the field `hash` of the kind `draw`",
                "the field `hash` of the kind `sound`"
            ]
        );
    }

    #[test]
    fn a_styled_text_or_a_code_view_put_to_a_canvas_from_before_them_names_the_kind_it_lacks() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before
            .kinds
            .retain(|info| !["styled", "code"].contains(&info.kind.as_str()));
        let styled: Content = serde_json::from_value(serde_json::json!({
            "kind": "styled", "spans": [{"text": "a", "color": "red"}]
        }))
        .unwrap();
        let code: Content =
            serde_json::from_value(serde_json::json!({"kind": "code", "lines": ["a"], "first": 3}))
                .unwrap();

        assert_eq!(
            missing(&put(styled.clone(), None), &before),
            ["the kind `styled`"]
        );
        assert_eq!(
            missing(&put(code.clone(), None), &before),
            ["the kind `code`"]
        );
        let own = describe::description();
        assert!(missing(&put(styled, None), &own).is_empty());
        assert!(missing(&put(code, None), &own).is_empty());
        let only_here = known_only_here(&before);
        assert!(
            only_here.contains(&"the kind `styled`".to_owned())
                && only_here.contains(&"the kind `code`".to_owned()),
            "{only_here:?}"
        );
    }

    #[test]
    fn a_sound_put_to_a_canvas_from_before_sound_names_the_kind_it_lacks() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.kinds.retain(|info| info.kind != "sound");
        let sound: Content = serde_json::from_value(serde_json::json!(
            {"kind": "sound", "label": "Tick", "tone": {"shape": "click"}}
        ))
        .unwrap();

        assert_eq!(
            missing(&put(sound.clone(), None), &before),
            ["the kind `sound`"]
        );
        assert!(missing(&put(sound, None), &describe::description()).is_empty());
        assert_eq!(known_only_here(&before), ["the kind `sound`"]);
    }

    #[test]
    fn a_feed_a_say_and_chat_events_sent_to_a_canvas_from_before_them_are_named_as_lacking() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.kinds.retain(|info| info.kind != "feed");
        before.requests.retain(|command| command != "say");
        before.events.retain(|info| info.kind != "chat");
        let feed: Content =
            serde_json::from_value(serde_json::json!({"kind": "feed", "chat": true})).unwrap();
        let say = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::Say {
                board: Id::new("talk").unwrap(),
                item: Id::new("chat").unwrap(),
                spans: vec![symbios_canvas_protocol::Span::plain("Hi")],
            },
        );

        assert_eq!(
            missing(&put(feed.clone(), None), &before),
            ["the kind `feed`"]
        );
        assert_eq!(missing(&say, &before), ["the request `say`"]);
        let own = describe::description();
        assert!(missing(&put(feed, None), &own).is_empty());
        assert!(missing(&say, &own).is_empty());
        assert_eq!(
            known_only_here(&before),
            ["the request `say`", "the kind `feed`", "the event `chat`"]
        );
    }

    #[test]
    fn clocks_a_transport_and_the_clock_request_sent_to_a_canvas_from_before_them_are_named_as_lacking()
     {
        let id = |name: &str| Id::new(name).unwrap();
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.kinds.retain(|info| info.kind != "transport");
        before.requests.retain(|command| command != "clock");
        before.apply.retain(|field| field.name != "clocks");
        let transport: Content = serde_json::from_value(serde_json::json!(
            {"kind": "transport", "clock": "song"}
        ))
        .unwrap();
        let clock = Call::new(
            Some(id("s1")),
            Request::Clock {
                board: id("song"),
                clock: id("song"),
                transport: Some(symbios_canvas_protocol::Transport::Play),
                seek: None,
            },
        );
        let apply: Call = serde_json::from_value(serde_json::json!({
            "protocol": symbios_canvas_protocol::PROTOCOL_VERSION,
            "session": "s1",
            "request": {"command": "board_apply", "board": "song", "items": [],
                "clocks": {"song": {"tempo": 90}}}
        }))
        .unwrap();

        assert_eq!(
            missing(&put(transport.clone(), None), &before),
            ["the kind `transport`"]
        );
        assert_eq!(missing(&clock, &before), ["the request `clock`"]);
        assert_eq!(
            missing(&apply, &before),
            ["the field `clocks` of `board_apply`"]
        );
        let own = describe::description();
        assert!(missing(&put(transport, None), &own).is_empty());
        assert!(missing(&clock, &own).is_empty());
        assert!(missing(&apply, &own).is_empty());
        assert_eq!(
            known_only_here(&before),
            [
                "the request `clock`",
                "the kind `transport`",
                "the field `clocks` of `board_apply`"
            ]
        );
    }

    #[test]
    fn a_snapshot_drawn_as_the_full_view_is_named_as_lacking_on_a_canvas_that_describes_no_snapshot_fields()
     {
        let mut before = describe::description();
        before.snapshot.clear();
        let snapshot = |full: bool| {
            Call::new(
                Some(Id::new("s1").unwrap()),
                Request::Snapshot {
                    board: Id::new("talk").unwrap(),
                    item: None,
                    size: None,
                    moments: None,
                    full,
                    look: false,
                },
            )
        };

        assert!(uses_full_view(&snapshot(true).request));
        assert!(!uses_full_view(&snapshot(false).request));
        assert_eq!(
            missing(&snapshot(true), &before),
            ["the field `full` of `snapshot`"]
        );
        assert!(missing(&snapshot(false), &before).is_empty());
        assert!(missing(&snapshot(true), &describe::description()).is_empty());
        assert_eq!(
            known_only_here(&before),
            [
                "the field `full` of `snapshot`",
                "the field `look` of `snapshot`"
            ]
        );
        // A description that lists no requests says nothing of what a call uses.
        before.requests.clear();
        assert!(missing(&snapshot(true), &before).is_empty());
    }

    #[test]
    fn a_look_of_a_snapshot_is_named_as_lacking_on_a_canvas_from_before_it() {
        // The canvas from before the look in words (canvas #82) describes a snapshot's fields, `look` not among them.
        let mut before = describe::description();
        before.snapshot.retain(|field| field.name != "look");
        let mut older = describe::description();
        older.snapshot.clear();
        let snapshot = |look: bool| {
            Call::new(
                Some(Id::new("s1").unwrap()),
                Request::Snapshot {
                    board: Id::new("plan").unwrap(),
                    item: None,
                    size: None,
                    moments: None,
                    full: false,
                    look,
                },
            )
        };

        for canvas in [&before, &older] {
            assert_eq!(
                missing(&snapshot(true), canvas),
                ["the field `look` of `snapshot`"]
            );
            assert!(missing(&snapshot(false), canvas).is_empty());
        }
        assert!(missing(&snapshot(true), &describe::description()).is_empty());
        assert_eq!(known_only_here(&before), ["the field `look` of `snapshot`"]);
    }

    #[test]
    fn moments_of_a_snapshot_sent_to_a_canvas_from_before_them_are_named_as_lacking() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.limits.remove("snapshot_moments");
        let snapshot = |moments: Option<Vec<symbios_canvas_protocol::Moment>>| {
            Call::new(
                Some(Id::new("s1").unwrap()),
                Request::Snapshot {
                    board: Id::new("song").unwrap(),
                    item: None,
                    size: None,
                    moments,
                    full: false,
                    look: false,
                },
            )
        };
        let at = snapshot(Some(vec![Default::default()]));

        assert_eq!(missing(&at, &before), ["the field `moments` of `snapshot`"]);
        assert!(missing(&snapshot(None), &before).is_empty());
        assert!(missing(&at, &describe::description()).is_empty());
        // A description that gives no limits says nothing of them.
        before.limits.clear();
        assert!(missing(&at, &before).is_empty());
    }

    #[test]
    fn a_search_sent_to_a_canvas_from_before_it_is_named_as_lacking() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.limits.remove("search_bytes");
        let list = |search: Option<&str>| {
            Call::new(
                None,
                Request::BoardList {
                    all: true,
                    search: search.map(str::to_owned),
                },
            )
        };

        assert_eq!(
            missing(&list(Some("hair")), &before),
            ["the field `search` of `board_list`"]
        );
        assert!(missing(&list(None), &before).is_empty());
        assert!(missing(&list(Some("hair")), &describe::description()).is_empty());
    }

    #[test]
    fn the_full_view_sent_to_a_canvas_from_before_it_is_named_as_lacking() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before.limits.remove("page_points");
        let call = |request| Call::new(Some(Id::new("s1").unwrap()), request);
        let show = |full| {
            call(Request::BoardShow {
                board: Id::new("talk").unwrap(),
                full,
            })
        };
        let deck: Node = serde_json::from_value(json!({"column": [
            {"item": "count"},
            {"pages": [{"item": "one"}, {"item": "two"}], "page": "slide", "size": [1280, 720]}
        ]}))
        .unwrap();
        // A `size` on a child of layers places it, as every canvas reads it: no page size.
        let placed: Node = serde_json::from_value(json!({"layers": [
            {"item": "map"},
            {"pages": [{"item": "one"}], "page": "slide", "at": [0, 0], "size": [100, 100]}
        ]}))
        .unwrap();
        let set = |layout: &Node| {
            call(Request::LayoutSet {
                board: Id::new("talk").unwrap(),
                layout: Some(layout.clone()),
            })
        };
        let patch = call(Request::BoardPatch {
            board: Id::new("talk").unwrap(),
            changes: vec![Change::Layout(Some(deck.clone()))],
            show: false,
            transient: false,
        });

        for full in [true, false] {
            assert_eq!(
                missing(&show(Some(full)), &before),
                ["the field `full` of `board_show`"]
            );
        }
        assert!(missing(&show(None), &before).is_empty());
        assert_eq!(
            missing(&set(&deck), &before),
            ["a `pages` node's `size` (the full view)"]
        );
        assert_eq!(
            missing(&patch, &before),
            ["a `pages` node's `size` (the full view)"]
        );
        assert!(missing(&set(&placed), &before).is_empty());
        let own = describe::description();
        assert!(missing(&show(Some(true)), &own).is_empty());
        assert!(missing(&set(&deck), &own).is_empty());
        // A description that gives no limits says nothing of them.
        before.limits.clear();
        assert!(missing(&show(Some(true)), &before).is_empty());
        assert!(missing(&set(&deck), &before).is_empty());

        // Only a call that uses the full view asks the canvas first.
        assert!(uses_full_view(&show(Some(false)).request));
        assert!(!uses_full_view(&show(None).request));
        assert!(uses_full_view(&set(&deck).request));
        assert!(uses_full_view(&patch.request));
        assert!(!uses_full_view(&set(&placed).request));
    }

    #[test]
    fn a_document_names_once_what_its_items_and_its_layout_use_that_the_canvas_lacks() {
        let table = |id: &str| Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new(id).unwrap(),
            title: None,
            caption: None,
            content: Content::Table {
                columns: vec!["a".into()],
                rows: vec![],
            },
        };
        let image = Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: Id::new("fig").unwrap(),
            title: None,
            caption: None,
            content: Content::Image {
                image: vec![1u8].into(),
                alt: Some("red".into()),
            },
        };
        let layout: Node = serde_json::from_value(json!(
            {"row": [{"item": "one", "weight": 2}, {"item": "two"}]}
        ))
        .unwrap();
        let apply = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::BoardApply {
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                keys: Default::default(),
                when: Vec::new(),
                board: Id::new("plan").unwrap(),
                title: None,
                items: vec![table("one"), image, table("two")],
                layout: Some(layout),
                state: symbios_canvas_protocol::State::new(),
                show: false,
                reset_state: false,
                transient: false,
            },
        );

        assert_eq!(
            missing(&apply, &lesser()),
            [
                "the kind `table`",
                "the field `alt` of the kind `image`",
                "the layout's key `weight`"
            ]
        );
        assert!(missing(&apply, &describe::description()).is_empty());

        // A patch names so what its puts and its layouts use, and a canvas without the request names that alone.
        let Request::BoardApply { items, layout, .. } = apply.request else {
            unreachable!()
        };
        let mut changes: Vec<Change> = items.into_iter().map(Change::Put).collect();
        changes.push(Change::Remove(Id::new("one").unwrap()));
        changes.push(Change::Layout(layout));
        let patch = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::BoardPatch {
                board: Id::new("plan").unwrap(),
                changes,
                show: false,
                transient: false,
            },
        );
        assert_eq!(
            missing(&patch, &lesser()),
            [
                "the kind `table`",
                "the field `alt` of the kind `image`",
                "the layout's key `weight`"
            ]
        );
        let mut older = lesser();
        older.requests.retain(|command| command != "board_patch");
        assert_eq!(missing(&patch, &older), ["the request `board_patch`"]);
        assert!(missing(&patch, &describe::description()).is_empty());
    }

    #[test]
    fn a_description_without_a_list_says_nothing_of_what_it_would_list() {
        let silent: Description = serde_json::from_value(json!({"build": "0.0.9"})).unwrap();
        let table = put(
            Content::Table {
                columns: vec![],
                rows: vec![],
            },
            Some("t"),
        );
        assert!(missing(&table, &silent).is_empty());
        assert!(known_only_here(&silent).is_empty());
    }

    #[test]
    fn what_only_this_build_knows_is_what_the_lesser_canvas_lacks() {
        assert_eq!(
            known_only_here(&lesser()),
            [
                "the request `board_show`",
                "the field `alt` of the kind `image`",
                "the kind `table`",
                "the layout's key `weight`",
            ]
        );
        assert!(known_only_here(&describe::description()).is_empty());
        // A canvas that sends events of another kind, and one whose press lacks a field and whose events lack `by`.
        let mut other = describe::description();
        other.events[0].kind = "chime".into();
        assert_eq!(known_only_here(&other), ["the event `press`"]);
        let mut fewer = describe::description();
        fewer.events[0]
            .payload
            .retain(|field| field.name != "label");
        fewer.event.retain(|field| field.name != "by");
        assert_eq!(
            known_only_here(&fewer),
            [
                "the event's field `by`",
                "the field `label` of the event `press`"
            ]
        );
    }

    /// What [`lacking`] makes of `refusal` of `call` from a stand-in canvas, in a directory `name` of its own, that
    /// describes itself as `canvas`: asked once, for its description without a session.
    fn lacking_from(
        name: &str,
        canvas: &Description,
        call: &Call,
        refusal: &Failure,
    ) -> Option<Failure> {
        let dir = TestDir::new(name);
        let socket = dir.join("c.sock");
        let line = described(canvas);
        let stand_in = canvas_by_command(&socket, 1, move |_| line.clone());
        let made = lacking(&socket, call, refusal);
        let calls = stand_in.join().unwrap();
        assert_eq!(calls[0]["request"], json!({"command": "describe"}));
        assert_eq!(calls[0].get("session"), None);
        made
    }

    #[test]
    fn a_refusal_an_older_canvas_can_explain_becomes_older_canvas_with_its_own_words() {
        let table = put(
            Content::Table {
                columns: vec!["a".into()],
                rows: vec![],
            },
            None,
        );
        let unread = Failure::new(Code::BadRequest, "unknown variant `table`", "h");

        let older = lacking_from("lacks-kind", &lesser(), &table, &unread).unwrap();

        assert_eq!(older.code, Code::OlderCanvas);
        assert!(
            older.message.contains("build 0.0.9")
                && older.message.contains("the kind `table`")
                && older
                    .message
                    .ends_with("; it answered: unknown variant `table`"),
            "{}",
            older.message
        );
        assert!(
            older.hint.contains("canvas restart")
                && older.hint.contains(describe::BUILD)
                && older.hint.contains("person's call"),
            "{}",
            older.hint
        );
    }

    #[test]
    fn board_state_sent_to_a_canvas_of_the_same_build_from_before_the_state_becomes_older_canvas() {
        use symbios_canvas_protocol::{State, StateValue};

        let id = |name: &str| Id::new(name).unwrap();
        // A canvas built before the state, of the build number this command line has: without `state_get` and
        // `state_set`, and without the lists of a `board_apply`'s fields, a patch's changes and the state's types.
        let mut before = describe::description();
        before
            .requests
            .retain(|command| !command.starts_with("state_"));
        before.apply.clear();
        before.changes.clear();
        before.values.clear();
        let apply = |state: State, reset_state| {
            Call::new(
                Some(id("s1")),
                Request::BoardApply {
                    clocks: Default::default(),
                    tracks: Vec::new(),
                    transitions: Vec::new(),
                    keys: Default::default(),
                    when: Vec::new(),
                    board: id("song"),
                    title: None,
                    items: vec![],
                    layout: None,
                    state,
                    show: false,
                    reset_state,
                    transient: false,
                },
            )
        };
        let unread = Failure::new(Code::BadRequest, "unknown field `state`", "h");

        let stated = lacking_from(
            "lacks-state",
            &before,
            &apply(State::from([(id("bpm"), StateValue::Number(90.0))]), false),
            &unread,
        )
        .unwrap();
        let reset =
            lacking_from("lacks-reset", &before, &apply(State::new(), true), &unread).unwrap();
        let plain = lacking_from(
            "lacks-nothing",
            &before,
            &apply(State::new(), false),
            &unread,
        );

        assert_eq!(stated.code, Code::OlderCanvas);
        assert!(
            stated
                .message
                .contains(&format!("build {}", describe::BUILD))
                && stated
                    .message
                    .contains("lacks what this call uses: the field `state` of `board_apply`")
                && stated
                    .message
                    .ends_with("; it answered: unknown field `state`"),
            "{}",
            stated.message
        );
        assert!(stated.hint.contains("canvas restart"), "{}", stated.hint);
        assert!(
            reset
                .message
                .contains("the field `reset_state` of `board_apply`"),
            "{}",
            reset.message
        );
        assert_eq!(
            plain, None,
            "a call without state uses nothing the canvas lacks"
        );
    }

    #[test]
    fn a_live_mark_or_a_set_of_marks_sent_to_a_canvas_of_the_same_build_from_before_them_becomes_older_canvas()
     {
        use symbios_canvas_protocol::{ItemSet, Mark, State};

        let id = |name: &str| Id::new(name).unwrap();
        // A canvas built before the marks, of the build number this command line has: without an item's `mark` and
        // `marks`, and without the live `mark` of any kind.
        let mut before = describe::description();
        before
            .item
            .retain(|field| !matches!(field.name.as_str(), "mark" | "marks"));
        for info in &mut before.kinds {
            info.live.retain(|field| field.name != "mark");
        }
        let noted = Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: serde_json::from_value(json!({"mark": {"value": "picked"}})).unwrap(),
            id: id("note"),
            title: None,
            caption: None,
            content: Content::Text { text: "a".into() },
        };
        let document = Call::new(
            Some(id("s1")),
            Request::BoardApply {
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                keys: Default::default(),
                when: Vec::new(),
                board: id("review"),
                title: None,
                items: vec![noted],
                layout: None,
                state: State::new(),
                show: false,
                reset_state: false,
                transient: false,
            },
        );
        let patch = Call::new(
            Some(id("s1")),
            Request::BoardPatch {
                board: id("review"),
                changes: vec![Change::Set(ItemSet {
                    item: id("photo"),
                    title: None,
                    caption: None,
                    alt: None,
                    mark: None,
                    marks: Some(Some(vec![Mark {
                        at: [4.0, 2.0],
                        size: None,
                        label: None,
                    }])),
                })],
                show: false,
                transient: false,
            },
        );
        let unread =
            |field: &str| Failure::new(Code::BadRequest, format!("unknown field `{field}`"), "h");

        let lived = lacking_from("lacks-live-mark", &before, &document, &unread("mark")).unwrap();
        let set = lacking_from("lacks-set-marks", &before, &patch, &unread("marks")).unwrap();
        let now = describe::description();
        let lived_now = lacking_from("has-live-mark", &now, &document, &unread("mark"));
        let set_now = lacking_from("has-set-marks", &now, &patch, &unread("marks"));

        assert_eq!(
            (lived.code, set.code),
            (Code::OlderCanvas, Code::OlderCanvas)
        );
        assert!(
            lived.message.contains(&format!(
                "build {}, lacks what this call uses: the live property `mark` of the kind `text`; it answered: \
                 unknown field `mark`",
                describe::BUILD
            )),
            "{}",
            lived.message
        );
        assert!(
            set.message
                .contains("lacks what this call uses: the item's field `marks`; it answered"),
            "{}",
            set.message
        );
        assert!(set.hint.contains("canvas restart"), "{}", set.hint);
        assert_eq!(
            (lived_now, set_now),
            (None, None),
            "the canvas of this build has both, and its refusal stands"
        );
    }

    #[test]
    fn an_operator_sent_to_a_canvas_of_the_same_build_from_before_it_becomes_older_canvas_wherever_it_is()
     {
        use symbios_canvas_protocol::State;

        let id = |name: &str| Id::new(name).unwrap();
        // A canvas built before canvas #85 and #97, of the build number this command line has.
        let mut before = describe::description();
        before.operators.retain(|operator| {
            !matches!(
                operator.name.as_str(),
                "abs" | "clamp" | "held" | "lookup" | "random" | "sin"
            )
        });
        let text = |live: serde_json::Value, actions: serde_json::Value| Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: serde_json::from_value(actions).unwrap(),
            live: serde_json::from_value(live).unwrap(),
            id: id("note"),
            title: None,
            caption: None,
            content: Content::Text { text: "a".into() },
        };
        let shown = json!({"shown": {"held": "Space"}});
        let document = Call::new(
            Some(id("s1")),
            Request::BoardApply {
                clocks: serde_json::from_value(json!({"tick": {"cues": [
                    {"every": 1, "do": [{"set": {"x": {"sin": {"value": "x"}}}}]}
                ]}}))
                .unwrap(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                keys: serde_json::from_value(
                    json!({"R": [{"set": {"x": {"random": [{"value": "x"}]}}}]}),
                )
                .unwrap(),
                when: serde_json::from_value(json!([
                    {"changes": "x", "do": [{"set": {"x": {"clamp": [{"value": "x"}, 0, 1]}}}]}
                ]))
                .unwrap(),
                board: id("game"),
                title: None,
                items: vec![text(
                    json!({"title": {"lookup": [{"value": "x"}, "a", "b"]}}),
                    json!([{"set": {"x": {"abs": {"add": [{"value": "x"}, 1]}}}}]),
                )],
                layout: Some(
                    serde_json::from_value(json!({"column": [{"item": "note", "live": shown}]}))
                        .unwrap(),
                ),
                state: serde_json::from_value::<State>(json!({"x": 0})).unwrap(),
                show: false,
                reset_state: false,
                transient: false,
            },
        );
        let put = Call::new(
            Some(id("s1")),
            Request::ItemPut {
                board: id("game"),
                item: text(json!({"shown": {"held": "Space"}}), json!([])),
                transient: false,
            },
        );
        let unread = Failure::new(Code::BadRequest, "unknown variant `held`", "h");

        let whole = lacking_from("lacks-operators", &before, &document, &unread).unwrap();
        let one = lacking_from("lacks-held", &before, &put, &unread).unwrap();
        let now = describe::description();

        assert_eq!(
            (whole.code, one.code),
            (Code::OlderCanvas, Code::OlderCanvas)
        );
        assert!(
            whole.message.contains(
                "lacks what this call uses: the operator `abs`, the operator `lookup`, the operator `held`, the \
                 operator `random`, the operator `clamp`, the operator `sin`; it answered: unknown variant `held`"
            ),
            "{}",
            whole.message
        );
        assert!(
            one.message
                .contains("lacks what this call uses: the operator `held`; it answered"),
            "{}",
            one.message
        );
        assert_eq!(
            (
                lacking_from("has-operators", &now, &document, &unread),
                lacking_from("has-held", &now, &put, &unread)
            ),
            (None, None),
            "the canvas of this build has them, and its refusal stands"
        );
    }

    /// A call that puts a content in the store, and the refusal of a canvas from before `content_put`, which reads a
    /// call past the small line cap for an `item_put` alone.
    fn long_content_put() -> (Call, Failure) {
        let call = Call::new(
            None,
            Request::ContentPut {
                bytes: vec![1, 2, 3].into(),
            },
        );
        let refusal = Failure::new(
            Code::TooLarge,
            "the request holds 2000000 bytes, past the cap of 1048576 for a request that carries no content",
            "send less at once: only item_put carries content, and any other request is short",
        );
        (call, refusal)
    }

    #[test]
    fn a_long_content_put_that_an_older_canvas_refuses_as_too_large_becomes_older_canvas() {
        let mut before = describe::description();
        before.build = "0.0.9".into();
        before
            .requests
            .retain(|command| !command.starts_with("content_"));
        let (content_put, too_long) = long_content_put();

        let older = lacking_from("long-put", &before, &content_put, &too_long).unwrap();

        assert_eq!(older.code, Code::OlderCanvas);
        assert!(
            older
                .message
                .contains("build 0.0.9, lacks what this call uses: the request `content_put`")
                && older
                    .message
                    .ends_with("; it answered: the request holds 2000000 bytes, past the cap of 1048576 for a request that carries no content"),
            "{}",
            older.message
        );
        // A canvas that has the request refuses a content past its own caps as too large, and that stands.
        assert_eq!(
            lacking_from(
                "long-put-same",
                &describe::description(),
                &content_put,
                &too_long
            ),
            None
        );
    }

    #[test]
    fn an_older_canvas_that_cannot_read_a_call_may_lack_what_it_does_not_describe() {
        // A request's own new field is nothing a description shows: the canvas only fails to read the call.
        let text = put(Content::Text { text: "t".into() }, None);
        let unread = Failure::new(Code::BadRequest, "unknown field `wrap`", "h");

        let older = lacking_from("may-lack", &lesser(), &text, &unread).unwrap();

        assert_eq!(older.code, Code::OlderCanvas);
        assert!(
            older
                .message
                .contains("build 0.0.9, is older than this command line and may lack")
                && older.message.ends_with("it answered: unknown field `wrap`"),
            "{}",
            older.message
        );
    }

    #[test]
    fn a_refusal_stands_when_the_canvas_is_not_older_or_did_not_fail_to_read_the_call() {
        let text = put(Content::Text { text: "t".into() }, None);
        let unread = Failure::new(Code::BadRequest, "unknown field `wrap`", "h");
        let fault = Failure::new(Code::Internal, "a fault of its own", "h");
        let mut newer = describe::description();
        newer.build = "99.0.0".into();

        assert_eq!(
            lacking_from("same", &describe::description(), &text, &unread),
            None
        );
        assert_eq!(lacking_from("newer", &newer, &text, &unread), None);
        // A request it answers, refused as a fault: nothing it lacks.
        assert_eq!(lacking_from("fault", &lesser(), &text, &fault), None);
    }

    #[test]
    fn only_a_refusal_of_reading_or_answering_asks_the_canvas_and_a_canvas_that_is_gone_says_nothing()
     {
        let dir = TestDir::new("filter");
        let socket = dir.join("c.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let table = put(
            Content::Table {
                columns: vec!["a".into()],
                rows: vec![],
            },
            None,
        );

        for code in [Code::NoSuchBoard, Code::BadId, Code::TooLarge] {
            assert_eq!(
                lacking(&socket, &table, &Failure::new(code, "m", "h")),
                None,
                "{code:?}"
            );
        }

        assert_eq!(
            listener.accept().map(drop).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "a refusal of another kind asked the canvas"
        );
        let unread = Failure::new(Code::BadRequest, "m", "h");
        assert_eq!(lacking(&dir.join("gone.sock"), &table, &unread), None);
    }

    #[test]
    fn builds_order_as_versions_do() {
        assert!(older("0.1.0", "0.2.0"));
        assert!(older("0.2.0-dev", "0.2.0"));
        assert!(older("0.2.0-dev.2", "0.2.0-dev.10"));
        assert!(older("0.2.0-dev.9", "0.2.0-rc"));
        assert!(older("0.9.9", "0.10.0"));
        assert!(!older("0.2.0", "0.2.0"));
        assert!(!older("0.2.0+a", "0.2.0+b"));
        assert!(!older("0.3.0", "0.2.0"));
        assert!(!older("0.2.0", "0.2.0-dev"));
        for not_a_version in ["", "0.2", "0.2.0.1", "x.2.0", "+1.2.0", "0.-2.0"] {
            assert!(!older(not_a_version, "9.0.0"), "`{not_a_version}`");
            assert!(!older("0.0.1", not_a_version), "`{not_a_version}`");
        }
    }

    #[test]
    fn a_canvas_from_before_describe_may_lack_what_it_refuses_to_read() {
        let dir = TestDir::new("before");
        let socket = dir.join("c.sock");
        let unknown = r#"{"ok": false, "error": {"code": "bad_request", "message": "the canvas could not read the request: unknown variant `describe`", "hint": "h"}}"#;
        let canvas = canvas_by_command(&socket, 3, move |_| unknown.to_owned());
        let table = put(
            Content::Table {
                columns: vec!["a".into()],
                rows: vec![],
            },
            None,
        );
        let refused = Failure::new(Code::BadRequest, "unknown variant `table`", "h");
        let (content_put, too_long) = long_content_put();

        let older = lacking(&socket, &table, &refused).unwrap();
        let internal = Failure::new(Code::Internal, "m", "h");
        let stands = lacking(&socket, &table, &internal);
        let long = lacking(&socket, &content_put, &too_long).unwrap();

        canvas.join().unwrap();
        assert_eq!(older.code, Code::OlderCanvas);
        assert!(
            older.message.contains("before `describe`")
                && older.message.contains("unknown variant `table`"),
            "{}",
            older.message
        );
        assert_eq!(
            stands, None,
            "an internal failure of an older canvas stands"
        );
        assert_eq!(long.code, Code::OlderCanvas);
        assert!(
            long.message.contains("before `describe`")
                && long
                    .message
                    .ends_with("for a request that carries no content"),
            "{}",
            long.message
        );
    }

    #[test]
    fn a_canvas_that_keeps_the_description_waiting_is_not_waited_for_long() {
        let dir = TestDir::new("hung");
        let socket = dir.join("c.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        // The stand-in takes the call and answers nothing, as a canvas stuck in a frame does.
        let canvas = thread::spawn(move || {
            let stream = accept(&listener);
            thread::sleep(Duration::from_secs(2));
            drop(stream);
        });
        let timed_out = Failure::new(Code::Internal, "did not answer within 30 s", "h");
        let text = put(Content::Text { text: "t".into() }, None);

        let started = std::time::Instant::now();
        let stands = lacking_within(&socket, &text, &timed_out, Duration::from_millis(200));

        assert_eq!(stands, None);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
        assert!(ASK_WITHIN < Request::Describe.answer_within());
        canvas.join().unwrap();
    }
}
