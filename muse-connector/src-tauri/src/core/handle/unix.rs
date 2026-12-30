//! Unix filesystem operations from an authorized root, using fd-relative openat traversal.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use crate::core::path_guard::Resolved;

#[derive(Debug)]
pub(crate) enum Error {
    Missing,
    NotDirectory,
    IsDirectory,
    Escape,
    Changed,
    Exists,
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            io::ErrorKind::NotADirectory => Self::NotDirectory,
            io::ErrorKind::IsADirectory => Self::IsDirectory,
            io::ErrorKind::AlreadyExists => Self::Exists,
            _ if error.raw_os_error() == Some(libc::ELOOP) => Self::Escape,
            _ => Self::Io(error),
        }
    }
}

fn map_errno(errno: i32) -> Error {
    Error::from(io::Error::from_raw_os_error(errno))
}

fn last_error() -> Error {
    Error::from(io::Error::last_os_error())
}

fn cstring(name: &OsStr) -> Result<CString, Error> {
    CString::new(name.as_bytes()).map_err(|_| Error::Escape)
}

fn relative(target: &Resolved) -> Result<&Path, Error> {
    let canonical = target
        .path
        .strip_prefix(&target.root)
        .map_err(|_| Error::Escape)?;
    Ok(if target.reject_reparse {
        &target.requested_relative
    } else {
        canonical
    })
}

fn fstat(file: &File) -> Result<libc::stat, Error> {
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0 {
        return Err(last_error());
    }
    Ok(st)
}

fn path_stat(path: &Path) -> Result<libc::stat, Error> {
    let c_path = cstring(path.as_os_str())?;
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe { libc::stat(c_path.as_ptr(), &mut st) } != 0 {
        return Err(last_error());
    }
    Ok(st)
}

fn is_dir(mode: libc::mode_t) -> bool {
    mode & libc::S_IFMT == libc::S_IFDIR
}

fn is_reg(mode: libc::mode_t) -> bool {
    mode & libc::S_IFMT == libc::S_IFREG
}

fn is_lnk(mode: libc::mode_t) -> bool {
    mode & libc::S_IFMT == libc::S_IFLNK
}

fn not_regular_file() -> Error {
    Error::from(io::Error::new(
        io::ErrorKind::InvalidData,
        "not a regular file",
    ))
}

/// Pointer to this thread's errno cell.
///
/// glibc exposes it as `__errno_location()`; macOS (and the BSDs) call the
/// same cell `__error()`. Keeping the split in one helper leaves the
/// readdir clear/check sequence below platform-neutral.
fn errno_location() -> *mut libc::c_int {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::__errno_location()
    }
    #[cfg(not(target_os = "linux"))]
    unsafe {
        libc::__error()
    }
}

/// Read the process umask without permanently changing it.
fn current_umask() -> libc::mode_t {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                let Some(value) = line.strip_prefix("Umask:") else {
                    continue;
                };
                if let Ok(parsed) = libc::mode_t::from_str_radix(value.trim(), 8) {
                    return parsed;
                }
            }
        }
        0o022
    }
    #[cfg(not(target_os = "linux"))]
    {
        // No /proc on macOS: the only portable query POSIX offers is to swap
        // the mask to 0 and restore it. That swap is process-global, so two
        // concurrent swappers can interleave (A clears, B reads 0, A restores
        // the original, B restores 0) and leave the mask at 000 permanently,
        // silently widening every file and directory created afterwards.
        // Nothing in this process changes its umask after startup (the swap
        // below is the only umask call in the codebase), so perform the swap
        // exactly once, serialized, and serve the cached value from then on:
        // after initialization no thread ever mutates the mask again. The
        // alternative (assuming 0o022) silently produces wrong modes for
        // every user whose umask differs.
        static CACHED_UMASK: std::sync::OnceLock<libc::mode_t> = std::sync::OnceLock::new();
        static SWAP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        *CACHED_UMASK.get_or_init(|| {
            let _guard = SWAP_LOCK.lock().unwrap();
            unsafe {
                let current = libc::umask(0);
                libc::umask(current);
                current
            }
        })
    }
}

fn fchmod(file: &File, mode: libc::mode_t) -> Result<(), Error> {
    if unsafe { libc::fchmod(file.as_raw_fd(), mode) } != 0 {
        return Err(last_error());
    }
    Ok(())
}

fn fstatat_name(directory: &File, name: &OsStr) -> Result<libc::stat, Error> {
    let c_name = cstring(name)?;
    let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            c_name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(last_error());
    }
    Ok(st)
}

fn owned_file(fd: libc::c_int) -> File {
    // SAFETY: caller transferred ownership of a valid open fd.
    unsafe { File::from(OwnedFd::from_raw_fd(fd)) }
}

fn open_flags(directory: bool) -> libc::c_int {
    let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if directory {
        flags |= libc::O_DIRECTORY;
    } else {
        // Prevent FIFO/device opens from blocking forever when no peer is present.
        flags |= libc::O_NONBLOCK;
    }
    flags
}

fn open_at(parent: &File, name: &OsStr, directory: bool) -> Result<File, Error> {
    let c_name = cstring(name)?;
    let fd = unsafe { libc::openat(parent.as_raw_fd(), c_name.as_ptr(), open_flags(directory)) };
    if fd < 0 {
        let err = last_error();
        // Linux reports ENOTDIR (not ELOOP) for O_NOFOLLOW|O_DIRECTORY on a symlink.
        if directory && matches!(err, Error::NotDirectory) {
            let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
            if unsafe {
                libc::fstatat(
                    parent.as_raw_fd(),
                    c_name.as_ptr(),
                    &mut st,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } == 0
                && is_lnk(st.st_mode)
            {
                return Err(Error::Escape);
            }
        }
        return Err(err);
    }
    Ok(owned_file(fd))
}

fn open_path_absolute(path: &Path, directory: bool) -> Result<File, Error> {
    let c_path = cstring(path.as_os_str())?;
    let fd = unsafe { libc::open(c_path.as_ptr(), open_flags(directory)) };
    if fd < 0 {
        return Err(last_error());
    }
    Ok(owned_file(fd))
}

fn open_from_root(path: &Path) -> Result<File, Error> {
    let mut current = open_path_absolute(Path::new("/"), true)?;
    for component in path.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => {
                current = open_at(&current, name, true)?;
            }
            _ => return Err(Error::Escape),
        }
    }
    Ok(current)
}

fn verify_root(file: &File, canonical_root: &Path) -> Result<(), Error> {
    let actual = fstat(file)?;
    if !is_dir(actual.st_mode) {
        return Err(Error::NotDirectory);
    }
    let expected = path_stat(canonical_root)?;
    if actual.st_dev != expected.st_dev || actual.st_ino != expected.st_ino {
        return Err(Error::Changed);
    }
    Ok(())
}

/// The anchor for a strict (reject_reparse) walk: the requested root as
/// spelled in the grant, never the canonical root. The canonical root is
/// computed once at resolve time; if a writable ancestor was briefly a
/// symlink during that computation it names an ungranted directory, and
/// walking it would escape the grant. Walking the requested spelling with
/// nofollow opens at use time fails closed instead, and verify_root() then
/// cross-checks that the two spellings name the same inode, so a poisoned
/// canonical root surfaces as Changed (409) rather than an escape.
#[cfg(target_os = "macos")]
fn strict_anchor(target: &Resolved) -> PathBuf {
    // The requested spelling can cross one of macOS's root-owned alias
    // symlinks (/var -> /private/var etc.), which a nofollow walk must
    // reject. Normalize exactly those three trusted prefixes (the same
    // table access::canonicalize_direct trusts); every other component is
    // walked as spelled, so any other symlink in the root path fails the
    // walk instead of being followed.
    crate::core::access::macos_alias_spelling(&target.requested_root)
        .unwrap_or_else(|| target.requested_root.clone())
}

#[cfg(not(target_os = "macos"))]
fn strict_anchor(target: &Resolved) -> PathBuf {
    target.requested_root.clone()
}

pub(super) fn open_root(target: &Resolved) -> Result<File, Error> {
    let file = if target.reject_reparse {
        open_from_root(&strict_anchor(target))?
    } else {
        open_path_absolute(&target.root, true)?
    };
    verify_root(&file, &target.root)?;
    Ok(file)
}

fn normal_components(path: &Path) -> Result<Vec<&OsStr>, Error> {
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => names.push(name),
            Component::CurDir => continue,
            _ => return Err(Error::Escape),
        }
    }
    Ok(names)
}

fn traverse(root: &File, path: &Path, final_directory: bool) -> Result<File, Error> {
    let names = normal_components(path)?;
    if names.is_empty() {
        return if final_directory {
            root.try_clone().map_err(Error::from)
        } else {
            Err(Error::IsDirectory)
        };
    }
    let mut current = root.try_clone().map_err(Error::from)?;
    let last = names.len() - 1;
    for (index, name) in names.into_iter().enumerate() {
        let directory = index < last || final_directory;
        current = open_at(&current, name, directory)?;
    }
    if !final_directory {
        let st = fstat(&current)?;
        if is_dir(st.st_mode) {
            return Err(Error::IsDirectory);
        }
        if !is_reg(st.st_mode) {
            return Err(not_regular_file());
        }
    }
    Ok(current)
}

/// Confirm `directory` is still the same inode reached by walking `parent_path` from a fresh root.
fn revalidate_directory(
    target: &Resolved,
    parent_path: &Path,
    directory: &File,
) -> Result<(), Error> {
    let root = open_root(target)?;
    let rewalked = match traverse(&root, parent_path, true) {
        Ok(file) => file,
        Err(Error::Missing | Error::NotDirectory | Error::Escape) => return Err(Error::Changed),
        Err(error) => return Err(error),
    };
    let expected = fstat(directory)?;
    let actual = fstat(&rewalked)?;
    if expected.st_dev != actual.st_dev || expected.st_ino != actual.st_ino {
        return Err(Error::Changed);
    }
    Ok(())
}

pub(crate) fn read(target: &Resolved) -> Result<File, Error> {
    let path = relative(target)?;
    if path.as_os_str().is_empty() {
        return Err(Error::IsDirectory);
    }
    let root = open_root(target)?;
    traverse(&root, path, false)
}

pub(crate) struct Entry {
    pub(crate) name: OsString,
    pub(crate) size: u64,
    pub(crate) mtime: f64,
    pub(crate) is_directory: bool,
    pub(crate) is_reparse: bool,
}

pub(crate) fn list(target: &Resolved, mut visit: impl FnMut(Entry)) -> Result<(), Error> {
    let path = relative(target)?;
    let root = open_root(target)?;
    let directory = traverse(&root, path, true)?;

    // fdopendir takes ownership of the fd; duplicate so `directory` stays valid for cleanup.
    let dup = unsafe { libc::dup(directory.as_raw_fd()) };
    if dup < 0 {
        return Err(last_error());
    }
    let dir = unsafe { libc::fdopendir(dup) };
    if dir.is_null() {
        let err = last_error();
        unsafe {
            libc::close(dup);
        }
        return Err(err);
    }

    let result = (|| {
        loop {
            // readdir uses errno: clear before call, then distinguish end vs error.
            unsafe {
                *errno_location() = 0;
            }
            let entry = unsafe { libc::readdir(dir) };
            if entry.is_null() {
                let errno = unsafe { *errno_location() };
                if errno == 0 {
                    return Ok(());
                }
                return Err(map_errno(errno));
            }
            let record = unsafe { &*entry };
            let name = unsafe { CStr::from_ptr(record.d_name.as_ptr()) };
            let name_bytes = name.to_bytes();
            if name_bytes == b"." || name_bytes == b".." {
                continue;
            }
            let os_name = OsString::from_vec(name_bytes.to_vec());
            let mut st = unsafe { std::mem::zeroed::<libc::stat>() };
            let rc = unsafe {
                libc::fstatat(
                    directory.as_raw_fd(),
                    name.as_ptr(),
                    &mut st,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if rc != 0 {
                let err = last_error();
                // Entry deleted between readdir and fstatat: skip it instead
                // of failing the whole listing.
                if matches!(err, Error::Missing) {
                    continue;
                }
                return Err(err);
            }
            let directory_entry = is_dir(st.st_mode);
            visit(Entry {
                name: os_name,
                size: if directory_entry {
                    0
                } else {
                    st.st_size.max(0) as u64
                },
                mtime: st.st_mtime as f64 + (st.st_mtime_nsec as f64) / 1_000_000_000.0,
                is_directory: directory_entry,
                is_reparse: is_lnk(st.st_mode),
            });
        }
    })();

    unsafe {
        libc::closedir(dir);
    }
    result
}

fn open_or_create_directory(parent: &File, name: &OsStr) -> Result<File, Error> {
    match open_at(parent, name, true) {
        Err(Error::Missing) => {
            let c_name = cstring(name)?;
            let rc = unsafe { libc::mkdirat(parent.as_raw_fd(), c_name.as_ptr(), 0o777) };
            if rc != 0 {
                let err = last_error();
                if matches!(err, Error::Exists) {
                    return open_at(parent, name, true);
                }
                return Err(err);
            }
            open_at(parent, name, true)
        }
        result => result,
    }
}

fn ensure_directory(target: &Resolved, path: &Path) -> Result<File, Error> {
    let mut current = open_root(target)?;
    for name in normal_components(path)? {
        current = open_or_create_directory(&current, name)?;
    }
    Ok(current)
}

pub(crate) fn mkdir(target: &Resolved) -> Result<(), Error> {
    ensure_directory(target, relative(target)?)?;
    Ok(())
}

pub(crate) fn unlink_at(directory: &File, name: &OsStr) -> Result<(), Error> {
    let c_name = cstring(name)?;
    if unsafe { libc::unlinkat(directory.as_raw_fd(), c_name.as_ptr(), 0) } != 0 {
        return Err(last_error());
    }
    Ok(())
}

pub(crate) fn write(target: &Resolved, bytes: &[u8]) -> Result<(), Error> {
    super::write_with(target, |temp| temp.write_all(bytes))
}

pub(crate) fn private_temp(directory: &File) -> Result<(String, File), Error> {
    (0..4)
        .find_map(|_| {
            let temp_name = format!(".muse-{}.tmp", crate::core::token::generate());
            let c_name = match cstring(OsStr::new(&temp_name)) {
                Ok(value) => value,
                Err(error) => return Some(Err(error)),
            };
            // Mode 0o600 keeps the temp private while being written; fchmod defeats umask.
            let fd = unsafe {
                libc::openat(
                    directory.as_raw_fd(),
                    c_name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                let err = last_error();
                return if matches!(err, Error::Exists) {
                    None
                } else {
                    Some(Err(err))
                };
            }
            let file = owned_file(fd);
            if let Err(error) = fchmod(&file, 0o600) {
                if matches_temp(directory, &file, OsStr::new(&temp_name)) {
                    let _ = unlink_at(directory, OsStr::new(&temp_name));
                }
                return Some(Err(error));
            }
            Some(Ok((temp_name, file)))
        })
        .ok_or(Error::Changed)?
}

#[cfg(target_os = "macos")]
fn sync_webdav_temp(file: &File, error: io::Error) -> io::Result<()> {
    // macOS WebDAV rejects F_FULLFSYNC with ENOTTY. Only retry an unsupported
    // flush on a confirmed network mount, using the same open file throughout.
    if error.raw_os_error() != Some(libc::ENOTTY) {
        return Err(error);
    }
    let fd = file.as_raw_fd();
    let mut stat = unsafe { std::mem::zeroed::<libc::statfs>() };
    if unsafe { libc::fstatfs(fd, &mut stat) } != 0
        || crate::core::access::macos_mount_type(&stat) != "webdav"
    {
        return Err(error);
    }
    if unsafe { libc::fsync(fd) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// WebDAV holds a write lock until the last close. Keep the verified parent
// open and re-acquire the same object read-only before MOVE. A substituted
// entry must never be committed or unlinked during error cleanup.
#[cfg(target_os = "macos")]
fn release_webdav_lock(
    directory: &File,
    name: &OsStr,
    slot: &mut Option<File>,
) -> Result<(), Error> {
    use std::os::fd::IntoRawFd;

    let expected = fstat(slot.as_ref().ok_or(Error::Changed)?)?;
    let fd = slot.take().ok_or(Error::Changed)?.into_raw_fd();
    // SAFETY: into_raw_fd transfers sole ownership. Do not retry close.
    let close_error = (unsafe { libc::close(fd) } != 0).then(last_error);
    let file = open_at(directory, name, false).map_err(|_| Error::Changed)?;
    let actual = fstat(&file)?;
    if !is_reg(actual.st_mode)
        || actual.st_dev != expected.st_dev
        || actual.st_ino != expected.st_ino
        || actual.st_size != expected.st_size
    {
        return Err(Error::Changed);
    }
    *slot = Some(file);
    if let Some(error) = close_error {
        return Err(error);
    }
    Ok(())
}

pub(crate) struct StagedWrite {
    target: Resolved,
    directory: File,
    existing: Option<(File, libc::stat)>,
    temp_name: OsString,
    pub(super) temp: Option<File>,
    committed: bool,
}

pub(crate) fn begin_staged_write(target: &Resolved) -> Result<StagedWrite, Error> {
    let path = relative(target)?;
    let name = path.file_name().ok_or(Error::IsDirectory)?;
    let parent_path = path.parent().ok_or(Error::Escape)?;
    let directory = ensure_directory(target, parent_path)?;
    revalidate_directory(target, parent_path, &directory)?;

    let existing = match open_at(&directory, name, false) {
        Ok(existing) => {
            let stat = fstat(&existing)?;
            let mode = stat.st_mode;
            if is_dir(mode) {
                return Err(Error::IsDirectory);
            }
            if !is_reg(mode) {
                return Err(not_regular_file());
            }
            Some((existing, stat))
        }
        Err(Error::Missing) => None,
        Err(error) => return Err(error),
    };

    let (temp_name, temp) = private_temp(&directory)?;
    Ok(StagedWrite {
        target: super::staged_target(target),
        directory,
        existing,
        temp_name: temp_name.into(),
        temp: Some(temp),
        committed: false,
    })
}

// exFAT can reassign IDs on allocation, chmod or rename. Compare live handles.
fn matches_temp(directory: &File, temp: &File, entry: &OsStr) -> bool {
    let Ok(current) = fstat(temp) else {
        return false;
    };
    is_reg(current.st_mode)
        && fstatat_name(directory, entry).is_ok_and(|s| {
            is_reg(s.st_mode) && s.st_dev == current.st_dev && s.st_ino == current.st_ino
        })
}

impl StagedWrite {
    fn check_destination(&self) -> Result<libc::mode_t, Error> {
        let path = relative(&self.target)?;
        let name = path.file_name().ok_or(Error::Changed)?;
        revalidate_directory(
            &self.target,
            path.parent().ok_or(Error::Changed)?,
            &self.directory,
        )
        .map_err(|_| Error::Changed)?;
        match (&self.existing, fstatat_name(&self.directory, name)) {
            (Some((_, old)), Ok(current))
                if old.st_dev == current.st_dev
                    && old.st_ino == current.st_ino
                    && old.st_mode == current.st_mode =>
            {
                Ok(old.st_mode & 0o0777)
            }
            (None, Err(Error::Missing)) => Ok(0o666 & !current_umask()),
            _ => Err(Error::Changed),
        }
    }

    pub(crate) fn commit(self) -> Result<(), Error> {
        self.commit_inner(true)
    }

    pub(super) fn commit_inner(mut self, exclusive_create: bool) -> Result<(), Error> {
        let path = relative(&self.target)?;
        let name = path.file_name().ok_or(Error::Changed)?;
        let directory = &self.directory;
        let temp = self.temp.as_ref().ok_or(Error::Changed)?;
        #[cfg(target_os = "macos")]
        let webdav = match temp.sync_all() {
            Ok(()) => false,
            Err(error) => {
                sync_webdav_temp(temp, error)?;
                true
            }
        };
        #[cfg(not(target_os = "macos"))]
        temp.sync_all()?;
        let final_mode = self.check_destination()?;
        if !matches_temp(directory, temp, &self.temp_name) {
            return Err(Error::Changed);
        }
        fchmod(temp, final_mode)?;
        #[cfg(target_os = "macos")]
        if webdav {
            release_webdav_lock(directory, &self.temp_name, &mut self.temp)?;
        }
        let temp = self.temp.as_ref().ok_or(Error::Changed)?;
        self.check_destination()?;
        if !matches_temp(directory, temp, &self.temp_name) {
            return Err(Error::Changed);
        }

        let c_temp = cstring(&self.temp_name)?;
        let c_final = cstring(name)?;
        let fd = directory.as_raw_fd();
        let from = c_temp.as_ptr();
        let to = c_final.as_ptr();
        // An absent raw target can appear in the final check/rename interval.
        // Ask the kernel to reject collisions on filesystems that support
        // exclusive rename flags, and fall back to verified renameat when a
        // network/FUSE/WebDAV mount reports the flag as unsupported.
        let result = if exclusive_create && self.existing.is_none() {
            let exclusive_res = {
                #[cfg(target_os = "linux")]
                unsafe {
                    libc::renameat2(fd, from, fd, to, libc::RENAME_NOREPLACE)
                }
                #[cfg(target_os = "macos")]
                unsafe {
                    libc::renameatx_np(fd, from, fd, to, libc::RENAME_EXCL)
                }
                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                unsafe {
                    libc::renameat(fd, from, fd, to)
                }
            };
            if exclusive_res != 0
                && io::Error::last_os_error()
                    .raw_os_error()
                    .is_some_and(|code| {
                        code == libc::ENOSYS
                            || code == libc::EINVAL
                            || code == libc::ENOTSUP
                            || code == libc::EOPNOTSUPP
                    })
            {
                self.check_destination()?;
                if !matches_temp(directory, temp, &self.temp_name) {
                    return Err(Error::Changed);
                }
                unsafe { libc::renameat(fd, from, fd, to) }
            } else {
                exclusive_res
            }
        } else {
            unsafe { libc::renameat(fd, from, fd, to) }
        };
        if result != 0 {
            return Err(match last_error() {
                Error::Exists => Error::Changed,
                error => error,
            });
        }

        self.committed = true;
        if !matches_temp(directory, temp, name) {
            return Err(Error::Changed);
        }
        revalidate_directory(
            &self.target,
            path.parent().ok_or(Error::Changed)?,
            directory,
        )
        .map_err(|_| Error::Changed)
    }
}

impl Drop for StagedWrite {
    fn drop(&mut self) {
        if !self.committed
            && let Some(temp) = &self.temp
            && matches_temp(&self.directory, temp, &self.temp_name)
        {
            let _ = unlink_at(&self.directory, &self.temp_name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::write_with;
    use super::*;
    use std::ffi::CString;
    use std::io::Read;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .join(format!("muse-handle-{}", crate::core::token::generate()));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn target(&self, path: &str) -> Resolved {
            let roots = [("root".to_owned(), self.0.clone())].into();
            let mut target = crate::core::path_guard::resolve(&roots, "root", path).unwrap();
            target.reject_reparse = true;
            target
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn file_mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn webdav_sync_does_not_mask_local_or_unrelated_errors() {
        let fixture = Fixture::new();
        let file = File::create(fixture.0.join("local")).unwrap();
        for code in [libc::ENOTTY, libc::EIO, libc::ENOSPC] {
            let error = sync_webdav_temp(&file, io::Error::from_raw_os_error(code)).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(code));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn webdav_reopen_rejects_a_substituted_temp() {
        let fixture = Fixture::new();
        let dir = File::open(&fixture.0).unwrap();
        let (name, temp) = private_temp(&dir).unwrap();
        let mut slot = Some(temp);
        let path = fixture.0.join(&name);
        std::fs::rename(&path, fixture.0.join("moved")).unwrap();
        File::create(&path).unwrap();
        assert!(matches!(
            release_webdav_lock(&dir, OsStr::new(&name), &mut slot),
            Err(Error::Changed)
        ));
        assert!(slot.is_none());
        assert!(path.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires MUSE_CONNECTOR_WEBDAV_QA pointing to a writable test share"]
    fn mounted_share_atomic_create_and_replace() {
        let dir = std::env::var_os("MUSE_CONNECTOR_WEBDAV_QA").expect("missing test share");
        let base = std::fs::canonicalize(dir).unwrap();
        let mut stat = unsafe { std::mem::zeroed::<libc::statfs>() };
        let mount = File::open(&base).unwrap();
        assert_eq!(unsafe { libc::fstatfs(mount.as_raw_fd(), &mut stat) }, 0);
        assert_eq!(crate::core::access::macos_mount_type(&stat), "webdav");
        let dir = base.join(format!("muse-fixture-{}", crate::core::token::generate()));
        std::fs::create_dir(&dir).unwrap();
        let fixture = Fixture(dir);
        let target = fixture.target("note.txt");
        for bytes in [b"original".as_slice(), b"replaced"] {
            write_with(&target, |file| file.write_all(bytes)).unwrap();
            assert_eq!(std::fs::read(&target.path).unwrap(), bytes);
        }
    }

    #[test]
    fn swapped_staging_entry_cannot_be_committed_or_removed() {
        let fixture = Fixture::new();
        let target = fixture.target("note");
        std::fs::write(&target.path, b"original").unwrap();
        let mut replacement = PathBuf::new();
        let result = write_with(&target, |writer| {
            writer.write_all(b"new")?;
            replacement = std::fs::read_dir(&fixture.0)?
                .flatten()
                .find(|entry| entry.file_name().to_string_lossy().starts_with(".muse-"))
                .unwrap()
                .path();
            std::fs::rename(&replacement, fixture.0.join("moved"))?;
            *writer = File::create(&replacement)?;
            writer.write_all(b"other")
        });
        assert!(matches!(result, Err(Error::Changed)));
        assert_eq!(std::fs::read(&target.path).unwrap(), b"original");
        assert_eq!(std::fs::read(replacement).unwrap(), b"other");
    }

    #[test]
    fn roundtrip_write_read_list_mkdir() {
        let fixture = Fixture::new();
        let file_target = fixture.target("notes/hello.txt");
        write(&file_target, b"payload").unwrap();

        let mut file = read(&file_target).unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"payload");

        let dir_target = fixture.target("notes");
        let mut names = Vec::new();
        list(&dir_target, |entry| names.push(entry.name)).unwrap();
        assert!(names.iter().any(|name| name == "hello.txt"));

        let nested = fixture.target("notes/extra");
        mkdir(&nested).unwrap();
        assert!(fixture.0.join("notes/extra").is_dir());
    }

    #[test]
    fn symlink_component_escapes_when_traversing() {
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.0.join("real")).unwrap();
        std::fs::write(fixture.0.join("real/note.txt"), b"secret").unwrap();
        symlink(fixture.0.join("real"), fixture.0.join("link")).unwrap();

        let target = fixture.target("link/note.txt");
        assert!(matches!(read(&target), Err(Error::Escape)));
    }

    #[test]
    fn strict_open_rejects_canonical_root_swapped_at_resolve_time() {
        // End state of a resolve()-time ancestor swap: the canonical root
        // names an ungranted directory while the requested root still names
        // the granted one. The strict walk must stay anchored to the
        // requested root, so root verification fails closed with Changed
        // (409) instead of reading or overwriting the ungranted directory.
        let fixture = Fixture::new();
        std::fs::write(fixture.0.join("note.txt"), b"granted").unwrap();
        let outside =
            std::env::temp_dir().join(format!("muse-outside-{}", crate::core::token::generate()));
        std::fs::create_dir(&outside).unwrap();
        let _cleanup = scopeguard_remove_dir(outside.clone());
        std::fs::write(outside.join("note.txt"), b"ungranted").unwrap();

        let target = Resolved {
            root: outside.clone(),
            path: outside.join("note.txt"),
            requested_root: fixture.0.clone(),
            requested_relative: PathBuf::from("note.txt"),
            reject_reparse: true,
        };
        assert!(matches!(read(&target), Err(Error::Changed)));
        assert!(matches!(write(&target, b"overwrite"), Err(Error::Changed)));
        assert_eq!(
            std::fs::read(outside.join("note.txt")).unwrap(),
            b"ungranted"
        );
    }

    #[test]
    fn missing_file_maps_to_missing() {
        let fixture = Fixture::new();
        let target = fixture.target("absent.txt");
        assert!(matches!(read(&target), Err(Error::Missing)));
    }

    #[test]
    fn reading_a_directory_is_rejected() {
        let fixture = Fixture::new();
        let target = fixture.target("folder");
        mkdir(&target).unwrap();
        assert!(matches!(read(&target), Err(Error::IsDirectory)));
    }

    #[test]
    fn write_rejects_existing_directory_target() {
        let fixture = Fixture::new();
        let target = fixture.target("folder");
        mkdir(&target).unwrap();
        std::fs::write(target.path.join("note.txt"), b"original").unwrap();
        assert!(matches!(
            write(&target, b"replacement"),
            Err(Error::IsDirectory)
        ));
        assert_eq!(
            std::fs::read(target.path.join("note.txt")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn revalidate_directory_detects_moved_parent() {
        let fixture = Fixture::new();
        let outside =
            std::env::temp_dir().join(format!("muse-outside-{}", crate::core::token::generate()));
        std::fs::create_dir(&outside).unwrap();
        let _cleanup = scopeguard_remove_dir(outside.clone());

        let target = fixture.target("a/b/file.txt");
        let path = relative(&target).unwrap();
        let parent_path = path.parent().unwrap();
        let directory = ensure_directory(&target, parent_path).unwrap();

        assert!(revalidate_directory(&target, parent_path, &directory).is_ok());

        std::fs::rename(fixture.0.join("a"), outside.join("a")).unwrap();
        assert!(matches!(
            revalidate_directory(&target, parent_path, &directory),
            Err(Error::Changed)
        ));
    }

    fn scopeguard_remove_dir(path: PathBuf) -> impl Drop {
        struct Guard(PathBuf);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        Guard(path)
    }

    #[test]
    fn write_preserves_existing_mode_0600() {
        let fixture = Fixture::new();
        let target = fixture.target("secret.txt");
        write(&target, b"first").unwrap();
        std::fs::set_permissions(&target.path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(file_mode(&target.path), 0o600);

        write(&target, b"second").unwrap();
        assert_eq!(file_mode(&target.path), 0o600);
        assert_eq!(std::fs::read(&target.path).unwrap(), b"second");
    }

    #[test]
    fn write_preserves_existing_mode_0755() {
        let fixture = Fixture::new();
        let target = fixture.target("tool.sh");
        write(&target, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&target.path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(file_mode(&target.path), 0o755);

        write(&target, b"#!/bin/sh\necho ok\n").unwrap();
        assert_eq!(file_mode(&target.path), 0o755);
    }

    #[test]
    fn write_drops_special_bits_on_replace() {
        let fixture = Fixture::new();
        let target = fixture.target("suid.sh");
        write(&target, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&target.path, std::fs::Permissions::from_mode(0o4755)).unwrap();
        assert_eq!(file_mode(&target.path), 0o4755);

        write(&target, b"#!/bin/sh\necho ok\n").unwrap();
        assert_eq!(file_mode(&target.path), 0o755);
    }

    #[test]
    fn write_new_file_uses_umask_default_not_0666() {
        let fixture = Fixture::new();
        let target = fixture.target("fresh.txt");
        write(&target, b"new").unwrap();
        let mode = file_mode(&target.path);
        assert_ne!(mode, 0o666);
        assert_eq!(mode, u32::from(0o666 & !current_umask()));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn concurrent_umask_queries_never_corrupt_the_process_mask() {
        // Probe the real process mask with a single swap-and-restore. Safe
        // here: current_umask() performs its one swap inside its OnceLock
        // initializer, which the first call below has already completed, so
        // this probe is the only swapper left in the process.
        fn probed_mask() -> libc::mode_t {
            unsafe {
                let current = libc::umask(0);
                libc::umask(current);
                current
            }
        }

        let expected = current_umask();
        assert_eq!(probed_mask(), expected);

        let threads: Vec<_> = (0..8)
            .map(|_| std::thread::spawn(move || (0..100).all(|_| current_umask() == expected)))
            .collect();
        for thread in threads {
            assert!(thread.join().unwrap());
        }
        assert_eq!(probed_mask(), expected);
    }

    #[test]
    fn read_rejects_fifo_promptly() {
        let fixture = Fixture::new();
        let fifo_path = fixture.0.join("pipe.fifo");
        let c_path = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

        let target = fixture.target("pipe.fifo");
        // Pre-fix this hung forever on a FIFO with no writer; must return promptly.
        assert!(read(&target).is_err());
    }

    #[test]
    fn write_rejects_fifo_target() {
        let fixture = Fixture::new();
        let fifo_path = fixture.0.join("pipe.fifo");
        let c_path = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

        let target = fixture.target("pipe.fifo");
        assert!(write(&target, b"nope").is_err());
    }
}
