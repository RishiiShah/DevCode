use std::io::{self, Write};

#[cfg(unix)]
pub fn read_secret() -> io::Result<String> {
    use std::io::BufRead;
    use std::os::fd::AsRawFd;
    let stdin = io::stdin();
    let fd = stdin.as_raw_fd();
    let mut original = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: fd is stdin, and original points to writable termios storage.
    if unsafe { libc::tcgetattr(fd, original.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: tcgetattr initialized original on success.
    let original = unsafe { original.assume_init() };
    let mut hidden = original;
    hidden.c_lflag &= !libc::ECHO;
    // SAFETY: hidden is initialized termios for the same terminal descriptor.
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &hidden) } != 0 {
        return Err(io::Error::last_os_error());
    }
    struct Restore {
        fd: i32,
        original: libc::termios,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: original was read from this terminal descriptor.
            unsafe {
                libc::tcsetattr(self.fd, libc::TCSANOW, &self.original);
            }
        }
    }
    let _restore = Restore { fd, original };
    // SAFETY: fd is the active terminal; TCIFLUSH discards pending input only.
    if unsafe { libc::tcflush(fd, libc::TCIFLUSH) } != 0 {
        return Err(io::Error::last_os_error());
    }
    eprint!("Paste the key now. Input is hidden. ");
    io::stderr().flush()?;
    let mut key = String::new();
    stdin.lock().read_line(&mut key)?;
    eprintln!();
    Ok(key.trim_end_matches(['\r', '\n']).to_string())
}

/// Reads one hidden line through crossterm raw mode, which also covers Windows consoles.
#[cfg(windows)]
pub fn read_secret() -> io::Result<String> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = disable_raw_mode();
        }
    }
    enable_raw_mode()?;
    let restore = Restore;
    eprint!("Paste the key now. Input is hidden. ");
    io::stderr().flush()?;
    let mut key = String::new();
    loop {
        let Event::Key(press) = event::read()? else {
            continue;
        };
        if press.kind == KeyEventKind::Release {
            continue;
        }
        match press.code {
            KeyCode::Enter => break,
            KeyCode::Backspace => {
                key.pop();
            }
            KeyCode::Char('c') if press.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
            }
            KeyCode::Char(c) => key.push(c),
            _ => {}
        }
    }
    drop(restore);
    eprintln!();
    Ok(key)
}

/// Drops typed-ahead bytes before a paste prompt. Windows consoles have no equivalent here.
pub fn discard_pending_input() -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: stdin fd; TCIFLUSH discards pending input only.
        if unsafe { libc::tcflush(io::stdin().as_raw_fd(), libc::TCIFLUSH) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
