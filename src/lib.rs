//! Non-destructive file-copy primitives for the SD-card importer.

use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const BUFFER_SIZE: usize = 128 * 1024;

/// Copy a single file, verify both copies, and publish without replacing an
/// existing destination. The source is never modified.
///
/// The caller must ensure that the source and destination directories remain
/// trusted and attached throughout this operation.
pub fn copy_verified(source: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut source = OpenOptions::new().read(true).open(source)?;
    if !source.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source is not a regular file",
        ));
    }

    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::fs::Permissions::from_mode(0o666));
    let mut temporary = builder.tempfile_in(parent)?;
    let mut copied_hash = Sha256::new();
    let mut buffer = vec![0; BUFFER_SIZE];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        temporary.write_all(&buffer[..count])?;
        copied_hash.update(&buffer[..count]);
    }
    temporary.as_file_mut().sync_all()?;

    let copied_hash = copied_hash.finalize();
    temporary.as_file_mut().seek(SeekFrom::Start(0))?;
    if hash_file(temporary.as_file_mut())? != copied_hash {
        return Err(io::Error::other("destination verification failed"));
    }
    source.seek(SeekFrom::Start(0))?;
    if hash_file(&mut source)? != copied_hash {
        return Err(io::Error::other("source changed during copy"));
    }

    temporary
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn hash_file(file: &mut File) -> io::Result<sha2::digest::Output<Sha256>> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; BUFFER_SIZE];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn copies_and_verifies_without_modifying_source() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let destination = dir.path().join("destination");
        let contents = vec![42; BUFFER_SIZE * 2 + 5];
        fs::write(&source, &contents).unwrap();
        copy_verified(&source, &destination).unwrap();
        assert_eq!(fs::read(&source).unwrap(), contents);
        assert_eq!(fs::read(&destination).unwrap(), contents);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn existing_destination_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let destination = dir.path().join("destination");
        fs::write(&source, b"new").unwrap();
        fs::write(&destination, b"existing").unwrap();
        assert_eq!(
            copy_verified(&source, &destination).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&source).unwrap(), b"new");
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn missing_source_does_not_create_destination() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("destination");
        assert!(copy_verified(&dir.path().join("missing"), &destination).is_err());
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn published_file_uses_normal_creation_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let normal = dir.path().join("normal");
        let destination = dir.path().join("destination");
        fs::write(&source, b"photo").unwrap();
        fs::write(&normal, b"photo").unwrap();
        copy_verified(&source, &destination).unwrap();
        assert_eq!(
            fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
            fs::metadata(&normal).unwrap().permissions().mode() & 0o777
        );
    }
}
