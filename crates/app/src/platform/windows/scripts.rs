//! Qxp: runs a script with its output in the editor, not in a console of its own.

use std::io;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Starts the program that runs `path` by its kind, in the script's folder.
pub(crate) fn run_script(path: &Path) -> io::Result<Child> {
    let ext = path
        .extension()
        .map_or_else(String::new, |e| e.to_string_lossy().to_lowercase());
    let start = |mut command: Command, set: &dyn Fn(&mut Command)| {
        let program = command.get_program().to_string_lossy().into_owned();
        set(&mut command);
        if let Some(dir) = path.parent() {
            command.current_dir(dir);
        }
        command
            .env("PYTHONUTF8", "1")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| io::Error::new(err.kind(), format!("{program}: {err}")))
    };
    match ext.as_str() {
        "bat" | "cmd" => start(Command::new("cmd.exe"), &|c| {
            // With /s the outer quotes go and the path keeps its own.
            c.raw_arg(format!("/d /s /c \"\"{}\"\"", path.display()));
        }),
        "ps1" => start(Command::new("powershell.exe"), &|c| {
            let file = path.to_string_lossy().replace('\'', "''");
            c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"])
                .arg(format!(
                    "[Console]::OutputEncoding=[Text.Encoding]::UTF8; & '{file}'; \
                     exit $LASTEXITCODE"
                ));
        }),
        "py" | "pyw" => start(Command::new("py.exe"), &|c| {
            c.arg(path);
        })
        .or_else(|_| {
            start(Command::new("python.exe"), &|c| {
                c.arg(path);
            })
        }),
        _ => start(Command::new("node.exe"), &|c| {
            c.arg(path);
        }),
    }
}

/// Ends the script's program and the ones it started.
pub(crate) fn stop_script(pid: u32) -> io::Result<()> {
    Command::new("taskkill.exe")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(drop)
}

/// What a console program wrote, in the console's own code page.
pub(crate) fn decode_console(bytes: &[u8]) -> String {
    // SAFETY: only asks which code page consoles use.
    let page = unsafe { windows::Win32::Globalization::GetOEMCP() };
    arke_platform::windows::text::decode(bytes, page)
}
