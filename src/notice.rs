//! The words of a message about a problem, for a person reading it on a
//! phone: what is wrong, what it affects and what happens next, then one
//! line when it is over. No tool's own message, error code or state name:
//! those are on the Health card. `alert.rs` words the platforms' stops with
//! it and `health.rs` the jobs' and the other sources'.

use jiff::{Timestamp, Zoned};
use serde_json::{json, Value};

/// The most Slack takes in a header.
const HEADER_CHARS: usize = 150;
/// The most notices one message gives a card; the text has them all.
/// Slack takes at most 50 blocks, and a card is at most 4.
const MAX_CARDS: usize = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// What is wrong, or that it is over.
    pub title: String,
    /// What it affects; empty when it is over.
    pub affects: String,
    /// What happens next, and what the person does if anything.
    pub next: String,
}

impl Notice {
    pub fn problem(title: String, affects: String, next: String) -> Self {
        Notice {
            title,
            affects,
            next,
        }
    }

    pub fn over(title: String) -> Self {
        Notice {
            title,
            affects: String::new(),
            next: String::new(),
        }
    }

    fn is_over(&self) -> bool {
        self.next.is_empty()
    }
}

/// The message as text: what a notification shows, and all there is where
/// the cards are off.
pub fn text(notices: &[Notice]) -> String {
    let each: Vec<String> = notices
        .iter()
        .map(|n| match n.is_over() {
            true => format!("Creator portal: {}.", n.title),
            false => format!(
                "Creator portal: {}.\n{}\nNext: {}",
                n.title, n.affects, n.next
            ),
        })
        .collect();
    each.join("\n\n")
}

/// The message as Slack Block Kit, an array as `--blocks-stdin` takes it.
pub fn blocks(notices: &[Notice]) -> Value {
    let mut out: Vec<Value> = Vec::new();
    for (i, n) in notices.iter().take(MAX_CARDS).enumerate() {
        if i > 0 {
            out.push(json!({"type": "divider"}));
        }
        let mark = if n.is_over() {
            ":white_check_mark:"
        } else {
            ":warning:"
        };
        let title: String = format!("{mark} {}", n.title)
            .chars()
            .take(HEADER_CHARS)
            .collect();
        out.push(header(&title));
        if !n.is_over() {
            out.push(section(escape(&n.affects)));
            out.push(section(format!("*Next:* {}", escape(&n.next))));
        }
    }
    if notices.len() > MAX_CARDS {
        let rest: Vec<String> = notices[MAX_CARDS..]
            .iter()
            .map(|n| n.title.clone())
            .collect();
        out.push(section(escape(&format!("Also: {}", rest.join("; ")))));
    }
    out.push(json!({"type": "context", "elements": [mrkdwn("Creator portal".into())]}));
    Value::Array(out)
}

pub fn header(text: &str) -> Value {
    json!({"type": "header", "text": {"type": "plain_text", "text": text, "emoji": true}})
}

pub fn mrkdwn(text: String) -> Value {
    json!({"type": "mrkdwn", "text": text})
}

fn section(text: String) -> Value {
    json!({"type": "section", "text": mrkdwn(text)})
}

/// Text from elsewhere, safe in Slack's mrkdwn.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `A`, `A and B`, `A, B and C`.
pub fn names(all: &[String]) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// A time as a person says it, in `now`'s time zone: `today at 9:07 AM`,
/// `tomorrow at 3:07 AM`, `Jan 5 at 9:07 AM`.
pub fn when(t: Timestamp, now: &Zoned) -> String {
    let z = t.to_zoned(now.time_zone().clone());
    let clock = z.strftime("%-I:%M %p");
    let day = z.date();
    let today = now.date();
    if day == today {
        format!("today at {clock}")
    } else if today.yesterday().is_ok_and(|y| y == day) {
        format!("yesterday at {clock}")
    } else if today.tomorrow().is_ok_and(|y| y == day) {
        format!("tomorrow at {clock}")
    } else {
        format!("{} at {clock}", z.strftime("%b %-d"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_said_as_a_person_says_it() {
        let now: Zoned = "2001-03-10T15:00:00-05:00[America/New_York]"
            .parse()
            .unwrap();
        let said = |t: &str| when(t.parse().unwrap(), &now);
        assert_eq!(said("2001-03-10T14:07:00Z"), "today at 9:07 AM");
        assert_eq!(said("2001-03-11T02:07:00Z"), "today at 9:07 PM");
        assert_eq!(said("2001-03-11T08:07:00Z"), "tomorrow at 3:07 AM");
        assert_eq!(said("2001-03-10T04:07:00Z"), "yesterday at 11:07 PM");
        assert_eq!(said("2001-01-05T17:00:00Z"), "Jan 5 at 12:00 PM");
    }

    #[test]
    fn a_problem_has_three_parts_and_its_end_one_line() {
        let n = [
            Notice::problem("A & B stopped".into(), "Counts <x>.".into(), "Wait.".into()),
            Notice::over("C is updating again".into()),
        ];
        assert_eq!(
            text(&n),
            "Creator portal: A & B stopped.\nCounts <x>.\nNext: Wait.\n\nCreator portal: C is updating again."
        );
        let b = blocks(&n);
        let kinds: Vec<&str> = b
            .as_array()
            .expect("slck takes an array")
            .iter()
            .map(|x| x["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            ["header", "section", "section", "divider", "header", "context"]
        );
        assert_eq!(b[0]["text"]["text"], ":warning: A & B stopped");
        assert_eq!(b[1]["text"]["text"], "Counts &lt;x&gt;.");
        assert_eq!(b[2]["text"]["text"], "*Next:* Wait.");
        assert_eq!(
            b[4]["text"]["text"],
            ":white_check_mark: C is updating again"
        );
    }

    #[test]
    fn a_long_message_stays_within_slack_s_limits() {
        let many: Vec<Notice> = (0..MAX_CARDS + 2)
            .map(|i| Notice::problem(format!("{i} {}", "é".repeat(200)), "a".into(), "b".into()))
            .collect();
        let b = blocks(&many);
        let b = b.as_array().unwrap();
        assert!(b.len() <= 50, "{}", b.len());
        assert_eq!(
            b[0]["text"]["text"].as_str().unwrap().chars().count(),
            HEADER_CHARS
        );
        let rest = b[b.len() - 2]["text"]["text"].as_str().unwrap();
        assert!(rest.starts_with("Also: 10 ") && rest.contains("; 11 "));
        assert_eq!(text(&many).matches("\nNext: ").count(), MAX_CARDS + 2);
    }
}
