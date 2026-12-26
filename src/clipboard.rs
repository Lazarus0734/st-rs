//! Буфер обмена Wayland через утилиты из пакета wl-clipboard.
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;

pub fn copy(text: String, primary: bool) {
    if text.is_empty() { return; }
    let mut cmd = Command::new("wl-copy");
    if primary { cmd.arg("--primary"); }
    match cmd.stdin(Stdio::piped()).spawn() {
        Ok(mut child) => {
            thread::spawn(move || {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                } // stdin закрылся, wl-copy получил весь текст
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("st-rs: wl-copy: {e}"),
    }
}

pub fn paste(primary: bool) -> Option<String> {
    let mut cmd = Command::new("wl-paste");
    cmd.arg("--no-newline");
    if primary { cmd.arg("--primary"); }
    match cmd.output() {
        Ok(out) if out.status.success() => String::from_utf8(out.stdout).ok(),
        Ok(_) => None, // буфер пуст
        Err(e) => {
            eprintln!("st-rs: wl-paste: {e}");
            None
        }
    }
}
