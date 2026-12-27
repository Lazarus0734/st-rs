mod clipboard;
mod config;
mod pty;
mod render;
mod term;

use std::fs::File;
use std::io::{Read, Write};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::{env, thread};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{Window, WindowId};

/// Сообщения из потока, читающего PTY.
enum Msg { Output(Vec<u8>), Exit }

struct Screen {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
}

struct App {
    config: config::Config,
    renderer: render::Renderer,
    term: term::Term,
    parser: vte::Parser,
    master: File,
    screen: Option<Screen>,
    mods: ModifiersState,
    wheel: f64,
    held: Option<u8>,                // кнопка, нажатие которой отдано программе
    mouse: (usize, usize),           // клетка под мышью: (колонка, строка экрана)
    anchor: Option<(usize, usize)>,  // где нажали кнопку: (строка, колонка)
    selection: Option<((usize, usize), (usize, usize))>,
}

impl App {
    fn send(&mut self, bytes: &[u8]) {
        let _ = self.master.write_all(bytes);
    }

    fn redraw(&self) {
        if let Some(s) = &self.screen { s.window.request_redraw(); }
    }

    /// Программа просит мышь себе. С зажатым Shift мышь остаётся у терминала.
    fn grabbed(&self) -> bool {
        self.term.mouse_mode != 0 && !self.mods.shift_key()
    }

    /// Сообщает программе о событии мыши в формате xterm.
    fn report(&mut self, mut code: u8, release: bool) {
        if self.mods.alt_key() { code += 8; }
        if self.mods.control_key() { code += 16; }
        let (x, y) = self.mouse;
        let bytes = if self.term.sgr_mouse {
            let end = if release { 'm' } else { 'M' };
            format!("\x1b[<{code};{};{}{end}", x + 1, y + 1).into_bytes()
        } else {
            if release { code |= 3; }
            vec![0x1b, b'[', b'M', 32 + code, 33 + x.min(222) as u8, 33 + y.min(222) as u8]
        };
        self.send(&bytes);
    }

    fn point(&self) -> (usize, usize) {
        (self.term.first_visible() + self.mouse.1, self.mouse.0)
    }

    fn copy(&self, primary: bool) {
        if let Some((a, b)) = self.selection {
            clipboard::copy(self.term.text(a, b), primary);
        }
    }

    fn paste(&mut self, primary: bool) {
        let Some(text) = clipboard::paste(primary) else { return };
        // ESC вырезаем, чтобы вставка не могла подделать конец bracketed paste
        let mut text = text.replace('\x1b', "").replace("\r\n", "\r").replace('\n', "\r");
        if self.term.bracketed_paste {
            text = format!("\x1b[200~{text}\x1b[201~");
        }
        self.term.offset = 0;
        self.send(text.as_bytes());
    }

    fn key(&mut self, event: KeyEvent) {
        // по физической клавише, чтобы работало и в русской раскладке
        if self.mods.control_key() && self.mods.shift_key() {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::KeyC) => return self.copy(false),
                PhysicalKey::Code(KeyCode::KeyV) => return self.paste(false),
                _ => {}
            }
        }
        if self.mods.shift_key() {
            let page = self.term.rows as isize / 2;
            match event.logical_key {
                Key::Named(NamedKey::PageUp) => return self.term.scroll_view(page),
                Key::Named(NamedKey::PageDown) => return self.term.scroll_view(-page),
                _ => {}
            }
        }
        let arrow = |c: char| {
            let prefix = if self.term.app_cursor { "\x1bO" } else { "\x1b[" };
            format!("{prefix}{c}")
        };
        let mut text = match event.logical_key {
            Key::Named(NamedKey::ArrowUp) => arrow('A'),
            Key::Named(NamedKey::ArrowDown) => arrow('B'),
            Key::Named(NamedKey::ArrowRight) => arrow('C'),
            Key::Named(NamedKey::ArrowLeft) => arrow('D'),
            Key::Named(NamedKey::Home) => arrow('H'),
            Key::Named(NamedKey::End) => arrow('F'),
            Key::Named(NamedKey::Delete) => "\x1b[3~".into(),
            Key::Named(NamedKey::PageUp) => "\x1b[5~".into(),
            Key::Named(NamedKey::PageDown) => "\x1b[6~".into(),
            Key::Named(NamedKey::Backspace) => "\x7f".into(),
            Key::Named(NamedKey::Tab) if self.mods.shift_key() => "\x1b[Z".into(),
            _ => event.text_with_all_modifiers().unwrap_or("").to_string(),
        };
        if text.is_empty() { return; }
        if self.mods.alt_key() && !text.starts_with('\x1b') { text.insert(0, '\x1b'); }
        self.term.offset = 0;
        self.selection = None;
        self.send(text.as_bytes());
    }

    fn scroll(&mut self, delta: MouseScrollDelta) {
        self.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y / self.renderer.cell_h as f64,
        };
        let lines = self.wheel.trunc() as isize;
        self.wheel = self.wheel.fract();
        if self.grabbed() {
            let code = if lines > 0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs().div_ceil(3) { self.report(code, false); }
        } else if self.term.alt {
            // в less и vim истории нет, поэтому шлём стрелки
            let arrow: &[u8] = match (lines > 0, self.term.app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            for _ in 0..lines.unsigned_abs() { self.send(arrow); }
        } else {
            self.term.scroll_view(lines);
        }
    }

    fn paint(&mut self) {
        let Some(screen) = &mut self.screen else { return };
        let size = screen.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if screen.surface.resize(w, h).is_err() { return; }
        let Ok(mut buf) = screen.surface.buffer_mut() else { return };
        let (w, h) = (size.width as usize, size.height as usize);
        self.renderer.draw(&self.term, &mut buf, w, h, self.config.background, self.selection);
        let _ = buf.present();
    }
}

impl ApplicationHandler<Msg> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.screen.is_some() { return; }
        let window = Rc::new(
            el.create_window(Window::default_attributes().with_title("st-rs"))
                .expect("не удалось создать окно"),
        );
        let context = softbuffer::Context::new(window.clone()).expect("softbuffer");
        let surface = softbuffer::Surface::new(&context, window.clone()).expect("softbuffer");
        self.screen = Some(Screen { window, surface });
    }

    fn user_event(&mut self, el: &ActiveEventLoop, msg: Msg) {
        match msg {
            Msg::Output(data) => {
                for byte in data { self.parser.advance(&mut self.term, byte); }
                let reply = std::mem::take(&mut self.term.reply);
                self.send(&reply);
                if let (Some(title), Some(s)) = (self.term.title.take(), &self.screen) {
                    s.window.set_title(&title);
                }
                self.redraw();
            }
            Msg::Exit => el.exit(),
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                let cols = (size.width as usize / self.renderer.cell_w).max(2);
                let rows = (size.height as usize / self.renderer.cell_h).max(1);
                self.selection = None;
                self.term.resize(cols, rows);
                pty::resize(&self.master, cols, rows);
                self.redraw();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(event);
                self.redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.scroll(delta);
                self.redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let x = (position.x.max(0.0) as usize / self.renderer.cell_w).min(self.term.cols - 1);
                let y = (position.y.max(0.0) as usize / self.renderer.cell_h).min(self.term.rows - 1);
                let moved = self.mouse != (x, y);
                self.mouse = (x, y);
                let mode = self.term.mouse_mode;
                if moved && self.anchor.is_none() && self.grabbed()
                    && (mode == 1003 || (mode == 1002 && self.held.is_some()))
                {
                    self.report(self.held.unwrap_or(3) + 32, false);
                }
                if let Some(a) = self.anchor {
                    let b = self.point();
                    if a != b || self.selection.is_some() {
                        self.selection = Some((a.min(b), a.max(b)));
                        self.redraw();
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let code = match button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    _ => return,
                };
                let pressed = state == ElementState::Pressed;
                if (pressed && self.grabbed()) || (!pressed && self.held == Some(code)) {
                    self.held = pressed.then_some(code);
                    self.selection = None;
                    self.report(code, !pressed);
                    return self.redraw();
                }
                match (button, state) {
                    (MouseButton::Left, ElementState::Pressed) => {
                        self.selection = None;
                        self.anchor = Some(self.point());
                    }
                    (MouseButton::Left, ElementState::Released) => {
                        self.anchor = None;
                        self.copy(true);  // для средней кнопки
                        self.copy(false); // сразу и в обычный буфер
                    }
                    (MouseButton::Middle, ElementState::Pressed) => self.paste(true),
                    _ => {}
                }
                self.redraw();
            }
            WindowEvent::RedrawRequested => self.paint(),
            _ => {}
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = config::Config::load()?;
    let shell = config.shell.clone()
        .or_else(|| env::var("SHELL").ok())
        .unwrap_or_else(|| "/bin/sh".to_string());
    let renderer = render::Renderer::new(&config.font, config.font_size)?;
    let size = libc::winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 };
    let (master, mut child) = pty::spawn(&shell, &config.term, size)?;

    let event_loop = EventLoop::<Msg>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut reader = master.try_clone()?;
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            if proxy.send_event(Msg::Output(buf[..n].to_vec())).is_err() { return; }
        }
        let _ = proxy.send_event(Msg::Exit);
    });

    let mut app = App {
        term: term::Term::new(80, 24, config.foreground, config.background),
        parser: vte::Parser::new(),
        config, renderer, master,
        screen: None,
        mods: ModifiersState::empty(),
        wheel: 0.0,
        held: None,
        mouse: (0, 0),
        anchor: None,
        selection: None,
    };
    event_loop.run_app(&mut app)?;
    drop(app); // закрываем PTY, shell получает SIGHUP
    let _ = child.try_wait();
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("st-rs: {e}");
        std::process::exit(1);
    }
}
