//! Developer-only preview of the window with made-up VMs, for checking the design without touching any
//! real ones. Examples aren't part of the `vm-ui` binary, so none of this data ships.
//!
//! `cargo run -p vm-ui --example preview -- <scene> [neutral | <red> <green> <blue>]`
//!
//! It takes on the desktop's accent like the real window does by default, unless told to stay neutral
//! or given another accent, with channels from 0 to 255. Its settings work but aren't saved.

use std::time::Duration;

use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition, Model, ModelRc, VecModel};
use vm_ui::backend::{Handler, Request};
use vm_ui::chart::{self, chart};
use vm_ui::console::{self, Entry, Level, Source};
use vm_ui::host::Host;
use vm_ui::{
    AccentSource, AppWindow, ConsoleLine, Dialog, Feed, HostView, NewVmForm, Notice, SettingsForm,
    Tab, VmStatus, VmView, build_on, guest, show_vms, theme, use_settings,
};

const SCENES: &str = "running, paused, stopped, error, unsupported, waiting, console, console-paused, \
                      console-empty, hardware, hardware-edited, hardware-errors, hardware-running, \
                      filter, no-match, toast, long, scrolled, empty, disconnected, new-vm, \
                      new-vm-errors, new-vm-disconnected, delete, settings, settings-custom, \
                      settings-errors";

fn main() -> Result<(), slint::PlatformError> {
    let scene = std::env::args().nth(1).unwrap_or_else(|| "running".into());
    let backend = (!scene.ends_with("disconnected")).then(sample_backend);
    let host = sample_host();
    let limits = Host {
        cores: host.threads as u32,
        memory_mib: host.memory_total_mib as u32,
    };
    let ui = build_on(limits, backend)?;
    use_settings(&ui, None, theme::desktop_accent);
    let theme_args: Vec<String> = std::env::args().skip(2).collect();
    let channels: Vec<u8> = theme_args.iter().flat_map(|arg| arg.parse()).collect();
    if let [red, green, blue] = channels[..] {
        let hex = format!("#{red:02x}{green:02x}{blue:02x}");
        change_accent(&ui, AccentSource::Custom, &hex);
    } else if !theme_args.is_empty() {
        change_accent(&ui, AccentSource::Neutral, "");
    }
    if !scene.ends_with("disconnected") {
        ui.set_host(host);
        if scene != "empty" {
            show_vms(&ui, sample_vms(&scene));
        }
    }

    match scene.as_str() {
        "running" | "unsupported" | "waiting" | "long" | "empty" => {}
        "disconnected" => ui.set_backend_problem("Permission denied (os error 13)".into()),
        "console" => ui.set_tab(Tab::Console),
        "console-paused" => {
            ui.set_selected(1);
            ui.set_tab(Tab::Console);
        }
        "console-empty" => {
            ui.set_selected(2);
            ui.set_tab(Tab::Console);
        }
        "hardware-running" => ui.set_tab(Tab::Hardware),
        "hardware" | "hardware-edited" | "hardware-errors" => {
            ui.set_selected(2);
            ui.set_tab(Tab::Hardware);
            // Once the window has noticed that another VM is selected.
            let (ui, scene) = (ui.as_weak(), scene.clone());
            slint::Timer::single_shot(Duration::from_millis(200), move || {
                let ui = ui.unwrap();
                let mut form = ui.get_hardware();
                match scene.as_str() {
                    "hardware-edited" => form.memory_mib = "8192".into(),
                    "hardware-errors" => {
                        form.name = "debian-lab".into();
                        form.disk_gib = "8".into();
                    }
                    _ => return,
                }
                ui.set_hardware(form);
            });
        }
        "filter" | "no-match" => {
            let filter = if scene == "filter" {
                "stopped"
            } else {
                "plan9"
            };
            ui.set_filter(filter.into());
            ui.invoke_filter_edited();
        }
        "toast" => ui.set_notice(Notice {
            title: "Couldn't start debian-lab".into(),
            message: "KVM isn't available: Insufficient permissions to access /dev/kvm.".into(),
            hint: "Add your user to the kvm group (sudo usermod -aG kvm $USER) and re-login."
                .into(),
            code: "KVM_UNAVAILABLE".into(),
        }),
        // A turn of the mouse wheel over the console, once the window is up.
        "scrolled" => {
            ui.set_tab(Tab::Console);
            let ui = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(500), move || {
                let position = LogicalPosition::new(700.0, 500.0);
                let (delta_x, delta_y) = (0.0, 400.0);
                let scroll = WindowEvent::PointerScrolled {
                    position,
                    delta_x,
                    delta_y,
                };
                ui.unwrap().window().dispatch_event(scroll);
            });
        }
        "paused" => ui.set_selected(1),
        "stopped" => ui.set_selected(2),
        "error" => ui.set_selected(4),
        "new-vm" | "new-vm-disconnected" => {
            ui.invoke_open_new_vm();
            ui.set_form(NewVmForm {
                name: "fedora-workstation".into(),
                ..ui.get_form()
            });
        }
        "new-vm-errors" => {
            ui.invoke_open_new_vm();
            ui.set_form(NewVmForm {
                name: "".into(),
                cpu_cores: "900".into(),
                memory_mib: "64".into(),
                disk_gib: "0".into(),
                iso_path: "/home/user/Downloads/a-directory-with-a-long-name/missing.iso".into(),
            });
            ui.set_form_attempted(true);
        }
        "delete" => {
            ui.set_selected(2);
            ui.set_dialog(Dialog::DeleteVm);
        }
        "settings" => ui.invoke_open_settings(),
        "settings-custom" => {
            ui.invoke_open_settings();
            change_accent(&ui, AccentSource::Custom, "#83d4d4");
        }
        "settings-errors" => {
            ui.invoke_open_settings();
            change_accent(&ui, AccentSource::Custom, "#35g");
            let problem = "config.toml has a syntax error. Until it's fixed, changes aren't saved.";
            ui.set_settings_problem(problem.into());
        }
        _ => {
            eprintln!("Unknown scene '{scene}'. Choose one of: {SCENES}");
            std::process::exit(2);
        }
    }
    ui.run()
}

/// Does what the Settings dialog does when another accent is chosen there.
fn change_accent(ui: &AppWindow, accent: AccentSource, hex: &str) {
    ui.set_settings(SettingsForm {
        accent,
        custom_accent: hex.into(),
        reduced_motion: false,
    });
    ui.invoke_settings_changed();
}

/// Applies each request to the list on screen, so that the buttons can be tried out.
fn sample_backend() -> Handler {
    Box::new(|ui: &AppWindow, request| {
        let mut vms: Vec<VmView> = ui.get_vms().iter().collect();
        let mut edit = |id: String, change: &dyn Fn(&mut VmView)| {
            vms.iter_mut()
                .filter(|vm| vm.id == id.as_str())
                .for_each(change);
        };
        match request {
            Request::Start(id) => edit(id, &|vm| vm.status = VmStatus::Running),
            Request::Pause(id) => edit(id, &|vm| vm.status = VmStatus::Paused),
            Request::Stop(id) => edit(id, &|vm| vm.status = VmStatus::Stopped),
            Request::ClearConsole(id) => edit(id, &|vm| vm.console_lines = Default::default()),
            Request::Update(id, new) => edit(id, &|vm| {
                if let Some(name) = &new.name {
                    vm.name = name.into();
                }
                vm.cpu_cores = new.cpu_cores.map_or(vm.cpu_cores, |n| n as i32);
                vm.memory_mib = new.memory_mib.map_or(vm.memory_mib, |n| n as i32);
                vm.disk_gib = new.disk_gib.map_or(vm.disk_gib, |n| n as i32);
                if let Some(iso) = &new.iso_path {
                    let iso = iso.as_ref().map(|path| path.to_string_lossy());
                    vm.iso_path = iso.unwrap_or_default().as_ref().into();
                }
            }),
            Request::Delete(id) => vms.retain(|vm| vm.id != id.as_str()),
            Request::Create(new) => {
                let iso = new.iso_path.unwrap_or_default();
                vms.push(VmView {
                    usage: Feed::Waiting,
                    ..sample(
                        &new.name,
                        VmStatus::Stopped,
                        (
                            new.cpu_cores as i32,
                            new.memory_mib as i32,
                            new.disk_gib as i32,
                        ),
                        &iso.to_string_lossy(),
                    )
                });
            }
        }
        show_vms(ui, vms);
    })
}

fn sample(name: &str, status: VmStatus, size: (i32, i32, i32), iso_path: &str) -> VmView {
    let (cpu_cores, memory_mib, disk_gib) = size;
    VmView {
        id: name.into(),
        name: name.into(),
        guest: guest::guess(name, iso_path),
        status,
        cpu_cores,
        memory_mib,
        disk_gib,
        disk_path: slint::format!("/home/user/.local/share/miragevm/disks/{name}.raw"),
        iso_path: iso_path.into(),
        created: "12 Dec 2026, 18:42".into(),
        usage: Feed::Live,
        console: Feed::Live,
        ..Default::default()
    }
}

fn sample_host() -> HostView {
    HostView {
        known: true,
        system: "Linux (PikaOS 4)".into(),
        kernel: "7.4.0-pikaos".into(),
        processor: "AMD Ryzen 7 7700X 8-Core Processor".into(),
        threads: 16,
        architecture: "x86_64".into(),
        memory_used_mib: 14200,
        memory_total_mib: 31800,
        disk_free_gib: 318,
        disk_total_gib: 931,
        kvm_available: true,
        kvm: "API 12 · AMD-V".into(),
        kvm_hint: "".into(),
    }
}

/// A minute of usage that wanders around `level`, up to where it is now.
fn usage(level: f32, swing: f32, now: f32) -> Vec<f32> {
    let wave =
        |i: f32| (i * 0.31).sin() * 0.5 + (i * 0.83 + 1.0).sin() * 0.3 + (i * 1.9).cos() * 0.2;
    let mut samples: Vec<f32> = (0..chart::SAMPLES)
        .map(|i| (level + swing * wave(i as f32)).clamp(0.0, 1.0))
        .collect();
    samples[chart::SAMPLES - 1] = now;
    samples
}

fn sample_vms(scene: &str) -> Vec<VmView> {
    use VmStatus::{Error, Paused, Running, Stopped};
    let mut vms = vec![
        VmView {
            cpu_percent: 37.0,
            cpu_chart: chart(&usage(0.38, 0.3, 0.37)),
            memory_used_mib: 2970,
            memory_chart: chart(&usage(0.33, 0.06, 2970.0 / 8192.0)),
            uptime_seconds: 8053,
            serial_bytes: 18_842,
            io_exits: 20_117,
            console_lines: boot_log(1),
            ..sample(
                "debian-lab",
                Running,
                (4, 8192, 64),
                "/home/user/ISOs/debian-13.iso",
            )
        },
        VmView {
            cpu_chart: chart(&usage(0.6, 0.35, 0.0)),
            memory_used_mib: 1210,
            memory_chart: chart(&usage(0.28, 0.04, 1210.0 / 4096.0)),
            uptime_seconds: 412,
            serial_bytes: 61,
            io_exits: 61,
            console_lines: lines(vec![
                serial("[    0.000000] Linux version 6.12.0\nbuild login: "),
                log(Level::Info, "VM paused by user request."),
            ]),
            ..sample(
                "arch-builder",
                Paused,
                (8, 4096, 120),
                "/home/user/ISOs/archlinux-x86_64.iso",
            )
        },
        sample(
            "windows-test",
            Stopped,
            (4, 6144, 80),
            "/home/user/ISOs/windows-11.iso",
        ),
        sample("edge-router", Stopped, (1, 512, 2), ""),
        VmView {
            problem: "KVM_CREATE_VM failed: Device or resource busy (os error 16)".into(),
            console_lines: lines(vec![
                log(
                    Level::Info,
                    "Opening /dev/kvm for VM 'fedora-ci' (2 vCPU, 2048 MB RAM)...",
                ),
                log(
                    Level::Error,
                    "Hypervisor error: KVM_CREATE_VM failed: Device or resource busy",
                ),
            ]),
            ..sample(
                "fedora-ci",
                Error,
                (2, 2048, 40),
                "/home/user/ISOs/Fedora-Server.iso",
            )
        },
        sample(
            "ubuntu-desktop",
            Stopped,
            (6, 8192, 100),
            "/home/user/ISOs/ubuntu-26.04.iso",
        ),
    ];
    match scene {
        "unsupported" | "waiting" => {
            let feed = if scene == "waiting" {
                Feed::Waiting
            } else {
                Feed::Unsupported
            };
            for vm in &mut vms {
                (vm.usage, vm.console) = (feed, feed);
                vm.console_lines = Default::default();
            }
        }
        "long" | "scrolled" => {
            let name = "a-virtual-machine-with-a-name-that-goes-on-far-longer-than-anyone-expects";
            vms[0].name = name.into();
            vms[0].iso_path = format!("/run/media/user/{name}/{name}.iso").into();
            vms[0].cpu_percent = 96.0;
            vms[0].cpu_chart = chart(&usage(0.9, 0.2, 0.96));
            vms[0].console_lines = boot_log(100);
            for i in 0..20 {
                vms.push(sample(&format!("clone-{i:02}"), Stopped, (2, 2048, 20), ""));
            }
        }
        _ => {}
    }
    vms
}

fn serial(text: &str) -> Entry {
    Entry {
        time: "16:04:12".into(),
        source: Source::Serial,
        text: text.into(),
    }
}

fn log(level: Level, text: &str) -> Entry {
    Entry {
        source: Source::Log(level),
        ..serial(text)
    }
}

fn lines(entries: Vec<Entry>) -> ModelRc<ConsoleLine> {
    let lines = VecModel::default();
    console::append(&lines, entries);
    ModelRc::new(lines)
}

fn boot_log(times: usize) -> ModelRc<ConsoleLine> {
    let mut entries = vec![log(
        Level::Info,
        "Opening /dev/kvm for VM 'debian-lab' (4 vCPU, 8192 MB RAM)...",
    )];
    entries.push(serial(&BOOT_LOG.repeat(times)));
    lines(entries)
}

const BOOT_LOG: &str = "\
[    0.000000] Linux version 6.12.0-amd64 (gcc 14.2.0) #1 SMP PREEMPT_DYNAMIC
[    0.000000] Command line: BOOT_IMAGE=/vmlinuz root=/dev/vda1 ro console=ttyS0
[    0.004113] tsc: Detected 3693.060 MHz processor
[    0.081920] Memory: 8012340K/8388084K available
[    0.231877] smp: Brought up 1 node, 4 CPUs
[    0.402210] ACPI: PCI: Warning: MMCONFIG at 0xb0000000 isn't reserved
[    0.642210] virtio_blk virtio1: [vda] 134217728 512-byte logical blocks (68.7 GB/64.0 GiB)
[    0.655871] EXT4-fs (vda1): mounted filesystem with ordered data mode
[    1.120034] systemd[1]: Detected virtualization kvm.
[    1.120311] systemd[1]: Detected architecture x86-64.
[    1.804402] virtio_net virtio0 enp1s0: renamed from eth0
[  OK  ] Started ssh.service - OpenBSD Secure Shell server.
[  OK  ] Started cron.service - Regular background program processing daemon.
[FAILED] Failed to start smartd.service - Self Monitoring Daemon.
[  OK  ] Reached target multi-user.target - Multi-User System.

Debian GNU/Linux 13 debian-lab ttyS0

debian-lab login: ";
