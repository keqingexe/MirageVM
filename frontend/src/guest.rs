//! Picks the badge for a VM. `vm-core` doesn't know what is installed on one, so this goes by the names
//! people give their ISOs and VMs. It's only decoration: nothing else may depend on it.

use crate::Guest;

/// Words that give a system away. A word counts if it starts with one of these.
const PREFIXES: [(&str, Guest); 34] = [
    ("debian", Guest::Debian),
    ("pikaos", Guest::Debian),
    ("ubuntu", Guest::Ubuntu),
    ("kubuntu", Guest::Ubuntu),
    ("xubuntu", Guest::Ubuntu),
    ("mint", Guest::Ubuntu),
    ("fedora", Guest::Fedora),
    ("rhel", Guest::Fedora),
    ("centos", Guest::Fedora),
    ("rocky", Guest::Fedora),
    ("alma", Guest::Fedora),
    ("bazzite", Guest::Fedora),
    ("archlinux", Guest::Arch),
    ("cachyos", Guest::Arch),
    ("endeavour", Guest::Arch),
    ("manjaro", Guest::Arch),
    ("steamos", Guest::Arch),
    ("alpine", Guest::Alpine),
    ("nixos", Guest::Nix),
    ("windows", Guest::Windows),
    ("win10", Guest::Windows),
    ("win11", Guest::Windows),
    ("pfsense", Guest::Network),
    ("opnsense", Guest::Network),
    ("openwrt", Guest::Network),
    ("vyos", Guest::Network),
    ("router", Guest::Network),
    ("firewall", Guest::Network),
    ("linux", Guest::Linux),
    ("suse", Guest::Linux),
    ("opensuse", Guest::Linux),
    ("gentoo", Guest::Linux),
    ("kali", Guest::Linux),
    ("void", Guest::Linux),
];
/// Too short to go by the start of a word: "archive" isn't Arch.
const WORDS: [(&str, Guest); 4] = [
    ("arch", Guest::Arch),
    ("nix", Guest::Nix),
    ("win", Guest::Windows),
    ("vpn", Guest::Network),
];

/// The ISO knows best. A VM without a telling one goes by its own name.
pub fn guess(name: &str, iso_path: &str) -> Guest {
    let iso = iso_path.rsplit('/').next().unwrap_or_default();
    recognize(iso)
        .or_else(|| recognize(name))
        .unwrap_or(Guest::Other)
}

fn recognize(text: &str) -> Option<Guest> {
    let text = text.to_lowercase();
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    words.find_map(|word| {
        let prefix = PREFIXES.iter().find(|(start, _)| word.starts_with(start));
        let whole = || WORDS.iter().find(|(whole, _)| word == *whole);
        prefix.or_else(whole).map(|known| known.1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_by_the_iso_then_the_name() {
        for (name, iso, expected) in [
            (
                "lab",
                "/isos/debian-13.1.0-amd64-netinst.iso",
                Guest::Debian,
            ),
            ("debian", "/isos/archlinux-x86_64.iso", Guest::Arch),
            ("Win11 Test", "", Guest::Windows),
            ("my-arch-box", "/isos/custom.iso", Guest::Arch),
            ("router", "/debian/alpine-virt.iso", Guest::Alpine),
            ("home-router", "", Guest::Network),
            ("archive", "", Guest::Other),
            ("darwin", "/isos/", Guest::Other),
            ("", "", Guest::Other),
        ] {
            assert_eq!(guess(name, iso), expected, "{name:?} with {iso:?}");
        }
    }
}
