//! The last image of each captured NUI page (see the helper's `capture.rs`),
//! decoded off the game's thread and drawn by `ui` with egui.

use sixm_egui::egui;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) use crate::nui_browser::STAGE_VIEW;

pub struct Shot {
    pub generation: u64,
    /// Rises with every new image, so the drawing side knows when to upload.
    pub serial: u64,
    /// Where the view lies in the game's frame, in pixels.
    pub at: (i32, i32),
    pub image: Arc<egui::ColorImage>,
}

#[derive(Default)]
struct State {
    /// The generation each mounted page is at: images of any other are late
    /// ones from a page closed or replaced since, and are dropped.
    current: BTreeMap<String, u64>,
    shots: BTreeMap<String, Shot>,
    serial: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut held = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(held.get_or_insert_with(State::default))
}

/// A page was mounted at `generation`: from now on only its images count.
pub fn mounted(name: &str, generation: u64) {
    with(|s| {
        s.current.insert(name.to_owned(), generation);
        if s.shots
            .get(name)
            .is_some_and(|shot| shot.generation != generation)
        {
            s.shots.remove(name);
        }
    });
}

/// The helper made its shared view (`ok`) at `generation`, or could not:
/// images count only from the stage made last.
pub fn stage(ok: bool, generation: u64) {
    if ok {
        mounted(STAGE_VIEW, generation);
    } else {
        forget(STAGE_VIEW);
    }
}

/// A view's new image as PNG, with where the view lies in the game's frame.
/// An image that does not decode, or that is not of the view's current
/// generation, is dropped.
pub fn put(name: &str, generation: u64, at: (i32, i32), png: &[u8]) {
    let Some(image) = decode(png) else { return };
    with(|s| {
        if s.current.get(name) != Some(&generation) {
            return;
        }
        s.serial += 1;
        let serial = s.serial;
        s.shots.insert(
            name.to_owned(),
            Shot {
                generation,
                serial,
                at,
                image: Arc::new(image),
            },
        );
    });
}

/// The page at `generation` is hidden: nothing of it is drawn until its next image.
pub fn hidden(name: &str, generation: u64) {
    with(|s| {
        if s.shots
            .get(name)
            .is_some_and(|shot| shot.generation == generation)
        {
            s.shots.remove(name);
        }
    });
}

/// The page is gone: nothing of it is drawn, and late images of it are dropped.
pub fn forget(name: &str) {
    with(|s| {
        s.current.remove(name);
        s.shots.remove(name);
    });
}

pub fn clear() {
    with(|s| {
        s.current.clear();
        s.shots.clear();
    });
}

pub fn any() -> bool {
    with(|s| !s.shots.is_empty())
}

/// Every view's image in the order drawn, the stage first so the console
/// and other views of their own lie over it: (name, serial, at, image).
pub fn all() -> Vec<(String, u64, (i32, i32), Arc<egui::ColorImage>)> {
    with(|s| {
        let mut shots: Vec<_> = s
            .shots
            .iter()
            .map(|(n, shot)| (n.clone(), shot.serial, shot.at, shot.image.clone()))
            .collect();
        shots.sort_by_key(|shot| shot.0 != STAGE_VIEW);
        shots
    })
}

fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    let pixels = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (rgba.len() == w * h * 4).then(|| egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(rgba)
            .unwrap();
        out
    }

    #[test]
    fn a_page_image_keeps_its_transparency() {
        let image = decode(&png_of(2, 1, &[0, 255, 0, 255, 255, 0, 0, 0])).unwrap();
        assert_eq!(image.resolution(), [2, 1]);
        // Green stays, the transparent pixel is fully transparent.
        assert_eq!(image[(0, 0)], egui::Color32::from_rgb(0, 255, 0));
        assert_eq!(image[(1, 0)], egui::Color32::TRANSPARENT);
    }

    /// The stage's name is the same in every test: these take turns.
    static STAGE_TESTS: Mutex<()> = Mutex::new(());

    fn shown(name: &str) -> Option<u64> {
        all()
            .into_iter()
            .find(|shot| shot.0 == name)
            .map(|shot| shot.1)
    }

    #[test]
    fn what_is_not_a_png_is_dropped() {
        assert!(decode(b"not a png").is_none());
        mounted("broken-page", 1);
        put("broken-page", 1, (0, 0), b"not a png");
        assert_eq!(shown("broken-page"), None);
    }

    #[test]
    fn a_new_image_replaces_the_last_and_a_hidden_page_goes() {
        let one = png_of(1, 1, &[1, 2, 3, 255]);
        mounted("frames-test", 1);
        put("frames-test", 1, (0, 0), &one);
        let first = shown("frames-test").unwrap();
        put("frames-test", 1, (0, 0), &one);
        assert!(
            shown("frames-test").unwrap() > first,
            "a new image gets a new serial"
        );
        hidden("frames-test", 1);
        assert_eq!(shown("frames-test"), None);
    }

    #[test]
    fn an_image_is_drawn_where_its_view_is() {
        let one = png_of(1, 1, &[1, 2, 3, 255]);
        mounted("place-console", 1);
        mounted("place-rect", 1);
        put("place-console", 1, (0, 0), &one);
        put("place-rect", 1, (10, 20), &one);
        let at = |name: &str| all().into_iter().find(|s| s.0 == name).map(|s| s.2);
        assert_eq!(at("place-console"), Some((0, 0)));
        assert_eq!(at("place-rect"), Some((10, 20)));
    }

    #[test]
    fn the_stage_is_drawn_below_the_other_views() {
        let _turn = STAGE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let one = png_of(1, 1, &[1, 2, 3, 255]);
        mounted("console", 1);
        mounted(STAGE_VIEW, 1);
        put("console", 1, (0, 0), &one);
        put(STAGE_VIEW, 1, (0, 0), &one);
        let names: Vec<String> = all().into_iter().map(|s| s.0).collect();
        assert_eq!(names.first().map(String::as_str), Some(STAGE_VIEW));
        assert!(names.iter().any(|n| n == "console"));
    }

    #[test]
    fn only_the_stage_made_last_is_drawn() {
        let _turn = STAGE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let one = png_of(1, 1, &[1, 2, 3, 255]);
        let drawn = || all().iter().any(|shot| shot.0 == STAGE_VIEW);
        stage(true, 1);
        put(STAGE_VIEW, 1, (0, 0), &one);
        assert!(drawn());
        stage(true, 2);
        assert!(!drawn(), "the lost stage's image goes");
        put(STAGE_VIEW, 1, (0, 0), &one);
        assert!(!drawn(), "a late image of the lost stage is dropped");
        put(STAGE_VIEW, 2, (0, 0), &one);
        assert!(drawn());
        stage(false, 0);
        assert!(!drawn(), "no stage, nothing of it");
    }

    #[test]
    fn a_late_image_does_not_bring_back_a_closed_or_replaced_page() {
        let one = png_of(1, 1, &[1, 2, 3, 255]);
        mounted("late-test", 1);
        put("late-test", 1, (0, 0), &one);
        forget("late-test");
        // Still in the pipe when the page was closed.
        put("late-test", 1, (0, 0), &one);
        assert_eq!(shown("late-test"), None, "a closed page stays closed");
        mounted("late-test", 2);
        put("late-test", 1, (0, 0), &one);
        assert_eq!(shown("late-test"), None, "the old page's image is dropped");
        put("late-test", 2, (0, 0), &one);
        let current = shown("late-test").expect("the new page's image is drawn");
        put("late-test", 1, (0, 0), &one);
        hidden("late-test", 1);
        assert_eq!(
            shown("late-test"),
            Some(current),
            "the old page neither replaces nor hides it"
        );
    }
}
