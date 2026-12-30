#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::*;

use super::path_guard::Resolved;

fn staged_target(target: &Resolved) -> Resolved {
    Resolved {
        root: target.root.clone(),
        path: target.path.clone(),
        requested_root: target.requested_root.clone(),
        requested_relative: target.requested_relative.clone(),
        reject_reparse: target.reject_reparse,
    }
}

impl StagedWrite {
    pub(crate) fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), Error> {
        use std::io::Write;
        self.temp.as_mut().ok_or(Error::Changed)?.write_all(bytes)?;
        Ok(())
    }

    pub(crate) fn abort(self) {
        // Drop always owns cleanup, including early returns and unwinding.
        drop(self);
    }
}

pub(crate) fn write_with(
    target: &Resolved,
    write_body: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), Error> {
    let staged = begin_staged_write(target)?;
    // A callback may replace its &mut File. Retain the original for verification.
    write_body(&mut staged.temp.as_ref().ok_or(Error::Changed)?.try_clone()?)?;
    #[cfg(unix)]
    return staged.commit_inner(false);
    #[cfg(windows)]
    staged.commit()
}

/// Transient in-memory directory identity used to deduplicate folder grants
/// according to the host filesystem's actual object identity rather than path casing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DirectoryId {
    volume: u64,
    object: u64,
}

pub(crate) fn directory_id(path: &std::path::Path) -> Result<DirectoryId, Error> {
    identify(&open_directory(path)?)
}

pub(crate) fn open_directory(path: &std::path::Path) -> Result<std::fs::File, Error> {
    let target = super::path_guard::Resolved {
        root: std::fs::canonicalize(path)?,
        path: path.into(),
        requested_root: path.into(),
        requested_relative: Default::default(),
        reject_reparse: true,
    };
    #[cfg(unix)]
    let file = unix::open_root(&target)?;
    #[cfg(windows)]
    let file = windows::open_root(&target, 0)?;
    Ok(file)
}

pub(crate) fn identify(file: &std::fs::File) -> Result<DirectoryId, Error> {
    #[cfg(unix)]
    let (volume, object) = {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        (meta.dev(), meta.ino())
    };
    #[cfg(windows)]
    let (volume, object) = windows::file_id(file)?;
    Ok(DirectoryId { volume, object })
}

/// Safely write a desktop user's Save-Dialog export file atomically via a sibling
/// temporary file, without rejecting reparse points on user-chosen parent folders
/// (such as Windows 11 OneDrive Desktop/Documents, junctions, mapped drives, or
/// macOS symlinked user directories). Still refuses overwriting a directory or
/// leaf symlink/reparse point.
pub(crate) fn write_user_export_file(
    path: &std::path::Path,
    write_body: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid export path"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid export filename"))?;
    let canonical_parent = std::fs::canonicalize(parent)?;
    match std::fs::symlink_metadata(&canonical_parent.join(name)) {
        Ok(meta) => {
            // Note: intentionally check `file_type().is_symlink()` rather than raw
            // `FILE_ATTRIBUTE_REPARSE_POINT` so Windows 11 OneDrive cloud-synced regular
            // files on Desktop/Documents can still be overwritten safely, while directories,
            // symlinks, and mount-point junctions remain strictly rejected.
            if meta.is_dir() || meta.file_type().is_symlink() || !meta.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "export target is not a regular file",
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let mut temp_pair = None;
    for _ in 0..4 {
        let candidate =
            canonical_parent.join(format!(".muselink-export-{}.tmp", super::token::generate()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).read(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(0);
        }
        match opts.open(&candidate) {
            Ok(file) => {
                temp_pair = Some((candidate, file));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let (temp_path, mut temp_file) = temp_pair.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create temporary export file",
        )
    })?;

    let write_res = (|| -> io::Result<()> {
        write_body(&mut temp_file)?;
        temp_file.sync_all()?;
        Ok(())
    })();
    drop(temp_file);

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }

    let final_path = canonical_parent.join(name);
    if let Err(err) = std::fs::rename(&temp_path, &final_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn streamed_write_rejects_a_replaced_destination() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(super::token::generate());
    std::fs::create_dir(&dir).unwrap();
    let root = std::fs::canonicalize(&dir).unwrap();
    let target = super::path_guard::Resolved {
        path: root.join("export.csv"),
        root: root.clone(),
        requested_root: dir.clone(),
        requested_relative: "export.csv".into(),
        reject_reparse: true,
    };
    std::fs::write(&target.path, "initial").unwrap();
    let result = write_with(&target, |temp| {
        temp.write_all(b"data")?;
        std::fs::rename(&target.path, root.join("old"))?;
        std::fs::write(&target.path, "replacement")
    });
    assert!(matches!(result, Err(Error::Changed)));
    assert_eq!(
        std::fs::read_to_string(&target.path).unwrap(),
        "replacement"
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
#[test]
fn write_user_export_file_overwrites_regular_files_and_rejects_directories() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("muse-export-write-{}", super::token::generate()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("logs.jsonl");
    write_user_export_file(&file, |f| f.write_all(b"first\n")).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\n");

    // Overwriting an existing regular export file must succeed cleanly with no stray temp files.
    write_user_export_file(&file, |f| f.write_all(b"second\n")).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "second\n");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    // Overwriting a directory must fail closed without touching it.
    let sub = dir.join("existing-dir");
    std::fs::create_dir(&sub).unwrap();
    assert!(write_user_export_file(&sub, |f| f.write_all(b"nope")).is_err());
    assert!(sub.is_dir());

    // Overwriting a leaf symlink must fail closed without touching the target file.
    #[cfg(unix)]
    {
        let target = dir.join("real-target.txt");
        let link = dir.join("link.jsonl");
        std::fs::write(&target, "untouched").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write_user_export_file(&link, |f| f.write_all(b"pwn")).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    }

    let _ = std::fs::remove_dir_all(&dir);
}
