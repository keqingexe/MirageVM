# MirageVM

Rust-based KVM hypervisor backend and virtual machine manager designed for Linux (CachyOS, PikaOS, Arch, Debian/Ubuntu) with a clean HTTP/WebSocket API and Tauri v2 IPC bridge.

## Workspace Layout

```text
MirageVM/
├── API_SPEC.md                  # Quick reference API index
└── backend/
    ├── API_SPEC.md              # Full JSON schemas, TypeScript types & Tauri v2 wiring
    ├── Cargo.toml               # Cargo workspace
    └── crates/
        ├── vm-core/             # KVM engine, VM CRUD, JSON storage, host/VM metrics, serial console
        └── vm-api/              # Axum REST/WebSocket server (`mirage-server`) + Tauri v2 bridge
```

## Quick Start

```bash
cd backend
cargo test
cargo run --bin mirage-server
```

The API server listens on `http://127.0.0.1:7878` by default (`MIRAGE_BIND_ADDR` to override).
VM configurations and sparse `.raw` disk images are stored in `~/.local/share/miragevm/` (`MIRAGE_DATA_DIR` to override).
