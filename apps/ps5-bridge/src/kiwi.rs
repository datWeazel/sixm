//! KiwiRP's own text menus (client/sans_page.luau) on the PS5. They were made when the PS5 could not take a city's car, and
//! leave its car screens to the web page the PS5 cannot draw; now it can, so they run as on a PC without the page, at once,
//! with the missing screens added (kiwi_ps5.luau). Their server still hears that this is a PS5 from the name, and decides
//! everything. A version of theirs that reads otherwise is left as it is.

const SCREENS: &str = include_str!("kiwi_ps5.luau");
const BEFORE: &str = "\nE.atelier = ";
/// (theirs, ours)
const WORDS: [(&str, &str); 3] = [
    ("\nlocal CONSOLE = console()\n", "\nlocal CONSOLE = false\n"),
    ("\tif CONSOLE then return dire(croix) end\n", "\tif true then return dire(croix) end\n"), // the pad's button, not the keyboard's
    ("if actif then avertir(\"Le menu Kiwi n'a pas pu", "if false then avertir(\"Le menu Kiwi n'a pas pu"), // "restart your PC"
];

/// Their source with ours in it, or None: not theirs, or not as we know it.
pub fn adapt(resource: &str, path: &str, src: &str) -> Option<String> {
    if resource != "kiwi" || !path.ends_with("sans_page.luau") { return None; }
    let once = |w: &str| src.matches(w).count() == 1;
    if !once(BEFORE) || !WORDS.iter().all(|w| once(w.0)) || !src.contains("function Kiwi_sans_page()") { return None; }
    let mut s = src.replace(BEFORE, &format!("\n{SCREENS}{BEFORE}"));
    for (a, b) in WORDS { s = s.replace(a, b); }
    // once the other scripts have loaded, as they do it for their console
    s.push_str("\nset_timeout(400, function() Kiwi_sans_page() end)\n");
    Some(s)
}
