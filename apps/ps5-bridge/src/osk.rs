//! The bridge's own keyboard (M15b76): the PS5's (sceImeDialog) stops the game while it is up, this one is a panel like any
//! other, so the world goes on. The pad is the keyboard's while a text box is open; what was typed goes to the box at the end,
//! as the PS5's does. The idea of a keyboard on the HUD is PNUT's. `--ps5-keyboard` gives the PS5's back.
//! Buttons as on the PS5's: Square deletes, Triangle is a space, L2 capitals, R2 is done, Circle gives up; L1 other signs.

use crate::host::{Panel, Row, Tone, pad};
use std::time::{Duration, Instant};

const PAGES: [[&str; 4]; 3] = [
    ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm,.-"],
    ["1234567890", "!?@#$%&*()", "+-=/\\_:;\"'", "<>[]{}|~^€"],
    ["àáâãäåæçèé", "êëìíîïñòóô", "õöøùúûüýÿß", "œšžğışćčđł"],
];
const WORDS: [(&str, u16); 5] = [("Shift", 1), ("More", 9), ("Space", 16), ("Delete", 24), ("Done", 33)];
const COLS: u16 = 42;
const MOST: usize = 120;
const FIRST: Duration = Duration::from_millis(380);
const NEXT: Duration = Duration::from_millis(90);
const REPEAT: u32 = pad::UP | pad::DOWN | pad::LEFT | pad::RIGHT | pad::SQUARE;

#[derive(Debug, PartialEq)]
pub enum End { Done(String), Gone }

pub struct Osk { title: String, text: String, page: usize, shift: bool, row: usize, col: usize, held: Option<(u32, Instant)> }

impl Osk {
    pub fn new(title: &str) -> Self {
        Osk { title: if title.is_empty() { "Say".into() } else { title.chars().take(COLS as usize - 4).collect() }, text: String::new(), page: 0, shift: false, row: 1, col: 0, held: None }
    }
    fn letter(&self, c: char) -> char { if self.shift && c != 'ß' && c != 'ı' { c.to_uppercase().next().unwrap_or(c) } else { c } }
    fn add(&mut self, c: char) {
        if self.text.chars().count() < MOST { self.text.push(c); }
        self.shift = false;
    }
    fn go(&mut self, b: u32) {
        let (was, rows) = (self.row, PAGES[0].len() + 1);
        match b {
            pad::UP => self.row = (self.row + rows - 1) % rows,
            pad::DOWN => self.row = (self.row + 1) % rows,
            pad::LEFT | pad::RIGHT => { let n = if self.row == rows - 1 { WORDS.len() } else { 10 }; self.col = (self.col + if b == pad::LEFT { n - 1 } else { 1 }) % n; }
            _ => { self.text.pop(); }
        }
        // the words are two keys wide
        if was != rows - 1 && self.row == rows - 1 { self.col /= 2; } else if was == rows - 1 && self.row != rows - 1 { self.col *= 2; }
    }
    /// This tick's pad. Some: it is over.
    pub fn press(&mut self, pressed: u32, down: u32, now: Instant) -> Option<End> {
        for b in [pad::UP, pad::DOWN, pad::LEFT, pad::RIGHT, pad::SQUARE] { if pressed & b != 0 { self.go(b); self.held = Some((b, now + FIRST)); } }
        if let Some((b, at)) = self.held {
            if down & REPEAT != b { if pressed & b == 0 { self.held = None; } } else if now >= at { self.go(b); self.held = Some((b, now + NEXT)); }
        }
        if pressed & pad::L2 != 0 { self.shift = !self.shift; }
        if pressed & pad::L1 != 0 { self.page = (self.page + 1) % PAGES.len(); }
        if pressed & pad::TRIANGLE != 0 { self.add(' '); }
        let mut done = pressed & pad::R2 != 0;
        if pressed & pad::CROSS != 0 {
            match (PAGES[self.page].get(self.row), self.col) {
                (Some(keys), c) => if let Some(c) = keys.chars().nth(c) { let c = self.letter(c); self.add(c); },
                (None, 0) => self.shift = !self.shift,
                (None, 1) => self.page = (self.page + 1) % PAGES.len(),
                (None, 2) => self.add(' '),
                (None, 3) => { self.text.pop(); }
                (None, _) => done = true,
            }
        }
        if pressed & pad::CIRCLE != 0 { return Some(End::Gone); }
        done.then(|| End::Done(self.text.trim().to_owned()))
    }
    pub fn draw(&self) -> Panel {
        let line = |band: u8, t: String, tone: u8| Row { band, spans: vec![(1, t, Tone::Named(tone))] };
        // the end of a long text
        let n = self.text.chars().count();
        let shown: String = self.text.chars().skip(n.saturating_sub(36)).collect();
        let mut rows = vec![line(1, self.title.clone(), 1), line(0, format!("{}{shown}_", if n > 36 { ".." } else { "" }), 3), Row { band: 3, spans: vec![] }];
        let chosen = |r: usize| if r == self.row { 8 + self.col as u8 } else { 0 };
        for (r, keys) in PAGES[self.page].iter().enumerate() {
            rows.push(Row { band: chosen(r), spans: keys.chars().enumerate().map(|(i, c)| (1 + 4 * i as u16, self.letter(c).to_string(), Tone::Named(0))).collect() });
        }
        rows.push(Row { band: chosen(4), spans: WORDS.iter().enumerate().map(|(i, w)| (w.1, w.0.to_owned(), Tone::Named(if i == 0 && self.shift { 4 } else { 3 }))).collect() });
        rows.push(Row { band: 3, spans: vec![] });
        rows.push(line(0, "Square: delete   Triangle: space   L2: shift".into(), 2));
        rows.push(line(0, "R2: done   L1: more signs   Circle: cancel".into(), 2));
        Panel { columns: COLS, rows, look: Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typing_a_name() {
        let mut k = Osk::new("Last name");
        let t = Instant::now();
        let mut go = |k: &mut Osk, b: &[u32]| { let mut e = None; for b in b { e = k.press(*b, 0, t); } e };
        use pad::*;
        go(&mut k, &[L2, RIGHT, CROSS, DOWN, LEFT, CROSS]); // W, a
        assert_eq!((k.text.as_str(), k.shift), ("Wa", false));
        go(&mut k, &[TRIANGLE, SQUARE, L1, L1, CROSS]); // accents: õ under a
        assert_eq!(k.text, "Waõ");
        let p = k.draw();
        assert_eq!((p.rows.len(), p.rows[5].band, p.rows[0].spans[0].1.as_str()), (11, 8, "Last name"));
        assert!(p.rows.iter().all(|r| r.spans.len() <= 11) && p.rows[1].spans[0].1 == "Waõ_");
        go(&mut k, &[DOWN, DOWN]);
        assert_eq!(k.row, 4);
        go(&mut k, &[RIGHT, RIGHT, RIGHT, CROSS]);
        assert_eq!(k.text, "Wa");
        assert_eq!(go(&mut k, &[RIGHT, CROSS]), Some(End::Done("Wa".into())));
        assert_eq!(go(&mut k, &[CIRCLE]), Some(End::Gone));
        for _ in 0..200 { k.add('x'); }
        assert_eq!(k.text.chars().count(), MOST);
    }
    #[test]
    fn a_held_button_repeats() {
        let (mut k, t) = (Osk::new(""), Instant::now());
        k.text = "abcdef".into();
        k.press(pad::SQUARE, pad::SQUARE, t);
        for ms in [100, 370, 390, 400, 490] { k.press(0, pad::SQUARE, t + Duration::from_millis(ms)); }
        assert_eq!(k.text, "abc");
        k.press(0, 0, t + Duration::from_millis(600)); k.press(0, pad::SQUARE, t + Duration::from_secs(2));
        assert_eq!(k.text, "abc");
    }
}
