//! Turns what a VM's console receives into the lines the Console tab shows.

use slint::{Model, SharedString, VecModel};

use crate::{ConsoleLine, LineTone};

/// The oldest lines go once there are more than this. `vm-core` keeps as many events.
pub const MAX_LINES: usize = 2048;

/// Something the console received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `16:04:59`
    pub time: String,
    pub source: Source,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Raw output of the guest. It may hold several lines, or end in the middle of one.
    Serial,
    /// A message of its own about the VM.
    Log(Level),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

/// Adds these entries at the end. A line the guest hadn't finished yet is continued.
pub fn append(lines: &VecModel<ConsoleLine>, entries: Vec<Entry>) {
    for entry in entries {
        match entry.source {
            Source::Log(level) => lines.push(log_line(entry.time, level, &entry.text)),
            Source::Serial => {
                for piece in entry.text.split_inclusive('\n') {
                    append_serial(lines, &entry.time, piece);
                }
            }
        }
    }
    let excess = lines.row_count().saturating_sub(MAX_LINES);
    if excess > 0 {
        lines.set_vec(lines.iter().skip(excess).collect::<Vec<_>>());
    }
}

fn append_serial(lines: &VecModel<ConsoleLine>, time: &str, piece: &str) {
    let (text, partial) = match piece.strip_suffix('\n') {
        Some(text) => (text, false),
        None => (piece, true),
    };
    // Other messages can come in between. The guest's own line is still the one to continue.
    let unfinished = (0..lines.row_count())
        .rev()
        .take(8)
        .find_map(|row| Some((row, lines.row_data(row).filter(|line| line.partial)?)));
    match unfinished {
        Some((row, line)) => {
            let text = format!("{}{}{text}", line.lead, line.text);
            lines.set_row_data(row, serial_line(line.time, &text, partial));
        }
        None => lines.push(serial_line(time.into(), text, partial)),
    }
}

fn serial_line(time: SharedString, text: &str, partial: bool) -> ConsoleLine {
    let text = clean(text);
    let (lead, lead_tone, text) = split_lead(&text);
    ConsoleLine {
        time,
        lead: lead.into(),
        lead_tone,
        text: text.into(),
        tone: tone_of(text),
        partial,
    }
}

fn log_line(time: String, level: Level, text: &str) -> ConsoleLine {
    let (lead, lead_tone, tone) = match level {
        Level::Debug => ("DEBUG ", LineTone::Dim, LineTone::Dim),
        Level::Info => ("INFO  ", LineTone::Info, LineTone::Muted),
        Level::Warning => ("WARN  ", LineTone::Warning, LineTone::Warning),
        Level::Error => ("ERROR ", LineTone::Error, LineTone::Error),
    };
    ConsoleLine {
        time: time.into(),
        lead: lead.into(),
        lead_tone,
        text: clean(text).into(),
        tone,
        partial: false,
    }
}

/// Removes what only a terminal understands: colours, cursor movements and other control characters.
fn clean(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '\x1b' {
            match escape_length(rest) {
                Some(length) => {
                    rest = &rest[length..];
                    continue;
                }
                // The other half is still on its way. It's removed once it's there.
                None => {
                    cleaned.push_str(rest);
                    break;
                }
            }
        }
        match c {
            '\t' => cleaned.push_str("    "),
            c if c.is_control() => {}
            c => cleaned.push(c),
        }
        rest = &rest[c.len_utf8()..];
    }
    cleaned
}

/// The length in bytes of the escape sequence at the start of `text`, or `None` if it isn't complete.
fn escape_length(text: &str) -> Option<usize> {
    let kind = text[1..].chars().next()?;
    let body = 1 + kind.len_utf8();
    let tail = &text[body..];
    match kind {
        // Like `ESC [ 1 ; 31 m`.
        '[' => Some(body + tail.find(|c| ('\x40'..='\x7e').contains(&c))? + 1),
        // Like `ESC ] 0 ; title BEL`.
        ']' => Some(body + tail.find('\x07')? + 1),
        // Like `ESC ( B`.
        '(' | ')' => Some(body + tail.chars().next()?.len_utf8()),
        _ => Some(body),
    }
}

/// Splits off the kernel's timestamp or systemd's status, the parts that have a colour of their own.
fn split_lead(text: &str) -> (&str, LineTone, &str) {
    let whole = ("", LineTone::Normal, text);
    let Some(inside) = text.strip_prefix('[') else {
        return whole;
    };
    let Some(end) = inside.find(']') else {
        return whole;
    };
    let label = inside[..end].trim();
    let is_stamp = label.contains('.') && label.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let tone = match label {
        "OK" => LineTone::Ok,
        "FAILED" => LineTone::Error,
        "WARN" | "DEPEND" | "TIME" => LineTone::Warning,
        "INFO" => LineTone::Info,
        _ if is_stamp => LineTone::Dim,
        _ => return whole,
    };
    // Up to and including the "]" and the spaces after it.
    let after = &inside[end + 1..];
    let lead = text.len() - after.trim_start_matches(' ').len();
    (&text[..lead], tone, &text[lead..])
}

const ERRORS: [&str; 9] = [
    "error", "errors", "fail", "failed", "failure", "fatal", "panic", "critical", "segfault",
];
const WARNINGS: [&str; 4] = ["warn", "warning", "warnings", "deprecated"];

fn tone_of(text: &str) -> LineTone {
    let has = |known: &[&str]| {
        let mut words = text.split(|c: char| !c.is_alphanumeric() && c != '=');
        words.any(|word| known.iter().any(|known| word.eq_ignore_ascii_case(known)))
    };
    if has(&ERRORS) {
        LineTone::Error
    } else if has(&WARNINGS) {
        LineTone::Warning
    } else {
        LineTone::Normal
    }
}

/// What the Copy button puts on the clipboard: the lines as they are on screen.
pub fn plain_text(lines: impl Iterator<Item = ConsoleLine>) -> String {
    let lines = lines.map(|line| format!("{}  {}{}\n", line.time, line.lead, line.text));
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serial(text: &str) -> Entry {
        Entry {
            time: "10:00:00".into(),
            source: Source::Serial,
            text: text.into(),
        }
    }

    fn log(level: Level, text: &str) -> Entry {
        Entry {
            source: Source::Log(level),
            ..serial(text)
        }
    }

    fn shown(entries: Vec<Entry>) -> Vec<ConsoleLine> {
        let lines = VecModel::default();
        append(&lines, entries);
        lines.iter().collect()
    }

    fn texts(entries: Vec<Entry>) -> Vec<String> {
        let lines = shown(entries).into_iter();
        lines.map(|l| format!("{}{}", l.lead, l.text)).collect()
    }

    #[test]
    fn splits_and_joins_lines() {
        assert_eq!(texts(vec![serial("one\r\ntwo\r\n")]), ["one", "two"]);
        assert_eq!(
            texts(vec![serial("lo"), serial("gin"), serial(": \nnext")]),
            ["login: ", "next"]
        );
        assert_eq!(texts(vec![serial("\r\n\r\n")]), ["", ""]);
    }

    #[test]
    fn a_message_in_between_does_not_split_a_line() {
        let entries = vec![
            serial("half"),
            log(Level::Info, "VM paused"),
            serial(" done\n"),
        ];
        assert_eq!(texts(entries), ["half done", "INFO  VM paused"]);
    }

    #[test]
    fn a_line_is_judged_as_a_whole() {
        let lines = shown(vec![serial("[  O"), serial("K  ] Started sshd\n")]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].lead, "[  OK  ] ");
        assert_eq!(lines[0].lead_tone, LineTone::Ok);
        assert_eq!(lines[0].text, "Started sshd");
    }

    #[test]
    fn leaves_out_terminal_codes() {
        let coloured = "\x1b[0;1;32m  OK  \x1b[0m \x1b]0;title\x07\x1b(Bdone\tnow\x07\n";
        assert_eq!(texts(vec![serial(coloured)]), ["  OK   done    now"]);
        assert_eq!(
            texts(vec![serial("\x1b[3"), serial("1mred\n")]),
            ["red"],
            "cut in two"
        );
    }

    #[test]
    fn colours_what_matters() {
        for (text, lead_tone, tone) in [
            ("[    0.642210] virtio_blk", LineTone::Dim, LineTone::Normal),
            ("[FAILED] Failed to start", LineTone::Error, LineTone::Error),
            ("[    1.0] Warning: old", LineTone::Dim, LineTone::Warning),
            (
                "Kernel panic - not syncing",
                LineTone::Normal,
                LineTone::Error,
            ),
            (
                "Opts: errors=remount-ro",
                LineTone::Normal,
                LineTone::Normal,
            ),
            ("[vda] 512-byte blocks", LineTone::Normal, LineTone::Normal),
            ("[1.0", LineTone::Normal, LineTone::Normal),
        ] {
            let line = &shown(vec![serial(text)])[0];
            assert_eq!((line.lead_tone, line.tone), (lead_tone, tone), "{text}");
            assert_eq!(format!("{}{}", line.lead, line.text), text);
        }
    }

    #[test]
    fn the_oldest_lines_go_first() {
        let entries = (0..MAX_LINES + 5).map(|i| serial(&format!("{i}\n")));
        let lines = texts(entries.collect());
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0], "5");
    }

    #[test]
    fn copies_what_is_on_screen() {
        let lines = shown(vec![log(Level::Error, "no"), serial("[ 1.0] hi\n")]);
        assert_eq!(
            plain_text(lines.into_iter()),
            "10:00:00  ERROR no\n10:00:00  [ 1.0] hi\n"
        );
    }
}
