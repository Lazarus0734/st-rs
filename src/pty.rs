use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// Открывает PTY и запускает shell на его "дальнем" конце.
/// Возвращает наш конец (master) и процесс shell.
pub fn spawn(shell: &str, term: &str, mut size: libc::winsize) -> io::Result<(File, Child)> {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: передаём указатели на живые переменные, имя и termios не нужны
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty только что выдал эти дескрипторы, владелец теперь мы
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };

    // чтобы shell не унаследовал лишние копии дескрипторов
    for fd in [&master, &slave] {
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }

    let mut cmd = Command::new(shell);
    cmd.env("TERM", term)
        .env_remove("COLUMNS")
        .env_remove("LINES")
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));

    // SAFETY: между fork и exec вызываем только системные вызовы
    unsafe {
        cmd.pre_exec(|| {
            // новая сессия, и PTY становится её управляющим терминалом
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let child = cmd.spawn()?;
    // cmd уничтожается при выходе из функции и закрывает наши копии slave
    Ok((File::from(master), child))
}

/// Сообщает программам внутри PTY новый размер окна.
pub fn resize(master: &File, cols: usize, rows: usize) {
    let ws = libc::winsize { ws_row: rows as u16, ws_col: cols as u16, ws_xpixel: 0, ws_ypixel: 0 };
    unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
}
