use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{MirageError, Result};
use crate::models::VmConfig;

const DB_FILENAME: &str = "vms.json";
const DISKS_DIRNAME: &str = "disks";

#[derive(Debug, Default, Serialize, Deserialize)]
struct VmDatabase {
    version: u32,
    vms: Vec<VmConfig>,
}

/// Local JSON-backed persistence store for VM configurations and sparse disk images.
#[derive(Debug, Clone)]
pub struct VmStore {
    root_dir: PathBuf,
    db_path: PathBuf,
    disks_dir: PathBuf,
}

impl VmStore {
    /// Creates or opens a [`VmStore`] at `root_dir`.
    /// If `root_dir` is `None`, defaults to `$XDG_DATA_HOME/miragevm` (or `~/.local/share/miragevm`).
    pub fn open(root_dir: Option<PathBuf>) -> Result<Self> {
        let root = match root_dir {
            Some(dir) => dir,
            None => dirs::data_local_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("miragevm"),
        };
        let disks_dir = root.join(DISKS_DIRNAME);
        fs::create_dir_all(&disks_dir)?;

        let db_path = root.join(DB_FILENAME);
        let store = Self {
            root_dir: root,
            db_path,
            disks_dir,
        };

        if !store.db_path.exists() {
            store.write_db(&VmDatabase {
                version: 1,
                vms: Vec::new(),
            })?;
        }

        Ok(store)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn disk_path_for(&self, vm_id: Uuid) -> PathBuf {
        self.disks_dir.join(format!("{vm_id}.raw"))
    }

    /// Loads all persisted VM configurations.
    pub fn load_all(&self) -> Result<Vec<VmConfig>> {
        let db = self.read_db()?;
        Ok(db.vms)
    }

    /// Persists the full VM list atomically (write to temp file, then rename).
    pub fn save_all(&self, vms: &[VmConfig]) -> Result<()> {
        let db = VmDatabase {
            version: 1,
            vms: vms.to_vec(),
        };
        self.write_db(&db)
    }

    /// Allocates a sparse `.raw` disk image of `size_gb` gigabytes.
    pub fn provision_disk(&self, disk_path: &Path, size_gb: u64) -> Result<()> {
        if let Some(parent) = disk_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(disk_path)?;

        let bytes = size_gb
            .checked_mul(1024 * 1024 * 1024)
            .ok_or_else(|| MirageError::InvalidConfig("disk_size_gb overflow".into()))?;
        file.set_len(bytes)?;
        Ok(())
    }

    /// Deletes a VM's disk image if it exists.
    pub fn remove_disk(&self, disk_path: &Path) -> Result<()> {
        if disk_path.exists() {
            fs::remove_file(disk_path)?;
        }
        Ok(())
    }

    fn read_db(&self) -> Result<VmDatabase> {
        let raw = fs::read_to_string(&self.db_path)?;
        let db: VmDatabase = serde_json::from_str(&raw)?;
        Ok(db)
    }

    fn write_db(&self, db: &VmDatabase) -> Result<()> {
        let tmp_path = self.db_path.with_extension("json.tmp");
        let serialized = serde_json::to_string_pretty(db)?;
        fs::write(&tmp_path, serialized)?;
        fs::rename(&tmp_path, &self.db_path)?;
        Ok(())
    }
}
