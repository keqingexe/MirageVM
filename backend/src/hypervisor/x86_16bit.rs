use crate::display::transliterate_to_ascii;

/// Guest physical load address for the 16-bit real-mode bootstrap payload.
pub const REAL_MODE_LOAD_ADDR: u64 = 0x1000;

/// Standard PC COM1 serial data port (RBR on read, THR on write).
pub const COM1_DATA_PORT: u16 = 0x03f8;

/// Standard PC COM1 Line Status Register (LSR).
/// - Bit 0 (`0x01`): Data Ready (DR) — RX FIFO has unread byte(s)
/// - Bit 5 (`0x20`): Transmitter Holding Register Empty (THRE)
/// - Bit 6 (`0x40`): Transmitter Empty (TEMT)
pub const COM1_LSR_PORT: u16 = 0x03fd;

/// Builds a 16-bit x86 real-mode binary that:
/// 1. Writes a boot banner byte-by-byte to COM1 (`0x3f8`).
/// 2. Enters an interactive serial input loop:
///    - Polls COM1 LSR (`0x3fd`) for Data Ready (`bit 0`).
///    - If no byte is queued, executes `hlt` so KVM yields the vCPU cleanly until
///      new keyboard input arrives.
///    - When a byte is ready, reads it from COM1 (`0x3f8`) via `in al, dx` and
///      echoes it back via `out dx, al` (expanding CR to CRLF on the host/guest).
///
/// Memory layout when loaded at [`REAL_MODE_LOAD_ADDR`] (`0x1000`):
/// ```text
/// 0x1000: BA F8 03        mov dx, 0x03f8
/// 0x1003: BE 22 10        mov si, 0x1022
/// 0x1006: AC              lodsb
/// 0x1007: 84 C0           test al, al
/// 0x1009: 74 03           jz   0x100e      ; interactive_loop
/// 0x100b: EE              out  dx, al
/// 0x100c: EB F8           jmp  0x1006      ; print_loop
///
/// ; interactive_loop (0x100e):
/// 0x100e: BA FD 03        mov dx, 0x03fd   ; COM1 LSR
/// 0x1011: EC              in  al, dx
/// 0x1012: A8 01           test al, 0x01    ; Data Ready?
/// 0x1014: 75 03           jnz  0x1019      ; read_char
/// 0x1016: F4              hlt              ; yield until host queues input
/// 0x1017: EB F5           jmp  0x100e      ; interactive_loop
///
/// ; read_char (0x1019):
/// 0x1019: BA F8 03        mov dx, 0x03f8   ; COM1 RBR/THR
/// 0x101c: EC              in  al, dx       ; read key byte from guest UART RX
/// 0x101d: EE              out dx, al       ; echo back to guest UART TX
/// 0x101e: EB EE           jmp  0x100e      ; interactive_loop (0x1020 - 18 = 0x100e)
/// 0x1020: 90 90           nop; nop         ; padding to 0x1022
/// 0x1022: <message bytes>\0
/// ```
pub fn build_serial_hello_payload(vm_name: &str, vcpu_count: u32, memory_mb: u64) -> Vec<u8> {
    let safe_name = transliterate_to_ascii(vm_name);
    let message = format!(
        "MirageVM Hypervisor v0.1.0 (x86 16-bit real-mode test)\r\n\
         VM: {safe_name} | vCPUs: {vcpu_count} | RAM: {memory_mb} MiB\r\n\
         Serial COM1 (0x3f8) TX/RX initialized successfully.\r\n\
         Guest ready -> type in display window (entering HLT until input).\r\n> "
    );

    const HEADER_LEN: u16 = 0x22;
    let msg_addr = (REAL_MODE_LOAD_ADDR as u16).wrapping_add(HEADER_LEN);
    let [addr_lo, addr_hi] = msg_addr.to_le_bytes();

    let mut code = Vec::with_capacity(HEADER_LEN as usize + message.len() + 1);
    code.extend_from_slice(&[
        // Print banner
        0xBA, 0xF8, 0x03, // 0x00: mov dx, 0x03f8
        0xBE, addr_lo, addr_hi, // 0x03: mov si, msg_addr
        0xAC, // 0x06: lodsb
        0x84, 0xC0, // 0x07: test al, al
        0x74, 0x03, // 0x09: jz 0x0e
        0xEE, // 0x0b: out dx, al
        0xEB, 0xF8, // 0x0c: jmp 0x06 (-8)
        // Interactive COM1 RX loop
        0xBA, 0xFD, 0x03, // 0x0e: mov dx, 0x03fd (LSR)
        0xEC, // 0x11: in al, dx
        0xA8, 0x01, // 0x12: test al, 0x01 (Data Ready)
        0x75, 0x03, // 0x14: jnz 0x19
        0xF4, // 0x16: hlt
        0xEB, 0xF5, // 0x17: jmp 0x0e (-11 = 0xF5; 0x19 - 11 = 0x0e)
        // Read & echo byte from COM1
        0xBA, 0xF8, 0x03, // 0x19: mov dx, 0x03f8
        0xEC, // 0x1c: in al, dx
        0xEE, // 0x1d: out dx, al
        0xEB, 0xEE, // 0x1e: jmp 0x0e (-18 = 0xEE; 0x20 - 18 = 0x0e)
        0x90, 0x90, // 0x20: nop; nop
    ]);
    debug_assert_eq!(code.len(), HEADER_LEN as usize);
    code.extend_from_slice(message.as_bytes());
    code.push(0x00);
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_starts_with_com1_io_and_transliterates_name() {
        let payload = build_serial_hello_payload("Wın", 2, 512);
        assert_eq!(&payload[0..3], &[0xBA, 0xF8, 0x03]);
        assert_eq!(*payload.last().unwrap(), 0x00);
        let text = std::str::from_utf8(&payload[0x22..payload.len() - 1]).unwrap();
        assert!(text.contains("MirageVM Hypervisor"));
        assert!(text.contains("VM: Win"));
    }
}
