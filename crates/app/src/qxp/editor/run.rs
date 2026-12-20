//! Runs the script being edited, with what it prints under it.

use std::io::Read;
use std::path::Path;
use std::process::Child;

use arke_core::text::TextEncoding;
use gpui::{AppContext as _, Context, Entity, Window};
use rust_i18n::t;

use super::super::buffer::Format;
use super::{Editor, Run};
use crate::qxp::has_extension;

/// What a program prints is kept up to this much; then its first half goes.
const MOST: usize = 4 << 20;

pub(super) struct Job {
    pub(super) out: Entity<Editor>,
    pid: u32,
    pub(super) state: State,
    _task: gpui::Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Running,
    /// With its exit code.
    Ended(i32),
    Stopped,
}

/// Closing the tab ends its program: nothing else would show it is still there.
impl Drop for Job {
    fn drop(&mut self) {
        if self.state == State::Running {
            stop(self.pid);
        }
    }
}

fn stop(pid: u32) {
    std::thread::spawn(move || {
        if let Err(err) = crate::platform::sys::stop_script(pid) {
            log::warn!("script not stopped: {err}");
        }
    });
}

const UTF8_PAGE: &str = "chcp 65001";

/// Whether the program that runs this script would show its accents wrong: cmd reads the old
/// DOS letters unless told otherwise, and Windows PowerShell the Windows ones without a mark.
pub(super) fn misreads(path: &Path, text: &str, format: Format) -> bool {
    let batch = has_extension(path, &["bat", "cmd"]);
    if !batch && !has_extension(path, &["ps1"]) {
        return false;
    }
    let is_comment = |line: &str| {
        let line = line.trim_start().trim_start_matches('@');
        if batch {
            line.starts_with("::")
                || line
                    .get(..4)
                    .is_some_and(|w| w.eq_ignore_ascii_case("rem "))
        } else {
            line.starts_with('#')
        }
    };
    if text.lines().all(|l| l.is_ascii() || is_comment(l)) {
        return false;
    }
    let utf8 = format.encoding == TextEncoding::Utf8;
    if batch {
        !(utf8 && !format.bom && text.contains(UTF8_PAGE))
    } else {
        utf8 && !format.bom
    }
}

/// What came out, as text: UTF-8, or the console's old letters. Leaves in `bytes` a letter cut
/// in two.
fn take_text(bytes: &mut Vec<u8>) -> String {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(err) if err.error_len().is_none() => {
            let rest = bytes.split_off(err.valid_up_to());
            let text = String::from_utf8_lossy(bytes).into_owned();
            *bytes = rest;
            return plain(&text);
        }
        Err(_) => crate::platform::sys::decode_console(bytes),
    };
    bytes.clear();
    plain(&text)
}

/// Without the codes that color a console.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                // Up to the letter that ends the code.
                while chars.next().is_some_and(|c| !c.is_ascii_alphabetic()) {}
            }
        } else if c != '\r' && c != '\u{0}' {
            out.push(c);
        }
    }
    out
}

/// Sends what `from` gives as it comes.
fn pipe(mut from: impl Read, to: &flume::Sender<Vec<u8>>) {
    let mut chunk = [0; 8192];
    while let Ok(n) = from.read(&mut chunk) {
        if n == 0 || to.send(chunk[..n].to_vec()).is_err() {
            return;
        }
    }
}

/// Reads both of the program's outputs until it ends, then sends its exit code.
fn follow(mut child: Child, text: flume::Sender<Vec<u8>>, end: &flume::Sender<Option<i32>>) {
    let errors = child.stderr.take().map(|errors| {
        let text = text.clone();
        std::thread::spawn(move || pipe(errors, &text))
    });
    if let Some(out) = child.stdout.take() {
        pipe(out, &text);
    }
    if let Some(errors) = errors {
        let _ = errors.join();
    }
    drop(text);
    let code = child.wait().ok().and_then(|s| s.code());
    let _ = end.send(code);
}

impl Editor {
    pub(super) fn runs(&self) -> bool {
        self.family == super::Family::Script && self.format.is_some()
    }

    pub(super) fn running(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|job| job.state == State::Running)
    }

    /// F5 and the bar's button: runs the script as it is now, or stops it.
    pub(super) fn run_script(&mut self, _: &Run, _: &mut Window, cx: &mut Context<Self>) {
        if !self.runs() {
            cx.propagate();
            return;
        }
        if self.running() {
            if let Some(job) = &self.run {
                stop(job.pid);
            }
            return;
        }
        // Not saved (changed outside, or it can't be written): the status says why.
        if !self.save_unasked(cx) {
            cx.notify();
            return;
        }
        let out = cx.new(Self::output);
        let child = match crate::platform::sys::run_script(&self.path) {
            Ok(child) => child,
            Err(err) => {
                let text = t!("qxp.run.failed", error = err).into_owned();
                out.update(cx, |out, cx| out.print(&text, cx));
                self.run = Some(Job {
                    out,
                    pid: 0,
                    state: State::Stopped,
                    _task: gpui::Task::ready(()),
                });
                cx.notify();
                return;
            }
        };
        let pid = child.id();
        let (text, texts) = flume::unbounded();
        let (end, ends) = flume::bounded(1);
        std::thread::spawn(move || follow(child, text, &end));
        let shown = out.downgrade();
        let task = cx.spawn(async move |this, cx| {
            let mut bytes = Vec::new();
            while let Ok(chunk) = texts.recv_async().await {
                bytes.extend(chunk);
                // All there is, so a program that prints a lot draws once.
                bytes.extend(texts.try_iter().flatten());
                let text = take_text(&mut bytes);
                if shown.update(cx, |out, cx| out.print(&text, cx)).is_err() {
                    return;
                }
            }
            let code = ends.recv_async().await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if let Some(job) = &mut this.run {
                    job.state = code.map_or(State::Stopped, State::Ended);
                }
                cx.notify();
            });
        });
        self.run = Some(Job {
            out,
            pid,
            state: State::Running,
            _task: task,
        });
        cx.notify();
    }

    fn print(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.append(text);
        let all = self.buffer.text();
        if all.len() > MOST {
            let from = all.ceil_char_boundary(all.len() - MOST / 2);
            let rest = all[from..].to_owned();
            self.buffer.reload(rest);
        }
        self.to_end = true;
        self.invalidate();
        cx.notify();
    }

    /// Makes the script's accents read right, the way the program that runs it takes them.
    pub(super) fn fix_accents(&mut self, cx: &mut Context<Self>) {
        let Some(format) = self.format.as_mut().filter(|_| !self.read_only) else {
            return;
        };
        let batch = has_extension(&self.path, &["bat", "cmd"]);
        *format = format.utf8(!batch);
        self.dirty.set(None);
        if batch && !self.buffer.text().contains(UTF8_PAGE) {
            let caret = self.buffer.caret();
            let line = format!("@{UTF8_PAGE} >nul\n");
            self.buffer.one_caret();
            self.buffer.replace(0..0, &line);
            self.buffer.move_to(caret + line.len(), false);
        }
        self.accents = false;
        self.edited(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qxp::buffer::open_bytes;

    #[test]
    fn knows_which_scripts_misread_their_accents() {
        let check = |name: &str, bytes: &[u8]| {
            let (text, format) = open_bytes(bytes).expect("text");
            misreads(Path::new(name), &text, format)
        };
        assert!(check("a.bat", "echo año".as_bytes()));
        assert!(!check("a.bat", "rem año\necho a".as_bytes()));
        assert!(!check("a.bat", "@chcp 65001 >nul\necho año".as_bytes()));
        assert!(check("a.ps1", "echo año".as_bytes()));
        assert!(!check("a.ps1", "\u{feff}echo año".as_bytes()));
        assert!(!check("a.py", "print('año')".as_bytes()));
    }

    #[test]
    fn a_letter_cut_in_two_waits_for_its_end() {
        let mut bytes = b"a\xC3".to_vec();
        assert_eq!(take_text(&mut bytes), "a");
        bytes.push(0xB1);
        assert_eq!(take_text(&mut bytes), "ñ");
        assert_eq!(plain("\u{1b}[31mrojo\u{1b}[0m\r\n"), "rojo\n");
    }
}
