//! Буфер обмена: wl-clipboard на Wayland, xclip на X11.
use std::io::Write;
use std::process::{Command, Stdio};
use std::{env, thread};

fn wayland() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// Команда для копирования (copy = true) или вставки.
/// primary это буфер выделения, который вставляется средней кнопкой.
fn command(copy: bool, primary: bool) -> Command {
    if wayland() {
        let mut cmd = Command::new(if copy { "wl-copy" } else { "wl-paste" });
        if !copy { cmd.arg("--no-newline"); }
        if primary { cmd.arg("--primary"); }
        cmd
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", if primary { "primary" } else { "clipboard" }])
            .arg(if copy { "-in" } else { "-out" });
        cmd
    }
}

pub fn copy(text: String, primary: bool) {
    if text.is_empty() { return; }
    match command(true, primary).stdin(Stdio::piped()).spawn() {
        Ok(mut child) => {
            thread::spawn(move || {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                } // stdin закрылся, утилита получила весь текст
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("st-rs: копирование: {e}"),
    }
}

pub fn paste(primary: bool) -> Option<String> {
    match command(false, primary).output() {
        Ok(out) if out.status.success() => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(_) => None, // буфер пуст
        Err(e) => {
            eprintln!("st-rs: вставка: {e}");
            None
        }
    }
}
