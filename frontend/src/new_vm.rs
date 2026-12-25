//! Validation for the New VM form.

use std::path::{Path, PathBuf};

use slint::SharedString;

use crate::{NewVmErrors, NewVmForm, host::Host};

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

pub fn validate(form: &NewVmForm, host: Host) -> Result<NewVm, NewVmErrors> {
    let mut errors = NewVmErrors::default();

    let name = form.name.trim().to_owned();
    if name.is_empty() {
        errors.name = "Enter a name".into();
    }
    let cpu_cores = number(&form.cpu_cores, 1, host.cores, "", &mut errors.cpu_cores);
    let memory_mib = number(
        &form.memory_mib,
        MIN_MEMORY_MIB,
        host.memory_mib,
        " MiB",
        &mut errors.memory_mib,
    );
    let disk_gib = number(
        &form.disk_gib,
        1,
        MAX_DISK_GIB,
        " GiB",
        &mut errors.disk_gib,
    );

    let iso = form.iso_path.trim();
    if !iso.is_empty() && !Path::new(iso).is_file() {
        errors.iso_path = "There's no file at this path".into();
    }

    if errors != NewVmErrors::default() {
        return Err(errors);
    }
    let iso_path = (!iso.is_empty()).then(|| iso.into());
    Ok(NewVm {
        name,
        cpu_cores,
        memory_mib,
        disk_gib,
        iso_path,
    })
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
        let vm = validate(&form(), HOST).unwrap();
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
        assert!(validate(&form, host).is_ok());
    }

    #[test]
    fn requires_a_name_and_trims_it() {
        let blank = NewVmForm {
            name: "   ".into(),
            ..form()
        };
        assert_eq!(validate(&blank, HOST).unwrap_err().name, "Enter a name");
        let padded = NewVmForm {
            name: " debian ".into(),
            ..form()
        };
        assert_eq!(validate(&padded, HOST).unwrap().name, "debian");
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
            assert_eq!(validate(&form, HOST).is_ok(), ok, "{cores} cores");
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
            assert_eq!(validate(&form, HOST).is_ok(), ok, "{mib} MiB");
        }
        for (gib, ok) in [("1", true), ("0", false), ("1.5", false), ("-4", false)] {
            let form = NewVmForm {
                disk_gib: gib.into(),
                ..form()
            };
            assert_eq!(validate(&form, HOST).is_ok(), ok, "{gib} GiB");
        }
    }

    #[test]
    fn iso_must_exist_when_given() {
        let missing = NewVmForm {
            iso_path: "/nonexistent/x.iso".into(),
            ..form()
        };
        assert_eq!(
            validate(&missing, HOST).unwrap_err().iso_path,
            "There's no file at this path"
        );
        // Any existing file will do; the UI doesn't judge its contents.
        let this_file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/new_vm.rs");
        let present = NewVmForm {
            iso_path: this_file.into(),
            ..form()
        };
        assert_eq!(
            validate(&present, HOST).unwrap().iso_path,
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
        let errors = validate(&bad, HOST).unwrap_err();
        assert!(!errors.name.is_empty() && !errors.disk_gib.is_empty());
        assert!(errors.cpu_cores.is_empty());
    }
}
