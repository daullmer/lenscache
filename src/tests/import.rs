use std::fs;

use super::common::setup;
use crate::imports::{self, run_import, source_preview, validate_folder};

#[test]
fn preview_shows_at_most_five_files_from_dcim() {
    let (_dir, app, _) = setup();
    let folder = app.source.join("DCIM/100FUJI");
    fs::write(folder.join("photo.HIF"), b"image").unwrap();
    fs::write(app.source.join("outside.jpg"), b"ignored").unwrap();
    let preview = source_preview(&app.source).unwrap();
    assert_eq!(preview.files, ["100FUJI/photo.HIF"]);
    assert!(!preview.more);
    assert_eq!(preview.counts.heif, 1);
    for i in 0..5 {
        fs::write(folder.join(format!("{i}.RAF")), b"image").unwrap();
    }
    let preview = source_preview(&app.source).unwrap();
    assert_eq!(preview.files.len(), 5);
    assert!(preview.more);
    assert_eq!(
        preview.counts,
        imports::Counts {
            heif: 1,
            raw: 5,
            other: 0
        }
    );
}

#[cfg(unix)]
#[test]
fn preview_rejects_linked_dcim_and_missing_source() {
    use std::os::unix::fs::symlink;
    let (dir, app, _) = setup();
    fs::remove_dir(app.source.join("DCIM/100FUJI")).unwrap();
    fs::remove_dir(app.source.join("DCIM")).unwrap();
    symlink(dir.path(), app.source.join("DCIM")).unwrap();
    assert!(source_preview(&app.source).is_err());
    assert!(source_preview(&dir.path().join("missing")).is_err());
}

#[test]
fn heif_only_imports_just_hif_files() {
    let (_dir, app, _) = setup();
    let card = app.source.join("DCIM/100FUJI");
    fs::write(card.join("DSCF0001.HIF"), b"h").unwrap();
    fs::write(card.join("DSCF0001.RAF"), b"r").unwrap();
    fs::write(card.join("movie.MOV"), b"m").unwrap();
    run_import(&app, 1, "heif", true).unwrap();
    let out = app.destination.join("heif");
    assert!(out.join("heic/DSCF0001.heic").exists());
    assert!(!out.join("raw").exists() && !out.join("other").exists());
    fs::remove_file(card.join("DSCF0001.HIF")).unwrap();
    let error = run_import(&app, 1, "none", true).unwrap_err();
    assert!(error.contains("no HIF"));
    assert!(!app.destination.join("none").exists());
}

#[test]
fn duplicate_names_across_camera_folders_fail_before_copying() {
    let (_dir, app, _) = setup();
    fs::create_dir_all(app.source.join("DCIM/101FUJI")).unwrap();
    fs::write(app.source.join("DCIM/100FUJI/DSCF0001.RAF"), b"a").unwrap();
    fs::write(app.source.join("DCIM/101FUJI/DSCF0001.RAF"), b"b").unwrap();
    let error = run_import(&app, 1, "2026-12-17_Dup", false).unwrap_err();
    assert!(error.contains("nothing was copied"));
    assert!(!app.destination.join("2026-12-17_Dup").exists());
}

#[test]
fn imports_recursive_dcim_and_fails_without_overwriting() {
    let (_dir, app, id) = setup();
    let source = app.source.join("DCIM/100FUJI/DSCF0001.RAF");
    fs::write(&source, b"raw").unwrap();
    fs::write(app.source.join("DCIM/100FUJI/DSCF0001.HIF"), b"hif").unwrap();
    fs::write(app.source.join("DCIM/100FUJI/DSCF0002.hIf"), b"hif2").unwrap();
    fs::write(app.source.join("DCIM/100FUJI/DSCF0002.raf"), b"raw2").unwrap();
    fs::write(app.source.join("DCIM/100FUJI/movie.MOV"), b"video").unwrap();
    fs::write(app.source.join("ignored"), b"ignored").unwrap();
    run_import(&app, id, "2026-12-17_Tolles_Event", false).unwrap();
    assert_eq!(
        fs::read(
            app.destination
                .join("2026-12-17_Tolles_Event/raw/DSCF0001.RAF")
        )
        .unwrap(),
        b"raw"
    );
    assert_eq!(
        fs::read(
            app.destination
                .join("2026-12-17_Tolles_Event/heic/DSCF0001.heic")
        )
        .unwrap(),
        b"hif"
    );
    assert_eq!(
        fs::read(
            app.destination
                .join("2026-12-17_Tolles_Event/heic/DSCF0002.heic")
        )
        .unwrap(),
        b"hif2"
    );
    assert_eq!(
        fs::read(
            app.destination
                .join("2026-12-17_Tolles_Event/raw/DSCF0002.raf")
        )
        .unwrap(),
        b"raw2"
    );
    assert_eq!(
        fs::read(
            app.destination
                .join("2026-12-17_Tolles_Event/other/movie.MOV")
        )
        .unwrap(),
        b"video"
    );
    assert!(!app.destination.join("ignored").exists());
    fs::write(&source, b"changed").unwrap();
    assert!(run_import(&app, id, "2026-12-17_Tolles_Event", false).is_err());
    assert_eq!(
        fs::read(
            app.destination
                .join("2026-12-17_Tolles_Event/raw/DSCF0001.RAF")
        )
        .unwrap(),
        b"raw"
    );
    assert_eq!(fs::read(source).unwrap(), b"changed");
}

#[test]
fn rejects_unsafe_folder_names() {
    for folder in [
        "",
        ".",
        "..",
        "../photos",
        "/tmp",
        "folder\\other",
        "x\nother",
        "name.",
        ".hidden",
    ] {
        assert!(validate_folder(folder).is_err(), "{folder:?}");
    }
    assert!(validate_folder("2026-12-17_Tolles_Event").is_ok());
    assert!(validate_folder("2026-12-17_Schöne Fotos").is_ok());
}

#[cfg(unix)]
#[test]
fn rejects_source_and_destination_symlinks() {
    use std::os::unix::fs::symlink;
    let (dir, app, id) = setup();
    let external = dir.path().join("external");
    fs::create_dir(&external).unwrap();
    symlink(&external, app.source.join("DCIM/link")).unwrap();
    assert!(run_import(&app, id, "test", false).is_err());
    fs::remove_file(app.source.join("DCIM/link")).unwrap();
    fs::write(app.source.join("DCIM/100FUJI/photo.jpg"), b"photo").unwrap();
    symlink(&external, app.destination.join("test")).unwrap();
    assert!(run_import(&app, id, "test", false).is_err());
    assert_eq!(fs::read_dir(external).unwrap().count(), 0);
}
