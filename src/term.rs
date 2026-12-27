//! "Мозг" терминала: сетка символов, курсор и история. Про окна ничего не знает.
use std::collections::VecDeque;
use std::mem::{replace, swap, take};
use vte::{Params, Perform};

const HISTORY: usize = 5000;

#[derive(Clone, Copy)]
pub struct Cell { pub c: char, pub fg: u32, pub bg: u32, pub wrap: bool }
pub type Line = Vec<Cell>;

pub struct Term {
    pub cols: usize,
    pub rows: usize,
    pub lines: Vec<Line>,
    pub history: VecDeque<Line>,
    pub offset: usize, // на сколько строк отлистали назад
    pub cx: usize,
    pub cy: usize,
    pub show_cursor: bool,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub mouse_mode: u16, // 0 (выкл), 1000, 1002 или 1003
    pub sgr_mouse: bool,
    pub title: Option<String>,
    pub alt: bool,
    pub reply: Vec<u8>, // ответы программам
    saved_lines: Vec<Line>,
    saved_cursor: (usize, usize),
    top: usize,
    bottom: usize,
    def_fg: u32,
    def_bg: u32,
    fg: u32,
    bg: u32,
    reverse: bool,
}

/// 256 цветов xterm, первые 16 как в config.def.h
fn color(n: u16) -> u32 {
    const BASE: [u32; 16] = [
        0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
        0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
    ];
    let n = n.min(255) as u32;
    match n {
        0..=15 => BASE[n as usize],
        16..=231 => {
            let v = |x: u32| if x == 0 { 0 } else { 55 + 40 * x };
            let i = n - 16;
            v(i / 36) << 16 | v(i / 6 % 6) << 8 | v(i % 6)
        }
        _ => (8 + 10 * (n - 232)) * 0x010101,
    }
}

/// Склеивает перенесённые строки обратно и режет их под новую ширину.
/// Курсор задан и возвращается как (колонка, номер строки).
fn reflow(mut old: Vec<Line>, cursor: (usize, usize), cols: usize, blank: Cell)
    -> (Vec<Line>, (usize, usize))
{
    let empty = |c: &Cell| c.c == ' ' && c.bg == blank.bg;
    // пустые строки под курсором не нужны
    while old.len() > cursor.1 + 1 && old.last().is_some_and(|l| l.iter().all(empty)) {
        old.pop();
    }

    let mut out: Vec<Line> = Vec::new();
    let mut new_cursor = (0, 0);
    let mut text: Line = Vec::new(); // одна логическая строка целиком
    let mut at = None; // где в ней стоит курсор
    let last = old.len().saturating_sub(1);
    for (i, mut line) in old.into_iter().enumerate() {
        if i == cursor.1 { at = Some(text.len() + cursor.0); }
        let wrapped = line.last().is_some_and(|c| c.wrap);
        if let Some(c) = line.last_mut() { c.wrap = false; }
        text.append(&mut line);
        if wrapped && i != last { continue; }

        while text.len() > at.unwrap_or(0) && text.last().is_some_and(empty) { text.pop(); }
        let mut count = text.len().div_ceil(cols).max(1);
        if let Some(p) = at.take() {
            // курсор сразу за последним символом полной строки остаётся на ней
            let row = if p > 0 && p % cols == 0 && p == text.len() { p / cols - 1 } else { p / cols };
            new_cursor = (p - row * cols, out.len() + row);
            count = count.max(row + 1);
        }
        text.resize(count * cols, blank);
        for (n, chunk) in text.chunks(cols).enumerate() {
            let mut row = chunk.to_vec();
            row[cols - 1].wrap = n + 1 < count;
            out.push(row);
        }
        text.clear();
    }
    (out, new_cursor)
}

impl Term {
    pub fn new(cols: usize, rows: usize, fg: u32, bg: u32) -> Term {
        let blank = vec![Cell { c: ' ', fg, bg, wrap: false }; cols];
        Term {
            cols, rows,
            lines: vec![blank; rows],
            history: VecDeque::new(),
            offset: 0, cx: 0, cy: 0,
            show_cursor: true, app_cursor: false, alt: false,
            bracketed_paste: false, title: None,
            mouse_mode: 0, sgr_mouse: false,
            reply: Vec::new(),
            saved_lines: Vec::new(),
            saved_cursor: (0, 0),
            top: 0, bottom: rows - 1,
            def_fg: fg, def_bg: bg, fg, bg,
            reverse: false,
        }
    }

    fn blank(&self) -> Cell { Cell { c: ' ', fg: self.fg, bg: self.bg, wrap: false } }

    /// Строка по номеру в общем счёте: сначала история, потом экран.
    pub fn line(&self, i: usize) -> Option<&Line> {
        self.history.get(i).or_else(|| self.lines.get(i - self.history.len()))
    }

    /// Номер (в общем счёте) верхней видимой строки.
    pub fn first_visible(&self) -> usize { self.history.len() - self.offset }

    /// Текст от точки a до точки b включительно, точка = (строка, колонка).
    pub fn text(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let mut out = String::new();
        for i in a.0..=b.0 {
            let Some(line) = self.line(i) else { break };
            let from = if i == a.0 { a.1 } else { 0 };
            let to = if i == b.0 { (b.1 + 1).min(line.len()) } else { line.len() };
            let part: String = line[from.min(to)..to].iter().map(|c| c.c).collect();
            if line.last().is_some_and(|c| c.wrap) {
                out.push_str(&part);
            } else {
                out.push_str(part.trim_end());
                if i < b.0 { out.push('\n'); }
            }
        }
        out
    }

    /// Строка y так, как она видна с учётом прокрутки.
    pub fn visible(&self, y: usize) -> &Line {
        let i = self.history.len() - self.offset + y;
        if i < self.history.len() { &self.history[i] } else { &self.lines[i - self.history.len()] }
    }

    pub fn scroll_view(&mut self, delta: isize) {
        self.offset = self.offset.saturating_add_signed(delta).min(self.history.len());
    }

    fn remember(&mut self, line: Line) {
        if self.alt { return; }
        self.history.push_back(line);
        if self.offset > 0 { self.offset += 1; } // вид не уезжает при новом выводе
        if self.history.len() > HISTORY { self.history.pop_front(); }
        self.offset = self.offset.min(self.history.len());
    }

    fn scroll_up(&mut self, from: usize, n: usize) {
        for _ in 0..n.min(self.bottom + 1 - from) {
            let line = self.lines.remove(from);
            self.lines.insert(self.bottom, vec![self.blank(); self.cols]);
            if from == 0 { self.remember(line); }
        }
    }

    fn scroll_down(&mut self, from: usize, n: usize) {
        for _ in 0..n.min(self.bottom + 1 - from) {
            self.lines.remove(self.bottom);
            self.lines.insert(from, vec![self.blank(); self.cols]);
        }
    }

    fn newline(&mut self) {
        if self.cy == self.bottom { self.scroll_up(self.top, 1); }
        else if self.cy + 1 < self.rows { self.cy += 1; }
    }

    fn goto(&mut self, x: usize, y: usize) {
        self.cx = x.min(self.cols - 1);
        self.cy = y.min(self.rows - 1);
    }

    fn erase(&mut self, y: usize, from: usize, to: usize) {
        let blank = self.blank();
        let to = to.min(self.cols);
        self.lines[y][from.min(to)..to].fill(blank);
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if (cols, rows) == (self.cols, self.rows) { return; }
        let blank = Cell { c: ' ', fg: self.def_fg, bg: self.def_bg, wrap: false };

        // в alt-режиме обычный экран отложен в saved_lines, переносим именно его
        let (main, cursor) = if self.alt {
            (take(&mut self.saved_lines), self.saved_cursor)
        } else {
            (take(&mut self.lines), (self.cx, self.cy))
        };
        let mut all: Vec<Line> = self.history.drain(..).collect();
        let cursor = (cursor.0, all.len() + cursor.1);
        all.extend(main);

        let (mut out, (x, y)) = reflow(all, cursor, cols, blank);
        // экран это последние rows строк, но курсор обязан на него попасть
        let start = out.len().saturating_sub(rows).min(y);
        let mut screen = out.split_off(start);
        screen.resize(rows, vec![blank; cols]);
        out.drain(..out.len().saturating_sub(HISTORY));
        self.history = out.into();
        self.offset = 0;

        if self.alt {
            self.saved_lines = screen;
            self.saved_cursor = (x.min(cols - 1), y - start);
            // vim, less и прочие сами перерисуются после ресайза
            self.lines.resize(rows, Vec::new());
            for line in &mut self.lines { line.resize(cols, blank); }
        } else {
            self.lines = screen;
            self.cx = x;
            self.cy = y - start;
        }
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
        self.cy = self.cy.min(rows - 1);
    }

    fn set_alt(&mut self, on: bool) {
        if on == self.alt { return; }
        if on {
            self.saved_cursor = (self.cx, self.cy);
            let empty = vec![vec![self.blank(); self.cols]; self.rows];
            self.saved_lines = replace(&mut self.lines, empty);
            self.alt = true;
            self.offset = 0;
        } else {
            swap(&mut self.lines, &mut self.saved_lines);
            self.alt = false;
            self.goto(self.saved_cursor.0, self.saved_cursor.1);
        }
    }

    fn sgr(&mut self, params: &Params) {
        let p: Vec<u16> = params.iter().flatten().copied().collect();
        let mut it = p.into_iter();
        while let Some(n) = it.next() {
            match n {
                0 => { self.fg = self.def_fg; self.bg = self.def_bg; self.reverse = false; }
                7 => self.reverse = true,
                27 => self.reverse = false,
                30..=37 => self.fg = color(n - 30),
                40..=47 => self.bg = color(n - 40),
                90..=97 => self.fg = color(n - 90 + 8),
                100..=107 => self.bg = color(n - 100 + 8),
                39 => self.fg = self.def_fg,
                49 => self.bg = self.def_bg,
                38 | 48 => {
                    let c = match it.next() {
                        Some(5) => it.next().map(color),
                        Some(2) => {
                            let mut v = || it.next().unwrap_or(0).min(255) as u32;
                            Some(v() << 16 | v() << 8 | v())
                        }
                        _ => None,
                    };
                    if let Some(c) = c {
                        if n == 38 { self.fg = c } else { self.bg = c }
                    }
                }
                _ => {}
            }
        }
    }
}

impl Perform for Term {
    fn print(&mut self, c: char) {
        if self.cx >= self.cols {
            self.lines[self.cy][self.cols - 1].wrap = true; // перенос, а не Enter
            self.cx = 0;
            self.newline();
        }
        let (fg, bg) = if self.reverse { (self.bg, self.fg) } else { (self.fg, self.bg) };
        self.lines[self.cy][self.cx] = Cell { c, fg, bg, wrap: false };
        self.cx += 1;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | 0x0b | 0x0c => self.newline(),
            b'\r' => self.cx = 0,
            0x08 => self.cx = self.cx.min(self.cols - 1).saturating_sub(1),
            b'\t' => self.cx = ((self.cx / 8 + 1) * 8).min(self.cols - 1),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], _ignore: bool, action: char) {
        let arg = |i: usize| params.iter().nth(i).map_or(0, |p| p[0] as usize);
        let n = arg(0).max(1);
        let (x, y) = (self.cx.min(self.cols - 1), self.cy);
        if inter == b"?" {
            let on = action == 'h';
            if action == 'h' || action == 'l' {
                for p in params.iter() {
                    match p[0] {
                        1 => self.app_cursor = on,
                        2004 => self.bracketed_paste = on,
                        1000 | 1002 | 1003 => self.mouse_mode = if on { p[0] } else { 0 },
                        1006 => self.sgr_mouse = on,
                        25 => self.show_cursor = on,
                        47 | 1047 | 1049 => self.set_alt(on),
                        _ => {}
                    }
                }
            }
            return;
        }
        if !inter.is_empty() { return; }
        match action {
            'A' => self.goto(x, y.saturating_sub(n)),
            'B' => self.goto(x, y + n),
            'C' => self.goto(x + n, y),
            'D' => self.goto(x.saturating_sub(n), y),
            'E' => self.goto(0, y + n),
            'F' => self.goto(0, y.saturating_sub(n)),
            'G' => self.goto(n - 1, y),
            'd' => self.goto(x, n - 1),
            'H' | 'f' => self.goto(arg(1).max(1) - 1, n - 1),
            'J' => {
                let (first, last) = match arg(0) {
                    0 => { self.erase(y, x, self.cols); (y + 1, self.rows) }
                    1 => { self.erase(y, 0, x + 1); (0, y) }
                    2 => (0, self.rows),
                    3 => { self.history.clear(); self.offset = 0; (0, 0) }
                    _ => (0, 0),
                };
                for row in first..last { self.erase(row, 0, self.cols); }
            }
            'K' => match arg(0) {
                0 => self.erase(y, x, self.cols),
                1 => self.erase(y, 0, x + 1),
                2 => self.erase(y, 0, self.cols),
                _ => {}
            },
            'X' => self.erase(y, x, x + n),
            '@' => for _ in 0..n.min(self.cols - x) {
                let blank = self.blank();
                self.lines[y].insert(x, blank);
                self.lines[y].pop();
            },
            'P' => for _ in 0..n.min(self.cols - x) {
                self.lines[y].remove(x);
                let blank = self.blank();
                self.lines[y].push(blank);
            },
            'L' if y >= self.top && y <= self.bottom => self.scroll_down(y, n),
            'M' if y >= self.top && y <= self.bottom => {
                // удалённые строки не должны попадать в историю
                for _ in 0..n.min(self.bottom + 1 - y) {
                    self.lines.remove(y);
                    self.lines.insert(self.bottom, vec![self.blank(); self.cols]);
                }
            }
            'S' => self.scroll_up(self.top, n),
            'T' => self.scroll_down(self.top, n),
            'r' => {
                let bottom = if arg(1) == 0 { self.rows } else { arg(1).min(self.rows) };
                if n < bottom {
                    self.top = n - 1;
                    self.bottom = bottom - 1;
                    self.goto(0, 0);
                }
            }
            'm' => self.sgr(params),
            // fish при запуске спрашивает, кто мы, и ждёт ответа
            'c' => self.reply.extend_from_slice(b"\x1b[?6c"),
            'n' if arg(0) == 6 => {
                self.reply.extend(format!("\x1b[{};{}R", y + 1, x + 1).bytes())
            }
            _ => {}
        }
    }

    // программы задают заголовок окна через OSC 0 или 2
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell: bool) {
        if let [b"0" | b"2", title, ..] = params {
            self.title = Some(String::from_utf8_lossy(title).into_owned());
        }
    }

    fn esc_dispatch(&mut self, inter: &[u8], _ignore: bool, byte: u8) {
        if !inter.is_empty() { return; }
        match byte {
            b'7' => self.saved_cursor = (self.cx, self.cy),
            b'8' => self.goto(self.saved_cursor.0, self.saved_cursor.1),
            b'M' if self.cy == self.top => self.scroll_down(self.top, 1),
            b'M' => self.cy = self.cy.saturating_sub(1),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(t: &mut Term, s: &str) {
        let mut parser = vte::Parser::new();
        for b in s.bytes() { parser.advance(t, b); }
    }

    #[test]
    fn resize_keeps_text() {
        let mut t = Term::new(10, 4, 7, 0);
        feed(&mut t, "abcdefghijklmno\r\n$ ");
        t.resize(4, 4);
        t.resize(20, 4);
        assert_eq!(t.text((0, 0), (1, 19)), "abcdefghijklmno\n$");
        assert_eq!((t.cx, t.cy), (2, 1));
    }

    #[test]
    fn scrolls_into_history() {
        let mut t = Term::new(10, 2, 7, 0);
        feed(&mut t, "one\r\ntwo\r\nthree");
        assert_eq!(t.history.len(), 1);
        t.scroll_view(100);
        assert_eq!(t.visible(0)[0].c, 'o');
    }
}
