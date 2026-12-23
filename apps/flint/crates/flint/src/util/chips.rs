//! A recipient field's contents: the people already entered ("chips"), and
//! turning what is typed or pasted into them.

use crate::util::identity::{format_mailbox, parse_mailbox};
use crate::util::replying::Recipients;
use flint_core::Mailbox;

/// One entry of a recipient field. Text that isn't an address stays as it was
/// typed, flagged, until it is corrected or removed.
#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    pub text: String,
    pub mailbox: Option<Mailbox>,
    /// The user put them there; Reply, Reply all or a stored draft the others
    pub by_hand: bool,
}

impl Chip {
    /// Someone filled in for the user
    pub fn of(m: &Mailbox) -> Chip {
        Chip { text: format_mailbox(m), mailbox: Some(m.clone()), by_hand: false }
    }

    /// Someone the user chose
    pub fn by_hand(m: &Mailbox) -> Chip {
        Chip { by_hand: true, ..Chip::of(m) }
    }

    fn is_one_of(&self, chips: &[Chip]) -> bool {
        chips.iter().any(|c| c.same_as(self))
    }

    fn same_as(&self, other: &Chip) -> bool {
        match (&self.mailbox, &other.mailbox) {
            (Some(a), Some(b)) => a.address.eq_ignore_ascii_case(&b.address),
            _ => self.text == other.text,
        }
    }
}

/// To, Cc and Bcc
pub type Chips = [Vec<Chip>; 3];

pub fn chips_of(r: &Recipients) -> Chips {
    [&r.to, &r.cc, &r.bcc].map(|list| list.iter().map(Chip::of).collect())
}

/// The addresses among `chips`
pub fn recipients_of(chips: &Chips) -> Recipients {
    let [to, cc, bcc] = [0, 1, 2].map(|i| chips[i].iter().filter_map(|c| c.mailbox.clone()).collect());
    Recipients { to, cc, bcc }
}

/// Add to a field, leaving out anyone already in it (who has then been asked
/// for by hand too)
pub fn add_chips(row: &mut Vec<Chip>, more: Vec<Chip>) {
    for chip in more {
        match row.iter_mut().find(|c| c.same_as(&chip)) {
            Some(there) => there.by_hand |= chip.by_hand,
            None => row.push(chip),
        }
    }
}

/// The fields of a reply that is now to go to `filled`: them, and those of
/// `now` the user added by hand, where they put them. Someone who is both
/// goes where `filled` has them, but for a blind copy, which stays blind.
pub fn refilled(now: &Chips, filled: &Recipients) -> Chips {
    let added = now.clone().map(|row| row.into_iter().filter(|c| c.by_hand).collect::<Vec<_>>());
    let [to, cc, _] = now;
    let hidden: Vec<Chip> = added[2].iter().filter(|c| !c.is_one_of(to) && !c.is_one_of(cc)).cloned().collect();
    let mut out = chips_of(filled).map(|row| row.into_iter().filter(|c| !c.is_one_of(&hidden)).collect::<Vec<_>>());
    for (i, chip) in added.into_iter().enumerate().flat_map(|(i, row)| row.into_iter().map(move |c| (i, c))) {
        match out.iter_mut().flatten().find(|c| c.same_as(&chip)) {
            Some(there) => there.by_hand = true,
            None => out[i].push(chip),
        }
    }
    out
}

/// Everything typed, as chips
pub fn parse_chips(text: &str) -> Vec<Chip> {
    let (mut done, rest) = take_finished(text);
    done.extend(entry(&rest));
    done
}

/// Split `text` at its last comma or semicolon (outside quotes and angle
/// brackets): the entries before it, and what is still being typed
pub fn take_finished(text: &str) -> (Vec<Chip>, String) {
    let mut chips = Vec::new();
    let mut current = String::new();
    let (mut in_quotes, mut in_angle) = (false, false);
    for ch in text.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '<' if !in_quotes => in_angle = true,
            '>' if !in_quotes => in_angle = false,
            _ => {}
        }
        if matches!(ch, ',' | ';' | '\n') && !in_quotes && !in_angle {
            chips.extend(entry(&std::mem::take(&mut current)));
        } else {
            current.push(ch);
        }
    }
    (chips, current.trim_start().to_string())
}

/// One entry between separators: a person, several bare addresses with only
/// spaces between them, or text to correct
fn entry(text: &str) -> Vec<Chip> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    if let Some(m) = parse_mailbox(text) {
        return vec![Chip::by_hand(&m)];
    }
    let words: Vec<Option<Mailbox>> = text.split_whitespace().map(parse_mailbox).collect();
    if words.len() > 1 && words.iter().all(Option::is_some) {
        return words.iter().flatten().map(Chip::by_hand).collect();
    }
    vec![Chip { text: text.to_string(), mailbox: None, by_hand: true }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(chips: &[Chip]) -> Vec<String> {
        chips.iter().map(|c| format!("{}{}", if c.mailbox.is_some() { "" } else { "!" }, c.text)).collect()
    }

    #[test]
    fn a_comma_finishes_an_entry() {
        let (done, rest) = take_finished("a@x.com, pri");
        assert_eq!((show(&done), rest.as_str()), (vec!["a@x.com".to_string()], "pri"));
        assert_eq!(take_finished("pri"), (vec![], "pri".into()));
        assert_eq!(take_finished(" , "), (vec![], String::new()));
        // Commas inside a quoted name aren't separators
        let (done, rest) = take_finished(r#""Last, First" <a@b.com>; "#);
        assert_eq!((show(&done), rest.as_str()), (vec![r#""Last, First" <a@b.com>"#.to_string()], ""));
        assert_eq!(done[0].mailbox.as_ref().unwrap().name.as_deref(), Some("Last, First"));
    }

    #[test]
    fn pasted_lists_and_mistakes() {
        assert_eq!(show(&parse_chips("a@x.com b@x.com\nC <c@x.com>, nope")), ["a@x.com", "b@x.com", "C <c@x.com>", "!nope"]);
        assert_eq!(show(&parse_chips("not an address")), ["!not an address"]);
        assert!(parse_chips("  ").is_empty());
    }

    #[test]
    fn refilling_keeps_who_was_added_by_hand_and_no_one_else() {
        let list = |s: &str| recipients_of(&[parse_chips(s), vec![], vec![]]).to;
        let one = Recipients::to(list("p@x.com"));
        let all = Recipients { to: list("p@x.com, j@x.com"), cc: list("s@x.com"), bcc: vec![] };
        let rows = |c: &Chips| c.clone().map(|r| show(&r).join(" "));
        assert_eq!(chips_of(&one), refilled(&chips_of(&all), &one));
        assert_eq!(chips_of(&all), refilled(&chips_of(&one), &all));

        let mut now = chips_of(&one);
        add_chips(&mut now[1], parse_chips("boss@x.com, S@x.com, nobody"));
        add_chips(&mut now[2], parse_chips("b@x.com, j@x.com"));
        let on_all = refilled(&now, &all);
        assert_eq!(rows(&on_all), ["p@x.com", "s@x.com boss@x.com !nobody", "b@x.com j@x.com"], "a blind copy isn't made an open one");
        // And back: someone both filled in and added stays, as added
        assert_eq!(rows(&refilled(&on_all, &one)), ["p@x.com", "s@x.com boss@x.com !nobody", "b@x.com j@x.com"]);
        // Asked for again by hand while already there
        let mut now = chips_of(&all);
        add_chips(&mut now[0], parse_chips("J@x.com"));
        assert_eq!(rows(&refilled(&now, &one)), ["p@x.com j@x.com", "", ""]);
    }

    #[test]
    fn nobody_is_added_twice() {
        let mut row = parse_chips("Ann <a@x.com>");
        add_chips(&mut row, parse_chips("A@X.com, b@x.com, nope, nope"));
        assert_eq!(show(&row), ["Ann <a@x.com>", "b@x.com", "!nope"]);
        // Only the real addresses are sent to
        let r = recipients_of(&[row, vec![], parse_chips("h@x.com")]);
        assert_eq!((r.to.len(), r.cc.len(), r.bcc.len()), (2, 0, 1));
        assert_eq!(recipients_of(&chips_of(&r)), r);
    }
}
