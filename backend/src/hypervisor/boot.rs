use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Parsed metadata from an attached ISO 9660 image or raw virtual disk.
#[derive(Debug, Clone)]
pub struct BootMediaReport {
    pub iso_path: Option<String>,
    pub iso_exists: bool,
    pub iso_size_mb: u64,
    pub iso_volume_id: Option<String>,
    pub el_torito_bootable: bool,
    pub disk_has_mbr: bool,
}

impl BootMediaReport {
    /// Inspects the configured ISO and raw disk image headers (ISO 9660 PVD at sector 16,
    /// El Torito Boot Record at sector 17, and MBR `0x55AA` signature at byte 510).
    pub fn inspect(iso_path: Option<&str>, disk_path: &Path) -> Self {
        let disk_has_mbr = has_mbr_signature(disk_path);

        let Some(iso) = iso_path.filter(|p| !p.trim().is_empty()) else {
            return Self {
                iso_path: None,
                iso_exists: false,
                iso_size_mb: 0,
                iso_volume_id: None,
                el_torito_bootable: false,
                disk_has_mbr,
            };
        };

        let path = Path::new(iso);
        let Ok(mut file) = File::open(path) else {
            return Self {
                iso_path: Some(iso.to_string()),
                iso_exists: false,
                iso_size_mb: 0,
                iso_volume_id: None,
                el_torito_bootable: false,
                disk_has_mbr,
            };
        };

        let iso_size_mb = file
            .metadata()
            .map(|m| m.len() / (1024 * 1024))
            .unwrap_or(0);

        let iso_volume_id = read_iso9660_volume_id(&mut file);
        let el_torito_bootable = check_el_torito(&mut file);

        Self {
            iso_path: Some(iso.to_string()),
            iso_exists: true,
            iso_size_mb,
            iso_volume_id,
            el_torito_bootable,
            disk_has_mbr,
        }
    }

    /// Formats a concise human-readable summary for the serial console & display.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(ref iso) = self.iso_path {
            if !self.iso_exists {
                lines.push(format!("ISO not found on host: {iso}"));
            } else {
                let vol = self
                    .iso_volume_id
                    .as_deref()
                    .unwrap_or("Unknown Volume");
                let boot_tag = if self.el_torito_bootable {
                    "El Torito bootable"
                } else {
                    "non-El-Torito"
                };
                lines.push(format!(
                    "ISO attached: {vol} ({} MiB, {boot_tag})",
                    self.iso_size_mb
                ));
                lines.push(
                    "Note: Full OS ISO boot requires V2 firmware/device model (OVMF/UEFI + VirtIO-blk/GPU); running 16-bit KVM console."
                        .into(),
                );
            }
        } else if self.disk_has_mbr {
            lines.push(
                "Disk MBR detected (0x55AA). Full disk boot requires V2 firmware/device model."
                    .into(),
            );
        }
        lines
    }
}

fn has_mbr_signature(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut sector = [0u8; 512];
    if file.read_exact(&mut sector).is_err() {
        return false;
    }
    sector[510] == 0x55 && sector[511] == 0xAA
}

fn read_iso9660_volume_id(file: &mut File) -> Option<String> {
    // ISO 9660 Primary Volume Descriptor sits at sector 16 (offset 32768 = 0x8000).
    file.seek(SeekFrom::Start(16 * 2048)).ok()?;
    let mut pvd = [0u8; 2048];
    file.read_exact(&mut pvd).ok()?;
    if pvd[0] != 0x01 || &pvd[1..6] != b"CD001" {
        return None;
    }
    let raw = &pvd[40..72];
    let vol = String::from_utf8_lossy(raw)
        .trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .to_string();
    if vol.is_empty() { None } else { Some(vol) }
}

fn check_el_torito(file: &mut File) -> bool {
    // El Torito Boot Record Volume Descriptor sits at sector 17 (offset 0x8800).
    if file.seek(SeekFrom::Start(17 * 2048)).is_err() {
        return false;
    }
    let mut br = [0u8; 2048];
    if file.read_exact(&mut br).is_err() {
        return false;
    }
    br[0] == 0x00 && &br[1..6] == b"CD001" && br[7..30].starts_with(b"EL TORITO SPECIFICATION")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use uuid::Uuid;

    #[test]
    fn detects_iso9660_volume_id_and_el_torito() {
        let dir = std::env::temp_dir().join(format!("mirage-boot-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let iso_path = dir.join("test.iso");
        let disk_path = dir.join("disk.raw");

        let mut buf = vec![0u8; 18 * 2048];
        // Sector 16: ISO 9660 PVD
        let pvd = &mut buf[16 * 2048..17 * 2048];
        pvd[0] = 0x01;
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[40..51].copy_from_slice(b"WIN10_TR_64");
        // Sector 17: El Torito
        let br = &mut buf[17 * 2048..18 * 2048];
        br[0] = 0x00;
        br[1..6].copy_from_slice(b"CD001");
        br[7..30].copy_from_slice(b"EL TORITO SPECIFICATION");

        let mut f = File::create(&iso_path).unwrap();
        f.write_all(&buf).unwrap();

        let report = BootMediaReport::inspect(Some(iso_path.to_str().unwrap()), &disk_path);
        assert!(report.iso_exists);
        assert_eq!(report.iso_volume_id.as_deref(), Some("WIN10_TR_64"));
        assert!(report.el_torito_bootable);
        assert!(!report.disk_has_mbr);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
