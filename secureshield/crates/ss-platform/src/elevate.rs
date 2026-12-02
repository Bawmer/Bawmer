//! Run a command with administrator rights.
//!
//! Windows: `ShellExecuteExW` with the `runas` verb shows the UAC consent
//! prompt; the call waits for the process and returns its exit code. A
//! declined prompt is reported as `PermissionDenied`. Other platforms run the
//! command directly (development use; the Unix service is root-owned anyway).

use std::io;
use std::path::Path;

/// Quote one argument for a Windows command line (`CommandLineToArgvW` rules).
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for c in a.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// Run `exe args…` elevated and wait; returns the exit code.
///
/// # Errors
/// `PermissionDenied` if the user declined the prompt; other I/O errors.
pub fn run_elevated(exe: &Path, args: &[&str]) -> io::Result<i32> {
    #[cfg(windows)]
    {
        win::run(exe, args)
    }
    #[cfg(not(windows))]
    {
        let st = std::process::Command::new(exe).args(args).status()?;
        Ok(st.code().unwrap_or(-1))
    }
}

#[cfg(windows)]
mod win {
    use super::quote_arg;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, WaitForSingleObject, INFINITE,
    };
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn run(exe: &Path, args: &[&str]) -> io::Result<i32> {
        let verb = wide(std::ffi::OsStr::new("runas"));
        let file = wide(exe.as_os_str());
        let params: Vec<String> = args.iter().map(|a| quote_arg(a)).collect();
        let params = wide(std::ffi::OsStr::new(&params.join(" ")));
        // SAFETY: SHELLEXECUTEINFOW is plain data; zero is a valid initial state.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0);
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_HIDE;
        // SAFETY: all string pointers are NUL-terminated buffers that outlive the call.
        let ok = unsafe { ShellExecuteExW(&raw mut info) };
        if ok == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == i32::try_from(ERROR_CANCELLED).ok() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "administrator approval was declined",
                ));
            }
            return Err(e);
        }
        let h = info.hProcess;
        if h.is_null() {
            return Ok(0);
        }
        let mut code = 0u32;
        // SAFETY: `h` is a valid process handle returned because of
        // SEE_MASK_NOCLOSEPROCESS; we wait, read the exit code and close it once.
        unsafe {
            WaitForSingleObject(h, INFINITE);
            GetExitCodeProcess(h, &raw mut code);
            CloseHandle(h);
        }
        Ok(i32::try_from(code).unwrap_or(-1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_follows_commandlinetoargvw() {
        assert_eq!(quote_arg("simple"), "simple");
        assert_eq!(quote_arg("with space"), "\"with space\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_arg(r"C:\dir with space\"), r#""C:\dir with space\\""#);
    }

    #[cfg(unix)]
    #[test]
    fn runs_directly_off_windows() {
        assert_eq!(
            run_elevated(Path::new("/bin/sh"), &["-c", "exit 3"]).unwrap(),
            3
        );
    }
}
