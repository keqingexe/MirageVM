# MirageVM API Specification

> Canonical full specification (JSON schemas, TypeScript types, REST/WebSocket endpoints, error codes, and Tauri v2 IPC wiring) lives in [`backend/API_SPEC.md`](backend/API_SPEC.md).

## Quick Endpoint Summary (`http://127.0.0.1:7878`)

| Method | Path | Tauri Bridge Function | Purpose |
| --- | --- | --- | --- |
| `GET` | `/api/v1/health` | — | Health check + KVM availability |
| `GET` | `/api/v1/system/kvm` | `cmd_check_kvm` | `/dev/kvm` permissions & capabilities |
| `GET` | `/api/v1/system/resources` | `cmd_get_host_resources` | Host CPU/RAM/disk availability |
| `GET` | `/api/v1/vms` | `cmd_list_vms` | List all VMs + live state |
| `POST` | `/api/v1/vms` | `cmd_create_vm` | Create VM + sparse disk |
| `GET` | `/api/v1/vms/{id}` | `cmd_get_vm` | Get single VM details |
| `PATCH` | `/api/v1/vms/{id}` | `cmd_update_vm` | Update stopped VM config |
| `DELETE` | `/api/v1/vms/{id}` | `cmd_delete_vm` | Delete VM + disk image |
| `POST` | `/api/v1/vms/{id}/start` | `cmd_start_vm` | Start or resume VM |
| `POST` | `/api/v1/vms/{id}/pause` | `cmd_pause_vm` | Pause running VM |
| `POST` | `/api/v1/vms/{id}/resume` | `cmd_resume_vm` | Resume paused VM |
| `POST` | `/api/v1/vms/{id}/stop` | `cmd_stop_vm` | Stop VM |
| `GET` | `/api/v1/vms/{id}/metrics` | `cmd_get_vm_metrics` | Live VM CPU/RAM/IO metrics |
| `GET` | `/api/v1/vms/{id}/console` | `cmd_get_console_events` | Poll serial (`0x3f8`) & logs |
| `DELETE` | `/api/v1/vms/{id}/console` | `cmd_clear_console` | Clear console buffer |
| `WS` | `/api/v1/vms/{id}/console/ws` | `VmManager::subscribe_console` | Live WebSocket console stream |
