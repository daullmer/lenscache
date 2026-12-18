use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReaderStatus {
    NotConfigured,
    ReaderAbsent,
    NoPartition,
    PartitionDetected,
    Ambiguous,
}

pub fn status(reader: Option<&Path>) -> Result<ReaderStatus, String> {
    let Some(reader) = reader else {
        return Ok(ReaderStatus::NotConfigured);
    };
    inspect(
        reader,
        Path::new("/sys/devices"),
        Path::new("/sys/class/block"),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub dev: String,
    pub diskseq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub status: ReaderStatus,
    pub card: Option<Card>,
}

pub fn locate(reader: &Path) -> Result<Located, String> {
    locate_in(
        reader,
        Path::new("/sys/devices"),
        Path::new("/sys/class/block"),
    )
}

fn locate_in(reader: &Path, devices_root: &Path, class_block: &Path) -> Result<Located, String> {
    let (status, partitions) = scan(reader, devices_root, class_block)?;
    let card = match partitions.as_slice() {
        [partition] => Some(read_card(partition)?),
        _ => None,
    };
    Ok(Located { status, card })
}

fn read_card(partition: &Path) -> Result<Card, String> {
    let name = partition
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid partition name")?
        .to_string();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("Unexpected partition name".into());
    }
    let dev = fs::read_to_string(partition.join("dev"))
        .map_err(|error| format!("Cannot read partition device number: {error}"))?
        .trim()
        .to_string();
    let valid_dev = dev
        .split_once(':')
        .is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok());
    if !valid_dev {
        return Err("Invalid partition device number".into());
    }
    let from_disk = partition
        .parent()
        .and_then(|disk| fs::read_to_string(disk.join("diskseq")).ok());
    let from_uevent = fs::read_to_string(partition.join("uevent"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("DISKSEQ=").map(str::to_string))
        });
    let diskseq = from_disk
        .or(from_uevent)
        .and_then(|text| text.trim().parse::<u64>().ok())
        .ok_or("Cannot read the card's kernel disk sequence number")?;
    Ok(Card { name, dev, diskseq })
}

fn inspect(reader: &Path, devices_root: &Path, class_block: &Path) -> Result<ReaderStatus, String> {
    scan(reader, devices_root, class_block).map(|(status, _)| status)
}

fn scan(
    reader: &Path,
    devices_root: &Path,
    class_block: &Path,
) -> Result<(ReaderStatus, Vec<PathBuf>), String> {
    if !reader.starts_with(devices_root)
        || reader
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err("Reader path must be a USB device under /sys/devices".into());
    }
    let root = fs::canonicalize(devices_root).map_err(|error| error.to_string())?;
    let reader = match fs::canonicalize(reader) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((ReaderStatus::ReaderAbsent, Vec::new()))
        }
        Err(error) => return Err(format!("Cannot inspect reader: {error}")),
    };
    if !reader.starts_with(&root) || reader == root {
        return Err("Reader path escapes /sys/devices".into());
    }
    let vendor = fs::read_to_string(reader.join("idVendor"))
        .map_err(|error| format!("Cannot read reader vendor: {error}"))?;
    let product = fs::read_to_string(reader.join("idProduct"))
        .map_err(|error| format!("Cannot read reader product: {error}"))?;
    if !vendor.trim().eq_ignore_ascii_case("05e3") || !product.trim().eq_ignore_ascii_case("0749") {
        return Err("The configured USB port does not contain the expected reader".into());
    }
    let mut partitions = Vec::new();
    for entry in fs::read_dir(class_block)
        .map_err(|error| format!("Cannot inspect block devices: {error}"))?
    {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        match fs::metadata(path.join("partition")) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err("Invalid block partition metadata".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("Cannot inspect block partition: {error}")),
        }
        let path: PathBuf = fs::canonicalize(path)
            .map_err(|error| format!("Block device changed during discovery: {error}"))?;
        if path.starts_with(&reader) {
            partitions.push(path);
        }
    }
    let status = match partitions.len() {
        0 => ReaderStatus::NoPartition,
        1 => ReaderStatus::PartitionDetected,
        _ => ReaderStatus::Ambiguous,
    };
    Ok((status, partitions))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let devices = tmp.path().join("sys/devices");
        let reader = devices.join("pci0000:00/0000:00:0d.0/usb2/2-3");
        let class = tmp.path().join("sys/class/block");
        fs::create_dir_all(&reader).unwrap();
        fs::create_dir_all(&class).unwrap();
        fs::write(reader.join("idVendor"), "05e3\n").unwrap();
        fs::write(reader.join("idProduct"), "0749\n").unwrap();
        (tmp, devices, reader, class)
    }

    fn partition(reader: &Path, class: &Path, name: &str) {
        let path = reader
            .join("2-3:1.0/host4/target4:0:0/4:0:0:0/block/sde")
            .join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("partition"), "1\n").unwrap();
        fs::write(path.join("dev"), "8:65\n").unwrap();
        fs::write(path.parent().unwrap().join("diskseq"), "24\n").unwrap();
        symlink(path, class.join(name)).unwrap();
    }

    #[test]
    fn detects_by_port_without_serial_or_device_name() {
        let (_tmp, devices, reader, class) = setup();
        assert_eq!(
            inspect(&reader, &devices, &class).unwrap(),
            ReaderStatus::NoPartition
        );
        partition(&reader, &class, "sde1");
        assert_eq!(
            inspect(&reader, &devices, &class).unwrap(),
            ReaderStatus::PartitionDetected
        );
        fs::remove_file(class.join("sde1")).unwrap();
        partition(&reader, &class, "sdf1");
        assert_eq!(
            inspect(&reader, &devices, &class).unwrap(),
            ReaderStatus::PartitionDetected
        );
        partition(&reader, &class, "sdg1");
        assert_eq!(
            inspect(&reader, &devices, &class).unwrap(),
            ReaderStatus::Ambiguous
        );
    }

    #[test]
    fn locates_single_card_with_incarnation() {
        let (_tmp, devices, reader, class) = setup();
        assert_eq!(locate_in(&reader, &devices, &class).unwrap().card, None);
        partition(&reader, &class, "sde1");
        let card = locate_in(&reader, &devices, &class).unwrap().card.unwrap();
        assert_eq!(
            card,
            Card {
                name: "sde1".into(),
                dev: "8:65".into(),
                diskseq: 24
            }
        );
        partition(&reader, &class, "sde2");
        assert_eq!(locate_in(&reader, &devices, &class).unwrap().card, None);
    }

    #[test]
    fn missing_incarnation_fails_closed() {
        let (_tmp, devices, reader, class) = setup();
        partition(&reader, &class, "sde1");
        let disk = reader.join("2-3:1.0/host4/target4:0:0/4:0:0:0/block/sde");
        fs::remove_file(disk.join("diskseq")).unwrap();
        assert!(locate_in(&reader, &devices, &class).is_err());
    }

    #[test]
    fn ignores_other_ports_and_rejects_wrong_reader() {
        let (_tmp, devices, reader, class) = setup();
        let other = devices.join("other-port");
        fs::create_dir_all(&other).unwrap();
        partition(&other, &class, "sda1");
        assert_eq!(
            inspect(&reader, &devices, &class).unwrap(),
            ReaderStatus::NoPartition
        );
        fs::write(reader.join("idProduct"), "9999\n").unwrap();
        assert!(inspect(&reader, &devices, &class).is_err());
        assert!(inspect(&devices.join("../outside"), &devices, &class).is_err());
    }

    #[test]
    fn reports_reader_absence_and_unconfigured() {
        let (_tmp, devices, reader, class) = setup();
        fs::remove_file(reader.join("idVendor")).unwrap();
        fs::remove_file(reader.join("idProduct")).unwrap();
        fs::remove_dir(&reader).unwrap();
        assert_eq!(
            inspect(&reader, &devices, &class).unwrap(),
            ReaderStatus::ReaderAbsent
        );
        assert_eq!(status(None).unwrap(), ReaderStatus::NotConfigured);
    }
}
