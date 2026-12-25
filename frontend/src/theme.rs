//! Material You colours: turns the desktop's accent into the tokens in `ui/theme.slint`.
//!
//! As in Material 3, a token has a fixed tone (how light it is, from 0 to 100) and the accent only
//! lends it hue and chroma. Contrast depends on tone alone, so text stays readable with any accent.

use std::process::Command;

use slint::{Color, ComponentHandle};

use crate::{AppWindow, Theme};

/// Most chroma (OKLCH) a token takes from the accent, so that a vivid wallpaper doesn't glow.
const ACCENT: f32 = 0.08;
const CONTAINER: f32 = 0.05;
const SELECTED: f32 = 0.03;
/// Barely visible: surfaces are meant to read as charcoal.
const SURFACE: f32 = 0.002;

/// The desktop's accent colour, from the XDG settings portal. KDE Plasma, for one, can derive it
/// from the wallpaper. `None` if the desktop doesn't publish one, or systemd's `busctl` tool is
/// missing; the neutral colours in `ui/theme.slint` then stay.
pub fn desktop_accent() -> Option<Color> {
    let output = Command::new("busctl")
        // Startup waits for this. The portal normally answers within milliseconds.
        .args(["--user", "--timeout=500ms", "call"])
        .arg("org.freedesktop.portal.Desktop")
        .arg("/org/freedesktop/portal/desktop")
        .args(["org.freedesktop.portal.Settings", "ReadOne", "ss"])
        .args(["org.freedesktop.appearance", "accent-color"])
        .env("LC_ALL", "C")
        .output();
    parse_accent(&String::from_utf8(output.ok()?.stdout).ok()?)
}

/// Reads `v (ddd) 0.2 0.5 0.9`. The portal reports "no accent" as values outside of 0 to 1.
fn parse_accent(reply: &str) -> Option<Color> {
    let channels: Vec<f32> = reply
        .trim()
        .strip_prefix("v (ddd) ")?
        .split(' ')
        .map(|channel| channel.parse().ok())
        .collect::<Option<_>>()?;
    match channels[..] {
        [r, g, b] if channels.iter().all(|c| (0.0..=1.0).contains(c)) => {
            Some(Color::from_rgb_f32(r, g, b))
        }
        _ => None,
    }
}

/// Recolours the window to go with `accent`.
pub fn apply(ui: &AppWindow, accent: Color) {
    let seed = accent.to_oklch();
    let tone = |tone, max_chroma| at_tone(seed.hue, seed.chroma.min(max_chroma), tone);
    let theme = ui.global::<Theme>();

    theme.set_surface_console(tone(4.0, SURFACE));
    theme.set_surface_base(tone(6.0, SURFACE));
    theme.set_surface_sidebar(tone(10.0, SURFACE));
    theme.set_surface_elevated(tone(12.0, SURFACE));
    theme.set_surface_overlay(tone(17.0, SURFACE));
    theme.set_surface_interactive(tone(22.0, SURFACE));
    theme.set_surface_selected(tone(24.0, SELECTED));
    theme.set_border_subtle(tone(24.0, SURFACE));
    theme.set_border_strong(tone(50.0, SURFACE));

    theme.set_accent_primary(tone(80.0, ACCENT));
    theme.set_accent_on_primary(tone(20.0, ACCENT));
    theme.set_accent_container(tone(30.0, CONTAINER));
    theme.set_accent_on_container(tone(90.0, CONTAINER));
    theme.set_meter(tone(65.0, ACCENT));
}

/// The colour with this hue and chroma whose CIE lightness is `tone`.
fn at_tone(hue: f32, chroma: f32, tone: f32) -> Color {
    let target = if tone > 8.0 {
        ((tone + 16.0) / 116.0).powi(3)
    } else {
        tone / 903.3
    };
    let color = |lightness| Color::from_oklch(lightness, chroma, hue, 1.0);
    let error = |lightness| luminance(color(lightness)) - target;
    // OKLCH lightness isn't CIE lightness, so search for the one that comes out right.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..16 {
        let middle = (low + high) / 2.0;
        if error(middle) < 0.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    // They are now one 8-bit step apart, on either side of the target.
    let nearer = if -error(low) < error(high) { low } else { high };
    color(nearer)
}

/// Relative luminance as WCAG defines it, from 0 to 1.
pub fn luminance(color: Color) -> f32 {
    let linear = |channel: u8| {
        let c = channel as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.red()) + 0.7152 * linear(color.green()) + 0.0722 * linear(color.blue())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_portal_reply() {
        let gold = parse_accent("v (ddd) 0.678431 0.596078 0.164706\n");
        assert_eq!(gold, Some(Color::from_rgb_u8(173, 152, 42)));
        assert_eq!(
            parse_accent("v (ddd) 0 1 0"),
            Some(Color::from_rgb_u8(0, 255, 0))
        );
    }

    #[test]
    fn rejects_a_missing_accent() {
        assert_eq!(parse_accent(""), None);
        assert_eq!(parse_accent("v u 1"), None);
        assert_eq!(parse_accent("v (ddd) 0.1 0.2"), None);
        assert_eq!(parse_accent("v (ddd) -1 -1 -1"), None, "unset");
        assert_eq!(parse_accent("v (ddd) nan nan nan"), None);
    }

    #[test]
    fn hits_the_requested_tone() {
        assert_eq!(at_tone(0.0, 0.0, 50.0), Color::from_rgb_u8(119, 119, 119));
        for hue in (0..360).step_by(15) {
            let y = luminance(at_tone(hue as f32, ACCENT, 80.0));
            assert!((y - 0.567).abs() < 0.01, "hue {hue} has luminance {y}");
        }
    }
}
