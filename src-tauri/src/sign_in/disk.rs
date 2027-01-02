// The only place where a sign-in changes the disk. Every change goes through `Disk::step`, so a test can stop the
// launcher after any of them and check that nothing is lost.
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::claude::{is_lock_error, is_reparse_point, remove_tree_with, to_extended_length_path};
use crate::store::write_bytes_atomic;

const RETRY_POLL: Duration = Duration::from_millis(500);

pub struct Disk {
    /// Files stay locked for a few seconds after Claude is closed.
    pub retry_for: Duration,
    #[cfg(test)]
    pub faults: super::test_world::Faults,
}

/// "Not found" is also what Windows answers for a folder behind a link to a drive that is disconnected. It is only
/// missing when the closest folder above it can be reached.
fn is_missing(path: &Path) -> io::Result<()> {
    let mut dir = path.to_path_buf();
    while dir.pop() {
        match fs::symlink_metadata(&dir) {
            Ok(_) if fs::metadata(&dir).is_ok_and(|meta| meta.is_dir()) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
            Ok(_) => break,
        }
    }
    Err(io::Error::other(format!(
        "cannot be reached: {}",
        path.display()
    )))
}

/// Whether something is at `path`, a broken link included. An error is never an answer: a Main profile that could not be
/// checked must not count as missing.
pub fn exists(path: &str) -> io::Result<bool> {
    let path = to_extended_length_path(path);
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => is_missing(&path).map(|()| false),
        Err(err) => Err(err),
    }
}

/// Like `exists`, for a folder that decides whether another one may be deleted: a link or a file there is an error.
pub fn real_dir_exists(path: &str) -> io::Result<bool> {
    if !exists(path)? {
        return Ok(false);
    }
    let meta = fs::symlink_metadata(to_extended_length_path(path))?;
    if meta.is_dir() && !is_reparse_point(&meta) {
        Ok(true)
    } else {
        Err(io::Error::other(format!("not a real folder: {path}")))
    }
}

impl Disk {
    pub fn new() -> Self {
        Self {
            retry_for: Duration::from_secs(15),
            #[cfg(test)]
            faults: Default::default(),
        }
    }

    /// Called right before each change.
    pub fn step(&self, what: &str, path: &Path) -> io::Result<()> {
        #[cfg(test)]
        self.faults.check(what, path)?;
        let _ = (what, path);
        Ok(())
    }

    fn retry(&self, mut change: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        let started = Instant::now();
        loop {
            match change() {
                Err(err) if is_lock_error(&err) && started.elapsed() < self.retry_for => {
                    std::thread::sleep(RETRY_POLL.min(self.retry_for));
                }
                other => return other,
            }
        }
    }

    pub fn create_dir(&self, path: &str) -> io::Result<()> {
        let path = to_extended_length_path(path);
        self.step("create folder", &path)?;
        fs::create_dir_all(&path)
    }

    /// Renames a folder. Never replaces one that is already there and never copies to another drive.
    pub fn move_dir(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (to_extended_length_path(from), to_extended_length_path(to));
        self.retry(|| {
            self.step("move", &from)?;
            #[cfg(test)]
            if self
                .faults
                .same_volume(&from.to_string_lossy(), &to.to_string_lossy())
                == Some(false)
            {
                return Err(io::Error::from_raw_os_error(17)); // ERROR_NOT_SAME_DEVICE
            }
            rename_folder(&from, &to)
        })
    }

    /// Deletes a folder without following the links in it. Missing is fine.
    pub fn remove_tree(&self, path: &str) -> io::Result<()> {
        self.retry(|| self.remove_tree_now(path))
    }

    /// `remove_tree` that does not wait for a locked file.
    pub fn remove_tree_now(&self, path: &str) -> io::Result<()> {
        if !exists(path)? {
            return Ok(());
        }
        remove_tree_with(&to_extended_length_path(path), &mut |item| {
            self.step("delete", item)
        })
    }

    /// Only when empty; anything else is left alone.
    pub fn remove_empty_dir(&self, path: &str) {
        let path = to_extended_length_path(path);
        if self.step("delete empty folder", &path).is_ok() {
            let _ = fs::remove_dir(&path);
        }
    }

    /// Copies a folder to a new one, each file forced to the disk: the original is deleted next. Links are not
    /// followed and not copied.
    pub fn copy_tree(&self, from: &str, to: &str) -> io::Result<()> {
        real_dir_exists(from)?;
        self.copy_dir(&to_extended_length_path(from), &to_extended_length_path(to))
    }

    fn copy_dir(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step("copy folder", to)?;
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            let target = to.join(entry.file_name());
            if is_reparse_point(&meta) {
                continue;
            } else if meta.is_dir() {
                self.copy_dir(&entry.path(), &target)?;
            } else {
                self.step("copy file", &target)?;
                let mut source = None;
                self.retry(|| {
                    source = Some(File::open(entry.path())?);
                    Ok(())
                })?;
                let mut copy = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)?;
                if let Some(mut source) = source {
                    io::copy(&mut source, &mut copy)?;
                }
                copy.sync_all()?;
            }
        }
        Ok(())
    }

    /// Temporary file, forced to the disk, then renamed into place.
    pub fn write_file(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.retry(|| {
            self.step("write", path)?;
            write_bytes_atomic(path, bytes)
        })
    }

    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.retry(|| {
            self.step("delete file", path)?;
            match fs::remove_file(path) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
                _ => Ok(()),
            }
        })
    }

    /// Whether a folder can go from one place to the other with a rename. Either may not exist yet.
    pub fn same_volume(&self, a: &str, b: &str) -> io::Result<bool> {
        #[cfg(test)]
        if let Some(answer) = self.faults.same_volume(a, b) {
            return Ok(answer);
        }
        Ok(volume_of(a)? == volume_of(b)?)
    }

    /// Free bytes available to the user on the drive holding `path` (or its closest existing parent).
    pub fn free_bytes(&self, path: &str) -> io::Result<u64> {
        #[cfg(test)]
        if let Some(res) = self.faults.free_bytes.borrow().as_ref() {
            return match res {
                Ok(bytes) => Ok(*bytes),
                Err(code) => Err(io::Error::from_raw_os_error(*code)),
            };
        }
        free_bytes_of(path)
    }
}

/// Closest existing ancestor of `path` without skipping a broken link (matches `volume_of`).
fn closest_existing_dir(path: &str) -> io::Result<PathBuf> {
    let mut dir: PathBuf = to_extended_length_path(path);
    while let Err(err) = fs::symlink_metadata(&dir) {
        if err.kind() != io::ErrorKind::NotFound || !dir.pop() {
            return Err(err);
        }
    }
    Ok(dir)
}

/// Serial number of the drive that holds `path`, or its closest folder that exists. Links are followed, because
/// `ClaudeProfiles` may be a link to another drive.
fn volume_of(path: &str) -> io::Result<u32> {
    let dir = closest_existing_dir(path)?;
    volume_serial(&dir)
}

fn free_bytes_of(path: &str) -> io::Result<u64> {
    let dir = closest_existing_dir(path)?;
    free_bytes_for_dir(&dir)
}

#[cfg(target_os = "windows")]
fn volume_serial(dir: &Path) -> io::Result<u32> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    };

    let folder = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    // SAFETY: `folder` keeps the handle open for the call, and `info` is a plain structure that the call fills.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(folder.as_raw_handle() as _, &mut info) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.dwVolumeSerialNumber)
    }
}

#[cfg(target_os = "windows")]
fn rename_folder(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    // `fs::rename` would replace an empty folder. Without the replace and copy flags, an existing destination or another
    // drive is an error. Write-through asks for the rename to reach the disk before the marker, on another drive, says so.
    // SAFETY: both buffers end with a zero and live until the call returns.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn free_bytes_for_dir(dir: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free_available: u64 = 0;
    // SAFETY: `wide` is null-terminated UTF-16 and `free_available` is a valid out pointer.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free_available)
}

#[cfg(not(target_os = "windows"))]
fn volume_serial(_dir: &Path) -> io::Result<u32> {
    Ok(0)
}

#[cfg(not(target_os = "windows"))]
fn free_bytes_for_dir(_dir: &Path) -> io::Result<u64> {
    Ok(u64::MAX)
}

#[cfg(not(target_os = "windows"))]
fn rename_folder(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    fs::rename(from, to)
}
