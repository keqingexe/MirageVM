//! Developer-only preview of the window with made-up VMs, for checking the design until `vm-core`
//! is connected. Examples aren't part of the `vm-ui` binary, so none of this data ships.
//!
//! `cargo run -p vm-ui --example preview -- <scene> [neutral | <red> <green> <blue>]`
//!
//! It takes on the desktop's accent like the real window does by default, unless told to stay neutral
//! or given another accent, with channels from 0 to 255. Its settings work but aren't saved.

use std::time::Duration;

use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition, Model, ModelRc, SharedString, VecModel};
use vm_ui::backend::{Handler, Request};
use vm_ui::host::Host;
use vm_ui::{
    AccentSource, AppWindow, Dialog, Feed, NewVmForm, SettingsForm, VmStatus, VmView, build_on,
    show_vms, theme, use_settings,
};

const SCENES: &str = "running, paused, stopped, unsupported, waiting, long, scrolled, empty, disconnected, \
                      new-vm, new-vm-errors, new-vm-disconnected, delete, settings, settings-errors";

fn main() -> Result<(), slint::PlatformError> {
    let scene = std::env::args().nth(1).unwrap_or_else(|| "running".into());
    let backend = (!scene.ends_with("disconnected")).then(sample_backend);
    let ui = build_on(Host::detect(), backend)?;
    use_settings(&ui, None, theme::desktop_accent);
    let theme_args: Vec<String> = std::env::args().skip(2).collect();
    let channels: Vec<u8> = theme_args.iter().flat_map(|arg| arg.parse()).collect();
    if let [red, green, blue] = channels[..] {
        let hex = format!("#{red:02x}{green:02x}{blue:02x}");
        change_accent(&ui, AccentSource::Custom, &hex);
    } else if !theme_args.is_empty() {
        change_accent(&ui, AccentSource::Neutral, "");
    }
    if !scene.ends_with("disconnected") && scene != "empty" {
        show_vms(&ui, sample_vms(&scene));
    }

    match scene.as_str() {
        "running" | "unsupported" | "waiting" | "long" | "empty" | "disconnected" => {}
        // A turn of the mouse wheel over the console, once the window is up.
        "scrolled" => {
            let ui = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(500), move || {
                let position = LogicalPosition::new(700.0, 600.0);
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
        let mut set_status = |id: String, status| {
            for vm in vms.iter_mut().filter(|vm| vm.id == id.as_str()) {
                vm.status = status;
            }
        };
        match request {
            Request::Start(id) => set_status(id, VmStatus::Running),
            Request::Pause(id) => set_status(id, VmStatus::Paused),
            Request::Stop(id) => set_status(id, VmStatus::Stopped),
            Request::Delete(id) => vms.retain(|vm| vm.id != id.as_str()),
            Request::Create(new) => vms.push(VmView {
                id: new.name.as_str().into(),
                name: new.name.as_str().into(),
                cpu_cores: new.cpu_cores as i32,
                memory_mib: new.memory_mib as i32,
                disk_gib: new.disk_gib as i32,
                iso_path: new
                    .iso_path
                    .map_or("".into(), |p| p.to_string_lossy().as_ref().into()),
                usage: Feed::Waiting,
                console: Feed::Waiting,
                ..Default::default()
            }),
        }
        show_vms(ui, vms);
    })
}

fn sample_vms(scene: &str) -> Vec<VmView> {
    let vm = |name: &str, status, cpu_cores, memory_mib, disk_gib, iso_path: &str| VmView {
        id: name.into(),
        name: name.into(),
        status,
        cpu_cores,
        memory_mib,
        disk_gib,
        iso_path: iso_path.into(),
        usage: Feed::Live,
        console: Feed::Live,
        ..Default::default()
    };
    let mut vms = vec![
        VmView {
            cpu_percent: 37.0,
            memory_used_mib: 2970,
            console_lines: lines(BOOT_LOG),
            ..vm(
                "debian-lab",
                VmStatus::Running,
                4,
                8192,
                64,
                "/home/user/ISOs/debian-13.iso",
            )
        },
        VmView {
            memory_used_mib: 1210,
            console_lines: lines("[    0.000000] Linux version 6.12.0\nbuild login: "),
            ..vm("build-runner", VmStatus::Paused, 8, 4096, 120, "")
        },
        vm(
            "windows-test",
            VmStatus::Stopped,
            4,
            6144,
            80,
            "/home/user/ISOs/windows-11.iso",
        ),
        vm("alpine-router", VmStatus::Stopped, 1, 512, 2, ""),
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
            vms[0].console_lines = lines(&BOOT_LOG.repeat(200));
            for i in 0..20 {
                let status = VmStatus::Stopped;
                vms.push(vm(&format!("clone-{i:02}"), status, 2, 2048, 20, ""));
            }
        }
        _ => {}
    }
    vms
}

fn lines(text: &str) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from_iter(text.lines().map(SharedString::from)))
}

const BOOT_LOG: &str = "\
[    0.000000] Linux version 6.12.0-amd64 (gcc 14.2.0) #1 SMP PREEMPT_DYNAMIC
[    0.000000] Command line: BOOT_IMAGE=/vmlinuz root=/dev/vda1 ro console=ttyS0
[    0.004113] tsc: Detected 3693.060 MHz processor
[    0.081920] Memory: 8012340K/8388084K available
[    0.231877] smp: Brought up 1 node, 4 CPUs
[    0.642210] virtio_blk virtio1: [vda] 134217728 512-byte logical blocks (68.7 GB/64.0 GiB)
[    0.655871] EXT4-fs (vda1): mounted filesystem with ordered data mode
[    1.120034] systemd[1]: Detected virtualization kvm.
[    1.120311] systemd[1]: Detected architecture x86-64.
[    1.804402] virtio_net virtio0 enp1s0: renamed from eth0
[  OK  ] Started ssh.service - OpenBSD Secure Shell server.
[  OK  ] Reached target multi-user.target - Multi-User System.
Debian GNU/Linux 13 debian-lab ttyS0
";
