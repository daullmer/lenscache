use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Serialize, Debug, PartialEq, Eq)]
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

fn inspect(reader: &Path, devices_root: &Path, class_block: &Path) -> Result<ReaderStatus, String> {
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
            return Ok(ReaderStatus::ReaderAbsent)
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
    let mut count = 0;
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
            count += 1;
        }
    }
    Ok(match count {
        0 => ReaderStatus::NoPartition,
        1 => ReaderStatus::PartitionDetected,
        _ => ReaderStatus::Ambiguous,
    })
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
