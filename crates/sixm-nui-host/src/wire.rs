use serde_json::Value;
use std::io::{self, Read, Write};
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
pub const MAX_EVENT: usize = 96 * 1024;
/// The shared stage's view in capture events: no page can have this name.
pub const STAGE_VIEW: &str = "#stage";
/// One frame of the pipe, up to `limit` bytes (read by the helper).
#[allow(dead_code)]
pub fn read_frame(r: &mut impl Read, limit: usize) -> io::Result<Value> {
    let buf = read_bytes(r, limit)?;
    serde_json::from_slice(&buf).map_err(io::Error::other)
}
fn read_bytes(r: &mut impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut h = [0; 4];
    r.read_exact(&mut h)?;
    let len = u32::from_le_bytes(h) as usize;
    if len == 0 || len > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid NUI frame length",
        ));
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf)?;
    Ok(buf)
}
/// The most an event of the helper's may take: a captured view's image
/// (see `capture.rs`) may be large, every other event is small.
pub fn event_limit(v: &Value) -> usize {
    if v["op"] == "frame" {
        MAX_FRAME
    } else {
        MAX_EVENT
    }
}
/// One event of the helper's, held to its kind's limit (read by the mod).
#[allow(dead_code)]
pub fn read_event(r: &mut impl Read) -> io::Result<Value> {
    let buf = read_bytes(r, MAX_FRAME)?;
    let v: Value = serde_json::from_slice(&buf).map_err(io::Error::other)?;
    if buf.len() > event_limit(&v) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid NUI frame length",
        ));
    }
    Ok(v)
}
pub fn write_frame(w: &mut impl Write, v: &Value, limit: usize) -> io::Result<()> {
    let b = serde_json::to_vec(v)?;
    if b.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUI frame too large",
        ));
    }
    w.write_all(&(b.len() as u32).to_le_bytes())?;
    w.write_all(&b)?;
    w.flush()
}
pub fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub fn path_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 240
        && s.split('/').all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}
/// Where a page finds the jQuery FiveM has for every page (3.6.0, MIT).
pub const JQUERY: &str = ".sixm/jquery.js";

/// FiveM's own addresses in a page's text, as this page's: its game's jQuery
/// and its own resource's files.
pub fn local_addresses(resource: &str, path: &str, bytes: Vec<u8>) -> Vec<u8> {
    let kind = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !matches!(kind.as_str(), "html" | "htm" | "css" | "js" | "mjs") {
        return bytes;
    }
    let Ok(text) = std::str::from_utf8(&bytes) else { return bytes };
    if !text.contains("nui://") && !text.contains("https://cfx-nui-") {
        return bytes;
    }
    let mut text = text.to_owned();
    for at in ["nui://", "https://cfx-nui-"] {
        text = text.replace(&format!("{at}game/ui/jquery.js"), &format!("/{JQUERY}"));
        text = text.replace(&format!("{at}{resource}/"), "/");
    }
    text.into_bytes()
}
pub fn route_ok(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
#[cfg(test)]
mod test {
    use super::*;
    #[test]
    fn bounded_frames() {
        let mut v = vec![];
        write_frame(&mut v, &serde_json::json!({"ok":true}), 256).unwrap();
        assert!(read_frame(&mut &v[..], 1).is_err());
        assert_eq!(read_frame(&mut &v[..], 256).unwrap()["ok"], true);
    }
    #[test]
    fn fivem_addresses_become_the_pages() {
        let page = r#"<script src="nui://game/ui/jquery.js"></script><img src="https://cfx-nui-radar/a.png"><img src="nui://other/b.png">"#;
        let out = String::from_utf8(local_addresses("radar", "ui/a.html", page.into())).unwrap();
        assert_eq!(out, r#"<script src="/.sixm/jquery.js"></script><img src="/a.png"><img src="nui://other/b.png">"#);
        assert_eq!(local_addresses("radar", "a.png", page.into()), page.as_bytes());
        assert!(path_ok(JQUERY));
    }
    #[test]
    fn paths_and_routes() {
        for s in ["../foo", "/absolute", "a//b", "a%2fb", "https:", "a\\b"] {
            assert!(!path_ok(s));
        }
        assert!(path_ok("ui/assets/app.12-ab.js"));
        assert!(!route_ok("a/b"));
        assert!(route_ok("save.name"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(v: &Value) -> Vec<u8> {
        let b = serde_json::to_vec(v).unwrap();
        let mut out = (b.len() as u32).to_le_bytes().to_vec();
        out.extend(b);
        out
    }

    #[test]
    fn only_an_image_may_be_a_large_event() {
        let big = "x".repeat(MAX_EVENT);
        let call = serde_json::json!({"op":"call","data":big});
        let image = serde_json::json!({"op":"frame","png":big});
        assert!(read_event(&mut raw(&call).as_slice()).is_err());
        assert!(read_event(&mut raw(&image).as_slice()).is_ok());
        let small = serde_json::json!({"op":"call","data":"x"});
        assert_eq!(read_event(&mut raw(&small).as_slice()).unwrap(), small);
        assert_eq!(event_limit(&image), MAX_FRAME);
        assert_eq!(event_limit(&call), MAX_EVENT);
    }

    #[test]
    fn the_stage_view_is_no_page_name() {
        assert!(!name_ok(STAGE_VIEW));
    }
}
