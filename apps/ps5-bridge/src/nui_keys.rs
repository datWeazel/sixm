//! M15b65: which data fields each of a page's callbacks reads (`RegisterNUICallback("buy", function(d) ... d.slot ...)`),
//! found in the resource's own scripts without running them. The pad menu (nui_menu.rs) uses it to send a callback
//! everything it needs, or not to offer it. One pass over the text plus a fixed budget, so a hostile or huge script
//! can't hold the bridge up: what wasn't worked out is simply "unknown".

use std::collections::{BTreeMap, BTreeSet};

/// More script than this isn't read: every callback stays unknown.
const MAX_TEXT: usize = 2 << 20;
/// Tokens looked at over all bodies and wrappers.
const BUDGET: usize = 3_000_000;
const MAX_KEYS: usize = 24;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Key {
    /// Read without a fallback (`d.x or 1`, `if d.x then` are optional).
    pub need: bool,
    /// Its own fields are read (`d.item.name`): the whole row belongs there.
    pub table: bool,
}

/// One callback's fields. `whole`: the table itself goes somewhere we can't follow, so the list may be short.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    pub keys: BTreeMap<String, Key>,
    pub whole: bool,
}

/// Every callback with a literal name; `other`: the handler of callbacks registered under a computed name, if there is
/// just one such place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    by_name: BTreeMap<String, Keys>,
    other: Option<Keys>,
}

impl Scan {
    /// None: not worked out.
    pub fn get(&self, name: &str) -> Option<&Keys> { self.by_name.get(name).or(self.other.as_ref()).filter(|k| !k.whole) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok<'a> { Id(&'a str), Str(&'a str), Num, P(u8), End }

fn tokens<'a>(s: &'a str, out: &mut Vec<Tok<'a>>) {
    let b = s.as_bytes();
    // `[[`, `[=[` at i: the index after the matching close, and where its text starts
    let long = |i: usize| -> Option<(usize, usize, usize)> {
        let mut k = i + 1;
        while b.get(k) == Some(&b'=') { k += 1; }
        if b.get(k) != Some(&b'[') { return None; }
        let level = k - i - 1;
        let mut j = k + 1;
        while j < b.len() {
            if b[j] == b']' {
                let mut e = j + 1;
                while b.get(e) == Some(&b'=') { e += 1; }
                if e - j - 1 == level && b.get(e) == Some(&b']') { return Some((e + 1, k + 1, j)); }
                j = e;
            } else { j += 1; }
        }
        Some((b.len(), k + 1, b.len()))
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i += 2;
                if b.get(i) == Some(&b'[') { if let Some((e, _, _)) = long(i) { i = e; continue; } }
                while i < b.len() && b[i] != b'\n' { i += 1; }
            }
            b'"' | b'\'' | b'`' => {
                let from = i + 1;
                i += 1;
                while i < b.len() && b[i] != c && (c == b'`' || b[i] != b'\n') { i += if b[i] == b'\\' { 2 } else { 1 }; }
                let to = i.min(b.len());
                out.push(Tok::Str(s.get(from..to).unwrap_or("")));
                i += 1;
            }
            b'[' => match long(i) {
                Some((e, f, t)) => { out.push(Tok::Str(s.get(f..t).unwrap_or(""))); i = e; }
                None => { out.push(Tok::P(b'[')); i += 1; }
            },
            _ if c.is_ascii_alphabetic() || c == b'_' => {
                let from = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') { i += 1; }
                out.push(Tok::Id(&s[from..i]));
            }
            _ if c.is_ascii_digit() => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (b[i] == b'.' && b.get(i + 1) != Some(&b'.'))) { i += 1; }
                out.push(Tok::Num);
            }
            _ if c.is_ascii_whitespace() || c >= 128 => i += 1,
            // two-character operators: their first character, marked (so `==` isn't `=`)
            b'.' if b.get(i + 1) == Some(&b'.') => { out.push(Tok::P(b'&')); while b.get(i) == Some(&b'.') { i += 1; } } // `..`, `...`
            b'=' | b'~' | b'<' | b'>' if b.get(i + 1) == Some(&b'=') => { out.push(Tok::P(b'?')); i += 2; }
            _ => { out.push(Tok::P(c)); i += 1; }
        }
    }
    out.push(Tok::End);
}

/// For each `function` token the index of its `end` (0: not found). `if a then b else c` as a value has no `end`.
fn ends(t: &[Tok]) -> Vec<(usize, usize)> {
    #[derive(PartialEq)]
    enum B { Func(usize), Block, IfValue }
    let mut st: Vec<B> = Vec::new();
    let mut out = Vec::new();
    let mut value_next = false; // the last `then`/`else` was a value's
    for (i, k) in t.iter().enumerate() {
        match *k {
            Tok::End => { st.clear(); value_next = false; }
            Tok::Id(w) => {
                let dotted = i > 0 && matches!(t[i - 1], Tok::P(b'.') | Tok::P(b':'));
                let was = std::mem::take(&mut value_next);
                if dotted { continue; }
                match w {
                    "function" => st.push(B::Func(i)),
                    "do" | "repeat" => st.push(B::Block),
                    "if" => {
                        let value = was || match i.checked_sub(1).map(|p| t[p]) {
                            Some(Tok::P(c)) => !matches!(c, b')' | b']' | b'}' | b';'),
                            Some(Tok::Id(p)) => matches!(p, "return" | "and" | "or" | "not"),
                            _ => false,
                        };
                        st.push(if value { B::IfValue } else { B::Block });
                    }
                    "then" => value_next = st.last() == Some(&B::IfValue),
                    "else" => if st.last() == Some(&B::IfValue) { st.pop(); value_next = true; },
                    "end" | "until" => if let Some(B::Func(f)) = st.pop() { out.push((f, i)); },
                    _ => {}
                }
            }
            _ => value_next = false,
        }
    }
    out.sort_unstable();
    out
}

struct Def<'a> { params: Vec<&'a str>, from: usize, to: usize }

struct Src<'a> { t: Vec<Tok<'a>>, ends: Vec<(usize, usize)>, left: usize }

impl<'a> Src<'a> {
    fn at(&self, i: usize) -> Tok<'a> { self.t.get(i).copied().unwrap_or(Tok::End) }

    /// The function whose `function` token is at `f`.
    fn def(&self, f: usize) -> Option<Def<'a>> {
        let to = self.ends[self.ends.binary_search_by_key(&f, |e| e.0).ok()?].1;
        let mut i = f + 1;
        while !matches!(self.at(i), Tok::P(b'(')) { if i >= to || i > f + 8 { return None; } i += 1; }
        let (mut params, mut depth, mut name_next) = (Vec::new(), 1, true);
        while depth > 0 {
            i += 1;
            if i >= to { return None; }
            match self.at(i) {
                Tok::P(b'(' | b'{' | b'[') => depth += 1,
                Tok::P(b')' | b'}' | b']') => depth -= 1,
                Tok::P(b',') if depth == 1 => name_next = true,
                Tok::Id(p) if depth == 1 && name_next => { params.push(p); name_next = false; }
                _ => {}
            }
        }
        Some(Def { params, from: i + 1, to })
    }

    /// The fields of `param` read in `d`, following it into the resource's own functions.
    fn reads(&mut self, d: &Def<'a>, param: &'a str, funcs: &BTreeMap<&'a str, Option<usize>>, depth: u8, out: &mut Keys) {
        let mut names = vec![param];
        let mut i = d.from;
        while i < d.to {
            if self.left == 0 { out.whole = true; return; }
            self.left -= 1;
            let Tok::Id(w) = self.at(i) else { i += 1; continue };
            let prev = if i > d.from { self.at(i - 1) } else { Tok::End };
            if !names.contains(&w) || matches!(prev, Tok::P(b'.') | Tok::P(b':')) { i += 1; continue; }
            let (key, after) = match (self.at(i + 1), self.at(i + 2), self.at(i + 3)) {
                (Tok::P(b'.'), Tok::Id(k), _) => (Some(k), i + 3),
                (Tok::P(b'['), Tok::Str(k), Tok::P(b']')) => (Some(k), i + 4),
                (Tok::P(b'['), ..) => (None, i + 2),
                _ => {
                    // the table itself: a test or a plain second name is harmless, a known function is followed
                    let next = self.at(i + 1);
                    let test = matches!(next, Tok::Id("and" | "or" | "then") | Tok::P(b'?' | b'~'))
                        || matches!(prev, Tok::Id("not"))
                        || (matches!(next, Tok::P(b'=')) && !matches!(prev, Tok::P(b'{' | b',')))
                        || (matches!((prev, next), (Tok::P(b'('), Tok::P(b')'))) && i >= 2 && matches!(self.at(i - 2), Tok::Id("type" | "typeof")));
                    let alias = match (prev, i.checked_sub(3).map(|p| self.at(p)), i.checked_sub(2).map(|p| self.at(p))) {
                        (Tok::P(b'='), Some(Tok::Id("local")), Some(Tok::Id(n))) => Some(n),
                        _ => None,
                    };
                    if let Some(n) = alias { if names.len() < 4 { names.push(n); } else { out.whole = true; } }
                    else if !test && !self.follow(i, d.from, funcs, depth, out) { out.whole = true; }
                    i += 1;
                    continue;
                }
            };
            let Some(key) = key else { out.whole = true; i = after; continue };
            let next = self.at(after);
            let written = matches!(next, Tok::P(b'=')) && !matches!(prev, Tok::P(b'{' | b',' | b'('));
            if !written {
                let optional = matches!(next, Tok::Id("or")) || (matches!(next, Tok::Id("then" | "and")) && !matches!(prev, Tok::Id("not")));
                if out.keys.len() >= MAX_KEYS && !out.keys.contains_key(key) { out.whole = true; return; }
                let e = out.keys.entry(key.chars().take(48).collect()).or_default();
                e.need |= !optional;
                e.table |= matches!(next, Tok::P(b'.' | b'['));
            }
            i = after;
        }
    }

    /// `name(x, d)` with a function of the resource's own: what that reads counts too.
    fn follow(&mut self, i: usize, from: usize, funcs: &BTreeMap<&'a str, Option<usize>>, depth: u8, out: &mut Keys) -> bool {
        if depth == 0 || !matches!(self.at(i + 1), Tok::P(b',' | b')')) { return false; }
        let (mut k, mut nth) = (i, 0);
        while k > from && i - k < 24 {
            k -= 1;
            match self.at(k) {
                Tok::P(b',') => nth += 1,
                Tok::P(b'(') => {
                    let Some(Tok::Id(f)) = k.checked_sub(1).map(|p| self.at(p)) else { return false };
                    if k >= 2 && matches!(self.at(k - 2), Tok::P(b'.' | b':')) { return false; }
                    let Some(Some(d)) = funcs.get(f).map(|d| d.and_then(|f| self.def(f))) else { return false };
                    let Some(&p) = d.params.get(nth) else { return false };
                    self.reads(&d, p, funcs, depth - 1, out);
                    return true;
                }
                Tok::Id(_) | Tok::Str(_) | Tok::Num | Tok::P(b'.') => {}
                _ => return false,
            }
        }
        false
    }
}

fn is_reply(p: &str) -> bool { ["cb", "reply", "respond", "done", "callback", "resolve", "_", "e", "res"].contains(&p) }

pub fn scan<'a>(scripts: impl Iterator<Item = &'a str>) -> Scan {
    let mut src = Src { t: Vec::new(), ends: Vec::new(), left: BUDGET };
    let mut size = 0;
    for s in scripts {
        size += s.len();
        if size > MAX_TEXT { return Scan::default(); }
        tokens(s, &mut src.t);
    }
    src.ends = ends(&src.t);
    // the resource's functions by name (two of one name: which is meant isn't known), and where each starts
    let mut funcs: BTreeMap<&str, Option<usize>> = BTreeMap::new();
    for &(f, _) in &src.ends {
        let name = match (src.at(f + 1), src.at(f + 2)) {
            (Tok::Id(n), Tok::P(b'(')) => Some(n),
            (Tok::P(b'('), _) if f >= 2 => match (src.at(f - 2), src.at(f - 1)) {
                (Tok::Id(n), Tok::P(b'=')) if f < 3 || !matches!(src.at(f - 3), Tok::P(b'.' | b',' | b'{')) => Some(n),
                _ => None,
            },
            _ => None,
        };
        if let Some(n) = name { funcs.entry(n).and_modify(|e| *e = None).or_insert(Some(f)); }
    }
    // what registers a callback: the function itself, and the resource's wrappers that pass their own first argument on
    let mut regs: BTreeSet<&str> = ["RegisterNUICallback", "RegisterNuiCallback"].into();
    for _ in 0..2 {
        let mut more = Vec::new();
        for (n, f) in &funcs {
            let Some(d) = f.and_then(|f| src.def(f)) else { continue };
            let Some(&first) = d.params.first() else { continue };
            for i in d.from..d.to {
                if src.left == 0 { return Scan::default(); }
                src.left -= 1;
                if matches!((src.at(i), src.at(i + 1), src.at(i + 2), src.at(i + 3)), (Tok::Id(r), Tok::P(b'('), Tok::Id(p), Tok::P(b',')) if regs.contains(r) && p == first) { more.push(*n); break; }
            }
        }
        regs.extend(more);
    }
    // the wrappers' own bodies: the registering call in there passes a name on, it isn't a page callback
    let own: Vec<(&str, usize, usize)> = funcs.iter().filter(|(w, _)| regs.contains(*w)).filter_map(|(_, f)| f.and_then(|f| src.def(f))).filter_map(|d| Some((*d.params.first()?, d.from, d.to))).take(16).collect();
    let mut out = Scan::default();
    let mut others = 0;
    for i in 0..src.t.len() {
        let (Tok::Id(r), Tok::P(b'('), name, Tok::P(b',')) = (src.at(i), src.at(i + 1), src.at(i + 2), src.at(i + 3)) else { continue };
        if !regs.contains(r) || matches!(i.checked_sub(1).map(|p| src.at(p)), Some(Tok::Id("function"))) { continue; }
        let direct = matches!(r, "RegisterNUICallback" | "RegisterNuiCallback");
        let def = match src.at(i + 4) {
            Tok::Id("function") => src.def(i + 4),
            Tok::Id(f) if matches!(src.at(i + 5), Tok::P(b')')) => funcs.get(f).copied().flatten().and_then(|f| src.def(f)),
            _ => None,
        };
        let mut k = Keys::default();
        match def {
            Some(d) if direct => if let Some(&p) = d.params.first() { src.reads(&d, p, &funcs, 2, &mut k) },
            Some(d) => for p in d.params.iter().copied().filter(|p| !is_reply(p)).take(3).collect::<Vec<_>>() { src.reads(&d, p, &funcs, 2, &mut k) },
            None => k.whole = true,
        }
        match name {
            Tok::Str(n) => {
                if out.by_name.len() >= 256 { break; }
                // registered twice: the later one counts at run time, but which that is isn't certain
                out.by_name.entry(n.to_owned()).and_modify(|e| e.whole = true).or_insert(k);
            }
            Tok::Id(n) if !own.iter().any(|o| o.0 == n && (o.1..o.2).contains(&i)) => {
                others += 1;
                out.other = (others == 1).then_some(k);
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &str, name: &str) -> Option<Vec<String>> {
        scan([s].into_iter()).get(name).map(|k| k.keys.iter().map(|(n, k)| format!("{n}{}{}", if k.need { "" } else { "?" }, if k.table { "." } else { "" })).collect())
    }
    fn some(v: &[&str]) -> Option<Vec<String>> { Some(v.iter().map(|s| s.to_string()).collect()) }

    #[test]
    fn fields_of_each_callback() {
        let s = r#"
            -- RegisterNUICallback("ghost", function(d) d.boo end)
            local x = if a then 1 elseif b then 2 else if c then 3 else 4
            RegisterNUICallback("buy", function(d, cb)
                if not d then return cb({}) end
                for i = 1, 2 do while false do end repeat local q = 1 until true end
                local n = if d.count then d.count else 1
                net.emit("shop:" .. d.slot, d["shelf"], d.note or "", 'd.fake')
                cb({ ok = true })
            end)
            RegisterNuiCallback("rename", function(data: { id: number, name: string }, cb: any) save(data.id, data.name) end)
            RegisterNUICallback("pass", function(d) net.emit("x", d) end)
            RegisterNUICallback("any", function(d) print(d[k]) end)
            RegisterNUICallback("none", function(_, cb) cb({}) end)
            RegisterNUICallback("deep", function(d) local t = d or {}; sell(t.item.name, t.n) end)
        "#;
        assert_eq!(keys(s, "buy"), some(&["count", "note?", "shelf", "slot"]));
        assert_eq!(keys(s, "rename"), some(&["id", "name"]));
        assert_eq!(keys(s, "deep"), some(&["item.", "n"]));
        assert_eq!(keys(s, "none"), some(&[]));
        for n in ["pass", "any", "ghost", "missing"] { assert_eq!(keys(s, n), None, "{n}"); }
    }

    #[test]
    fn wrappers_and_named_handlers() {
        let s = r#"
            local function route(name, fn)
                RegisterNUICallback(name, function(d, cb) local ok = fn(d or {}) cb({ ok = ok }) end)
            end
            local function hear(what, f) route(what, f) end
            route("use", function(d) net.emit("inv:use", d.slot) end)
            hear("give", function(d) net.emit("inv:give", d.slot, d.count, d.target) end)
            local function drop(d, cb) really(1, d) cb({}) end
            function really(n, what) net.emit("drop", what.slot, n) end
            RegisterNUICallback("drop", drop)
        "#;
        assert_eq!(keys(s, "use"), some(&["slot"]));
        assert_eq!(keys(s, "give"), some(&["count", "slot", "target"]));
        assert_eq!(keys(s, "drop"), some(&["slot"]));
        assert_eq!(keys(s, "else"), None, "a wrapper's own call is no page callback");
        // names from a loop: one handler, so it is known
        let s = "for name, n in pairs({ buy = 1, sell = 2 }) do RegisterNUICallback(name, function(d, cb) take(n, d.id) cb({}) end) end";
        assert_eq!(keys(s, "sell"), some(&["id"]));
    }

    /// What is found in real scripts: `NUI_SCAN=a.luau:b.luau cargo test real_scripts -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_scripts() {
        for f in std::env::var("NUI_SCAN").unwrap_or_default().split(':').filter(|f| !f.is_empty()) {
            let s = scan([std::fs::read_to_string(f).unwrap().as_str()].into_iter());
            println!("== {f}");
            for (n, k) in &s.by_name { println!("  {n} {}{:?}", if k.whole { "UNKNOWN " } else { "" }, k.keys.iter().map(|(n, k)| format!("{n}{}{}", if k.need { "" } else { "?" }, if k.table { "." } else { "" })).collect::<Vec<_>>()); }
            if let Some(o) = &s.other { println!("  (computed name) {o:?}"); }
        }
    }

    #[test]
    fn hostile_scripts_end_quickly() {
        let t = std::time::Instant::now();
        let nest = "RegisterNUICallback('a', function(d) d.x() ".repeat(20_000);
        let _ = scan([nest.as_str()].into_iter());
        let nest = format!("{}{}", "function f(d) RegisterNUICallback(d, function(d) f(d) ".repeat(15_000), "end end ".repeat(15_000));
        let _ = scan([nest.as_str()].into_iter());
        let junk = "[==[ `\\ '\" --[[ ]] if else then end function ( until [[";
        for i in 0..junk.len() { let _ = scan([&junk[i..], "é\\", "\"\\"].into_iter()); }
        let big = "d.x = 1\n".repeat(300_000);
        assert_eq!(scan([big.as_str(), "RegisterNUICallback('a', function(d) end)"].into_iter()), Scan::default(), "too much text: unknown");
        let many: String = (0..100).map(|i| format!("d.k{i} ")).collect();
        assert_eq!(keys(&format!("RegisterNUICallback('a', function(d) {many} end)"), "a"), None);
        assert!(t.elapsed().as_secs() < 8, "{:?}", t.elapsed());
    }
}
