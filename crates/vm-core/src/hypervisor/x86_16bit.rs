/// Guest physical load address for the 16-bit real-mode bootstrap payload.
pub const REAL_MODE_LOAD_ADDR: u64 = 0x1000;

/// Standard PC COM1 serial data port.
pub const COM1_DATA_PORT: u16 = 0x03f8;

/// Standard PC COM1 Line Status Register (LSR).
pub const COM1_LSR_PORT: u16 = 0x03fd;

/// Builds a 16-bit x86 real-mode binary that writes `message` byte-by-byte to
/// COM1 (`0x3f8`) via `out dx, al` and then executes `hlt`.
pub fn build_serial_hello_payload(vm_name: &str, vcpu_count: u32, memory_mb: u64) -> Vec<u8> {
    let message = format!(
        "MirageVM Hypervisor v0.1.0 (x86 16-bit real-mode test)\r\n\
         VM: {vm_name} | vCPUs: {vcpu_count} | RAM: {memory_mb} MB\r\n\
         Serial COM1 (0x3f8) initialized successfully.\r\n\
         Guest payload complete -> entering HLT.\r\n"
    );

    const HEADER_LEN: u16 = 0x11;
    let msg_addr = (REAL_MODE_LOAD_ADDR as u16).wrapping_add(HEADER_LEN);
    let [addr_lo, addr_hi] = msg_addr.to_le_bytes();

    let mut code = Vec::with_capacity(HEADER_LEN as usize + message.len() + 1);
    code.extend_from_slice(&[
        0xBA, 0xF8, 0x03, // mov dx, 0x03f8
        0xBE, addr_lo, addr_hi, // mov si, msg_addr
        0xAC, // lodsb
        0x84, 0xC0, // test al, al
        0x74, 0x03, // jz done
        0xEE, // out dx, al
        0xEB, 0xF8, // jmp loop
        0xF4, // hlt
        0xEB, 0xFD, // jmp done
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
    fn payload_starts_with_com1_io_and_is_null_terminated() {
        let payload = build_serial_hello_payload("test-vm", 2, 512);
        assert_eq!(&payload[0..3], &[0xBA, 0xF8, 0x03]);
        assert_eq!(*payload.last().unwrap(), 0x00);
        let text = std::str::from_utf8(&payload[0x11..payload.len() - 1]).unwrap();
        assert!(text.contains("MirageVM Hypervisor"));
        assert!(text.contains("test-vm"));
    }
}
