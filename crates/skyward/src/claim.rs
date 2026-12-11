//! The phone's own name for itself.
//!
//! One image is built on one member of a family of phones — dandelion's stock
//! recovery, say, for the whole blossom family — and the family's members are
//! not told apart by what the image was built on but by what the bootloader
//! says. On this platform the kernel command line carries
//! `androidboot.hwname=<codename>`, so a phone that reports a name the
//! configuration lists in `[device] family` is called by that name from the
//! first line of the log on.
//!
//! What the image can do for a member it was not built on is a question of
//! hardware, not of naming: the name decides what the pages call the phone,
//! and nothing else here assumes the phone is the one the stock image came
//! from.

use anyhow::{Context, Result};
use skyward_config::DeviceConfig;

/// Where the kernel command line is.
const CMDLINE: &str = "/proc/cmdline";

/// What the recovery is to call the phone it is running on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The configured name stands: the phone agrees with it, or it says
    /// nothing this recovery can read.
    Keep,
    /// The phone names itself, and the configuration says its family holds
    /// that name.
    Take(String),
    /// The phone names itself with a name the family does not hold: it goes
    /// on as the configured phone, saying so in the log.
    Foreign(String),
}

/// The name the kernel command line gives the phone, if it gives one.
///
/// The line is a run of `key=value` words; the one this platform writes for
/// the hardware is `androidboot.hwname`, and a word with no value names
/// nothing.
pub fn hwname(cmdline: &str) -> Option<&str> {
    cmdline
        .split_whitespace()
        .find_map(|word| word.strip_prefix("androidboot.hwname="))
        .filter(|name| !name.is_empty())
}

/// What to call the phone, from the configured `family` and the name the
/// phone reports.
pub fn claimed(family: &[String], codename: &str, said: Option<&str>) -> Claim {
    let Some(said) = said else {
        return Claim::Keep;
    };
    if said == codename {
        return Claim::Keep;
    }
    if family.is_empty() {
        return Claim::Foreign(said.to_string());
    }
    match family.iter().any(|member| member == said) {
        true => Claim::Take(said.to_string()),
        false => Claim::Foreign(said.to_string()),
    }
}

/// Reads the phone's own name and takes it when the configuration says the
/// family holds it, so that everything after this — the log's opening line,
/// the identity properties, the pages — names the phone the phone says it is.
pub fn claim(cfg: &mut DeviceConfig) -> Result<()> {
    let cmdline = std::fs::read_to_string(CMDLINE).with_context(|| format!("read {CMDLINE}"))?;
    let said = hwname(&cmdline);
    match claimed(&cfg.device.family, &cfg.device.codename, said) {
        Claim::Keep => match said {
            Some(name) => skyward_sys::kmsg(&format!("the phone says it is a {name}")),
            None => skyward_sys::kmsg("the kernel command line names no phone"),
        },
        Claim::Take(name) => {
            skyward_sys::kmsg(&format!(
                "the phone is a {name}, one of the family {} serves",
                cfg.device.codename
            ))?;
            cfg.device.codename = name.clone();
            // The name the build was made for is another member's, so it is
            // not put on this phone's card: until the installed system says
            // what this one is called, it goes by the name it reports.
            cfg.device.model = name;
            Ok(())
        }
        Claim::Foreign(name) => skyward_sys::kmsg(&format!(
            "the phone says it is a {name}, which {} does not serve; it goes on as one",
            cfg.device.codename
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{Claim, claimed, hwname};

    fn family(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn a_command_line_names_the_hardware_it_boots() {
        let line = "console=tty0 androidboot.hardware=mt6762 androidboot.hwname=dandelion androidboot.dtb_idx=0";
        assert_eq!(hwname(line), Some("dandelion"));
        assert_eq!(hwname("console=tty0 androidboot.hardware=mt6762"), None, "no name given");
        assert_eq!(hwname("androidboot.hwname= "), None, "a name with no value names nothing");
        assert_eq!(hwname("androidboot.hwname=dandelion\n"), Some("dandelion"), "a line ends with a newline");
    }

    #[test]
    fn a_family_takes_the_name_its_member_reports() {
        let blossom = family(&["dandelion", "angelica", "angelican", "angelicain", "cattail"]);
        assert_eq!(claimed(&blossom, "dandelion", Some("angelica")), Claim::Take("angelica".into()));
        assert_eq!(claimed(&blossom, "dandelion", Some("dandelion")), Claim::Keep, "it agrees");
        assert_eq!(
            claimed(&blossom, "dandelion", Some("nezha")),
            Claim::Foreign("nezha".into()),
            "a phone the family does not hold is not taken for one"
        );
        assert_eq!(claimed(&blossom, "dandelion", None), Claim::Keep, "nothing said, nothing changed");
    }

    #[test]
    fn a_phone_on_its_own_is_not_called_by_another_name() {
        assert_eq!(claimed(&[], "nezha", Some("ishtar")), Claim::Foreign("ishtar".into()), "one phone serves itself");
        assert_eq!(claimed(&[], "nezha", Some("nezha")), Claim::Keep);
        assert_eq!(claimed(&[], "nezha", None), Claim::Keep);
    }
}
