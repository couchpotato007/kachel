//! The graphics cards of `/sys/class/drm` (ADR 0121, #345): each card with its load and memory where the driver tells them, and
//! a name that a user reads. A card is read from its `device` directory. A card that sleeps (`power/runtime_status` is
//! `suspended`) is not woken: its load and memory are None, and its load files are not read. What a driver does not tell is
//! None, never 0. The name comes from `pci.ids` when it is there, else from the vendor.

use std::fs;
use std::path::Path;

use super::reading::{is_asleep, number_duplicates, read_int, read_trimmed};

/// A graphics card as a user reads it: its name, the driver's name (`amdgpu`, `i915`, ...), its load from 0.0 to 1.0, and its
/// memory in bytes (total and used).
#[derive(Debug, Clone, PartialEq)]
pub struct Graphic {
    pub name: String,
    pub driver: String,
    pub load: Option<f64>,
    pub memory_total: Option<i64>,
    pub memory_used: Option<i64>,
}

/// A card as the files tell it, before it is named: the number of its `cardN` entry, its PCI vendor and device ids, and its
/// values.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub number: u32,
    pub vendor: u16,
    pub device: u16,
    pub driver: String,
    pub load: Option<f64>,
    pub memory_total: Option<i64>,
    pub memory_used: Option<i64>,
}

/// The text of `pci.ids` (from hwdata), read once per run; None when no usual place has it (the last is that of NixOS).
pub fn pci_ids() -> Option<&'static str> {
    static IDS: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    IDS.get_or_init(|| {
        ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/run/current-system/sw/share/hwdata/pci.ids"]
            .iter()
            .find_map(|path| fs::read_to_string(path).ok())
    })
    .as_deref()
}

/// The cards of `sys` (the `sys` directory, `/sys` in a run), named with the text of `pci.ids` when it is given. Sorted by
/// the card number. Empty when there is no card.
pub fn read_graphics(sys: &Path, pci_ids: Option<&str>) -> Vec<Graphic> {
    name_cards(read_cards(sys), pci_ids)
}

/// The cards of `sys/class/drm`: the entries `cardN` (the connectors, `card0-eDP-1`, are not cards).
fn read_cards(sys: &Path) -> Vec<Card> {
    let Ok(entries) = fs::read_dir(sys.join("class/drm")) else {
        return Vec::new();
    };
    let mut cards: Vec<Card> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let number: u32 = entry.file_name().to_str()?.strip_prefix("card")?.parse().ok()?;
            read_card(&entry.path().join("device"), number)
        })
        .collect();
    cards.sort_by_key(|card| card.number);
    cards
}

/// One card of its `device` directory; None when it has no vendor or device id.
fn read_card(device: &Path, number: u32) -> Option<Card> {
    let vendor = hex_id(&read_trimmed(&device.join("vendor"))?)?;
    let device_id = hex_id(&read_trimmed(&device.join("device"))?)?;
    let driver = fs::read_link(device.join("driver"))
        .ok()
        .and_then(|link| link.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let (load, memory_total, memory_used) = if is_asleep(device) {
        (None, None, None)
    } else {
        let busy = read_int(&device.join("gpu_busy_percent")).filter(|p| (0..=100).contains(p));
        let total = read_int(&device.join("mem_info_vram_total")).filter(|m| *m >= 0);
        let used = read_int(&device.join("mem_info_vram_used")).filter(|m| *m >= 0);
        (busy.map(|p| p as f64 / 100.0), total, used)
    };
    Some(Card { number, vendor, device: device_id, driver, load, memory_total, memory_used })
}

/// A PCI id written in hex (`0x1002`) as a number; None when it is not one.
fn hex_id(text: &str) -> Option<u16> {
    u16::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}

/// The names of the cards: the device name of `pci.ids`, else the vendor's name. With two or more cards the vendor's name
/// gets the card's number. A name that two cards share gets a number each (`number_duplicates`).
pub fn name_cards(cards: Vec<Card>, pci_ids: Option<&str>) -> Vec<Graphic> {
    let many = cards.len() > 1;
    let mut graphics: Vec<Graphic> = cards
        .into_iter()
        .map(|card| {
            let name = pci_ids.and_then(|text| pci_name(text, card.vendor, card.device)).unwrap_or_else(|| {
                let vendor = vendor_name(card.vendor);
                if many {
                    format!("{vendor} {}", card.number)
                } else {
                    vendor.to_string()
                }
            });
            Graphic {
                name,
                driver: card.driver,
                load: card.load,
                memory_total: card.memory_total,
                memory_used: card.memory_used,
            }
        })
        .collect();
    let mut names: Vec<String> = graphics.iter().map(|g| g.name.clone()).collect();
    number_duplicates(&mut names);
    for (graphic, name) in graphics.iter_mut().zip(names) {
        graphic.name = name;
    }
    graphics
}

/// The name of a vendor when `pci.ids` does not name the device.
fn vendor_name(vendor: u16) -> &'static str {
    match vendor {
        0x1002 => "AMD graphics",
        0x8086 => "Intel graphics",
        0x10de => "NVIDIA graphics",
        _ => "Graphics",
    }
}

/// The device's name in `pci.ids` text: the words in its square brackets when it has them (the marketing name), else the
/// whole name. None when the vendor or the device is not listed.
pub fn pci_name(text: &str, vendor: u16, device: u16) -> Option<String> {
    let mut in_vendor = false;
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            in_vendor = hex_id(&format!("0x{}", line.get(..4)?)) == Some(vendor);
            continue;
        }
        if !in_vendor || line.starts_with("\t\t") {
            continue;
        }
        let rest = &line[1..];
        if hex_id(&format!("0x{}", rest.get(..4)?)) != Some(device) {
            continue;
        }
        let name = rest.get(4..)?.trim();
        return Some(match (name.find('['), name.find(']')) {
            (Some(open), Some(close)) if open < close => name[open + 1..close].to_string(),
            _ => name.to_string(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PCI_IDS: &str = "# comment\n\
1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\
\t744c  Navi 31 [Radeon RX 7900 XT/7900 XTX]\n\
\t\t1002 0e3a  Some subsystem\n\
\t1638  Cezanne\n\
8086  Intel Corporation\n\
\t4680  Alder Lake-S GT1\n";

    fn card(number: u32, vendor: u16, device: u16) -> Card {
        Card {
            number,
            vendor,
            device,
            driver: "amdgpu".to_string(),
            load: Some(0.5),
            memory_total: Some(100),
            memory_used: Some(40),
        }
    }

    /// A stand-in `sys` with an empty drm directory.
    fn stand_in(name: &str) -> std::path::PathBuf {
        let sys = std::env::temp_dir().join(format!("kachel-graphics-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&sys);
        fs::create_dir_all(sys.join("class/drm")).expect("the drm directory");
        sys
    }

    /// A card `cardN` of `sys` with its vendor, device, driver and the other files given.
    fn add_card(sys: &Path, number: u32, vendor: &str, device: &str, driver: &str, files: &[(&str, &str)]) {
        let dev = sys.join(format!("class/drm/card{number}/device"));
        fs::create_dir_all(dev.join("power")).expect("a device");
        fs::write(dev.join("vendor"), format!("{vendor}\n")).expect("vendor");
        fs::write(dev.join("device"), format!("{device}\n")).expect("device");
        for (file, text) in files {
            fs::write(dev.join(file), format!("{text}\n")).expect("a file");
        }
        // The link's target is the driver's directory; only its last name is read.
        let target = sys.join("drivers").join(driver);
        std::os::unix::fs::symlink(target, dev.join("driver")).expect("driver link");
    }

    #[test]
    fn the_name_of_pci_ids_is_the_bracketed_marketing_name() {
        assert_eq!(pci_name(PCI_IDS, 0x1002, 0x744c).as_deref(), Some("Radeon RX 7900 XT/7900 XTX"));
        assert_eq!(pci_name(PCI_IDS, 0x1002, 0x1638).as_deref(), Some("Cezanne"), "no brackets: the whole name");
        assert_eq!(pci_name(PCI_IDS, 0x8086, 0x4680).as_deref(), Some("Alder Lake-S GT1"));
    }

    #[test]
    fn a_device_or_vendor_that_pci_ids_does_not_list_has_no_name() {
        assert_eq!(pci_name(PCI_IDS, 0x1002, 0x9999), None);
        assert_eq!(pci_name(PCI_IDS, 0x10de, 0x744c), None);
        assert_eq!(pci_name("", 0x1002, 0x744c), None);
    }

    #[test]
    fn one_card_is_named_by_its_vendor_or_by_pci_ids() {
        let names = name_cards(vec![card(0, 0x1002, 0x744c)], None);
        assert_eq!(names[0].name, "AMD graphics");
        let named = name_cards(vec![card(0, 0x1002, 0x744c)], Some(PCI_IDS));
        assert_eq!(named[0].name, "Radeon RX 7900 XT/7900 XTX");
        assert_eq!(named[0].driver, "amdgpu");
    }

    #[test]
    fn two_cards_without_pci_ids_get_the_number_of_their_card() {
        let names = name_cards(vec![card(0, 0x1002, 0x744c), card(1, 0x8086, 0x4680)], None);
        assert_eq!(names[0].name, "AMD graphics 0");
        assert_eq!(names[1].name, "Intel graphics 1");
    }

    #[test]
    fn two_identical_names_get_a_number_each() {
        let names = name_cards(vec![card(0, 0x1002, 0x744c), card(1, 0x1002, 0x744c)], Some(PCI_IDS));
        assert_eq!(names[0].name, "Radeon RX 7900 XT/7900 XTX 1");
        assert_eq!(names[1].name, "Radeon RX 7900 XT/7900 XTX 2");
    }

    #[test]
    fn a_card_keeps_what_the_driver_does_not_tell_as_none() {
        let mut intel = card(0, 0x8086, 0x4680);
        intel.driver = "i915".to_string();
        intel.load = None;
        intel.memory_total = None;
        intel.memory_used = None;
        let graphics = name_cards(vec![intel], None);
        assert_eq!(graphics[0].load, None, "an Intel card tells no load to a normal user");
        assert_eq!(graphics[0].memory_total, None);
    }

    #[test]
    fn two_amd_cards_with_one_asleep_are_read_from_their_files() {
        let sys = stand_in("two_amd");
        add_card(
            &sys,
            0,
            "0x1002",
            "0x744c",
            "amdgpu",
            &[("gpu_busy_percent", "25"), ("mem_info_vram_total", "17179869184"), ("mem_info_vram_used", "4294967296")],
        );
        add_card(&sys, 1, "0x1002", "0x1638", "amdgpu", &[("power/runtime_status", "suspended")]);
        // The connector of card 0 is not a card of its own.
        fs::create_dir_all(sys.join("class/drm/card0-eDP-1")).expect("a connector");
        let graphics = read_graphics(&sys, None);
        assert_eq!(graphics.len(), 2);
        assert_eq!(graphics[0].name, "AMD graphics 0");
        assert_eq!(graphics[0].load, Some(0.25));
        assert_eq!(graphics[0].memory_total, Some(17_179_869_184));
        assert_eq!(graphics[0].memory_used, Some(4_294_967_296));
        assert_eq!(graphics[1].load, None, "a sleeping card is not woken");
        assert_eq!(graphics[1].memory_total, None);
        let _ = fs::remove_dir_all(&sys);
    }

    #[test]
    fn an_intel_card_without_busy_or_vram_files_has_no_load_and_no_memory() {
        let sys = stand_in("intel");
        add_card(&sys, 0, "0x8086", "0x4680", "i915", &[]);
        let graphics = read_graphics(&sys, None);
        assert_eq!(graphics.len(), 1);
        assert_eq!(graphics[0].name, "Intel graphics");
        assert_eq!(graphics[0].driver, "i915");
        assert_eq!((graphics[0].load, graphics[0].memory_total, graphics[0].memory_used), (None, None, None));
        let _ = fs::remove_dir_all(&sys);
    }

    #[test]
    fn no_card_or_no_drm_directory_gives_an_empty_list() {
        let sys = stand_in("none");
        assert!(read_graphics(&sys, None).is_empty());
        let absent = std::env::temp_dir().join("kachel-graphics-absent-directory");
        assert!(read_graphics(&absent, None).is_empty());
        let _ = fs::remove_dir_all(&sys);
    }

    #[test]
    fn impossible_busy_or_memory_values_are_none() {
        let sys = stand_in("impossible");
        add_card(&sys, 0, "0x1002", "0x744c", "amdgpu", &[("gpu_busy_percent", "140"), ("mem_info_vram_total", "-1")]);
        let graphics = read_graphics(&sys, None);
        assert_eq!((graphics[0].load, graphics[0].memory_total), (None, None));
        let _ = fs::remove_dir_all(&sys);
    }
}
