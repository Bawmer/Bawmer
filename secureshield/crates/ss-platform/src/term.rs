//! Reading secrets from the terminal without echo.

use std::io::{self, BufRead, Write};
use zeroize::Zeroizing;

/// Print `prompt` to stderr and read one line from the console with echo
/// turned off. Falls back to a plain line read when stdin is not a terminal.
///
/// # Errors
/// I/O errors, end of input.
pub fn read_secret(prompt: &str) -> io::Result<Zeroizing<String>> {
    eprint!("{prompt}");
    io::stderr().flush()?;
    let guard = EchoOff::new();
    let mut line = Zeroizing::new(String::new());
    let n = io::stdin().lock().read_line(&mut line);
    drop(guard);
    eprintln!();
    if n? == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no input"));
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

/// Read one line from stdin (for `--password-stdin`), trailing newline removed.
///
/// # Errors
/// I/O errors, end of input.
pub fn read_stdin_line() -> io::Result<Zeroizing<String>> {
    let mut line = Zeroizing::new(String::new());
    if io::stdin().lock().read_line(&mut line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "no input on stdin",
        ));
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

/// Restores the console mode on drop.
struct EchoOff {
    #[cfg(unix)]
    saved: Option<rustix::termios::Termios>,
    #[cfg(windows)]
    saved: Option<(windows_sys::Win32::Foundation::HANDLE, u32)>,
}

impl EchoOff {
    #[cfg(unix)]
    fn new() -> Self {
        use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions};
        let fd = io::stdin();
        let Ok(old) = tcgetattr(&fd) else {
            return Self { saved: None };
        };
        let mut t = old.clone();
        t.local_modes.remove(LocalModes::ECHO);
        t.local_modes.insert(LocalModes::ECHONL);
        if tcsetattr(&fd, OptionalActions::Now, &t).is_err() {
            return Self { saved: None };
        }
        Self { saved: Some(old) }
    }

    #[cfg(windows)]
    fn new() -> Self {
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE,
        };
        // SAFETY: plain calls; the handle is a process-global pseudo handle
        // that must not be closed.
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0u32;
            if h.is_null() || GetConsoleMode(h, &raw mut mode) == 0 {
                return Self { saved: None };
            }
            if SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) == 0 {
                return Self { saved: None };
            }
            Self {
                saved: Some((h, mode)),
            }
        }
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(old) = self.saved.take() {
            let _ = rustix::termios::tcsetattr(
                io::stdin(),
                rustix::termios::OptionalActions::Now,
                &old,
            );
        }
        #[cfg(windows)]
        if let Some((h, mode)) = self.saved.take() {
            // SAFETY: restores the mode read in `new` on the same handle.
            unsafe { windows_sys::Win32::System::Console::SetConsoleMode(h, mode) };
        }
    }
}
