# MirageVM Backend API Specification (v1 — MVP)

This document is the canonical integration contract between the **MirageVM Rust Backend** (`backend/crates/vm-core`, `backend/crates/vm-api`) and the **Tauri v2 + React/TypeScript Frontend**.

---

## 1. Integration Modes

The frontend can talk to MirageVM using **either** of the two identical interfaces:

1. **Local HTTP + WebSocket API** (`mirage-server` binary in `vm-api`)
   - Default base URL: `http://127.0.0.1:7878/api/v1`
   - Default WebSocket URL: `ws://127.0.0.1:7878/api/v1/vms/{id}/console/ws`
   - Configurable via env vars:
     - `MIRAGE_BIND_ADDR` (default: `127.0.0.1:7878`)
     - `MIRAGE_DATA_DIR` (default: `$XDG_DATA_HOME/miragevm` or `~/.local/share/miragevm`)
     - `RUST_LOG` (default: `info`)
2. **Direct Tauri v2 IPC Commands** (`vm_api::tauri_bridge::cmd_*`)
   - Add `vm-api = { path = "../backend/crates/vm-api" }` to `src-tauri/Cargo.toml`.
   - Register `Arc<VmManager>` with `app.manage(manager)` and wrap the functions in `vm_api::tauri_bridge` with `#[tauri::command]`.
   - All Rust structs use the exact same JSON field names (`snake_case`) in both HTTP and Tauri IPC.

---

## 2. Standard Envelope & Error Codes

Every HTTP response uses `ApiResponse<T>`:

```json
{
  "ok": true,
  "data": { "...": "..." }
}
```

On error:

```json
{
  "ok": false,
  "error": {
    "code": "VM_NOT_FOUND",
    "message": "VM not found: 550e8400-e29b-41d4-a716-446655440000"
  }
}
```

> In **Tauri IPC**, commands return `Result<T, ErrorDetail>` directly (resolved `T` on success, rejected `{ code, message }` on error).

### Error Codes

| `error.code` | HTTP Status | Meaning |
| --- | --- | --- |
| `VM_NOT_FOUND` | `404` | No VM exists with the given UUID |
| `VM_NAME_CONFLICT` | `409` | A VM with the same name (case-insensitive) already exists |
| `INVALID_STATE` | `409` | Action not allowed in current `VmState` (e.g., `pause` on a `Stopped` VM) |
| `INVALID_CONFIG` | `400` | Validation failed (`name`, `vcpu_count`, `memory_mb`, `disk_size_gb`) |
| `KVM_UNAVAILABLE` | `503` | `/dev/kvm` is missing or lacks read/write permissions |
| `HYPERVISOR_ERROR` | `500` | Low-level KVM ioctl or vCPU runtime error |
| `STORAGE_ERROR` | `500` | Failed to read/write `vms.json` or sparse disk image |
| `IO_ERROR` | `500` | Filesystem or OS I/O error |
| `SERIALIZATION_ERROR` | `500` | JSON encoding/decoding failure |

---

## 3. TypeScript Types (1:1 Mirror of Rust Structs)

```ts
export type VmState = "Running" | "Stopped" | "Paused" | "Error";

export interface ErrorDetail {
  code: string;
  message: string;
}

export interface ApiResponse<T> {
  ok: boolean;
  data?: T;
  error?: ErrorDetail;
}

export interface VmConfig {
  id: string; // UUID v4
  name: string;
  vcpu_count: number; // 1..=128
  memory_mb: number; // >= 16
  disk_size_gb: number; // 1..=16384
  disk_path: string; // e.g. "/home/user/.local/share/miragevm/disks/<uuid>.raw"
  iso_path: string | null;
  created_at: string; // RFC 3339 UTC timestamp
  updated_at: string; // RFC 3339 UTC timestamp
}

export interface CreateVmRequest {
  name: string;
  vcpu_count: number;
  memory_mb: number;
  disk_size_gb: number;
  iso_path?: string | null;
}

export interface UpdateVmRequest {
  name?: string;
  vcpu_count?: number;
  memory_mb?: number;
  disk_size_gb?: number;
  iso_path?: string; // send "" to detach ISO
}

export interface VmSummary {
  config: VmConfig;
  state: VmState;
  last_error: string | null;
  started_at: string | null; // RFC 3339 UTC timestamp when Running/Paused
}

export interface HealthResponse {
  status: "ok";
  version: string;
  kvm_available: boolean;
}

export interface KvmStatus {
  available: boolean;
  device_path: string; // "/dev/kvm"
  device_exists: boolean;
  readable: boolean;
  writable: boolean;
  api_version: number | null; // typically 12
  recommended_vcpus: number | null;
  max_vcpus: number | null;
  cpu_virtualization_flag: "vmx" | "svm" | null;
  error_message: string | null;
  hint: string | null;
}

export interface HostResources {
  os_name: string;
  os_version: string;
  kernel_version: string;
  cpu_brand: string;
  cpu_logical_cores: number;
  cpu_usage_percent: number;
  memory_total_mb: number;
  memory_used_mb: number;
  memory_available_mb: number;
  disk_total_gb: number;
  disk_available_gb: number;
  timestamp: string;
}

export interface VmMetrics {
  vm_id: string;
  state: VmState;
  allocated_memory_mb: number;
  estimated_memory_used_mb: number;
  vcpu_count: number;
  estimated_cpu_usage_percent: number;
  uptime_seconds: number;
  serial_bytes_emitted: number;
  io_exits: number;
  timestamp: string;
}

export type ConsoleStreamKind = "serial" | "system_log";
export type LogLevel = "debug" | "info" | "warn" | "error";

export interface ConsoleEvent {
  seq: number; // monotonically increasing per VM
  vm_id: string;
  kind: ConsoleStreamKind;
  level: LogLevel | null; // null when kind === "serial"
  data: string;
  timestamp: string;
}

export type WsConsoleFrame =
  | { type: "history"; events: ConsoleEvent[] }
  | { type: "event"; event: ConsoleEvent }
  | { type: "notice"; message: string };
```

---

## 4. Endpoints & Tauri Commands Reference

### 4.1 System & KVM Readiness

#### `GET /api/v1/health`
- **Response (`200`)**: `ApiResponse<HealthResponse>`
```json
{
  "ok": true,
  "data": {
    "status": "ok",
    "version": "0.1.0",
    "kvm_available": true
  }
}
```

#### `GET /api/v1/system/kvm` — Tauri: `cmd_check_kvm`
Checks `/dev/kvm` presence, read/write permissions, CPU `vmx`/`svm` flag, and KVM API version.
- **Response (`200`)**: `ApiResponse<KvmStatus>`
```json
{
  "ok": true,
  "data": {
    "available": true,
    "device_path": "/dev/kvm",
    "device_exists": true,
    "readable": true,
    "writable": true,
    "api_version": 12,
    "recommended_vcpus": 16,
    "max_vcpus": 1024,
    "cpu_virtualization_flag": "svm",
    "error_message": null,
    "hint": null
  }
}
```

#### `GET /api/v1/system/resources` — Tauri: `cmd_get_host_resources`
Returns current host OS, CPU, RAM, and disk availability (works on CachyOS, PikaOS, and standard Linux).
- **Response (`200`)**: `ApiResponse<HostResources>`

---

### 4.2 VM Management (CRUD)

#### `GET /api/v1/vms` — Tauri: `cmd_list_vms`
Lists all configured VMs ordered by `created_at` ascending.
- **Response (`200`)**: `ApiResponse<VmSummary[]>`

#### `POST /api/v1/vms` — Tauri: `cmd_create_vm`
Creates a new VM, allocates a sparse `.raw` disk image, and persists to `vms.json`.
- **Request Body**: `CreateVmRequest`
```json
{
  "name": "CachyOS-Lab",
  "vcpu_count": 4,
  "memory_mb": 4096,
  "disk_size_gb": 40,
  "iso_path": "/home/user/Downloads/cachyos.iso"
}
```
- **Response (`201`)**: `ApiResponse<VmSummary>`

#### `GET /api/v1/vms/{id}` — Tauri: `cmd_get_vm(vm_id)`
- **Response (`200`)**: `ApiResponse<VmSummary>`

#### `PATCH /api/v1/vms/{id}` — Tauri: `cmd_update_vm(vm_id, req)`
Updates a `Stopped` VM's configuration. Returns `409 INVALID_STATE` if the VM is `Running` or `Paused`.
- **Request Body**: `UpdateVmRequest`
- **Response (`200`)**: `ApiResponse<VmSummary>`

#### `DELETE /api/v1/vms/{id}` — Tauri: `cmd_delete_vm(vm_id)`
Stops the VM if active, deletes its entry from `vms.json`, and removes its `.raw` disk file.
- **Response (`200`)**: `ApiResponse<null>`

---

### 4.3 KVM Lifecycle Control

#### `POST /api/v1/vms/{id}/start` — Tauri: `cmd_start_vm(vm_id)`
Starts a `Stopped` VM (boots the MVP 16-bit x86 real-mode KVM guest and streams COM1 `0x3f8` serial output) or resumes a `Paused` VM.
- **Response (`200`)**: `ApiResponse<VmSummary>` (with `state: "Running"`)

#### `POST /api/v1/vms/{id}/pause` — Tauri: `cmd_pause_vm(vm_id)`
Pauses a `Running` VM.
- **Response (`200`)**: `ApiResponse<VmSummary>` (with `state: "Paused"`)

#### `POST /api/v1/vms/{id}/resume` — Tauri: `cmd_resume_vm(vm_id)`
Resumes a `Paused` VM.
- **Response (`200`)**: `ApiResponse<VmSummary>` (with `state: "Running"`)

#### `POST /api/v1/vms/{id}/stop` — Tauri: `cmd_stop_vm(vm_id)`
Stops a `Running` or `Paused` VM and releases KVM + guest memory resources.
- **Response (`200`)**: `ApiResponse<VmSummary>` (with `state: "Stopped"`)

---

### 4.4 Resource Monitoring

#### `GET /api/v1/vms/{id}/metrics` — Tauri: `cmd_get_vm_metrics(vm_id)`
Returns live estimated CPU/RAM usage, uptime, serial bytes emitted, and KVM I/O exits.
- **Response (`200`)**: `ApiResponse<VmMetrics>`
```json
{
  "ok": true,
  "data": {
    "vm_id": "550e8400-e29b-41d4-a716-446655440000",
    "state": "Running",
    "allocated_memory_mb": 256,
    "estimated_memory_used_mb": 1,
    "vcpu_count": 2,
    "estimated_cpu_usage_percent": 0.14,
    "uptime_seconds": 12,
    "serial_bytes_emitted": 159,
    "io_exits": 159,
    "timestamp": "2026-12-25T12:45:00Z"
  }
}
```

---

### 4.5 Serial Console (`0x3f8`) & System Logs

#### `GET /api/v1/vms/{id}/console` — Tauri: `cmd_get_console_events(vm_id, since_seq, limit)`
Polling getter for buffered serial output and hypervisor logs (ring buffer holds up to 2048 events per VM).
- **Query Params**:
  - `since_seq` (`u64`, optional): return only events with `seq > since_seq`
  - `limit` (`usize`, optional): max number of events to return
- **Response (`200`)**: `ApiResponse<ConsoleEvent[]>`

#### `DELETE /api/v1/vms/{id}/console` — Tauri: `cmd_clear_console(vm_id)`
Clears the in-memory console buffer for the VM.
- **Response (`200`)**: `ApiResponse<null>`

#### `WS /api/v1/vms/{id}/console/ws`
Live WebSocket stream for a VM's serial console and system logs:
1. Immediately upon connection, the server sends a `{ "type": "history", "events": [...] }` frame with up to 500 recent events.
2. Each subsequent serial output chunk or log entry is pushed as `{ "type": "event", "event": { ... } }`.
3. If the client lags behind the broadcast buffer, the server sends `{ "type": "notice", "message": "..." }`.

---

## 5. Tauri v2 Example Wiring (`src-tauri/src/main.rs`)

```rust
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;
use vm_api::tauri_bridge::{self, CommandResult};
use vm_core::{CreateVmRequest, KvmStatus, VmManager, VmSummary};

#[tauri::command]
fn check_kvm(mgr: State<Arc<VmManager>>) -> CommandResult<KvmStatus> {
    tauri_bridge::cmd_check_kvm(&mgr)
}

#[tauri::command]
fn create_vm(mgr: State<Arc<VmManager>>, req: CreateVmRequest) -> CommandResult<VmSummary> {
    tauri_bridge::cmd_create_vm(&mgr, req)
}

#[tauri::command]
fn start_vm(mgr: State<Arc<VmManager>>, vm_id: Uuid) -> CommandResult<VmSummary> {
    tauri_bridge::cmd_start_vm(&mgr, vm_id)
}
```
