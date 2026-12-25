//! Validation for the New VM form, and for the same fields in the Hardware tab.

use std::path::{Path, PathBuf};

use slint::SharedString;

use crate::{NewVmErrors, NewVmForm, VmView, host::Host};

const MIN_MEMORY_MIB: u32 = 128;
/// 16 TiB, the largest file ext4 can hold.
const MAX_DISK_GIB: u32 = 16 * 1024;

/// A form that passed validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewVm {
    pub name: String,
    pub cpu_cores: u32,
    pub memory_mib: u32,
    pub disk_gib: u32,
    pub iso_path: Option<PathBuf>,
}

/// What the Hardware tab changes about an existing VM. `None` leaves a value as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub name: Option<String>,
    pub cpu_cores: Option<u32>,
    pub memory_mib: Option<u32>,
    pub disk_gib: Option<u32>,
    /// `Some(None)` detaches the ISO.
    pub iso_path: Option<Option<PathBuf>>,
}

/// A modest starting point that never takes more than half of the host.
pub fn defaults(host: Host) -> NewVmForm {
    let memory = (host.memory_mib / 2 / 512 * 512).clamp(512, 4096);
    NewVmForm {
        name: SharedString::new(),
        cpu_cores: slint::format!("{}", (host.cores / 2).clamp(1, 2)),
        memory_mib: slint::format!("{memory}"),
        disk_gib: "32".into(),
        iso_path: SharedString::new(),
    }
}

/// The form for an existing VM, as it's configured now.
pub fn form_of(vm: &VmView) -> NewVmForm {
    NewVmForm {
        name: vm.name.clone(),
        cpu_cores: slint::format!("{}", vm.cpu_cores),
        memory_mib: slint::format!("{}", vm.memory_mib),
        disk_gib: slint::format!("{}", vm.disk_gib),
        iso_path: vm.iso_path.clone(),
    }
}

/// `taken` are the names of the other VMs.
pub fn validate(
    form: &NewVmForm,
    host: Host,
    taken: &[SharedString],
) -> Result<NewVm, NewVmErrors> {
    let mut errors = NewVmErrors::default();
    let vm = NewVm {
        name: name(&form.name, taken, &mut errors.name),
        cpu_cores: cpu_cores(&form.cpu_cores, host, &mut errors.cpu_cores),
        memory_mib: memory_mib(&form.memory_mib, host, &mut errors.memory_mib),
        disk_gib: disk_gib(&form.disk_gib, 1, &mut errors.disk_gib),
        iso_path: iso_path(&form.iso_path, &mut errors.iso_path),
    };
    if errors == NewVmErrors::default() {
        Ok(vm)
    } else {
        Err(errors)
    }
}

/// What to change about `vm` so that it matches the form. A value that's left alone is never wrong:
/// its ISO may be on a drive that isn't plugged in, and it may come from a bigger computer.
pub fn changes(
    form: &NewVmForm,
    vm: &VmView,
    host: Host,
    taken: &[SharedString],
) -> Result<Changes, NewVmErrors> {
    let old = form_of(vm);
    let mut errors = NewVmErrors::default();
    let edited = |new: &SharedString, old: &SharedString| new.trim() != old.trim();
    let changes = Changes {
        name: edited(&form.name, &old.name).then(|| name(&form.name, taken, &mut errors.name)),
        cpu_cores: edited(&form.cpu_cores, &old.cpu_cores)
            .then(|| cpu_cores(&form.cpu_cores, host, &mut errors.cpu_cores)),
        memory_mib: edited(&form.memory_mib, &old.memory_mib)
            .then(|| memory_mib(&form.memory_mib, host, &mut errors.memory_mib)),
        // Cutting a disk short would destroy what's at its end.
        disk_gib: edited(&form.disk_gib, &old.disk_gib)
            .then(|| disk_gib(&form.disk_gib, vm.disk_gib as u32, &mut errors.disk_gib)),
        iso_path: edited(&form.iso_path, &old.iso_path)
            .then(|| iso_path(&form.iso_path, &mut errors.iso_path)),
    };
    if errors == NewVmErrors::default() {
        Ok(changes)
    } else {
        Err(errors)
    }
}

fn name(text: &str, taken: &[SharedString], error: &mut SharedString) -> String {
    let name = text.trim();
    if name.is_empty() {
        *error = "Enter a name".into();
    } else if taken.iter().any(|other| other.eq_ignore_ascii_case(name)) {
        *error = "Another VM has this name".into();
    }
    name.into()
}

fn cpu_cores(text: &str, host: Host, error: &mut SharedString) -> u32 {
    number(text, 1, host.cores, "", error)
}

fn memory_mib(text: &str, host: Host, error: &mut SharedString) -> u32 {
    number(text, MIN_MEMORY_MIB, host.memory_mib, " MiB", error)
}

fn disk_gib(text: &str, min: u32, error: &mut SharedString) -> u32 {
    number(text, min, MAX_DISK_GIB, " GiB", error)
}

fn iso_path(text: &str, error: &mut SharedString) -> Option<PathBuf> {
    let path = text.trim();
    if !path.is_empty() && !Path::new(path).is_file() {
        *error = "There's no file at this path".into();
    }
    (!path.is_empty()).then(|| path.into())
}

/// Parses a whole number in `min..=max`, or writes a message to `error` and returns 0.
fn number(text: &str, min: u32, max: u32, unit: &str, error: &mut SharedString) -> u32 {
    match text.trim().parse() {
        Ok(value) if (min..=max).contains(&value) => value,
        _ => {
            *error = slint::format!("Enter {min} to {max}{unit}");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: Host = Host {
        cores: 8,
        memory_mib: 16000,
    };

    fn form() -> NewVmForm {
        NewVmForm {
            name: "debian".into(),
            ..defaults(HOST)
        }
    }

    #[test]
    fn accepts_the_defaults_once_named() {
        let vm = validate(&form(), HOST, &[]).unwrap();
        assert_eq!(
            vm,
            NewVm {
                name: "debian".into(),
                cpu_cores: 2,
                memory_mib: 4096,
                disk_gib: 32,
                iso_path: None
            }
        );
    }

    #[test]
    fn defaults_are_valid_on_a_tiny_host() {
        let host = Host {
            cores: 1,
            memory_mib: 900,
        };
        let form = NewVmForm {
            name: "tiny".into(),
            ..defaults(host)
        };
        assert!(validate(&form, host, &[]).is_ok());
    }

    #[test]
    fn requires_a_name_and_trims_it() {
        let blank = NewVmForm {
            name: "   ".into(),
            ..form()
        };
        assert_eq!(
            validate(&blank, HOST, &[]).unwrap_err().name,
            "Enter a name"
        );
        let padded = NewVmForm {
            name: " debian ".into(),
            ..form()
        };
        assert_eq!(validate(&padded, HOST, &[]).unwrap().name, "debian");
    }

    #[test]
    fn limits_numbers_to_the_host() {
        for (cores, ok) in [
            ("1", true),
            ("8", true),
            ("0", false),
            ("9", false),
            ("", false),
        ] {
            let form = NewVmForm {
                cpu_cores: cores.into(),
                ..form()
            };
            assert_eq!(validate(&form, HOST, &[]).is_ok(), ok, "{cores} cores");
        }
        for (mib, ok) in [
            ("128", true),
            ("16000", true),
            ("127", false),
            ("16001", false),
        ] {
            let form = NewVmForm {
                memory_mib: mib.into(),
                ..form()
            };
            assert_eq!(validate(&form, HOST, &[]).is_ok(), ok, "{mib} MiB");
        }
        for (gib, ok) in [("1", true), ("0", false), ("1.5", false), ("-4", false)] {
            let form = NewVmForm {
                disk_gib: gib.into(),
                ..form()
            };
            assert_eq!(validate(&form, HOST, &[]).is_ok(), ok, "{gib} GiB");
        }
    }

    #[test]
    fn iso_must_exist_when_given() {
        let missing = NewVmForm {
            iso_path: "/nonexistent/x.iso".into(),
            ..form()
        };
        assert_eq!(
            validate(&missing, HOST, &[]).unwrap_err().iso_path,
            "There's no file at this path"
        );
        // Any existing file will do; the UI doesn't judge its contents.
        let this_file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/new_vm.rs");
        let present = NewVmForm {
            iso_path: this_file.into(),
            ..form()
        };
        assert_eq!(
            validate(&present, HOST, &[]).unwrap().iso_path,
            Some(this_file.into())
        );
    }

    #[test]
    fn reports_every_problem_at_once() {
        let bad = NewVmForm {
            name: "".into(),
            disk_gib: "x".into(),
            ..form()
        };
        let errors = validate(&bad, HOST, &[]).unwrap_err();
        assert!(!errors.name.is_empty() && !errors.disk_gib.is_empty());
        assert!(errors.cpu_cores.is_empty());
    }

    #[test]
    fn names_are_unique() {
        let taken = ["Debian".into(), "arch".into()];
        let error = validate(&form(), HOST, &taken).unwrap_err().name;
        assert_eq!(error, "Another VM has this name");
        assert!(validate(&form(), HOST, &["debian-2".into()]).is_ok());
    }

    /// Bigger than this host allows, with an ISO that isn't there any more.
    fn existing() -> VmView {
        VmView {
            name: "old".into(),
            cpu_cores: 64,
            memory_mib: 4096,
            disk_gib: 32,
            iso_path: "/gone/x.iso".into(),
            ..Default::default()
        }
    }

    fn edit(change: impl FnOnce(&mut NewVmForm)) -> Result<Changes, NewVmErrors> {
        let mut form = form_of(&existing());
        change(&mut form);
        changes(&form, &existing(), HOST, &["taken".into()])
    }

    #[test]
    fn only_what_was_edited_changes() {
        assert_eq!(edit(|_| ()), Ok(Changes::default()));
        assert_eq!(
            edit(|form| form.memory_mib = "8192".into()),
            Ok(Changes {
                memory_mib: Some(8192),
                ..Default::default()
            })
        );
        assert_eq!(
            edit(|form| {
                form.name = " new ".into();
                form.iso_path = "".into();
            }),
            Ok(Changes {
                name: Some("new".into()),
                iso_path: Some(None),
                ..Default::default()
            })
        );
    }

    #[test]
    fn edits_are_checked() {
        let errors = edit(|form| {
            form.name = "Taken".into();
            form.cpu_cores = "65".into();
            form.memory_mib = "0".into();
            form.disk_gib = "31".into();
            form.iso_path = "/gone/y.iso".into();
        })
        .unwrap_err();
        assert_eq!(errors.name, "Another VM has this name");
        assert_eq!(errors.cpu_cores, "Enter 1 to 8");
        assert!(!errors.memory_mib.is_empty() && !errors.iso_path.is_empty());
        assert_eq!(errors.disk_gib, "Enter 32 to 16384 GiB", "never smaller");
        assert_eq!(
            edit(|f| f.disk_gib = "64".into()).unwrap().disk_gib,
            Some(64)
        );
    }
}
