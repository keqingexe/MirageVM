# MirageVM

Native Linux virtual machine manager built as a Rust Cargo workspace with a KVM hypervisor backend (`vm-core`) and a Slint desktop UI (`vm-ui`).

Designed for **CachyOS (Arch)** and **PikaOS (Debian/Ubuntu)** with standard Cargo dependencies and zero external C library requirements.

## Workspace Layout

```text
MirageVM/
├── Cargo.toml           # Root Cargo workspace
├── API_SPEC.md          # Complete `vm-core` Rust API & Slint integration guide
├── CLAUDE.md            # UI/Backend ownership & workflow rules
├── backend/             # `vm-core`: KVM hypervisor engine, VM CRUD, JSON storage, host/VM metrics, COM1 (0x3f8) console
└── frontend/            # `vm-ui`: Native desktop UI (Slint, Material You 3)
```

## Quick Start

```bash
cargo check
cargo test --workspace
cargo run -p vm-ui
```

VM configurations and sparse `.raw` disk images are stored in `~/.local/share/miragevm/`.
