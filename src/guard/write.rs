use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Resolve again at mutation time and refuse substituted symlinks on Unix.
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
    let mut file = open_file(&root, relative)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing a hard-linked file",
            ));
        }
    }
    file.set_len(0)?;
    file.write_all(content)?;
    if let Some(mode) = mode {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode & 0o7777))?;
        }
        #[cfg(not(unix))]
        {
            let mut permissions = file.metadata()?.permissions();
            permissions.set_readonly(mode & 0o200 == 0);
            file.set_permissions(permissions)?;
        }
    }
    file.sync_all()
}

#[cfg(unix)]
fn open_file(root: &Path, relative: &Path) -> io::Result<fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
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
        let last = components.peek().is_none();
        let flags = if last {
            libc::O_WRONLY | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_NONBLOCK
        } else {
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW
        };
        // Open relative to the held directory so a substituted symlink cannot redirect writes.
        let mut fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o666) };
        if fd < 0 && !last && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            let result = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o777) };
            if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
                return Err(io::Error::last_os_error());
            }
            fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        }
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { fs::File::from_raw_fd(fd) };
        if last {
            return Ok(file);
        }
        dir = file;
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
}

#[cfg(not(unix))]
fn open_file(root: &Path, relative: &Path) -> io::Result<fs::File> {
    let target = root.join(relative);
    fs::create_dir_all(target.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let checked = super::canonicalize(root, relative)
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    if checked != target {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    crate::platform::open_nofollow(fs::OpenOptions::new().write(true).create(true)).open(target)
}
