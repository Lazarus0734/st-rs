//! Рисуем сетку в буфер пикселей.
use crate::term::Term;
use fontdue::{Font, FontSettings, Metrics};
use std::collections::HashMap;
use std::process::Command;

pub struct Renderer {
    font: Font,
    size: f32,
    pub cell_w: usize,
    pub cell_h: usize,
    ascent: i32,
    cache: HashMap<char, (Metrics, Vec<u8>)>,
}

impl Renderer {
    pub fn new(name: &str, size: f32) -> Result<Renderer, String> {
        // fontconfig сам найдёт файл шрифта по имени
        let out = Command::new("fc-match")
            .args(["-f", "%{file}", name])
            .output()
            .map_err(|e| format!("fc-match: {e}"))?;
        let path = String::from_utf8_lossy(&out.stdout).into_owned();
        let data = std::fs::read(&path).map_err(|e| format!("шрифт {path}: {e}"))?;
        let font = Font::from_bytes(data, FontSettings::default())?;
        let line = font.horizontal_line_metrics(size).ok_or("плохой шрифт")?;
        Ok(Renderer {
            cell_w: (font.metrics('M', size).advance_width.ceil() as usize).max(1),
            cell_h: (line.new_line_size.ceil() as usize).max(1),
            ascent: line.ascent.ceil() as i32,
            font, size,
            cache: HashMap::new(),
        })
    }

    pub fn draw(&mut self, term: &Term, buf: &mut [u32], w: usize, h: usize, bg: u32,
                sel: Option<((usize, usize), (usize, usize))>) {
        buf.fill(bg);
        for y in 0..term.rows {
            for (x, cell) in term.visible(y).iter().take(term.cols).enumerate() {
                let cursor = term.show_cursor && term.offset == 0
                    && y == term.cy && x == term.cx.min(term.cols - 1);
                let pos = (term.first_visible() + y, x);
                let selected = sel.is_some_and(|(a, b)| pos >= a && pos <= b);
                let (fg, back) = if cursor { (cell.bg, 0xcccccc) }
                    else if selected { (cell.bg, cell.fg) }
                    else { (cell.fg, cell.bg) };
                let (px, py) = (x * self.cell_w, y * self.cell_h);
                for row in py..(py + self.cell_h).min(h) {
                    let end = (px + self.cell_w).min(w);
                    buf[row * w + px.min(end)..row * w + end].fill(back);
                }
                if cell.c == ' ' { continue; }
                let (font, size) = (&self.font, self.size);
                let (m, bitmap) = self.cache.entry(cell.c)
                    .or_insert_with(|| font.rasterize(cell.c, size));
                let left = px as i32 + m.xmin;
                let top = py as i32 + self.ascent - m.height as i32 - m.ymin;
                for (i, &a) in bitmap.iter().enumerate() {
                    let gx = left + (i % m.width) as i32;
                    let gy = top + (i / m.width) as i32;
                    if a == 0 || gx < 0 || gy < 0 || gx >= w as i32 || gy >= h as i32 { continue; }
                    let dst = &mut buf[gy as usize * w + gx as usize];
                    *dst = blend(*dst, fg, a as u32);
                }
            }
        }
    }
}

fn blend(back: u32, front: u32, a: u32) -> u32 {
    let mix = |s: u32| (((front >> s & 255) * a + (back >> s & 255) * (255 - a)) / 255) << s;
    mix(16) | mix(8) | mix(0)
}
