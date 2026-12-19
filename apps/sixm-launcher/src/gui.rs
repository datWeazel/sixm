//! The launcher's window: started with no options (a double click). Finds the
//! runners, shows what FasterMP will do with each, and runs the same steps as the
//! console (`act`) on a worker thread. The look is our own 80s neon sunset,
//! drawn with shapes: no pictures, fonts or names from any game.

use crate::{
    Act, Americas, Installed, Profile, act, describe, discover, env_path, installed, json,
    last_start_problem, move_strays, plan,
    runners::{self, Family, Found},
    save_profile,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc::{Receiver, Sender, channel},
    time::Instant,
};

// The palette: night, magenta, sunset, neon.
const NIGHT: Color32 = Color32::from_rgb(0x12, 0x03, 0x24);
const DUSK: Color32 = Color32::from_rgb(0x3d, 0x0a, 0x5c);
const MAGENTA: Color32 = Color32::from_rgb(0xa3, 0x19, 0x5b);
const SUNSET: Color32 = Color32::from_rgb(0xff, 0x7a, 0x59);
const GROUND: Color32 = Color32::from_rgb(0x0c, 0x01, 0x1c);
const PINK: Color32 = Color32::from_rgb(0xff, 0x2e, 0x93);
const CYAN: Color32 = Color32::from_rgb(0x2e, 0xf2, 0xff);
const SUN_TOP: Color32 = Color32::from_rgb(0xff, 0xe0, 0x5a);
const SUN_LOW: Color32 = Color32::from_rgb(0xff, 0x3d, 0x8b);
const SHADE: Color32 = Color32::from_rgb(0x09, 0x00, 0x14);
const GREEN: Color32 = Color32::from_rgb(0x5d, 0xff, 0x9c);
const AMBER: Color32 = Color32::from_rgb(0xff, 0xc2, 0x4d);
const RED: Color32 = Color32::from_rgb(0xff, 0x55, 0x66);
const DIM: Color32 = Color32::from_rgb(0xb9, 0xa8, 0xd6);

struct Row {
    found: Found,
    family: Result<Family, String>,
}

enum Msg {
    Found(Vec<Row>),
    Done(Act, Result<(), String>),
}

struct App {
    local: PathBuf,
    adjacent: PathBuf,
    settings: PathBuf,
    a: Americas,
    profile: Profile,
    rows: Vec<Row>,
    chosen: Option<usize>,
    scanning: bool,
    busy: Option<Act>,
    lines: Vec<String>,
    status: Option<(bool, String)>,
    lines_rx: Receiver<String>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    shown: Option<Result<Shown, String>>,
    started: Instant,
    close_at: Option<Instant>,
}

/// What the chosen runner's plan says, for the window.
#[derive(Clone)]
struct Shown {
    game: PathBuf,
    folder: PathBuf,
    installed: Installed,
    note: Option<&'static str>,
    hidden: usize,
    /// What went wrong at the last start, from the host's log.
    problem: Option<String>,
    /// The folder of FasterMP files this runner doesn't read, if any.
    stray: Option<PathBuf>,
}

pub fn run() -> ExitCode {
    hide_own_console();
    let Some(local) = env_path("LOCALAPPDATA") else {
        return ExitCode::FAILURE;
    };
    let adjacent = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_owned))
        .unwrap_or_default();
    let settings = local.join("SixMLauncher/settings.json");
    let profile = json::<Profile>(&settings).unwrap_or_default();
    let (lines_tx, lines_rx) = channel();
    *crate::SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(lines_tx);
    let (tx, rx) = channel();
    let a = Americas::load(local.join("AmericasLauncher"));
    let mut app = App {
        local,
        adjacent,
        settings,
        a,
        profile,
        rows: Vec::new(),
        chosen: None,
        scanning: false,
        busy: None,
        lines: Vec::new(),
        status: None,
        lines_rx,
        tx,
        rx,
        shown: None,
        started: Instant::now(),
        close_at: None,
    };
    app.scan();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FasterMP Launcher")
            .with_inner_size([980.0, 640.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };
    match eframe::run_native(
        "FasterMP Launcher",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(app))
        }),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// A double-clicked console program gets a console of its own: close it. One
/// started from a command prompt keeps the prompt's.
fn hide_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut ids = [0u32; 4];
    // SAFETY: fills at most 4 ids.
    unsafe {
        if GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) <= 1 {
            FreeConsole();
        }
    }
}

/// The Windows file picker for one program.
fn pick_file(title: &str) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<u16> = "Programs (*.exe)\0*.exe\0Any file in the folder\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut buf = vec![0u16; 2048];
    // SAFETY: all pointers outlive the call; the struct is zeroed first.
    let ok = unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        GetOpenFileNameW(&mut ofn)
    };
    if ok == 0 {
        return None;
    }
    let n = buf.iter().position(|c| *c == 0)?;
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

impl App {
    fn scan(&mut self) {
        self.scanning = true;
        let (a, adjacent, last, tx) = (
            self.a.clone(),
            self.adjacent.clone(),
            self.profile.larp.clone(),
            self.tx.clone(),
        );
        std::thread::spawn(move || {
            let mut found = discover(&a, &adjacent);
            if let Some(last) = last.filter(|p| p.is_file()) {
                runners::push(&mut found, last, "your last choice", None);
            }
            let rows = found
                .into_iter()
                .map(|found| Row {
                    family: runners::family(&found.exe),
                    found,
                })
                .collect();
            let _ = tx.send(Msg::Found(rows));
        });
    }

    fn founds(&self) -> Vec<Found> {
        self.rows.iter().map(|r| r.found.clone()).collect()
    }

    fn profile_for_choice(&self) -> Profile {
        let mut p = self.profile.clone();
        p.larp = self.chosen.map(|i| self.rows[i].found.exe.clone());
        p
    }

    fn refresh(&mut self) {
        let p = self.profile_for_choice();
        self.shown = self.chosen.map(|_| {
            plan(p, &self.a, &self.local, &self.founds()).map(|sel| Shown {
                installed: installed(&sel),
                problem: last_start_problem(&sel),
                stray: crate::strays(&sel).first().and_then(|f| f.parent()).map(Path::to_owned),
                game: sel.game,
                folder: sel.host_dir,
                note: sel.family.note(),
                hidden: sel.hidden.len(),
            })
        });
    }

    /// Keeps the runner picked (and the game), so the next start shows the same
    /// one: a runner we can't start was forgotten before, and showed "not yet".
    fn remember(&mut self) {
        let p = self.profile_for_choice();
        if p.larp.is_some() && p.larp != self.profile.larp {
            self.profile.larp = p.larp;
        }
        if let Err(e) = save_profile(&self.profile, &self.settings) {
            self.lines.push(format!("Could not save your choice: {e}"));
        }
    }

    fn start(&mut self, what: Act) {
        let p = self.profile_for_choice();
        if what != Act::OpenMods {
            self.remember();
        }
        self.busy = Some(what);
        self.status = None;
        self.lines.clear();
        let (a, local, founds, tx) = (
            self.a.clone(),
            self.local.clone(),
            self.founds(),
            self.tx.clone(),
        );
        std::thread::spawn(move || {
            let r = plan(p, &a, &local, &founds).and_then(|sel| {
                if what != Act::OpenMods {
                    describe(&sel);
                }
                act(&sel, what)
            });
            let _ = tx.send(Msg::Done(what, r));
        });
    }

    fn take_messages(&mut self, ctx: &egui::Context) {
        while let Ok(line) = self.lines_rx.try_recv() {
            self.lines.extend(line.lines().map(str::to_owned));
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Found(rows) => {
                    self.scanning = false;
                    self.rows = rows;
                    let last = self.profile.larp.clone();
                    self.chosen = self
                        .rows
                        .iter()
                        .position(|r| Some(&r.found.exe) == last.as_ref())
                        .or_else(|| {
                            self.rows
                                .iter()
                                .position(|r| r.family.as_ref().is_ok_and(|f| f.loads_mods()))
                        })
                        .or((!self.rows.is_empty()).then_some(0));
                    self.refresh();
                    // For our own tests: press a button once the list is in.
                    if let Ok(press) = std::env::var("SIXM_LAUNCHER_TEST_PRESS")
                        && matches!(&self.shown, Some(Ok(_)))
                        && self.busy.is_none()
                    {
                        match press.as_str() {
                            "install" => self.start(Act::Install),
                            "play" => self.start(Act::Play),
                            _ => {}
                        }
                    }
                }
                Msg::Done(what, r) => {
                    self.busy = None;
                    self.status = Some(match r {
                        Ok(()) if what == Act::Play => {
                            self.close_at =
                                Some(Instant::now() + std::time::Duration::from_secs(6));
                            (
                                true,
                                "The game is starting. Press F8 in game for FasterMP.".into(),
                            )
                        }
                        Ok(()) if what == Act::Install => (
                            true,
                            "FasterMP is installed. Play from here or from your usual launcher.".into(),
                        ),
                        Ok(()) => (true, "Opened.".into()),
                        Err(e) => (false, e),
                    });
                    self.refresh();
                }
            }
        }
        if self.close_at.is_some_and(|t| Instant::now() >= t) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.take_messages(&ctx);
        let t = self.started.elapsed().as_secs_f32();
        let full = ui.max_rect();
        let painter = ui.painter().clone();
        backdrop(&painter, full, t);
        title(&painter, full);

        let card = Rect::from_min_size(
            full.min + vec2(28.0, 118.0),
            vec2((full.width() * 0.58).min(620.0), full.height() - 146.0),
        );
        glow_rect(&painter, card, 12.0, PINK, 0.35);
        painter.rect_filled(card, 12.0, Color32::from_rgba_unmultiplied(10, 2, 26, 226));
        painter.rect_stroke(card, 12.0, Stroke::new(1.5, PINK), StrokeKind::Inside);
        let inner = card.shrink(18.0);
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| self.card(ui, t));
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}

impl App {
    fn card(&mut self, ui: &mut Ui, t: f32) {
        let w = ui.available_width();
        ui.horizontal(|ui| {
            label(ui, "YOUR RUNNERS", 15.0, CYAN);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if small_button(ui, "Scan again").clicked() && !self.scanning {
                    self.scan();
                }
                if small_button(ui, "+ Add runner").clicked()
                    && let Some(file) =
                        pick_file("Pick your runner's program, or any file in its folder")
                {
                    let exe = match runners::resolve_pick(&file) {
                        Ok(exe) => exe,
                        Err(e) => {
                            self.status = Some((false, e));
                            return;
                        }
                    };
                    let mut found = self.founds();
                    runners::push(&mut found, exe.clone(), "picked by you", None);
                    if !self.rows.iter().any(|r| r.found.exe == exe) {
                        self.rows.push(Row {
                            family: runners::family(&exe),
                            found: found.pop().expect("just pushed"),
                        });
                    }
                    self.chosen = self.rows.iter().position(|r| r.found.exe == exe);
                    self.remember();
                    self.refresh();
                }
            });
        });
        ui.add_space(6.0);

        let list_h = 196.0;
        egui::ScrollArea::vertical()
            .max_height(list_h)
            .min_scrolled_height(list_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.scanning && self.rows.is_empty() {
                    let dots = ".".repeat(1 + (t * 3.0) as usize % 3);
                    label(ui, &format!("Looking for runners on this PC{dots}"), 14.0, DIM);
                }
                if !self.scanning && self.rows.is_empty() {
                    label(ui, "No runner found yet. Press \"+ Add runner\" and pick your runner's program.", 14.0, DIM);
                }
                let mut clicked = None;
                for (i, row) in self.rows.iter().enumerate() {
                    if runner_row(ui, w - 14.0, row, self.chosen == Some(i)).clicked() {
                        clicked = Some(i);
                    }
                }
                if let Some(i) = clicked {
                    self.chosen = Some(i);
                    self.remember();
                    self.refresh();
                }
            });
        ui.add_space(10.0);

        // The game and where FasterMP goes.
        match self.shown.clone() {
            Some(Ok(s)) => {
                ui.horizontal(|ui| {
                    label(ui, "GAME", 12.0, CYAN);
                    label(ui, &short(&s.game, 62), 12.0, DIM);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_button(ui, "Change").clicked()
                            && let Some(g) = pick_file("Pick game_scarlett_master.exe")
                        {
                            self.profile.game = Some(g);
                            self.refresh();
                        }
                    });
                });
                ui.horizontal(|ui| {
                    label(ui, "FASTERMP", 12.0, CYAN);
                    label(ui, &short(&s.folder, 50), 12.0, DIM);
                    let (text, color) = match s.installed {
                        Installed::Yes => ("installed".to_owned(), GREEN),
                        Installed::Missing(f) => (format!("{f} missing"), AMBER),
                        Installed::No => ("not yet".to_owned(), AMBER),
                    };
                    label(ui, &text, 12.0, color);
                });
                if let Some(stray) = s.stray.as_ref().filter(|_| s.installed != Installed::Yes) {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!(
                                "FasterMP is in {}, which this runner doesn't load mods from.",
                                short(stray, 48)
                            ))
                            .size(12.0)
                            .color(AMBER),
                        )
                        .wrap(),
                    );
                    if small_button(ui, "Move it to the right folder").clicked() {
                        let p = self.profile_for_choice();
                        let r = plan(p, &self.a, &self.local, &self.founds())
                            .and_then(|sel| move_strays(&sel));
                        self.status = Some((r.is_ok(), r.unwrap_or_else(|e| e)));
                        self.refresh();
                    }
                }
                if let Some(problem) = &s.problem {
                    ui.add(
                        egui::Label::new(egui::RichText::new(problem).size(12.0).color(RED)).wrap(),
                    );
                }
                if let Some(note) = s.note {
                    ui.add(
                        egui::Label::new(egui::RichText::new(note).size(12.0).color(AMBER)).wrap(),
                    );
                }
                if s.hidden > 0 {
                    label(
                        ui,
                        "An older FasterMP copy in a later folder is ignored by this runner.",
                        12.0,
                        DIM,
                    );
                }
            }
            Some(Err(e)) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(e.clone()).size(12.5).color(RED)).wrap(),
                );
                if e.contains("game executable")
                    && small_button(ui, "Pick the game").clicked()
                    && let Some(g) = pick_file("Pick game_scarlett_master.exe")
                {
                    self.profile.game = Some(g);
                    self.refresh();
                }
            }
            None => {}
        }

        // The buttons sit at the bottom of the card, the log above them.
        let rest = ui.available_rect_before_wrap();
        let buttons_y = rest.bottom() - 58.0;
        let log_rect = Rect::from_min_max(
            pos2(rest.left(), (buttons_y - 92.0).max(rest.top() + 4.0)),
            pos2(rest.right(), buttons_y - 12.0),
        );
        let p = ui.painter();
        p.rect_filled(log_rect, 6.0, Color32::from_rgba_unmultiplied(0, 0, 0, 120));
        let mut y = log_rect.bottom() - 6.0;
        let status = self.status.clone();
        if let Some((ok, text)) = &status {
            let color = if *ok { GREEN } else { RED };
            for line in wrap(text, 84).into_iter().rev() {
                y -= 15.0;
                if y < log_rect.top() + 2.0 {
                    break;
                }
                p.text(
                    pos2(log_rect.left() + 8.0, y),
                    Align2::LEFT_TOP,
                    line,
                    FontId::proportional(13.0),
                    color,
                );
            }
        }
        for line in self.lines.iter().rev() {
            y -= 14.0;
            if y < log_rect.top() + 2.0 {
                break;
            }
            p.text(
                pos2(log_rect.left() + 8.0, y),
                Align2::LEFT_TOP,
                cut_end(line, 82),
                FontId::monospace(11.0),
                Color32::from_rgb(0x9f, 0xe8, 0xf2),
            );
        }
        if let Some(busy) = self.busy {
            let what = match busy {
                Act::Play => "Getting FasterMP ready and starting the game",
                Act::Install => "Installing FasterMP",
                Act::OpenMods => "Opening the mods folder",
            };
            let dots = ".".repeat(1 + (t * 3.0) as usize % 3);
            p.text(
                pos2(log_rect.left() + 8.0, log_rect.top() + 6.0),
                Align2::LEFT_TOP,
                format!("{what}{dots}"),
                FontId::proportional(13.0),
                AMBER,
            );
        }

        let ready = matches!(&self.shown, Some(Ok(_))) && self.busy.is_none();
        let can_start = ready
            && self
                .chosen
                .and_then(|i| self.rows[i].family.as_ref().ok().copied())
                .is_some_and(|f| f.start_verb().is_some());
        let play = Rect::from_min_size(
            pos2(rest.left(), buttons_y),
            vec2(rest.width() * 0.44, 50.0),
        );
        let install = Rect::from_min_size(
            pos2(play.right() + 12.0, buttons_y + 4.0),
            vec2(rest.width() * 0.29, 42.0),
        );
        let mods = Rect::from_min_max(
            pos2(install.right() + 12.0, buttons_y + 4.0),
            pos2(rest.right(), buttons_y + 46.0),
        );
        if neon_button(ui, play, "PLAY", PINK, true, can_start, t).clicked() {
            self.start(Act::Play);
        }
        if neon_button(ui, install, "INSTALL ONLY", CYAN, false, ready, t).clicked() {
            self.start(Act::Install);
        }
        if neon_button(ui, mods, "MODS FOLDER", DIM, false, ready, t).clicked() {
            self.start(Act::OpenMods);
        }
    }
}

// ---- widgets ----

fn label(ui: &mut Ui, text: &str, size: f32, color: Color32) -> Response {
    ui.label(egui::RichText::new(text).size(size).color(color))
}

fn small_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(12.5).color(CYAN))
            .fill(Color32::from_rgba_unmultiplied(46, 242, 255, 18))
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(46, 242, 255, 120),
            ))
            .corner_radius(6.0),
    )
}

fn chip(f: &Result<Family, String>) -> (&'static str, Color32) {
    match f {
        Ok(Family::NoLoader) => ("CAN'T LOAD MODS", RED),
        Ok(Family::ReVictory | Family::LarpApi) => ("PLAY FROM HERE", AMBER),
        Ok(Family::Jaxe | Family::Other) => ("INSTALL ONLY", AMBER),
        Ok(_) => ("READY", GREEN),
        Err(_) => ("UNKNOWN", DIM),
    }
}

fn runner_row(ui: &mut Ui, w: f32, row: &Row, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 50.0), Sense::click());
    let p = ui.painter();
    let fill = if selected {
        Color32::from_rgba_unmultiplied(255, 46, 147, 46)
    } else if resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 14)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 6)
    };
    p.rect_filled(rect, 8.0, fill);
    if selected {
        p.rect_stroke(rect, 8.0, Stroke::new(1.5, PINK), StrokeKind::Inside);
    }
    let name = row.family.as_ref().map_or("Unknown runner", |f| f.name());
    let x = rect.left() + 12.0;
    p.text(
        pos2(x, rect.top() + 7.0),
        Align2::LEFT_TOP,
        name,
        FontId::proportional(15.5),
        Color32::WHITE,
    );
    let sub = format!(
        "{}   ·   {}",
        short_str(&row.found.exe.to_string_lossy(), 58),
        row.found.from
    );
    p.text(
        pos2(x, rect.top() + 29.0),
        Align2::LEFT_TOP,
        sub,
        FontId::proportional(11.5),
        DIM,
    );
    let (text, color) = chip(&row.family);
    let galley = p.layout_no_wrap(text.into(), FontId::proportional(11.0), color);
    let chip = Rect::from_min_size(
        pos2(rect.right() - galley.size().x - 26.0, rect.top() + 8.0),
        galley.size() + vec2(14.0, 6.0),
    );
    p.rect_filled(chip, 9.0, color.gamma_multiply(0.16));
    p.rect_stroke(chip, 9.0, Stroke::new(1.0, color), StrokeKind::Inside);
    p.galley(chip.min + vec2(7.0, 3.0), galley, color);
    ui.add_space(4.0);
    resp
}

fn neon_button(
    ui: &mut Ui,
    rect: Rect,
    text: &str,
    color: Color32,
    filled: bool,
    enabled: bool,
    t: f32,
) -> Response {
    let resp = ui.interact(
        rect,
        egui::Id::unique(("sixm-button", text)),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    let color = if enabled {
        color
    } else {
        color.gamma_multiply(0.35)
    };
    let pulse = if enabled && filled {
        0.75 + 0.25 * (t * 2.2).sin()
    } else {
        0.5
    };
    let hot = enabled && resp.hovered();
    glow_rect(p, rect, 10.0, color, if hot { 0.9 } else { pulse * 0.6 });
    if filled {
        p.rect_filled(
            rect,
            10.0,
            mix(
                color,
                Color32::from_rgb(0xb3, 0x12, 0x6b),
                if hot { 0.1 } else { 0.35 },
            ),
        );
        let shine = Rect::from_min_max(
            rect.min + vec2(3.0, 3.0),
            pos2(rect.right() - 3.0, rect.center().y),
        );
        p.rect_filled(
            shine,
            egui::CornerRadius {
                nw: 8,
                ne: 8,
                sw: 2,
                se: 2,
            },
            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
        );
    } else {
        p.rect_filled(rect, 10.0, Color32::from_rgba_unmultiplied(8, 0, 20, 200));
    }
    p.rect_stroke(rect, 10.0, Stroke::new(2.0, color), StrokeKind::Inside);
    let text_color = if filled { Color32::WHITE } else { color };
    let size = if filled { 24.0 } else { 14.0 };
    // A little weight: the same letters twice, a pixel apart.
    for dx in [0.0, 0.8] {
        p.text(
            rect.center() + vec2(dx, 0.0),
            Align2::CENTER_CENTER,
            spaced(text),
            FontId::proportional(size),
            text_color,
        );
    }
    resp
}

// ---- drawing ----

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// The sky's colour at height `f` (0 top, 1 the horizon).
fn sky(f: f32) -> Color32 {
    if f < 0.45 {
        mix(NIGHT, DUSK, f / 0.45)
    } else if f < 0.8 {
        mix(DUSK, MAGENTA, (f - 0.45) / 0.35)
    } else {
        mix(MAGENTA, SUNSET, (f - 0.8) / 0.2)
    }
}

fn vgrad(p: &Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bottom);
    m.colored_vertex(r.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

fn glow_rect(p: &Painter, r: Rect, round: f32, color: Color32, strength: f32) {
    for i in 1..=6 {
        let a = (strength * 46.0 / i as f32) as u8;
        let grow = i as f32 * 2.5;
        p.rect_stroke(
            r.expand(grow),
            round + grow,
            Stroke::new(2.5, color.gamma_multiply(a as f32 / 255.0)),
            StrokeKind::Middle,
        );
    }
}

fn backdrop(p: &Painter, r: Rect, t: f32) {
    let horizon = r.top() + r.height() * 0.70;
    // Sky, in bands so the colours follow `sky`.
    let bands = 24;
    for i in 0..bands {
        let f0 = i as f32 / bands as f32;
        let f1 = (i + 1) as f32 / bands as f32;
        let band = Rect::from_min_max(
            pos2(r.left(), r.top() + (horizon - r.top()) * f0),
            pos2(r.right(), r.top() + (horizon - r.top()) * f1 + 0.5),
        );
        vgrad(p, band, sky(f0), sky(f1));
    }
    // Stars, twinkling, in the upper sky.
    let mut seed = 0x9e37_79b9u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    for _ in 0..70 {
        let (x, y, ph) = (rnd(), rnd() * 0.42, rnd() * std::f32::consts::TAU);
        let a = 0.35 + 0.35 * (t * 1.7 + ph).sin();
        p.circle_filled(
            pos2(r.left() + x * r.width(), r.top() + y * (horizon - r.top())),
            1.1,
            Color32::WHITE.gamma_multiply(a),
        );
    }
    // The sun, low on the right, with a glow and stripes.
    let c = pos2(r.left() + r.width() * 0.80, horizon - 34.0);
    let rad = r.height() * 0.24;
    for i in (1..=8).rev() {
        p.circle_filled(c, rad + i as f32 * 9.0, SUN_LOW.gamma_multiply(0.035));
    }
    let mut m = Mesh::default();
    m.colored_vertex(c, mix(SUN_TOP, SUN_LOW, 0.5));
    let steps = 96;
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU;
        let mut q = c + vec2(a.cos(), a.sin()) * rad;
        q.y = q.y.min(horizon);
        let f = ((q.y - (c.y - rad)) / (2.0 * rad)).clamp(0.0, 1.0);
        m.colored_vertex(q, mix(SUN_TOP, SUN_LOW, f));
        if i > 0 {
            m.add_triangle(0, i, i + 1);
        }
    }
    p.add(Shape::mesh(m));
    // Stripes cut into the sun's lower half, thicker toward the horizon.
    let mut y = c.y - rad * 0.35;
    let mut k = 0;
    while y < horizon {
        let h = 2.0 + k as f32 * 1.3;
        let f = (y - r.top()) / (horizon - r.top());
        p.rect_filled(
            Rect::from_min_max(
                pos2(c.x - rad - 2.0, y),
                pos2(c.x + rad + 2.0, (y + h).min(horizon)),
            ),
            0.0,
            sky(f),
        );
        y += h + (12.0 - k as f32 * 0.7).max(4.0);
        k += 1;
    }
    // Ground with a moving grid, toward the sun.
    let ground = Rect::from_min_max(pos2(r.left(), horizon), r.max);
    vgrad(p, ground, Color32::from_rgb(0x2a, 0x05, 0x3d), GROUND);
    p.line_segment(
        [pos2(r.left(), horizon), pos2(r.right(), horizon)],
        Stroke::new(2.0, PINK),
    );
    let depth = r.bottom() - horizon;
    let scroll = (t * 0.35).fract();
    for i in 0..14 {
        let z = (i as f32 + scroll) / 14.0;
        let yy = horizon + depth * z * z;
        p.line_segment(
            [pos2(r.left(), yy), pos2(r.right(), yy)],
            Stroke::new(1.2, PINK.gamma_multiply(0.15 + 0.6 * z)),
        );
    }
    for i in -18..=18 {
        let x_far = c.x + i as f32 * 18.0;
        let x_near = c.x + i as f32 * 150.0;
        p.line_segment(
            [pos2(x_far, horizon), pos2(x_near, r.bottom())],
            Stroke::new(1.2, CYAN.gamma_multiply(0.38)),
        );
    }
    // Palms in front: one tall on the right edge, one leaning by the sun.
    palm(
        p,
        pos2(r.right() - 40.0, r.bottom() + 6.0),
        r.height() * 0.78,
        -0.22,
        t,
    );
    palm(
        p,
        pos2(r.left() + r.width() * 0.66, r.bottom() + 6.0),
        r.height() * 0.52,
        0.28,
        t + 1.3,
    );
}

/// A palm's silhouette: a curved trunk and drooping fronds of tapering strokes.
fn palm(p: &Painter, base: Pos2, height: f32, lean: f32, t: f32) {
    let top = base + vec2(lean * height, -height);
    let bend = base + vec2(lean * height * 0.15, -height * 0.55);
    let point = |s: f32| {
        let a = base.lerp(bend, s);
        let b = bend.lerp(top, s);
        a.lerp(b, s)
    };
    let n = 18;
    for i in 0..n {
        let s0 = i as f32 / n as f32;
        let s1 = (i + 1) as f32 / n as f32;
        let w = 15.0 - 9.0 * s0;
        p.line_segment([point(s0), point(s1)], Stroke::new(w, SHADE));
        // Rings on the trunk.
        if i % 2 == 0 {
            let q = point(s0);
            p.line_segment(
                [q + vec2(-w * 0.5, 0.0), q + vec2(w * 0.5, -1.5)],
                Stroke::new(1.0, Color32::from_rgb(0x1d, 0x04, 0x30)),
            );
        }
    }
    let sway = (t * 0.9).sin() * 0.04;
    let fronds: [(f32, f32); 8] = [
        (-2.9, 1.0),
        (-2.5, 0.9),
        (-2.0, 0.8),
        (-1.4, 0.65),
        (-0.9, 0.7),
        (-0.5, 0.85),
        (-0.15, 0.95),
        (0.25, 0.9),
    ];
    for (angle, len) in fronds {
        let len = len * height * 0.36;
        let mut prev = top;
        let segs = 14;
        for j in 1..=segs {
            let s = j as f32 / segs as f32;
            // Out along the angle, then drooping.
            let a = angle + sway;
            let q = top + vec2(a.cos(), a.sin()) * len * s + vec2(0.0, len * 0.55 * s * s);
            let w = 7.0 * (1.0 - s) + 1.0;
            p.line_segment([prev, q], Stroke::new(w, SHADE));
            // Leaflets on both sides.
            if j % 2 == 0 && j < segs {
                let dir = (q - prev).normalized();
                let side = vec2(-dir.y, dir.x) * (10.0 * (1.0 - s) + 3.0);
                p.line_segment(
                    [q, q + side + dir * 4.0 + vec2(0.0, 5.0)],
                    Stroke::new(2.0, SHADE),
                );
                p.line_segment(
                    [q, q - side + dir * 4.0 + vec2(0.0, 5.0)],
                    Stroke::new(2.0, SHADE),
                );
            }
            prev = q;
        }
    }
    p.circle_filled(top, 6.0, SHADE);
}

fn title(p: &Painter, r: Rect) {
    let at = pos2(r.left() + 30.0, r.top() + 22.0);
    let font = FontId::proportional(64.0);
    // Cyan shadow, then hot pink in a few close passes for weight.
    for (d, c) in [
        (vec2(5.0, 5.0), CYAN.gamma_multiply(0.85)),
        (vec2(3.0, 3.0), CYAN.gamma_multiply(0.4)),
    ] {
        p.text(at + d, Align2::LEFT_TOP, "FASTERMP", font.clone(), c);
    }
    for dx in [0.0, 1.0, 2.0] {
        p.text(
            at + vec2(dx, 0.0),
            Align2::LEFT_TOP,
            "FASTERMP",
            font.clone(),
            PINK,
        );
    }
    p.text(
        at + vec2(4.0, 72.0),
        Align2::LEFT_TOP,
        spaced("ONLINE  ·  ANY RUNNER"),
        FontId::proportional(14.0),
        CYAN,
    );
}

// ---- text ----

fn spaced(s: &str) -> String {
    s.chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("\u{200A}")
}

fn short_str(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_owned();
    }
    let tail: String = s.chars().skip(n - (max - 1)).collect();
    format!("…{tail}")
}

/// A log line, cut at its end to fit.
fn cut_end(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let head: String = s.chars().take(max - 1).collect();
    format!("{head}…")
}

fn short(p: &Path, max: usize) -> String {
    short_str(&p.to_string_lossy(), max)
}

fn wrap(s: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in s.split_whitespace() {
        let last = out.last_mut().expect("one line");
        if !last.is_empty() && last.chars().count() + 1 + word.chars().count() > width {
            out.push(word.to_owned());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_helpers_keep_the_end_of_paths_and_wrap_words() {
        assert_eq!(short_str("C:\\a\\b\\larp.exe", 100), "C:\\a\\b\\larp.exe");
        let cut = short_str("C:\\very\\long\\folder\\bin\\larp.exe", 12);
        assert!(cut.starts_with('…') && cut.ends_with("\\larp.exe"));
        assert_eq!(cut.chars().count(), 12);
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(cut_end("abcdef", 4), "abc…");
        assert_eq!(sky(0.0), NIGHT);
        assert_eq!(mix(PINK, CYAN, 1.0), CYAN);
    }
}
