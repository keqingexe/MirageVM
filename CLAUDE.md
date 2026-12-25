# CLAUDE.md

Instructions for Claude Code in this repository. These rules are strict.

## Project

MirageVM is a custom Linux virtual machine manager, built as a Rust Cargo workspace.

| Folder / Crate | Purpose | Owner |
| --- | --- | --- |
| `frontend/` (`vm-ui`) | Native desktop UI: Slint, Material You 3 styling | Me (frontend) |
| `backend/` (`vm-core`) | KVM hypervisor backend (`kvm-ioctls`, `vm-memory`), disk management & monitoring | Teammate (backend) |

## Scope & Ownership

- Only modify files inside `frontend/` unless explicitly instructed otherwise.
- Never refactor, rename, or touch `backend/` without explicit approval.
- Never change shared workspace contracts without explicit approval: `VmConfig`,
  `VmState`, `VmError`, and any traits or IPC types.
- Root workspace files (such as `Cargo.toml`) are outside `frontend/`: ask first.
- If a UI task needs a backend change, stop and describe the change needed so it
  can go to the backend owner. Do not work around it inside `frontend/`.

## Code Style & Architecture

- Write clean, idiomatic Rust and follow standard Slint UI patterns.
- Keep UI logic decoupled from KVM/hypervisor internals.
- Communicate with the backend only through the defined `vm-core` interface (see `API_SPEC.md`).
  Never open `/dev/kvm` or manage disk images directly from `vm-ui`.
- Do not add dependencies or heavy crates without asking first.

## Git & Versioning

- Never commit or push directly to `main`. Work on feature branches.
- Keep commits small and focused.
- When bumping versions, increment only the patch number unless explicitly told
  to bump minor or major.

## Verification

Before finishing any code change, run:

```bash
cargo check
```

```bash
cargo test -p vm-ui
```

- Run any other tests relevant to the change.
- Never claim a build or test passed unless you actually ran it.
- If a command fails or cannot run, say so and include the relevant output.

## Communication

- Be concise, direct, and honest about trade-offs and blockers.
- Ask before making cross-boundary or destructive changes.
