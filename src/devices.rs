//! The drives of the machine.
//!
//! rfn only looks. It reads what the system says about the disks and asks
//! the system to mount or unmount them. It never writes to a disk, never
//! becomes root and never touches a file outside the folder of the user.
//!
//! The system is asked in the way that fits it:
//!
//! * On Linux the parts of the disks are read from `/sys/class/block`, the
//!   mounted places from `/proc/mounts`, and `udisksctl` does the mounting.
//! * On macOS the mounted volumes are the folders in `/Volumes`, and
//!   `diskutil` does the mounting.
//!
//! Which way is used is found out at runtime, so the same program is built
//! for every system and nothing is left out of the build.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
/// One drive of the machine.
#[derive(Debug, Clone)]
pub struct Device {
    /// The name of the drive, like `sda1` or `disk3s1`.
    pub name: String,
    /// The place of the drive, like `/dev/sda1`.
    pub path: PathBuf,
    /// The place it is mounted, if it is mounted.
    pub mount: Option<PathBuf>,
    /// The file system on it, if it is known.
    pub filesystem: Option<String>,
    /// How big it is, in bytes. Zero when the size is not known.
    pub size: u64,
}

impl Device {
    /// Is the drive mounted right now?
    pub fn is_mounted(&self) -> bool {
        self.mount.is_some()
    }

    /// The size in a way a person reads it.
    pub fn size_text(&self) -> String {
        if self.size == 0 {
            return String::new();
        }
        let gib = self.size as f64 / (1024.0 * 1024.0 * 1024.0);
        if gib >= 1.0 {
            format!("{gib:.1} GB")
        } else {
            let mib = self.size as f64 / (1024.0 * 1024.0);
            format!("{mib:.0} MB")
        }
    }
}

/// How the machine is asked about its drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum System {
    /// The systems that use udisks2: Linux and the others.
    Udisks,
    /// macOS.
    Diskutil,
}

/// The way this machine is asked.
fn system() -> System {
    // The system that has diskutil and the volumes of macOS is macOS. The
    // test is done at runtime, so the program is the same everywhere.
    if Path::new("/Volumes").is_dir() && find_program("diskutil").is_some() {
        System::Diskutil
    } else {
        System::Udisks
    }
}

/// Look for a program in the PATH of the user.
fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for folder in std::env::split_paths(&path) {
        let candidate = folder.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Every drive of the machine that rfn knows about.
pub async fn list() -> Vec<Device> {
    match system() {
        System::Udisks => list_udisks(),
        System::Diskutil => list_diskutil().await,
    }
}

/// Where the system keeps the things rfn asks about.
///
/// The tests point this at a folder of their own, so they never read the
/// disks of the machine and never need a drive of their own. A person
/// never has to set it: without it the real system is read.
fn fake_root() -> Option<PathBuf> {
    std::env::var_os("RFN_DEVICES_ROOT").map(PathBuf::from)
}

/// The folder where the system keeps the parts of the disks.
fn block_dir() -> PathBuf {
    fake_root()
        .map(|root| root.join("block"))
        .unwrap_or_else(|| PathBuf::from("/sys/class/block"))
}

/// The file where the system writes down what is mounted.
fn mounts_file() -> PathBuf {
    fake_root()
        .map(|root| root.join("mounts"))
        .unwrap_or_else(|| PathBuf::from("/proc/mounts"))
}

/// The folder where the devices of the system are.
fn dev_dir() -> PathBuf {
    fake_root()
        .map(|root| root.join("dev"))
        .unwrap_or_else(|| PathBuf::from("/dev"))
}

/// The drives of a machine that uses udisks2.
fn list_udisks() -> Vec<Device> {
    let mounts = read_mounts(&mounts_file());
    let mut devices = Vec::new();

    for (name, size) in read_partitions(&block_dir()) {
        let path = PathBuf::from("/dev").join(&name);
        // A drive that the system does not have is not shown.
        if !dev_dir().join(&name).exists() {
            continue;
        }
        let (mount, filesystem) = match mounts.get(&path) {
            Some((place, filesystem)) => (Some(place.clone()), Some(filesystem.clone())),
            None => (None, None),
        };
        devices.push(Device {
            name,
            path,
            mount,
            filesystem,
            size,
        });
    }

    devices
}

/// The parts of the disks of a machine that uses udisks2.
///
/// A disk is not a place where files can be put: its parts are. The parts
/// are the ones that have a `partition` file in the system, so the disks
/// themselves and the pretend disks (loop, ram, zram) are left out.
///
/// The size is counted in blocks of 512 bytes, which is what the system
/// writes down.
fn read_partitions(sys_block: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(sys_block) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if is_fake_disk(&name) {
            continue;
        }
        // A disk has no partition file. Only its parts have one.
        if !entry.path().join("partition").is_file() {
            continue;
        }
        let blocks = std::fs::read_to_string(entry.path().join("size"))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .unwrap_or(0);
        out.push((name, blocks * 512));
    }

    out.sort();
    out
}

/// Is this one of the pretend disks?
///
/// The system makes disks that are not really there: a file that is shown
/// as a disk, a disk in the memory, a compressed disk. They cannot be put
/// in a drawer and plugged in again, so they are not shown.
fn is_fake_disk(name: &str) -> bool {
    name.starts_with("loop")
        || name.starts_with("ram")
        || name.starts_with("zram")
        || name.starts_with("fd")
        || name.starts_with("sr")
        || name.starts_with("dm-")
}

/// The places where the drives are mounted.
///
/// The table of the system is read as it is: the drive, the place, the
/// file system. The things that are not drives (the memory of the kernel,
/// the processes, ...) are left out, because there is no drive to go to.
fn read_mounts(mounts: &Path) -> HashMap<PathBuf, (PathBuf, String)> {
    let Ok(text) = std::fs::read_to_string(mounts) else {
        return HashMap::new();
    };

    let mut out = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(device), Some(place)) = (parts.next(), parts.next()) else {
            continue;
        };
        if !device.starts_with("/dev/") {
            continue;
        }
        let filesystem = parts.next().unwrap_or("").to_string();
        out.insert(PathBuf::from(device), (PathBuf::from(place), filesystem));
    }
    out
}

/// The volumes of a macOS machine.
///
/// The folders in `/Volumes` are the volumes that are mounted. The drives
/// that are not mounted are asked for with `diskutil`.
async fn list_diskutil() -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();

    // `mount` says which drive is mounted where. It is one program and one
    // answer, so the whole list comes at once.
    for (name, place, filesystem) in mounted_volumes().await {
        devices.push(Device {
            name: name.clone(),
            path: PathBuf::from("/dev").join(&name),
            mount: Some(place),
            filesystem,
            size: 0,
        });
    }

    // The drives that are not mounted are in the list of `diskutil`.
    for (name, size) in diskutil_parts().await {
        if devices.iter().any(|device| device.name == name) {
            continue;
        }
        devices.push(Device {
            name: name.clone(),
            path: PathBuf::from("/dev").join(&name),
            mount: None,
            filesystem: None,
            size,
        });
    }

    devices
}

/// The volumes that are mounted, the way `mount` says them.
///
/// The lines look like this:
///
/// ```text
/// /dev/disk3s1 on / (apfs, sealed, local, read-only, journaled)
/// ```
///
/// The name of the drive is behind `/dev/`, the place it is mounted at is
/// behind ` on ` and the kind of file system is the first word of the
/// brackets.
async fn mounted_volumes() -> Vec<(String, PathBuf, Option<String>)> {
    let Ok(output) = tokio::process::Command::new("mount").output().await else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();

    for line in text.lines() {
        let Some((device, rest)) = line.split_once(" on ") else {
            continue;
        };
        let Some(name) = device.trim().strip_prefix("/dev/") else {
            continue;
        };
        if !is_diskutil_name(name) {
            continue;
        }
        let (place, kind) = match rest.split_once(" (") {
            Some((place, kind)) => {
                let kind = kind.split(')').next().unwrap_or("");
                let kind = kind.split(',').next().unwrap_or("").trim();
                (place.trim().to_string(), kind.to_string())
            }
            None => (rest.trim().to_string(), String::new()),
        };
        out.push((
            name.to_string(),
            PathBuf::from(place),
            if kind.is_empty() {
                None
            } else {
                Some(kind.to_string())
            },
        ));
    }

    out
}

/// The parts of the disks of a macOS machine.
///
/// The list of `diskutil` looks like this:
///
/// ```text
/// /dev/disk3 (x86_64):
///    #:                       TYPE NAME                    SIZE       IDENTIFIER
///    0:               GPT APM_EFI ...                     1MB       disk3s1
/// ```
///
/// The name of the drive is the last word of the line and the size is the
/// word before it.
async fn diskutil_parts() -> Vec<(String, u64)> {
    let Ok(output) = tokio::process::Command::new("diskutil")
        .arg("list")
        .output()
        .await
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut out: Vec<(String, u64)> = Vec::new();

    for line in text.lines() {
        // Only the lines of the table are read: they start with spaces and
        // a number.
        let trimmed = line.trim_start();
        if !trimmed.starts_with(|character: char| character.is_ascii_digit()) {
            continue;
        }
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        let Some(name) = words.last() else {
            continue;
        };
        if !is_diskutil_name(name) {
            continue;
        }
        let size = words
            .len()
            .checked_sub(2)
            .and_then(|index| words.get(index))
            .and_then(|word| parse_size(word))
            .unwrap_or(0);
        if !out.iter().any(|(other, _)| other == name) {
            out.push((name.to_string(), size));
        }
    }

    out
}

/// How many bytes a size of `diskutil` is.
///
/// The system writes `500MB` or `500MiB`; the first is a thousand and the
/// second is a power of two.
fn parse_size(text: &str) -> Option<u64> {
    let split = text.find(|character: char| character.is_ascii_alphabetic())?;
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let factor = match unit {
        "B" => 1.0,
        "KB" | "kB" => 1_000.0,
        "MB" => 1_000_000.0,
        "GB" => 1_000_000_000.0,
        "TB" => 1_000_000_000_000.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024f64.powi(3),
        "TiB" => 1024f64.powi(4),
        _ => return None,
    };
    Some((number * factor) as u64)
}

/// Is this the name of a drive of macOS, like `disk3` or `disk3s1`?
fn is_diskutil_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("disk") else {
        return false;
    };
    let mut parts = rest.split('s');
    let number = parts.next().unwrap_or("");
    if number.is_empty() || !number.chars().all(|character| character.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(part) => !part.is_empty() && part.chars().all(|character| character.is_ascii_digit()),
    }
}

/// Mount a drive.
///
/// The system does the work, so the password of the user is asked by the
/// system itself and rfn never becomes root. The place the drive is
/// mounted at is the answer, when the system tells it.
pub async fn mount(device: &Device) -> Result<Option<PathBuf>, String> {
    let path = device.path.to_string_lossy().to_string();
    let output = match system() {
        System::Udisks => run(&["udisksctl", "mount", "-b", &path]).await?,
        System::Diskutil => run(&["diskutil", "mount", &path]).await?,
    };
    Ok(mount_point_from_output(&output))
}

/// Unmount a drive.
///
/// The files on it have to be closed, so the system refuses when something
/// is still using them. The answer says what is in the way.
pub async fn unmount(device: &Device) -> Result<(), String> {
    let path = device.path.to_string_lossy().to_string();
    match system() {
        System::Udisks => run(&["udisksctl", "unmount", "-b", &path])
            .await
            .map(|_| ()),
        System::Diskutil => run(&["diskutil", "unmount", &path]).await.map(|_| ()),
    }
}

/// Run a program and give back what it said.
///
/// The program is not run through a shell, so nothing in the name of a
/// drive can be taken for another program.
async fn run(program: &[&str]) -> Result<String, String> {
    let Some((first, rest)) = program.split_first() else {
        return Err("There is no program to run".to_string());
    };
    if find_program(first).is_none() {
        return Err(match *first {
            "udisksctl" => "udisksctl is not installed, so the drive cannot be mounted".to_string(),
            "diskutil" => "diskutil is not installed, so the drive cannot be mounted".to_string(),
            other => format!("{other} is not installed"),
        });
    }

    let output = tokio::process::Command::new(first)
        .args(rest)
        .output()
        .await
        .map_err(|error| format!("{first} could not be run: {error}"))?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }

    let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if error.is_empty() {
        Err(format!("{first} did not manage it"))
    } else {
        Err(error)
    }
}

/// The place a drive was mounted at, when the system says it.
///
/// `udisksctl` says `Mounted /dev/sda1 at /media/user/USB`. The place is
/// the part behind the last ` at `.
fn mount_point_from_output(output: &str) -> Option<PathBuf> {
    for line in output.lines() {
        let line = line.trim();
        let Some(index) = line.rfind(" at ") else {
            continue;
        };
        let place = line[index + 4..].trim();
        if !place.is_empty() {
            return Some(PathBuf::from(place));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let path = PathBuf::from("/tmp/opencode/rfn-devices-tests").join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the test folder can be made");
        path
    }

    #[test]
    fn the_parts_of_the_disks_are_found_and_the_disks_are_not() {
        let root = scratch("parts");
        let block = root.join("block");
        for name in ["sda", "sdb", "zram0", "loop0"] {
            std::fs::create_dir_all(block.join(name)).expect("the folder can be made");
        }
        for name in ["sda1", "sda2", "sdb1"] {
            let folder = block.join(name);
            std::fs::create_dir_all(&folder).expect("the folder can be made");
            std::fs::write(folder.join("partition"), "1\n").expect("the file can be made");
            std::fs::write(folder.join("size"), "2048\n").expect("the file can be made");
        }

        let parts = read_partitions(&block);
        let names: Vec<&str> = parts.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["sda1", "sda2", "sdb1"]);
        // The size is in blocks of 512 bytes.
        assert_eq!(parts[0].1, 2048 * 512);
    }

    #[test]
    fn the_pretend_disks_are_left_out() {
        assert!(is_fake_disk("loop0"));
        assert!(is_fake_disk("ram0"));
        assert!(is_fake_disk("zram0"));
        assert!(!is_fake_disk("sda1"));
        assert!(!is_fake_disk("nvme0n1p1"));
    }

    #[test]
    fn the_mounted_places_are_found() {
        let root = scratch("mounts");
        let file = root.join("mounts");
        std::fs::write(
            &file,
            "/dev/sdb3 / ext4 rw,relatime 0 0\n\
             /dev/sda1 /media/user/USB vfat rw 0 0\n\
             tmpfs /run tmpfs rw 0 0\n\
             proc /proc proc rw 0 0\n",
        )
        .expect("the file can be made");

        let mounts = read_mounts(&file);
        assert_eq!(mounts.len(), 2);
        assert_eq!(
            mounts
                .get(Path::new("/dev/sdb3"))
                .map(|(place, _)| place.clone()),
            Some(PathBuf::from("/"))
        );
        assert_eq!(
            mounts
                .get(Path::new("/dev/sda1"))
                .map(|(_, kind)| kind.clone()),
            Some("vfat".to_string())
        );
    }

    #[test]
    fn a_missing_mount_table_is_not_a_problem() {
        let mounts = read_mounts(Path::new("/this/does/not/exist"));
        assert!(mounts.is_empty());
    }

    #[test]
    fn a_missing_block_folder_is_not_a_problem() {
        let parts = read_partitions(Path::new("/this/does/not/exist"));
        assert!(parts.is_empty());
    }

    #[test]
    fn the_place_of_a_mount_is_read_from_what_the_system_says() {
        let output = "Mounted /dev/sda1 at /media/user/USB\n";
        assert_eq!(
            mount_point_from_output(output),
            Some(PathBuf::from("/media/user/USB"))
        );
        assert_eq!(mount_point_from_output("nothing here"), None);
    }

    #[test]
    fn the_names_of_the_drives_of_macos_are_told_apart() {
        assert!(is_diskutil_name("disk3"));
        assert!(is_diskutil_name("disk3s1"));
        assert!(!is_diskutil_name("disk"));
        assert!(!is_diskutil_name("disk3s"));
        assert!(!is_diskutil_name("sda1"));
        assert!(!is_diskutil_name("identifier"));
    }

    #[test]
    fn the_sizes_of_macos_are_read() {
        assert_eq!(parse_size("1MB"), Some(1_000_000));
        assert_eq!(parse_size("1MiB"), Some(1_048_576));
        assert_eq!(parse_size("500GB"), Some(500_000_000_000));
        assert_eq!(parse_size("1.5GiB"), Some(1_610_612_736));
        assert_eq!(parse_size("512B"), Some(512));
        assert_eq!(parse_size("nothing"), None);
        assert_eq!(parse_size("12XB"), None);
    }
}
