//! The temperatures and the fans of `/sys/class/hwmon` (ADR 0121, #345). Each hwmon device has a driver name (`name`), and its
//! sensors are `tempN_input` (millidegrees) and `fanN_input` (rpm), with optional labels, limits and the critical value. A name
//! that a user reads comes from a small table of the driver and the label; else the label; else the driver. Values that cannot
//! be true are left out: a temperature below -50 or above 200 degrees, and exactly 0 degrees (a sensor that reports nothing).
//! The sensors of a device that sleeps are left out and not read: amdgpu wakes its card for a temperature.

use std::fs;
use std::path::Path;

use super::reading::{is_asleep, number_duplicates, read_int, read_trimmed};

/// A temperature sensor: its name, the part it belongs to (a word of a fixed set, see `part_of`), its value in degrees Celsius,
/// and the limits that the sensor gives (None when it gives none).
#[derive(Debug, Clone, PartialEq)]
pub struct Temperature {
    pub name: String,
    pub part: String,
    pub celsius: f64,
    pub high: Option<f64>,
    pub critical: Option<f64>,
}

/// A fan: its name, its part, and its speed in revolutions per minute (0 when it stands still).
#[derive(Debug, Clone, PartialEq)]
pub struct Fan {
    pub name: String,
    pub part: String,
    pub rpm: i64,
}

/// The parts that a temperature or a fan can belong to (`part_of`).
pub const PARTS: [&str; 8] = ["processor", "graphics", "disk", "memory", "network", "battery", "board", "other"];

/// The temperatures and the fans of the hwmon devices in `dir` (`/sys/class/hwmon`), the devices by their directory's name.
pub fn read_sensors(dir: &Path) -> (Vec<Temperature>, Vec<Fan>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (Vec::new(), Vec::new());
    };
    let mut devices: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    devices.sort();
    let mut temperatures = Vec::new();
    let mut fans = Vec::new();
    for device in devices {
        if is_asleep(&device.join("device")) {
            continue;
        }
        let driver = read_trimmed(&device.join("name")).unwrap_or_default();
        let part = part_of(&driver);
        for index in sensor_indices(&device, "temp") {
            let label = read_trimmed(&device.join(format!("temp{index}_label")));
            let Some(milli) = read_int(&device.join(format!("temp{index}_input"))) else {
                continue;
            };
            let limit =
                |file: String| read_int(&device.join(file)).and_then(|milli| plausible_celsius(milli as f64 / 1000.0));
            let Some(celsius) = plausible_celsius(milli as f64 / 1000.0) else {
                continue;
            };
            temperatures.push(Temperature {
                name: name_of(&driver, label.as_deref()),
                part: part.to_string(),
                celsius,
                high: limit(format!("temp{index}_max")),
                critical: limit(format!("temp{index}_crit")),
            });
        }
        for index in sensor_indices(&device, "fan") {
            let Some(rpm) = read_int(&device.join(format!("fan{index}_input"))).filter(|rpm| *rpm >= 0) else {
                continue;
            };
            let name = read_trimmed(&device.join(format!("fan{index}_label")))
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| format!("Fan {index}"));
            fans.push(Fan { name, part: part.to_string(), rpm });
        }
    }
    let mut names: Vec<String> = temperatures.iter().map(|t| t.name.clone()).collect();
    number_duplicates(&mut names);
    for (temperature, name) in temperatures.iter_mut().zip(names) {
        temperature.name = name;
    }
    let mut names: Vec<String> = fans.iter().map(|f| f.name.clone()).collect();
    number_duplicates(&mut names);
    for (fan, name) in fans.iter_mut().zip(names) {
        fan.name = name;
    }
    (temperatures, fans)
}

/// The numbers N of the files `{prefix}N_input` of `device`, in order.
fn sensor_indices(device: &Path, prefix: &str) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(device) else {
        return Vec::new();
    };
    let mut indices: Vec<u32> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let middle = file.strip_prefix(prefix)?.strip_suffix("_input")?;
            middle.parse().ok()
        })
        .collect();
    indices.sort_unstable();
    indices
}

/// A temperature in degrees: None when it is impossible (not finite, below -50 or above 200, or exactly 0, which is a sensor
/// that reports nothing).
fn plausible_celsius(celsius: f64) -> Option<f64> {
    (celsius.is_finite() && (-50.0..=200.0).contains(&celsius) && celsius != 0.0).then_some(celsius)
}

/// The name a user reads for a sensor of `driver` with the `label` (the table of ADR 0121, #345).
pub fn name_of(driver: &str, label: Option<&str>) -> String {
    let known = match (driver, label) {
        ("k10temp", Some("Tctl")) => Some("Processor"),
        ("coretemp", Some(l)) if l.starts_with("Package id") => Some("Processor"),
        ("amdgpu", Some("edge")) => Some("Graphics"),
        ("amdgpu", Some("junction")) => Some("Graphics hot spot"),
        ("amdgpu", Some("mem")) => Some("Graphics memory"),
        ("nvme", Some("Composite")) => Some("SSD"),
        _ => None,
    };
    match (known, label, driver) {
        (Some(name), _, _) => name.to_string(),
        (None, Some(label), _) if !label.is_empty() => label.to_string(),
        (None, _, driver) => driver.to_string(),
    }
}

/// The part that a driver belongs to: a word of the fixed set `processor`, `graphics`, `disk`, `memory`, `network`,
/// `battery`, `board`, `other`.
pub fn part_of(driver: &str) -> &'static str {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| driver.starts_with(p));
    if starts(&["k10temp", "coretemp", "zenpower"]) {
        "processor"
    } else if starts(&["amdgpu", "i915", "xe", "nouveau", "radeon"]) {
        "graphics"
    } else if starts(&["nvme", "drivetemp"]) {
        "disk"
    } else if starts(&["iwl", "ath", "rtw", "mt7", "r8", "e1000", "igc"]) {
        "network"
    } else if starts(&["jc42", "spd5118", "ee1004"]) {
        "memory"
    } else if starts(&["BAT", "cros_charge"]) {
        "battery"
    } else if starts(&["acpitz", "nct", "it8", "f71", "w83", "asus", "thinkpad", "dell", "gigabyte"]) {
        "board"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in hwmon directory with one device of `driver` and the files given.
    fn device(name: &str, driver: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-sensors-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let dev = dir.join("hwmon0");
        fs::create_dir_all(&dev).expect("a device");
        fs::write(dev.join("name"), format!("{driver}\n")).expect("name");
        for (file, text) in files {
            fs::write(dev.join(file), format!("{text}\n")).expect("a file");
        }
        dir
    }

    #[test]
    fn the_table_gives_the_names_a_user_reads() {
        assert_eq!(name_of("k10temp", Some("Tctl")), "Processor");
        assert_eq!(name_of("coretemp", Some("Package id 0")), "Processor");
        assert_eq!(name_of("coretemp", Some("Core 2")), "Core 2", "no table entry: the label");
        assert_eq!(name_of("amdgpu", Some("edge")), "Graphics");
        assert_eq!(name_of("amdgpu", Some("junction")), "Graphics hot spot");
        assert_eq!(name_of("amdgpu", Some("mem")), "Graphics memory");
        assert_eq!(name_of("nvme", Some("Composite")), "SSD");
        assert_eq!(name_of("nvme", None), "nvme", "no label: the driver");
        assert_eq!(name_of("acpitz", Some("")), "acpitz", "an empty label is no label");
    }

    #[test]
    fn the_part_of_a_driver_is_a_word_of_the_fixed_set() {
        assert_eq!(part_of("k10temp"), "processor");
        assert_eq!(part_of("amdgpu"), "graphics");
        assert_eq!(part_of("nvme"), "disk");
        assert_eq!(part_of("iwlwifi"), "network");
        assert_eq!(part_of("jc42"), "memory");
        assert_eq!(part_of("acpitz"), "board");
        assert_eq!(part_of("something_new"), "other");
    }

    #[test]
    fn the_sensors_of_a_sleeping_device_are_left_out() {
        let dir = device("asleep", "amdgpu", &[("temp1_input", "40000"), ("temp1_label", "edge"), ("fan1_input", "0")]);
        let power = dir.join("hwmon0/device/power");
        fs::create_dir_all(&power).expect("a power directory");
        fs::write(power.join("runtime_status"), "suspended\n").expect("the status");
        assert_eq!(read_sensors(&dir), (Vec::new(), Vec::new()), "a reading would wake the card");
        fs::write(power.join("runtime_status"), "active\n").expect("the status");
        let (temperatures, fans) = read_sensors(&dir);
        assert_eq!((temperatures.len(), fans.len()), (1, 1), "an awake card is read");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_temperature_with_its_limits_is_read_in_degrees() {
        let dir = device(
            "temp",
            "k10temp",
            &[("temp1_input", "61500"), ("temp1_label", "Tctl"), ("temp1_max", "70000"), ("temp1_crit", "95000")],
        );
        let (temperatures, fans) = read_sensors(&dir);
        assert!(fans.is_empty());
        assert_eq!(temperatures.len(), 1);
        assert_eq!(temperatures[0].name, "Processor");
        assert_eq!(temperatures[0].part, "processor");
        assert_eq!(temperatures[0].celsius, 61.5);
        assert_eq!(temperatures[0].high, Some(70.0));
        assert_eq!(temperatures[0].critical, Some(95.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_temperature_without_limits_has_none_for_them() {
        let dir = device("nolimit", "nvme", &[("temp1_input", "38000"), ("temp1_label", "Composite")]);
        let (temperatures, _) = read_sensors(&dir);
        assert_eq!(temperatures[0].name, "SSD");
        assert_eq!((temperatures[0].high, temperatures[0].critical), (None, None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn impossible_temperatures_are_left_out_and_impossible_limits_are_none() {
        let dir = device(
            "impossible",
            "acpitz",
            &[
                ("temp1_input", "-60000"),
                ("temp2_input", "0"),
                ("temp3_input", "250000"),
                ("temp4_input", "40000"),
                ("temp4_max", "0"),
                ("temp4_crit", "300000"),
            ],
        );
        let (temperatures, _) = read_sensors(&dir);
        assert_eq!(temperatures.len(), 1, "below -50, exactly 0 and above 200 are left out");
        assert_eq!(temperatures[0].celsius, 40.0);
        assert_eq!((temperatures[0].high, temperatures[0].critical), (None, None));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fan_is_named_by_its_label_or_by_its_number_and_a_stopped_one_is_zero() {
        let dir = device(
            "fans",
            "nct6775",
            &[("fan1_input", "0"), ("fan2_input", "1200"), ("fan2_label", "CPU Fan"), ("fan3_input", "-5")],
        );
        let (_, fans) = read_sensors(&dir);
        assert_eq!(fans.len(), 2, "a negative speed is left out");
        assert_eq!((fans[0].name.as_str(), fans[0].rpm), ("Fan 1", 0));
        assert_eq!((fans[1].name.as_str(), fans[1].rpm, fans[1].part.as_str()), ("CPU Fan", 1200, "board"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_sensors_of_one_name_get_a_number_each() {
        let dir = std::env::temp_dir().join(format!("kachel-sensors-{}-twins", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for n in 0..2 {
            let dev = dir.join(format!("hwmon{n}"));
            fs::create_dir_all(&dev).expect("a device");
            fs::write(dev.join("name"), "nvme\n").expect("name");
            fs::write(dev.join("temp1_input"), "35000\n").expect("input");
            fs::write(dev.join("temp1_label"), "Composite\n").expect("label");
        }
        let (temperatures, _) = read_sensors(&dir);
        assert_eq!(temperatures[0].name, "SSD 1");
        assert_eq!(temperatures[1].name, "SSD 2");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_hwmon_directory_gives_empty_lists() {
        let absent = std::env::temp_dir().join("kachel-sensors-absent-directory");
        assert_eq!(read_sensors(&absent), (Vec::new(), Vec::new()));
    }
}
