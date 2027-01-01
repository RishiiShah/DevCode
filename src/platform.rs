//! Shims for unix-only std APIs. Windows has no permission bits, inodes or ctime.
use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata, OpenOptions};
use std::io;
use std::path::Path;

/// Unix mode bits. On Windows only the read-only flag exists, so report 0o444 or 0o644.
pub fn mode(meta: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    }
    #[cfg(windows)]
    {
        if meta.permissions().readonly() {
            0o444
        } else {
            0o644
        }
    }
}

/// Applies unix mode bits. On Windows only the owner write bit maps (to the read-only flag).
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_readonly(mode & 0o200 == 0);
        fs::set_permissions(path, perms)
    }
}

/// True when this process can add and remove entries of the folder. Windows does not apply the
/// read-only flag to the entries of a folder.
pub fn can_change_entries(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `path` is a valid C string.
        unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
    }
    #[cfg(windows)]
    {
        let _ = dir;
        true
    }
}

/// True when group and other have no access. Windows files inherit the owner-only ACL of the
/// user profile directory, so there is no mode to check.
pub fn is_private(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        mode(meta) & 0o077 == 0
    }
    #[cfg(windows)]
    {
        let _ = meta;
        true
    }
}

/// Refuses to follow a symlink at the final path component.
pub fn open_nofollow(opts: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
    }
}

/// Creates the file owner-only (0o600). No-op on Windows, see `is_private`.
pub fn create_private(opts: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
    }
    #[cfg(windows)]
    {
        opts
    }
}

/// Status change time in nanoseconds, or 0 where the platform has none.
pub fn ctime_ns(meta: &Metadata) -> i128 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (meta.ctime() as i128) * 1_000_000_000 + (meta.ctime_nsec() as i128)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        0
    }
}

/// Inode number, or 0 where the platform has none.
pub fn inode(meta: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    }
    #[cfg(windows)]
    {
        let _ = meta;
        0
    }
}

/// True when any execute bit is set. Windows has none: callers match executable extensions.
pub fn is_executable(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        mode(meta) & 0o111 != 0
    }
    #[cfg(windows)]
    {
        let _ = meta;
        true
    }
}

pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// Relative path for tool output: always forward slashes, so the model sees one form.
pub fn rel_display(path: &Path) -> String {
    path.to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// Raw path bytes. Windows paths are UTF-16, so they pass through lossy UTF-8.
pub fn os_bytes(s: &OsStr) -> Cow<'_, [u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Cow::Borrowed(s.as_bytes())
    }
    #[cfg(windows)]
    {
        match s.to_string_lossy() {
            Cow::Borrowed(b) => Cow::Borrowed(b.as_bytes()),
            Cow::Owned(o) => Cow::Owned(o.into_bytes()),
        }
    }
}

pub fn os_from_bytes(bytes: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(bytes).to_owned()
    }
    #[cfg(windows)]
    {
        OsString::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Kills a process and all its descendants. `pid` must be a child spawned with a unix process
/// group of its own (see `isolate_group`). Returns once the signal or taskkill ran.
#[cfg(windows)]
pub fn kill_tree(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Puts the child in its own process group so a later kill reaches its descendants.
pub fn isolate_group(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
    }
    #[cfg(windows)]
    {
        cmd
    }
}

/// A path as text with `/` separators, so records and prompts read the same on every platform.
/// A backslash is a legal file name character on unix, so only Windows rewrites it.
pub fn slashed(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}
