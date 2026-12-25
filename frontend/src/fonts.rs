//! Slint looks fonts up by exact family name and doesn't know the generic name "monospace", so ask
//! fontconfig which font the desktop uses for it.

use std::process::Command;

/// `None` if fontconfig's `fc-match` tool is missing; the theme's default then applies.
pub fn system_monospace() -> Option<String> {
    let output = Command::new("fc-match")
        .args(["--format=%{family[0]}", "monospace"])
        .output();
    let family = String::from_utf8(output.ok()?.stdout).ok()?;
    (!family.is_empty()).then_some(family)
}
