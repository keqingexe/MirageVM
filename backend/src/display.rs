use std::sync::Mutex;

use uuid::Uuid;

use crate::models::{FramebufferSnapshot, KeyEvent, PointerEvent};

/// Default virtual VGA display width in pixels (80 columns * 8 px).
pub const DISPLAY_WIDTH: u32 = 640;
/// Default virtual VGA display height in pixels (25 rows * 16 px).
pub const DISPLAY_HEIGHT: u32 = 400;

const COLS: usize = 80;
const ROWS: usize = 25;
const GLYPH_W: usize = 8;
const GLYPH_H: usize = 16;

/// RGBA color palette for the virtual VGA text console.
const BG_RGBA: [u8; 4] = [14, 16, 22, 255];
const FG_RGBA: [u8; 4] = [226, 232, 240, 255];
const HEADER_BG_RGBA: [u8; 4] = [26, 32, 46, 255];
const HEADER_FG_RGBA: [u8; 4] = [125, 211, 252, 255];
const CURSOR_RGBA: [u8; 4] = [74, 222, 128, 255];

struct DisplayState {
    cells: [[u8; COLS]; ROWS],
    cursor_col: usize,
    cursor_row: usize,
    pointer: Option<(u32, u32)>,
    rgba: Vec<u8>,
    revision: u64,
    dirty: bool,
}

/// Thread-safe virtual VGA text-mode display that renders a `640x400` RGBA8 framebuffer
/// directly consumable by `slint::SharedPixelBuffer::<slint::Rgba8Pixel>`.
pub struct VirtualDisplay {
    vm_id: Uuid,
    header_line: String,
    inner: Mutex<DisplayState>,
}

/// Transliterates UTF-8 text (including Turkish and common Latin diacritics) into
/// safe single-byte ASCII for the 8x8 VGA bitmap font and 16-bit serial console.
pub fn transliterate_to_ascii(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' | '\n' | '\x08' | '\x7f' => out.push(ch),
            c if c.is_ascii() && (0x20..=0x7e).contains(&(c as u32)) => out.push(c),
            // Turkish characters
            'ı' => out.push('i'),
            'İ' => out.push('I'),
            'ş' => out.push('s'),
            'Ş' => out.push('S'),
            'ğ' => out.push('g'),
            'Ğ' => out.push('G'),
            'ü' => out.push('u'),
            'Ü' => out.push('U'),
            'ö' => out.push('o'),
            'Ö' => out.push('O'),
            'ç' => out.push('c'),
            'Ç' => out.push('C'),
            // Common European Latin diacritics
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => out.push('a'),
            'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => out.push('A'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'É' | 'È' | 'Ê' | 'Ë' => out.push('E'),
            'í' | 'ì' | 'î' | 'ï' => out.push('i'),
            'Í' | 'Ì' | 'Î' | 'Ï' => out.push('I'),
            'ó' | 'ò' | 'ô' | 'õ' => out.push('o'),
            'Ó' | 'Ò' | 'Ô' | 'Õ' => out.push('O'),
            'ú' | 'ù' | 'û' => out.push('u'),
            'Ú' | 'Ù' | 'Û' => out.push('U'),
            'ñ' => out.push('n'),
            'Ñ' => out.push('N'),
            'ß' => out.push('s'),
            // Control characters (other than CR/LF/BS) are ignored; other non-ASCII -> '?'
            c if c.is_control() => {}
            _ => out.push('?'),
        }
    }
    out
}

impl VirtualDisplay {
    pub fn new(vm_id: Uuid, vm_name: &str, vcpu_count: u32, memory_mb: u64) -> Self {
        let safe_name = transliterate_to_ascii(vm_name);
        let header_line = format!(
            " MirageVM Display | {} | {} vCPU | {} MiB RAM ",
            safe_name, vcpu_count, memory_mb
        );

        let mut state = DisplayState {
            cells: [[b' '; COLS]; ROWS],
            cursor_col: 0,
            cursor_row: 1, // Row 0 is reserved for the status header bar.
            pointer: None,
            rgba: vec![0u8; (DISPLAY_WIDTH * DISPLAY_HEIGHT * 4) as usize],
            revision: 1,
            dirty: true,
        };
        write_header_row(&mut state.cells[0], &header_line);
        render_rgba(&mut state);

        Self {
            vm_id,
            header_line,
            inner: Mutex::new(state),
        }
    }

    /// Appends guest serial / console text onto the virtual display.
    pub fn write_text(&self, text: &str) {
        let ascii = transliterate_to_ascii(text);
        let mut state = self.inner.lock().expect("VirtualDisplay mutex poisoned");
        for byte in ascii.bytes() {
            match byte {
                b'\r' => state.cursor_col = 0,
                b'\n' => {
                    state.cursor_col = 0;
                    advance_row(&mut state, &self.header_line);
                }
                0x08 | 0x7f => {
                    if state.cursor_col > 0 {
                        state.cursor_col -= 1;
                        let (row, col) = (state.cursor_row, state.cursor_col);
                        state.cells[row][col] = b' ';
                    }
                }
                b if (0x20..=0x7e).contains(&b) => {
                    let row = state.cursor_row;
                    let col = state.cursor_col;
                    state.cells[row][col] = b;
                    state.cursor_col += 1;
                    if state.cursor_col >= COLS {
                        state.cursor_col = 0;
                        advance_row(&mut state, &self.header_line);
                    }
                }
                _ => {}
            }
        }
        state.dirty = true;
        state.revision += 1;
    }

    /// Handles a keyboard event from the frontend display window.
    pub fn handle_key(&self, event: &KeyEvent) {
        if !event.pressed {
            return;
        }
        if event.text == "\r" || event.text == "\n" {
            self.write_text("\r\n");
        } else if event.text == "\u{8}" || event.text == "\u{7f}" {
            self.write_text("\x08");
        } else if !event.text.is_empty() {
            self.write_text(&event.text);
        }
    }

    /// Handles a pointer event from the frontend display window.
    pub fn handle_pointer(&self, event: &PointerEvent) {
        let mut state = self.inner.lock().expect("VirtualDisplay mutex poisoned");
        let x = event.x.min(DISPLAY_WIDTH.saturating_sub(1));
        let y = event.y.min(DISPLAY_HEIGHT.saturating_sub(1));
        if state.pointer != Some((x, y)) {
            state.pointer = Some((x, y));
            state.dirty = true;
            state.revision += 1;
        }
    }

    /// Returns a cloned RGBA8 framebuffer snapshot (re-rendering only when dirty).
    pub fn snapshot(&self) -> FramebufferSnapshot {
        let mut state = self.inner.lock().expect("VirtualDisplay mutex poisoned");
        if state.dirty {
            render_rgba(&mut state);
            state.dirty = false;
        }
        FramebufferSnapshot {
            vm_id: self.vm_id,
            width: DISPLAY_WIDTH,
            height: DISPLAY_HEIGHT,
            rgba: state.rgba.clone(),
            revision: state.revision,
        }
    }
}

fn write_header_row(row: &mut [u8; COLS], text: &str) {
    let ascii = transliterate_to_ascii(text);
    row.fill(b' ');
    for (i, b) in ascii.bytes().take(COLS).enumerate() {
        row[i] = b;
    }
}

fn advance_row(state: &mut DisplayState, header_line: &str) {
    if state.cursor_row + 1 < ROWS {
        state.cursor_row += 1;
    } else {
        // Scroll rows 1..ROWS upward while keeping row 0 as the header bar.
        for r in 1..(ROWS - 1) {
            state.cells[r] = state.cells[r + 1];
        }
        state.cells[ROWS - 1].fill(b' ');
        write_header_row(&mut state.cells[0], header_line);
    }
}

fn render_rgba(state: &mut DisplayState) {
    let width = DISPLAY_WIDTH as usize;

    for row in 0..ROWS {
        let (bg, fg) = if row == 0 {
            (HEADER_BG_RGBA, HEADER_FG_RGBA)
        } else {
            (BG_RGBA, FG_RGBA)
        };

        for col in 0..COLS {
            let ch = state.cells[row][col];
            let glyph = glyph_8x8(ch);
            let is_cursor = row == state.cursor_row && col == state.cursor_col;

            for gy in 0..GLYPH_H {
                let py = row * GLYPH_H + gy;
                let bits = glyph[gy / 2]; // 2x vertical scale -> crisp 8x16 cell
                for gx in 0..GLYPH_W {
                    let px = col * GLYPH_W + gx;
                    let lit = (bits & (0x80 >> gx)) != 0;
                    let color = if is_cursor && gy >= GLYPH_H - 3 {
                        CURSOR_RGBA
                    } else if lit {
                        fg
                    } else {
                        bg
                    };
                    let idx = (py * width + px) * 4;
                    state.rgba[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }
    }

    // Draw a small crisp crosshair if pointer input has been received.
    if let Some((mx, my)) = state.pointer {
        let mx = mx as i32;
        let my = my as i32;
        for d in -3..=3 {
            put_pixel(&mut state.rgba, mx + d, my, CURSOR_RGBA);
            put_pixel(&mut state.rgba, mx, my + d, CURSOR_RGBA);
        }
    }
}

fn put_pixel(rgba: &mut [u8], x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= DISPLAY_WIDTH as i32 || y >= DISPLAY_HEIGHT as i32 {
        return;
    }
    let idx = ((y as usize) * (DISPLAY_WIDTH as usize) + (x as usize)) * 4;
    rgba[idx..idx + 4].copy_from_slice(&color);
}

/// Minimal built-in 8x8 ASCII bitmap font (covers printable ASCII 0x20..=0x7E).
fn glyph_8x8(ch: u8) -> [u8; 8] {
    match ch.to_ascii_uppercase() {
        b' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'!' => [0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x00],
        b'"' => [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'#' => [0x24, 0x7E, 0x24, 0x24, 0x7E, 0x24, 0x00, 0x00],
        b'%' => [0x62, 0x64, 0x08, 0x10, 0x26, 0x46, 0x00, 0x00],
        b'\'' => [0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'(' => [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00],
        b')' => [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00],
        b'*' => [0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00],
        b'+' => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00],
        b',' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30],
        b'-' => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
        b'/' => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x00, 0x00],
        b'0' => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00],
        b'1' => [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00],
        b'2' => [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x60, 0x7E, 0x00],
        b'3' => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
        b'4' => [0x0C, 0x1C, 0x3C, 0x6C, 0x7E, 0x0C, 0x0C, 0x00],
        b'5' => [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00],
        b'6' => [0x3C, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'7' => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x00],
        b'8' => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00],
        b'9' => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00],
        b':' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00],
        b';' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x30, 0x00],
        b'<' => [0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00],
        b'=' => [0x00, 0x00, 0x7E, 0x00, 0x7E, 0x00, 0x00, 0x00],
        b'>' => [0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x00],
        b'?' => [0x3C, 0x66, 0x06, 0x1C, 0x18, 0x00, 0x18, 0x00],
        b'@' => [0x3C, 0x66, 0x6E, 0x6E, 0x60, 0x62, 0x3C, 0x00],
        b'A' => [0x18, 0x3C, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x00],
        b'B' => [0x7C, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x7C, 0x00],
        b'C' => [0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00],
        b'D' => [0x78, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00],
        b'E' => [0x7E, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x7E, 0x00],
        b'F' => [0x7E, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x00],
        b'G' => [0x3C, 0x66, 0x60, 0x6E, 0x66, 0x66, 0x3E, 0x00],
        b'H' => [0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00],
        b'I' => [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00],
        b'J' => [0x1E, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00],
        b'K' => [0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00],
        b'L' => [0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00],
        b'M' => [0x63, 0x77, 0x7F, 0x6B, 0x63, 0x63, 0x63, 0x00],
        b'N' => [0x66, 0x76, 0x7E, 0x7E, 0x6E, 0x66, 0x66, 0x00],
        b'O' => [0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'P' => [0x7C, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x00],
        b'Q' => [0x3C, 0x66, 0x66, 0x66, 0x6A, 0x6C, 0x36, 0x00],
        b'R' => [0x7C, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x00],
        b'S' => [0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00],
        b'T' => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'U' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00],
        b'V' => [0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x00],
        b'W' => [0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00],
        b'X' => [0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00],
        b'Y' => [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x00],
        b'Z' => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00],
        b'[' => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00],
        b']' => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00],
        b'|' => [0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        _ => [0x00, 0x3C, 0x42, 0x42, 0x42, 0x3C, 0x00, 0x00],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transliterates_turkish_and_non_ascii_cleanly() {
        assert_eq!(transliterate_to_ascii("Wın"), "Win");
        assert_eq!(transliterate_to_ascii("İıŞşĞğÜüÖöÇç"), "IiSsGgUuOoCc");
        assert_eq!(transliterate_to_ascii("VM 🚀 test"), "VM ? test");
    }

    #[test]
    fn header_and_body_never_corrupt_turkish_vm_name() {
        let display = VirtualDisplay::new(Uuid::new_v4(), "Wın", 4, 4096);
        display.write_text("VM: Wın\r\n");

        let state = display.inner.lock().unwrap();
        let header = std::str::from_utf8(&state.cells[0]).unwrap();
        let row1 = std::str::from_utf8(&state.cells[1]).unwrap();
        assert!(header.contains("| Win |"), "header was: {header:?}");
        assert!(row1.starts_with("VM: Win"), "row1 was: {row1:?}");
    }
}
