//! An `@` in what a member of a shared project writes. An agent program attaches the file that follows one to the message
//! by itself, before the rule for reading in `agent.rs` is asked, so a member could have any file of the owner's computer
//! that way. Each `@` that may name something outside the project's folder is broken up with a space here, which makes it
//! plain text. One that names a file in the project stays, as do addresses and names such as `@robin`.

use serde_json::json;
use uuid::Uuid;

use crate::{
    agent::claude_reads_resolve_inside,
    engine::Engine,
    read_only::{path_inside, percent_decoded},
    store::Project,
};

/// The longest name looked at, in bytes. What a longer one names can't be told.
const LONGEST: usize = 1_000;
/// How many names are looked up on disk for one text, so none keeps the machine busy. Past that, nothing can be told.
const MOST_LOOKS: usize = 2_000;
/// The quotes a name may stand in, each with the one that closes it.
const QUOTES: [(char, char); 6] = [('"', '"'), ('\'', '\''), ('`', '`'), ('\u{201c}', '\u{201d}'), ('\u{2018}', '\u{2019}'), ('\u{ab}', '\u{bb}')];
/// What may open before a name and is no part of it.
const OPENERS: [char; 10] = ['(', '[', '{', '<', '"', '\'', '`', '\u{201c}', '\u{2018}', '\u{ab}'];

impl Engine {
    /// What a member wrote, as the agent of conversation `card` gets it.
    pub(crate) fn members_words(&self, project: &Project, card: Uuid, text: &str) -> String {
        broken_up(&self.work_folder(project, card), text)
    }

    /// What holds words from the project's board, as the agent of conversation `card` gets it. A card doesn't say who wrote
    /// which part of it, so on a shared project all of it counts as a member's.
    pub(crate) fn boards_words(&self, project: &Project, card: Uuid, text: String) -> String {
        if self.shared(project.id) {
            self.members_words(project, card, &text)
        } else {
            text
        }
    }
}

/// `text` with a space after each `@` that may name something outside `folder`.
pub(crate) fn broken_up(folder: &str, text: &str) -> String {
    let mut look = Look { folder, left: MOST_LOOKS };
    let mut kept = String::with_capacity(text.len());
    let mut from = 0;
    for (at, sign) in text.match_indices('@') {
        let after = at + sign.len();
        kept.push_str(&text[from..after]);
        if !look.stays_inside(&text[after..]) {
            kept.push(' ');
        }
        from = after;
    }
    kept.push_str(&text[from..]);
    kept
}

/// The looks one text gets.
struct Look<'a> {
    folder: &'a str,
    left: usize,
}

impl Look<'_> {
    /// Whether `rest`, what follows an `@`, names nothing outside the folder, whichever way a program reads it.
    fn stays_inside(&mut self, rest: &str) -> bool {
        let Some(first) = rest.chars().next().filter(|c| !c.is_ascii_whitespace()) else { return true };
        let quoted = QUOTES.iter().find(|(open, _)| *open == first).and_then(|(open, close)| rest[open.len_utf8()..].split_once(*close));
        let name = match quoted {
            // The path goes on after the quote, so where it ends can't be told.
            Some((_, after)) if word(after).contains(['/', '\\']) => return false,
            Some((name, _)) => name,
            None => word(rest),
        };
        if name.len() > LONGEST {
            return false;
        }
        let bare = name.trim_start_matches(OPENERS);
        let mut readings = vec![name.to_string(), bare.to_string(), unescaped(name)];
        if quoted.is_none() {
            // Most programs end it at any blank, also at one with a backslash before it.
            readings.push(bare.split(char::is_whitespace).next().unwrap_or_default().to_string());
        }
        readings.sort_unstable();
        readings.dedup();
        readings.iter().all(|reading| self.reading_stays(reading))
    }

    /// The same for one reading. A colon ends a name, as in `@cart.rs:42` or `@robin:`, unless it is a drive's or that of
    /// `file:`, and what follows it must stay inside too, as in `@docs:file:///etc/passwd`.
    fn reading_stays(&mut self, reading: &str) -> bool {
        // A variable for a folder, or characters nobody sees and a program may leave out.
        if reading.starts_with(['$', '%']) || reading.chars().any(|c| c.is_control() || unseen(c)) {
            return false;
        }
        let mut rest = reading;
        loop {
            let own = if rest.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("file:")) {
                // Any other form of it may name another computer, or a path from wherever the program stands.
                if !rest.starts_with("file:///") {
                    return false;
                }
                8 + drive(&rest[8..])
            } else {
                drive(rest)
            };
            let Some(colon) = rest[own..].find(':').map(|at| own + at) else { return self.leads_inside(rest) };
            if !self.leads_inside(&rest[..colon]) {
                return false;
            }
            rest = &rest[colon + 1..];
        }
    }

    /// Whether `path` stays in the folder, links followed, wherever a program ends it: at a mark such as the `#` of
    /// `@cart.rs#L10`, or before the marks that close a sentence.
    fn leads_inside(&mut self, path: &str) -> bool {
        if !path_inside(self.folder, path) {
            return false;
        }
        let mark = |c: char| !(c.is_alphanumeric() || r"/\.:%_-~+ ".contains(c));
        let mut names: Vec<&str> = path.char_indices().filter(|(_, c)| mark(*c)).map(|(at, _)| &path[..at]).collect();
        names.push(path);
        names.push(path.trim_end_matches(|c: char| !c.is_alphanumeric()));
        names.push(path.trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_')));
        names.sort_unstable();
        names.dedup();
        // No file on Windows has one of these in its name, and asking for one fails as a file that can't be read does.
        names.retain(|name| !name.is_empty() && !(cfg!(windows) && name.contains(['<', '>', '"', '|', '?', '*'])));
        if !names.into_iter().all(|name| self.resolves_inside(name)) {
            return false;
        }
        // It may be read as an address is, with %2e for a dot.
        if path.starts_with("file:") {
            return true;
        }
        let address = percent_decoded(path);
        address == path || self.leads_inside(&address)
    }

    fn resolves_inside(&mut self, name: &str) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        claude_reads_resolve_inside(self.folder, "Read", &json!({ "file_path": name }))
    }
}

/// The word `rest` begins with. A blank with a backslash before it doesn't end it. One longer than [`LONGEST`] is cut
/// just past that.
fn word(rest: &str) -> &str {
    let mut before = ' ';
    for (at, c) in rest.char_indices() {
        if at > LONGEST || (c.is_ascii_whitespace() && before != '\\') {
            return &rest[..at];
        }
        before = c;
    }
    rest
}

/// `name` without the quotes in it and the backslashes that only escape what follows them. On Windows that is a blank,
/// since any other backslash parts folders there.
fn unescaped(name: &str) -> String {
    let mut plain = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' | '`' => {}
            '\\' if chars.peek().is_some_and(|next| next.is_whitespace() || !cfg!(windows)) => plain.extend(chars.next()),
            _ => plain.push(c),
        }
    }
    plain
}

/// How much of `path` is a drive, such as `C:`.
fn drive(path: &str) -> usize {
    match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => 2,
        _ => 0,
    }
}

/// Characters that show nothing, such as a zero-width space, or turn the direction of the text.
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}')
}
