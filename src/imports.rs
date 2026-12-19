use crate::{
    db,
    state::{db_error, App},
};
use lenscache::copy_verified;
use rusqlite::Connection;
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tracing::{debug, info};
use walkdir::WalkDir;

#[derive(Serialize)]
pub(crate) struct SourcePreview {
    pub(crate) files: Vec<String>,
    pub(crate) more: bool,
    pub(crate) counts: Counts,
}

#[derive(Serialize, Default, Debug, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) heif: usize,
    pub(crate) raw: usize,
    pub(crate) other: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Heif,
    Raw,
    Other,
}

fn categorize(path: &Path) -> Category {
    let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    if extension.eq_ignore_ascii_case("hif") {
        Category::Heif
    } else if extension.eq_ignore_ascii_case("raf") {
        Category::Raw
    } else {
        Category::Other
    }
}

pub(crate) fn source_preview(source: &Path) -> Result<SourcePreview, String> {
    let root = fs::canonicalize(source).map_err(|e| format!("Source unavailable: {e}"))?;
    let dcim = root.join("DCIM");
    let metadata = fs::symlink_metadata(&dcim)
        .map_err(|e| format!("Cannot access the source DCIM folder: {e}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("Source has no regular DCIM directory".into());
    }

    let mut files = Vec::new();
    let mut more = false;
    let mut counts = Counts::default();
    for entry in WalkDir::new(&dcim).follow_links(false) {
        let entry = entry.map_err(db_error)?;
        if entry.file_type().is_symlink() {
            return Err(format!("Symlink rejected: {}", entry.path().display()));
        }
        if entry.file_type().is_file() {
            match categorize(entry.path()) {
                Category::Heif => counts.heif += 1,
                Category::Raw => counts.raw += 1,
                Category::Other => counts.other += 1,
            }
            if files.len() == 5 {
                more = true;
                continue;
            }
            files.push(
                entry
                    .path()
                    .strip_prefix(&dcim)
                    .map_err(db_error)?
                    .to_string_lossy()
                    .into_owned(),
            );
        } else if !entry.file_type().is_dir() {
            return Err(format!(
                "Unsupported source entry: {}",
                entry.path().display()
            ));
        }
    }
    Ok(SourcePreview {
        files,
        more,
        counts,
    })
}

pub(crate) fn validate_folder(folder: &str) -> Result<(), String> {
    if folder.is_empty()
        || folder.len() > 120
        || folder.trim() != folder
        || folder.starts_with('.')
        || folder.ends_with('.')
        || !folder
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
    {
        return Err(
            "Use a folder name with letters, numbers, spaces, dots, underscores or hyphens".into(),
        );
    }
    Ok(())
}

fn update(
    db: &Mutex<Connection>,
    id: i64,
    total: usize,
    completed: usize,
    current: &str,
) -> Result<(), String> {
    let db = db.lock().map_err(db_error)?;
    db::progress(&db, id, total, completed, current).map_err(db_error)
}

pub(crate) fn run_import(app: &App, id: i64, folder: &str, heif_only: bool) -> Result<(), String> {
    validate_folder(folder)?;
    info!(import_id = id, "Scanning source");
    let root = fs::canonicalize(&app.source).map_err(|e| format!("Source unavailable: {e}"))?;
    let destination =
        fs::canonicalize(&app.destination).map_err(|e| format!("Destination unavailable: {e}"))?;
    if root.starts_with(&destination) || destination.starts_with(&root) {
        return Err("Source and destination must not overlap".into());
    }
    let dcim = root.join("DCIM");
    if !dcim.is_dir()
        || fs::symlink_metadata(&dcim)
            .map_err(db_error)?
            .file_type()
            .is_symlink()
    {
        return Err("Card has no regular DCIM directory".into());
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(&dcim).follow_links(false) {
        let entry = entry.map_err(db_error)?;
        if entry.file_type().is_symlink() {
            return Err(format!("Symlink rejected: {}", entry.path().display()));
        }
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        } else if !entry.file_type().is_dir() {
            return Err(format!(
                "Unsupported source entry: {}",
                entry.path().display()
            ));
        }
    }
    if heif_only {
        files.retain(|file| categorize(file) == Category::Heif);
    }
    if files.is_empty() {
        return Err(if heif_only {
            "DCIM contains no HIF files".into()
        } else {
            "DCIM contains no files".into()
        });
    }
    files.sort();
    info!(import_id = id, files = files.len(), "Found files to import");
    let mut planned = Vec::with_capacity(files.len());
    let mut seen = std::collections::HashSet::new();
    for source in &files {
        let relative = source.strip_prefix(&dcim).map_err(db_error)?;
        let name = source.file_name().ok_or("Source file has no name")?;
        let extension = source.extension().and_then(|s| s.to_str()).unwrap_or("");
        let category = match categorize(source) {
            Category::Heif => "heic",
            Category::Raw => "raw",
            Category::Other => "other",
        };
        let mut target = PathBuf::from(category).join(name);
        if extension.eq_ignore_ascii_case("hif") {
            target.set_extension("heic");
        }
        // Camera folders are dropped, so identical names on one card must not collide.
        if !seen.insert(target.to_string_lossy().to_lowercase()) {
            return Err(format!(
                "Two files would be imported as {}; nothing was copied ({})",
                target.display(),
                relative.display()
            ));
        }
        planned.push((relative.to_path_buf(), target));
    }
    let output = destination.join(folder);
    fs::create_dir(&output)
        .map_err(|error| format!("Cannot create import folder {folder}: {error}"))?;
    for (index, (source, (relative, target))) in files.iter().zip(planned).enumerate() {
        let target = output.join(target);
        let parent = target.parent().ok_or("Destination has no parent")?;
        prepare_destination(&destination, parent)?;
        update(&app.db, id, files.len(), index, &relative.to_string_lossy())?;
        debug!(import_id = id, file = %relative.display(), "Copy started");
        copy_verified(source, &target).map_err(|e| format!("{}: {e}", relative.display()))?;
        debug!(
            import_id = id,
            completed = index + 1,
            total = files.len(),
            file = %relative.display(),
            "File copied and verified"
        );
        update(
            &app.db,
            id,
            files.len(),
            index + 1,
            &relative.to_string_lossy(),
        )?;
    }
    Ok(())
}

fn prepare_destination(root: &Path, parent: &Path) -> Result<(), String> {
    let relative = parent.strip_prefix(root).map_err(db_error)?;
    let mut path = root.to_path_buf();
    for component in relative.components() {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(format!("Unsafe destination directory: {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&path).map_err(db_error)?;
            }
            Err(error) => return Err(db_error(error)),
        }
    }
    Ok(())
}
