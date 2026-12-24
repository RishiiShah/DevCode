use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Resolve again at mutation time and refuse substituted symlinks on Unix. The file is replaced
/// atomically: after an error it still holds its previous bytes.
pub(crate) fn write_workspace_file(
    root: &Path,
    relative: &Path,
    content: &[u8],
    mode: Option<u32>,
) -> io::Result<()> {
    let root = root.canonicalize()?;
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    super::deny_devcode(&root, &root.join(relative))
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = format!(".devcode-tmp-{}-{nonce}", std::process::id());
    replace_file(&root, relative, &temp, content, mode)
}

/// Writes a sibling temp file and renames it over the target, so a failed write leaves the
/// original bytes. Every step is relative to the held parent directory, so a substituted symlink
/// cannot redirect it.
#[cfg(unix)]
fn replace_file(
    root: &Path,
    relative: &Path,
    temp: &str,
    content: &[u8],
    mode: Option<u32>,
) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (dir, name) = open_parent(root, relative)?;
    let temp = CString::new(temp).map_err(|_| io::ErrorKind::InvalidInput)?;
    let write = libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    // Opening for write keeps read-only files and symlinks refused, as an in-place write would.
    let old = match open_at(&dir, &name, write) {
        Ok(file) => Some(file.metadata()?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some(meta) = &old {
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing a hard-linked file",
            ));
        }
    }
    let mut file = open_at(&dir, &temp, write | libc::O_CREAT | libc::O_EXCL)?;
    let result = (|| {
        if let Some(meta) = &old {
            // Private until the content is complete. Another owner is kept only when permitted.
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            let _ = std::os::unix::fs::fchown(&file, Some(meta.uid()), Some(meta.gid()));
        }
        file.write_all(content)?;
        // Like an in-place write, an edit drops set-user-ID and set-group-ID.
        if let Some(mode) = mode
            .map(|m| m & 0o7777)
            .or(old.as_ref().map(|m| m.mode() & 0o1777))
        {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.sync_all()?;
        // SAFETY: both names are valid C strings and `dir` is an open directory.
        if unsafe {
            libc::renameat(
                dir.as_raw_fd(),
                temp.as_ptr(),
                dir.as_raw_fd(),
                name.as_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if result.is_err() {
        // SAFETY: as above.
        unsafe { libc::unlinkat(dir.as_raw_fd(), temp.as_ptr(), 0) };
    } else {
        let _ = dir.sync_all();
    }
    result
}

#[cfg(unix)]
fn open_at(dir: &fs::File, name: &std::ffi::CStr, flags: libc::c_int) -> io::Result<fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: `name` is a valid C string and `dir` is an open directory.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o666) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just opened and has no other owner.
    Ok(unsafe { fs::File::from_raw_fd(fd) })
}

/// Opens the parent directory of `relative`, creating missing directories, and returns it with
/// the final component.
#[cfg(unix)]
fn open_parent(root: &Path, relative: &Path) -> io::Result<(fs::File, std::ffi::CString)> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let mut dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let std::path::Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let name = CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        if components.peek().is_none() {
            return Ok((dir, name));
        }
        // Open relative to the held directory so a substituted symlink cannot redirect writes.
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW;
        dir = match open_at(&dir, &name, flags) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let result = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o777) };
                if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
                    return Err(io::Error::last_os_error());
                }
                open_at(&dir, &name, flags)?
            }
            opened => opened?,
        };
    }
    Err(io::ErrorKind::InvalidInput.into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn substituted_symlink_and_hardlink_cannot_redirect_writes() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("file"), b"original").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("dir")).unwrap();
        assert!(
            write_workspace_file(root.path(), Path::new("dir/file"), b"changed", None).is_err()
        );
        fs::hard_link(outside.path().join("file"), root.path().join("link")).unwrap();
        assert!(write_workspace_file(root.path(), Path::new("link"), b"changed", None).is_err());
        assert_eq!(fs::read(outside.path().join("file")).unwrap(), b"original");
    }

    #[test]
    fn replacement_keeps_mode_and_refuses_read_only_files() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("run.sh");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        fs::write(&path, b"original").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        write_workspace_file(root.path(), Path::new("run.sh"), b"changed", None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        assert_eq!(mode(&path), 0o750);
        write_workspace_file(root.path(), Path::new("run.sh"), b"again", Some(0o444)).unwrap();
        assert_eq!(mode(&path), 0o444);
        assert!(write_workspace_file(root.path(), Path::new("run.sh"), b"no", None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"again");
        write_workspace_file(root.path(), Path::new("a/b/new"), b"new", None).unwrap();
        assert_eq!(fs::read(root.path().join("a/b/new")).unwrap(), b"new");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn failed_write_leaves_the_original_file() {
        const CHILD: &str = "DEVCODE_TEST_WORKSPACE_WRITE_LIMIT";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "guard::write::tests::failed_write_leaves_the_original_file",
                ])
                .env(CHILD, "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("file"), b"original").unwrap();
        // Limit only this subprocess so parallel tests retain their normal file limits.
        unsafe {
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
        }
        assert!(write_workspace_file(root.path(), Path::new("file"), b"changed", None).is_err());
        assert_eq!(fs::read(root.path().join("file")).unwrap(), b"original");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

/// Writes a sibling temp file and renames it over the target, so a failed write leaves the
/// original bytes.
#[cfg(not(unix))]
fn replace_file(
    root: &Path,
    relative: &Path,
    temp: &str,
    content: &[u8],
    mode: Option<u32>,
) -> io::Result<()> {
    let target = root.join(relative);
    let parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let checked = super::canonicalize(root, relative)
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    if checked != target {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Opening for write keeps read-only files and symlinks refused, as an in-place write would.
    match crate::platform::open_nofollow(fs::OpenOptions::new().write(true)).open(&target) {
        Ok(file) if !file.metadata()?.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let temp = parent.join(temp);
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(content)?;
        if let Some(mode) = mode {
            let mut permissions = file.metadata()?.permissions();
            permissions.set_readonly(mode & 0o200 == 0);
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
