//! The server browser and the name prompt, as egui draws them.
//!
//! `menu` owns what is true (the servers, the join under way, the name
//! being asked for); this shows it and reports what the player asked for.

use std::path::Path;

use larp_net::list::Listed;
use sixm_egui::egui::{self, Color32, RichText};

use super::list::{self, Filter, Mode, Sort};
use super::store::{self, Visit};

pub(super) const PINK: Color32 = Color32::from_rgb(255, 105, 180);
pub(super) const DIM: Color32 = Color32::from_rgb(150, 150, 160);
pub(super) const GOOD: Color32 = Color32::from_rgb(120, 210, 140);
pub(super) const WARN: Color32 = Color32::from_rgb(240, 190, 90);
pub(super) const RED: Color32 = Color32::from_rgb(236, 96, 96);

/// The name being asked for.
pub struct Naming<'a> {
    /// The server waiting for it, if one was chosen first.
    pub server: Option<&'a str>,
    /// Why it is asked again.
    pub note: Option<&'a str>,
    /// What to start the box with.
    pub saved: &'a str,
    /// No name is saved yet: the prompt stays until one is.
    pub required: bool,
    pub hint: &'a str,
    pub rules: &'a str,
    pub valid: fn(&str) -> bool,
}

/// What `menu` knows this frame.
pub struct View<'a> {
    pub servers: &'a [Listed],
    pub reading: bool,
    pub error: Option<&'a str>,
    /// A line for the player and its colour.
    pub note: Option<(&'a str, [u8; 3])>,
    /// The server that needs the other mode: its key.
    pub confirm: Option<&'a str>,
    /// The name of the server being joined.
    pub joining: Option<&'a str>,
    /// The server the game is in, or is joining: its button disconnects.
    pub connected: Option<list::Connected<'a>>,
    pub naming: Option<Naming<'a>>,
    pub name: &'a str,
    /// The protocol this game speaks.
    pub version: u32,
    /// Unix seconds now.
    pub now: u64,
    pub menu_key: &'a str,
    pub console_key: &'a str,
    /// The pad buttons that turn tabs, as shown; empty if none.
    pub tab_buttons: &'a str,
    /// The pad this frame: up or down the list, join, back, read again, switch mode.
    pub pad: Pad,
    pub fluxer: Fluxer<'a>,
}

/// Signing in with Fluxer, as the browser shows it.
#[derive(Clone, Copy, Default)]
pub struct Fluxer<'a> {
    /// Signed in: the name the account shows.
    pub account: Option<&'a str>,
    /// The browser is out.
    pub waiting: bool,
    /// The browser came back; the server list is finishing.
    pub finishing: bool,
    pub failed: Option<&'a str>,
    /// The account's username would do as the player name (and isn't it).
    pub name_fits: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Pad {
    pub step: i32,
    pub accept: bool,
    pub back: bool,
    pub refresh: bool,
    pub switch: bool,
    /// Tabs to move: -1 back, 1 on.
    pub tab: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Close,
    Refresh,
    /// Join the listed server with this key.
    Join(String),
    /// Leave the server the game is in.
    Disconnect,
    /// Change mode for, then join, the listed server with this key.
    Switch(String),
    /// Join an address, with its fingerprint if known, under this name.
    Direct {
        name: String,
        address: String,
        fingerprint: Option<String>,
    },
    /// The name typed in.
    Name(String),
    /// Leave the name prompt.
    Back,
    /// Ask for a new name.
    Rename,
    Settings,
    /// Open the browser to sign in with Fluxer.
    FluxerSignIn,
    /// Sign in with Fluxer, then join the listed server with this key.
    FluxerJoin(String),
    FluxerCancel,
    FluxerSignOut,
    /// Play under the Fluxer username.
    FluxerName,
    /// Open SixM's community on Fluxer in the player's web browser.
    FluxerCommunity,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Servers,
    Favourites,
    History,
    Direct,
}

#[derive(Default)]
pub struct State {
    tab: Tab,
    filter: Filter,
    reset_enter_held: bool,
    /// The server whose Fluxer notice is on screen.
    notice: Option<Notice>,
    /// The server History asks about before joining it with Fluxer.
    asked: Option<String>,
    reset_click: bool,
    /// The key of the server picked in the list.
    picked: Option<String>,
    favourites: Vec<String>,
    history: Vec<Visit>,
    address: String,
    fingerprint: String,
    direct_error: Option<&'static str>,
    name: String,
    /// The prompt the name box was last filled for.
    naming: bool,
    /// The interface's size, in percent.
    size: u32,
}

pub fn style(context: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.selection.bg_fill = Color32::from_rgb(120, 50, 90);
    visuals.selection.stroke = egui::Stroke::new(1.0, PINK);
    visuals.hyperlink_color = PINK;
    context.set_visuals(visuals);
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        for (text, font) in style.text_styles.iter_mut() {
            font.size = match text {
                egui::TextStyle::Heading => 22.0,
                egui::TextStyle::Small => 12.0,
                _ => 15.0,
            };
        }
    });
}

/// The pointer, drawn by us while the system shows none (the game hides it).
pub fn cursor(ui: &egui::Ui) {
    let Some(at) = ui.ctx().pointer_latest_pos() else {
        return;
    };
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("sixm-cursor"),
    ));
    let shape =
        [(0.0, 0.0), (0.0, 16.0), (4.5, 12.0), (11.5, 12.0)].map(|(x, y)| at + egui::vec2(x, y));
    painter.add(egui::Shape::convex_polygon(
        shape.to_vec(),
        Color32::WHITE,
        egui::Stroke::new(1.5, Color32::BLACK),
    ));
}

fn ago(seconds: u64) -> String {
    match seconds {
        0..=89 => "just now".into(),
        90..=5399 => format!("{} min ago", (seconds + 30) / 60),
        5400..=129_599 => format!("{} h ago", (seconds + 1800) / 3600),
        _ => format!("{} days ago", (seconds + 43_200) / 86_400),
    }
}

/// Whether `server` is the one the game is in.
fn here(view: &View, server: &Listed) -> bool {
    view.connected
        .is_some_and(|c| c.is(&server.listing.fingerprint, &server.join))
}

/// What leaving that server is called: a join still under way is cancelled.
fn leaving(view: &View) -> &'static str {
    if view.joining.is_some() {
        "Cancel join"
    } else {
        "Disconnect"
    }
}

fn players(server: &Listed) -> String {
    let l = &server.listing;
    if l.max_players > 0 {
        format!("{}/{}", l.occupancy(), l.max_players)
    } else {
        l.occupancy().to_string()
    }
}

/// The screen dimmed and the panel in its middle, a fixed size that what
/// is in it never makes grow; the panel's rectangle.
pub(super) fn panel(ui: &mut egui::Ui) -> egui::Rect {
    let screen = ui.max_rect();
    ui.painter()
        .rect_filled(screen, 0.0, Color32::from_black_alpha(150));
    let size = egui::vec2(
        (screen.width() - 60.0).min(1280.0),
        (screen.height() - 60.0).min(760.0),
    );
    let panel = egui::Rect::from_center_size(screen.center(), size).round();
    let painter = ui.painter();
    painter.rect_filled(
        panel,
        10.0,
        Color32::from_rgba_unmultiplied(22, 22, 28, 245),
    );
    painter.rect_stroke(
        panel,
        10.0,
        egui::Stroke::new(1.0, Color32::from_gray(70)),
        egui::StrokeKind::Inside,
    );
    panel
}

/// `add` laid out top to bottom in `rect`, and kept inside it.
pub(super) fn region<R>(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            add(ui)
        },
    )
    .inner
}

/// A five-pointed star: filled for a favourite, an outline otherwise.
fn paint_star(
    painter: &egui::Painter,
    centre: egui::Pos2,
    radius: f32,
    filled: bool,
    colour: Color32,
) {
    let points: Vec<egui::Pos2> = (0..10)
        .map(|i| {
            let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
            let r = if i % 2 == 0 { radius } else { radius * 0.45 };
            centre + egui::vec2(angle.cos() * r, angle.sin() * r)
        })
        .collect();
    if filled {
        // A star is not convex: its middle, then its five points.
        let inner: Vec<egui::Pos2> = points.iter().skip(1).step_by(2).copied().collect();
        painter.add(egui::Shape::convex_polygon(
            inner,
            colour,
            egui::Stroke::NONE,
        ));
        for k in 0..5 {
            let tip = [points[(2 * k + 9) % 10], points[2 * k], points[2 * k + 1]];
            painter.add(egui::Shape::convex_polygon(
                tip.to_vec(),
                colour,
                egui::Stroke::NONE,
            ));
        }
    }
    painter.add(egui::Shape::closed_line(
        points,
        egui::Stroke::new(1.3, colour),
    ));
}

/// One server in the list, drawn in fixed columns: the star, the name (cut
/// short to fit), the mode and the players. The row, and whether the star
/// was clicked.
fn server_row(
    ui: &mut egui::Ui,
    server: &Listed,
    chosen: bool,
    starred: bool,
    version: u32,
) -> (egui::Response, bool) {
    let height = 32.0;
    let (rect, row) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let star_rect = egui::Rect::from_min_size(rect.min, egui::vec2(height, height));
    let star = ui
        .interact(star_rect, row.id.with("star"), egui::Sense::click())
        .on_hover_text(if starred {
            "Remove from favourites"
        } else {
            "Add to favourites"
        });
    let painter = ui.painter_at(rect);
    let text = ui.visuals().text_color();
    if chosen {
        painter.rect_filled(rect, 5.0, ui.visuals().selection.bg_fill);
    } else if row.hovered() || star.hovered() {
        painter.rect_filled(rect, 5.0, Color32::from_gray(38));
    }
    let star_colour = if starred {
        PINK
    } else if star.hovered() {
        text
    } else {
        DIM
    };
    paint_star(&painter, star_rect.center(), 7.5, starred, star_colour);

    let middle = rect.center().y;
    let body = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let right = rect.right() - 12.0;
    let count = painter.layout_no_wrap(
        players(server),
        body.clone(),
        if list::full(server) { WARN } else { GOOD },
    );
    painter.galley(
        egui::pos2(right - count.size().x, middle - count.size().y / 2.0),
        count,
        GOOD,
    );
    // The players column is 70 wide, the mode's 80 to its left.
    let mode_right = right - 70.0;
    let (story, name) = list::mode(&server.listing.name);
    if let Some(story) = story {
        let tag = painter.layout_no_wrap(
            (if story { "story" } else { "online" }).to_owned(),
            small,
            DIM,
        );
        painter.galley(
            egui::pos2(mode_right - tag.size().x, middle - tag.size().y / 2.0),
            tag,
            DIM,
        );
    }
    let name_left = star_rect.right() + 4.0;
    let colour = if server.listing.version != version {
        DIM
    } else {
        text
    };
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), body, colour);
    job.wrap = egui::text::TextWrapping {
        max_width: (mode_right - 90.0 - name_left).max(24.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let title = painter.layout_job(job);
    painter.galley(
        egui::pos2(name_left, middle - title.size().y / 2.0),
        title,
        colour,
    );
    (row, star.clicked())
}

// Clearing the filters of an empty list.
impl State {
    // Called only when the filtered list is empty. A saved key alone
    // doesn't mean there's a listing we can bring back.
    fn can_reset(&self, servers: &[Listed], failed: bool) -> bool {
        if failed {
            return false;
        }
        match self.tab {
            Tab::Servers => !servers.is_empty(),
            Tab::Favourites => servers.iter().any(|s| self.favourites.contains(&s.key)),
            _ => false,
        }
    }

    // Typed Enter arrives as press + release together, even on repeat.
    // Wait for physical release AND a frame without queued Enter events.
    fn join_enter(&mut self, pulse: bool, down: bool) -> bool {
        self.reset_enter_held &= down || pulse;
        pulse && !self.reset_enter_held
    }

    fn reset_filters(&mut self) {
        self.reset_enter_held = true;
        self.filter = Filter {
            sort: self.filter.sort,
            ..Filter::default()
        };
    }
}

impl State {
    pub fn load(dir: &Path) -> Self {
        Self {
            favourites: store::favourites(dir),
            history: store::history(dir),
            size: store::size(dir),
            ..Self::default()
        }
    }

    pub fn joined(&mut self, dir: &Path, visit: Visit) {
        self.history = store::visited(std::mem::take(&mut self.history), visit);
        let _ = store::save_history(dir, &self.history);
    }

    /// The interface's size in percent.
    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn set_size(&mut self, dir: &Path, percent: u32) {
        self.size = store::clamp_size(percent);
        let _ = store::save_size(dir, self.size);
    }

    fn star(&mut self, dir: &Path, key: &str) {
        match self.favourites.iter().position(|k| k == key) {
            Some(at) => {
                self.favourites.remove(at);
            }
            None => self.favourites.push(key.to_owned()),
        }
        let _ = store::save_favourites(dir, &self.favourites);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, view: &View, dir: &Path, actions: &mut Vec<Action>) {
        let panel = panel(ui);
        region(ui, panel.shrink(20.0), |ui| match &view.naming {
            Some(naming) => self.name_prompt(ui, naming, actions),
            None => {
                self.naming = false;
                self.browser(ui, view, dir, actions);
            }
        });
    }

    fn name_prompt(&mut self, ui: &mut egui::Ui, naming: &Naming, actions: &mut Vec<Action>) {
        let first = !std::mem::replace(&mut self.naming, true);
        if first {
            self.name = naming.saved.to_owned();
        }
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(
                RichText::new(if naming.required {
                    "Welcome to SixM"
                } else {
                    "Your name"
                })
                .heading()
                .color(PINK),
            );
            ui.add_space(6.0);
            ui.label(match naming.server {
                Some(server) => format!("{server} asks every player for a name."),
                None => "Choose the name other players will see.".to_owned(),
            });
            ui.add_space(18.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .char_limit(16)
                    .desired_width(300.0)
                    .margin(egui::Margin::symmetric(12, 9))
                    .align(egui::Align2::LEFT_CENTER)
                    .font(egui::TextStyle::Heading),
            );
            // The hint drawn by us, clear of the text cursor (egui draws its
            // own under the cursor), and gone once something is typed.
            if self.name.is_empty() {
                let font = egui::TextStyle::Heading.resolve(ui.style());
                ui.painter().text(
                    egui::pos2(edit.rect.left() + 12.0 + 8.0, edit.rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Type your name",
                    font,
                    DIM.gamma_multiply(0.8),
                );
            }
            // The box keeps the keys: nothing else on this screen types.
            if first || ui.ctx().memory(|memory| memory.focused().is_none()) {
                edit.request_focus();
            }
            let valid = (naming.valid)(self.name.trim());
            let shown = larp_net::names::softened(self.name.trim());
            ui.add_space(4.0);
            ui.label(RichText::new(naming.hint).color(DIM));
            if let Some(note) = naming.note {
                ui.colored_label(WARN, note);
            } else if shown.is_none() {
                ui.colored_label(RED, "That name is not allowed. Choose another.");
            } else if !self.name.is_empty() && !valid {
                ui.colored_label(WARN, "That name can't be used yet.");
            } else if let Some(shown) = shown.filter(|s| s != self.name.trim()) {
                ui.colored_label(WARN, format!("Players will see {shown}"));
            }
            ui.add_space(14.0);
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let go = ui
                .add_enabled(
                    valid,
                    egui::Button::new(if naming.server.is_some() {
                        "Save and join"
                    } else {
                        "Save"
                    }),
                )
                .clicked();
            if (go || enter) && valid {
                actions.push(Action::Name(self.name.trim().to_owned()));
            } else if enter {
                edit.request_focus();
            }
            if !naming.required || naming.server.is_some() {
                ui.add_space(4.0);
                if ui.button("Back").clicked() || escape {
                    actions.push(Action::Back);
                }
            }
            ui.add_space(22.0);
            for line in naming.rules.lines() {
                ui.label(RichText::new(line).small().color(DIM));
            }
        });
    }

    fn browser(&mut self, ui: &mut egui::Ui, view: &View, dir: &Path, actions: &mut Vec<Action>) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) || view.pad.back {
            actions.push(Action::Close);
        }
        if view.pad.refresh {
            actions.push(Action::Refresh);
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("SixM").heading().color(PINK));
            ui.label(RichText::new("servers").heading());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    actions.push(Action::Close);
                }
                let mut size = self.size;
                egui::ComboBox::from_id_salt("size")
                    .selected_text(format!("Size {size}%"))
                    .show_ui(ui, |ui| {
                        for choice in store::SIZES {
                            ui.selectable_value(&mut size, choice, format!("{choice}%"));
                        }
                    })
                    .response
                    .on_hover_text("Ctrl and + or - change it too");
                if size != self.size {
                    self.set_size(dir, size);
                }
                if ui.button("Settings").clicked() {
                    actions.push(Action::Settings);
                }
                if ui.button("Change name").clicked() {
                    actions.push(Action::Rename);
                }
                ui.label(RichText::new(format!("Playing as {}", view.name)).color(DIM));
                ui.separator();
                fluxer_status(ui, &view.fluxer, actions);
            });
        });
        ui.horizontal(|ui| {
            for (tab, title) in [
                (Tab::Servers, "Servers"),
                (Tab::Favourites, "Favourites"),
                (Tab::History, "History"),
                (Tab::Direct, "Direct connect"),
            ] {
                ui.selectable_value(&mut self.tab, tab, title);
            }
        });
        if view.pad.tab != 0 {
            const TABS: [Tab; 4] = [Tab::Servers, Tab::Favourites, Tab::History, Tab::Direct];
            let at = TABS.iter().position(|&t| t == self.tab).unwrap_or(0) as i32;
            self.tab = TABS[(at + view.pad.tab).rem_euclid(TABS.len() as i32) as usize];
        }
        ui.separator();
        let foot = 58.0;
        let body = ui.available_height() - foot;
        ui.allocate_ui(egui::vec2(ui.available_width(), body), |ui| {
            ui.set_min_height(body);
            match self.tab {
                Tab::Servers | Tab::Favourites => self.servers(ui, view, dir, actions),
                Tab::History => self.history(ui, view, actions),
                Tab::Direct => self.direct(ui, actions),
            }
        });
        ui.separator();
        // Enter does what the picked server's button says.
        let enter = if matches!(self.tab, Tab::Servers | Tab::Favourites)
            && view
                .servers
                .iter()
                .any(|s| self.picked.as_ref() == Some(&s.key) && here(view, s))
        {
            if view.joining.is_some() {
                "cancel join"
            } else {
                "disconnect"
            }
        } else {
            "join"
        };
        ui.horizontal(|ui| {
            if let Some(joining) = view.joining {
                ui.spinner();
                ui.label(format!("Joining {joining}..."));
            } else if let Some((note, [r, g, b])) = view.note {
                ui.colored_label(Color32::from_rgb(r, g, b), note);
            } else if let Some(failed) = view.fluxer.failed {
                ui.colored_label(RED, failed);
            } else if let Some(error) = view.error {
                ui.colored_label(RED, format!("The server list could not be read: {error}"));
            } else {
                ui.label(
                    RichText::new(format!(
                        "{}: open or close    Enter: {enter}    {}: console{}",
                        view.menu_key,
                        view.console_key,
                        if view.tab_buttons.is_empty() {
                            String::new()
                        } else {
                            format!("    {}: tabs", view.tab_buttons)
                        }
                    ))
                    .color(DIM),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Join Us on Fluxer").clicked() {
                    actions.push(Action::FluxerCommunity);
                }
            });
        });
    }

    fn servers(&mut self, ui: &mut egui::Ui, view: &View, dir: &Path, actions: &mut Vec<Action>) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter.search)
                    .hint_text("Search name, description or tag")
                    .desired_width(260.0),
            );
            egui::ComboBox::from_id_salt("sort")
                .selected_text(match self.filter.sort {
                    Sort::Players => "Most players",
                    Sort::Name => "Name",
                    Sort::Seen => "Last seen",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.sort, Sort::Players, "Most players");
                    ui.selectable_value(&mut self.filter.sort, Sort::Name, "Name");
                    ui.selectable_value(&mut self.filter.sort, Sort::Seen, "Last seen");
                });
            egui::ComboBox::from_id_salt("mode")
                .selected_text(match self.filter.mode {
                    Mode::Any => "Any mode",
                    Mode::Story => "Story",
                    Mode::Free => "Online",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.mode, Mode::Any, "Any mode");
                    ui.selectable_value(&mut self.filter.mode, Mode::Story, "Story");
                    ui.selectable_value(&mut self.filter.mode, Mode::Free, "Online");
                });
            ui.checkbox(&mut self.filter.hide_empty, "Hide empty");
            ui.checkbox(&mut self.filter.hide_full, "Hide full");
            ui.checkbox(&mut self.filter.hide_other, "Hide other versions");
            if ui.button("Refresh").clicked() {
                actions.push(Action::Refresh);
            }
            if view.reading {
                ui.spinner();
            }
        });
        ui.add_space(4.0);
        let mut shown = list::shown(view.servers, &self.filter, view.version);
        if self.tab == Tab::Favourites {
            shown.retain(|&i| self.favourites.contains(&view.servers[i].key));
        }
        // The keys and the pad move the pick and join it.
        let at = self
            .picked
            .as_ref()
            .and_then(|k| shown.iter().position(|&i| &view.servers[i].key == k));
        let step = view.pad.step
            + ui.input(|i| {
                i32::from(i.key_pressed(egui::Key::ArrowDown))
                    - i32::from(i.key_pressed(egui::Key::ArrowUp))
            });
        let mut moved = false;
        if !shown.is_empty() && (step != 0 || at.is_none()) {
            let next = match at {
                Some(at) => (at as i32 + step).rem_euclid(shown.len() as i32) as usize,
                None => 0,
            };
            self.picked = Some(view.servers[shown[next]].key.clone());
            moved = step != 0;
        }
        let picked = shown
            .iter()
            .map(|&i| &view.servers[i])
            .find(|s| self.picked.as_ref() == Some(&s.key));
        let typing = ui.ctx().memory(|memory| memory.focused().is_some());
        let held = self.reset_enter_held && super::mouse::down(super::vk::ENTER);
        let enter = self.join_enter(ui.input(|i| i.key_pressed(egui::Key::Enter)), held) && !typing;
        if let Some(server) = picked {
            if here(view, server) {
                if enter || view.pad.accept {
                    actions.push(Action::Disconnect);
                }
            } else if view.pad.switch && view.confirm == Some(server.key.as_str()) {
                actions.push(Action::Switch(server.key.clone()));
            } else if enter || view.pad.accept {
                if !needs_fluxer(&server.listing) {
                    actions.push(Action::Join(server.key.clone()));
                } else if !view.fluxer.waiting
                    && !view.fluxer.finishing
                    && self.notice.as_ref().is_some_and(|n| {
                        n.read(&server.key, ui.input(|i| i.time), ui.ctx().cumulative_frame_nr())
                    })
                {
                    actions.push(Action::FluxerJoin(server.key.clone()));
                }
            }
        }

        // The list on the left, the server picked on the right.
        let body = ui.available_rect_before_wrap();
        let split = (body.left() + body.width() * 0.58).round();
        ui.painter().vline(
            split,
            body.y_range(),
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
        let list_rect = egui::Rect::from_min_max(body.min, egui::pos2(split - 10.0, body.max.y));
        let detail_rect = egui::Rect::from_min_max(egui::pos2(split + 12.0, body.min.y), body.max);
        region(ui, list_rect, |ui| {
            if shown.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    let reset = !view.reading && self.can_reset(view.servers, view.error.is_some());
                    let message = if view.reading {
                        "Reading the server list..."
                    } else if view.error.is_some() {
                        "Server list unavailable. Refresh to check again."
                    } else if reset {
                        "No server matches the search and filters."
                    } else if self.tab != Tab::Favourites {
                        "No servers are listed right now."
                    } else if self.favourites.is_empty() {
                        "No favourites yet. Star a server to keep it here."
                    } else {
                        "None of your favourites are listed right now."
                    };
                    ui.label(RichText::new(message).color(DIM));
                    if reset {
                        let clear = ui.button("Clear search and filters");
                        if clear.clicked() || view.pad.accept {
                            // Keep this frame empty: only a fresh input may join.
                            self.reset_click = clear.clicked_by(egui::PointerButton::Primary);
                            self.reset_filters();
                        }
                    }
                });
                return;
            }
            if !view.reading && view.error.is_some() {
                ui.colored_label(WARN, "Refresh failed. Showing cached servers.");
            }
            egui::ScrollArea::vertical()
                .id_salt("servers")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for &i in &shown {
                        let server = &view.servers[i];
                        let chosen = self.picked.as_deref() == Some(server.key.as_str());
                        let starred = self.favourites.contains(&server.key);
                        let (row, star) = server_row(ui, server, chosen, starred, view.version);
                        if moved && chosen {
                            row.scroll_to_me(None);
                        }
                        if star {
                            self.star(dir, &server.key);
                        } else if row.double_clicked()
                            && !self.reset_click
                            && !needs_fluxer(&server.listing)
                            && !here(view, server)
                        {
                            actions.push(Action::Join(server.key.clone()));
                        } else if row.clicked() {
                            // The second click on Clear may land on a restored row.
                            self.reset_click = false;
                            self.picked = Some(server.key.clone());
                        }
                    }
                });
        });
        region(ui, detail_rect, |ui| match picked {
            Some(server) => self.detail(ui, view, dir, server, actions),
            None => {
                ui.label(RichText::new("Pick a server to see who is on it.").color(DIM));
            }
        });
    }

    fn detail(
        &mut self,
        ui: &mut egui::Ui,
        view: &View,
        dir: &Path,
        server: &Listed,
        actions: &mut Vec<Action>,
    ) {
        let l = &server.listing;
        let (story, name) = list::mode(&l.name);
        ui.label(RichText::new(name).heading());
        ui.horizontal_wrapped(|ui| {
            if let Some(story) = story {
                ui.label(RichText::new(if story { "Story mode" } else { "Online" }).color(PINK));
            }
            for tag in l.tags.iter().filter(|t| !t.starts_with("fluxer")).take(8) {
                ui.label(RichText::new(tag).small().color(DIM));
            }
        });
        let fluxer_required = needs_fluxer(l);
        if fluxer_required {
            let said = ui.colored_label(PINK, FLUXER_SHARED).rect;
            let (now, frame) = (ui.input(|i| i.time), ui.ctx().cumulative_frame_nr());
            // Pushed out by a long name or many tags, it wasn't read.
            let whole = ui.clip_rect().expand(1.0).contains_rect(said);
            self.notice = whole.then(|| Notice::shown(self.notice.take(), &server.key, now, frame));
            // The server names its players after their Fluxer account.
            ui.label(
                RichText::new(match view.fluxer.account {
                    Some(account) => format!("You play here as {account}, your Fluxer name."),
                    None => "You play here under your Fluxer name.".to_owned(),
                })
                .color(DIM),
            );
        }
        // Signing in first, then joining, where the server needs it and the
        // player has nothing to show it.
        let sign_in_first = fluxer_required && view.fluxer.account.is_none();
        if !l.description.is_empty() {
            ui.add_space(4.0);
            ui.label(&l.description);
        }
        ui.add_space(8.0);
        if l.version == view.version {
            ui.colored_label(GOOD, "Protocol matches. The server may still require a newer build.");
        } else {
            ui.colored_label(
                WARN,
                format!("Runs protocol {} (yours is {}). {}", l.version, view.version,
                    if l.version > view.version { "Update SixM and restart." } else { "Ask the host to update SixM." }),
            );
        }
        ui.label(
            RichText::new(format!(
                "Last heard from {}",
                ago(view.now.saturating_sub(server.seen))
            ))
            .color(DIM),
        );
        if l.fingerprint.len() >= 16 {
            ui.label(
                RichText::new(format!("Fingerprint {}...", &l.fingerprint[..16]))
                    .small()
                    .color(DIM),
            );
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let switching = view.confirm == Some(server.key.as_str());
            let current = here(view, server);
            let text = if current {
                leaving(view)
            } else if switching {
                "Switch mode and join"
            } else if sign_in_first {
                "Sign in with Fluxer and join"
            } else if fluxer_required {
                "Join with Fluxer"
            } else {
                "Join"
            };
            if ui
                .add_enabled(
                    current
                        || (view.joining.is_none()
                            && !view.fluxer.waiting
                            && !view.fluxer.finishing
                            && l.version == view.version),
                    egui::Button::new(RichText::new(text).strong()),
                )
                .clicked()
            {
                actions.push(if current {
                    Action::Disconnect
                } else if switching {
                    Action::Switch(server.key.clone())
                } else if fluxer_required {
                    Action::FluxerJoin(server.key.clone())
                } else {
                    Action::Join(server.key.clone())
                });
            }
            let starred = self.favourites.contains(&server.key);
            if ui
                .button(if starred {
                    "Remove favourite"
                } else {
                    "Add favourite"
                })
                .clicked()
            {
                self.star(dir, &server.key);
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(format!("Players ({})", players(server))).strong());
        egui::ScrollArea::vertical()
            .id_salt("players")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if l.occupancy() == 0 {
                    ui.label(RichText::new("Nobody is on right now.").color(DIM));
                }
                for player in &l.players {
                    ui.label(player);
                }
                let others = l.occupancy() - l.players.len();
                if others > 0 {
                    ui.label(RichText::new(format!("+{others} more")).color(DIM));
                }
            });
    }

    fn history(&mut self, ui: &mut egui::Ui, view: &View, actions: &mut Vec<Action>) {
        if self.history.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Servers you join are kept here.").color(DIM))
            });
            return;
        }
        // Above the list, where nothing scrolls it out of sight.
        let asked = self.asked.as_ref().and_then(|k| view.servers.iter().find(|s| &s.key == k && needs_fluxer(&s.listing)));
        let busy = view.joining.is_some() || view.fluxer.waiting || view.fluxer.finishing;
        if let Some(server) = asked {
            ui.add(egui::Label::new(RichText::new(list::mode(&server.listing.name).1).strong()).truncate());
            ui.colored_label(PINK, FLUXER_SHARED);
            let mut done = false;
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Join with Fluxer")).clicked() {
                    actions.push(Action::FluxerJoin(server.key.clone()));
                    done = true;
                }
                done |= ui.button("Cancel").clicked();
            });
            ui.separator();
            if done {
                self.asked = None;
            }
        }
        let mut ask = None;
        egui::ScrollArea::vertical()
            .id_salt("history")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for visit in &self.history {
                    // A server still listed is joined as the list has it now.
                    let listed = view
                        .servers
                        .iter()
                        .find(|s| !visit.key.is_empty() && s.key == visit.key);
                    // It may require Fluxer only since the last visit.
                    let fluxer = listed.is_some_and(|s| needs_fluxer(&s.listing));
                    let current = match listed {
                        Some(listed) => here(view, listed),
                        None => view
                            .connected
                            .is_some_and(|c| c.is(&visit.fingerprint, &visit.join)),
                    };
                    ui.horizontal(|ui| {
                        let text = if current {
                            leaving(view)
                        } else if fluxer {
                            "Join with Fluxer..."
                        } else {
                            "Join"
                        };
                        let free = if fluxer {
                            !busy
                        } else {
                            view.joining.is_none()
                        };
                        if ui
                            .add_enabled(current || free, egui::Button::new(text))
                            .clicked()
                        {
                            match listed {
                                _ if current => actions.push(Action::Disconnect),
                                Some(listed) if fluxer => ask = Some(listed.key.clone()),
                                Some(listed) => actions.push(Action::Join(listed.key.clone())),
                                None => actions.push(Action::Direct {
                                    name: visit.name.clone(),
                                    address: visit.join.clone(),
                                    fingerprint: (!visit.fingerprint.is_empty())
                                        .then(|| visit.fingerprint.clone()),
                                }),
                            }
                        }
                        ui.label(list::mode(&visit.name).1);
                        ui.label(RichText::new(&visit.join).color(DIM));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(ago(view.now.saturating_sub(visit.at))).color(DIM),
                            );
                        });
                    });
                }
            });
        if ask.is_some() {
            self.asked = ask;
        }
    }

    fn direct(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.add_space(10.0);
        ui.label("Join a server by its address.");
        ui.add_space(6.0);
        egui::Grid::new("direct")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("Address");
                ui.add(
                    egui::TextEdit::singleline(&mut self.address)
                        .hint_text("host:port")
                        .desired_width(360.0),
                );
                ui.end_row();
                ui.label("Fingerprint");
                ui.add(
                    egui::TextEdit::singleline(&mut self.fingerprint)
                        .hint_text("optional, 64 letters and digits")
                        .desired_width(520.0),
                );
                ui.end_row();
            });
        ui.add_space(4.0);
        if self.fingerprint.trim().is_empty() {
            ui.colored_label(
                WARN,
                "Without a fingerprint the server can't be checked: only join addresses you trust.",
            );
        }
        ui.label(
            RichText::new("Ctrl+V pastes. A server's host can give you both from its console.")
                .color(DIM),
        );
        ui.add_space(8.0);
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.button(RichText::new("Connect").strong()).clicked() || enter {
            match store::direct(&self.address, &self.fingerprint) {
                Ok((address, fingerprint)) => {
                    self.direct_error = None;
                    actions.push(Action::Direct {
                        name: address.clone(),
                        address,
                        fingerprint,
                    });
                }
                Err(why) => self.direct_error = Some(why),
            }
        }
        if let Some(why) = self.direct_error {
            ui.colored_label(RED, why);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_waits_for_release_and_drain() {
        let mut state = State::default();
        state.reset_filters();
        for pulse in [true, false, true, true] {
            assert!(!state.join_enter(pulse, true));
        }
        assert!(!state.join_enter(true, false));
        assert!(!state.join_enter(false, false));
        assert!(state.join_enter(true, false));
    }

    #[test]
    fn enter_joins_with_fluxer_only_after_the_notice() {
        let n = Notice::shown(None, "a", 10.0, 1);
        assert!(!n.read("a", 10.1, 2), "only just shown");
        let n = Notice::shown(Some(n), "a", 10.6, 2);
        assert!(n.read("a", 10.7, 3));
        assert!(!n.read("b", 10.7, 3), "another server's");
        assert!(!n.read("a", 10.7, 5), "gone from the screen since");
        // Another server, or back after a while: from the start.
        assert!(!Notice::shown(Some(n), "b", 10.8, 3).read("b", 10.9, 4));
        let back = Notice::shown(Some(Notice { key: "a".into(), since: 1.0, frame: 3 }), "a", 20.0, 9);
        assert!(!back.read("a", 20.1, 10));
    }

    #[test]
    fn reset_needs_a_listed_key_on_this_tab() {
        let servers = [Listed {
            key: "listed".into(),
            listing: Default::default(),
            join: String::new(),
            seen: 0,
        }];
        let mut state = State::default();
        assert!(!state.can_reset(&[], false));
        assert!(state.can_reset(&servers, false));
        state.tab = Tab::Favourites;
        assert!(!state.can_reset(&servers, false));
        state.favourites.push("missing".into());
        assert!(!state.can_reset(&servers, false));
        state.favourites.push("listed".into());
        assert!(!state.can_reset(&servers, true));
        assert!(state.can_reset(&servers, false));
        assert!(!state.can_reset(&[], false));
        state.filter = Filter {
            search: "absent".into(),
            sort: Sort::Seen,
            mode: Mode::Free,
            hide_empty: true,
            hide_full: true,
            hide_other: true,
        };
        assert!(list::shown(&servers, &state.filter, 1).is_empty());
        state.reset_filters();
        assert_eq!(
            state.filter,
            Filter {
                sort: Sort::Seen,
                ..Filter::default()
            }
        );
        assert_eq!(list::shown(&servers, &state.filter, 1), vec![0]);
        assert!(state.tab == Tab::Favourites && state.can_reset(&servers, false));
        assert_eq!(state.favourites.len(), 2);
    }

    #[test]
    fn times_past_read_as_a_player_would_say_them() {
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(89), "just now");
        assert_eq!(ago(120), "2 min ago");
        assert_eq!(ago(2 * 3600), "2 h ago");
        assert_eq!(ago(3 * 86_400), "3 days ago");
    }

    fn text_at(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() / 2.0),
            egui::Shape::Vec(v) => v.iter().find_map(|s| text_at(s, text)),
            _ => None,
        }
    }

    #[test]
    fn join_us_on_fluxer_sits_bottom_right_and_asks_for_the_community() {
        let view = View {
            servers: &[],
            reading: false,
            error: None,
            note: None,
            confirm: None,
            joining: None,
            connected: None,
            naming: None,
            name: "Ann",
            version: larp_net::proto::VERSION,
            now: 0,
            menu_key: "F8",
            console_key: "F9",
            tab_buttons: "",
            pad: Pad::default(),
            fluxer: Fluxer::default(),
        };
        let (context, mut state, mut time) = (egui::Context::default(), State::default(), 1.0);
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0),
                )),
                time: Some(time),
                events,
                focused: true,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = context.clone().run_ui(raw, |ui| {
                state.show(ui, &view, Path::new("."), &mut actions)
            });
            output.textures_delta.clear();
            (actions, output)
        };
        frame(vec![]);
        let (_, out) = frame(vec![]);
        let at = out
            .shapes
            .iter()
            .find_map(|s| text_at(&s.shape, "Join Us on Fluxer"))
            .expect("the button is drawn");
        // The panel is 1280 x 760 in the middle of the screen: its bottom
        // right corner is at (1600, 920).
        assert!(at.x > 1300.0 && at.x < 1600.0, "{at:?}");
        assert!(at.y > 840.0 && at.y < 920.0, "{at:?}");
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![press(true)]);
        assert_eq!(frame(vec![press(false)]).0, [Action::FluxerCommunity]);
    }

    #[test]
    fn the_server_joined_says_disconnect_and_the_others_join() {
        let print = "ab".repeat(32);
        let listed = |name: &str, players: usize, fingerprint: &str, join: &str| Listed {
            listing: larp_net::list::Listing {
                name: name.into(),
                fingerprint: fingerprint.into(),
                players: (0..players).map(|i| format!("p{i}")).collect(),
                version: larp_net::proto::VERSION,
                ..Default::default()
            },
            key: name.into(),
            join: join.into(),
            seen: 0,
        };
        // Joined by name; listed by its address, under the same certificate.
        let servers = [
            listed("Here", 3, &print, "203.0.113.5:30120"),
            listed("There", 1, &"cd".repeat(32), "203.0.113.6:30120"),
        ];
        let mut view = View {
            servers: &servers,
            reading: false,
            error: None,
            note: None,
            confirm: None,
            joining: None,
            connected: Some(list::Connected {
                address: "play.example.org",
                pin: Some(&print),
            }),
            naming: None,
            name: "Ann",
            version: larp_net::proto::VERSION,
            now: 0,
            menu_key: "F8",
            console_key: "F9",
            tab_buttons: "",
            pad: Pad::default(),
            fluxer: Fluxer::default(),
        };
        let (context, mut state, mut time) = (egui::Context::default(), State::default(), 1.0);
        let mut frame = |view: &View, events: Vec<egui::Event>| {
            time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0),
                )),
                time: Some(time),
                events,
                focused: true,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = context
                .clone()
                .run_ui(raw, |ui| state.show(ui, view, Path::new("."), &mut actions));
            output.textures_delta.clear();
            (actions, output)
        };
        let drawn =
            |out: &egui::FullOutput, text| out.shapes.iter().find_map(|s| text_at(&s.shape, text));
        let click = |at| {
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            [
                vec![egui::Event::PointerMoved(at)],
                vec![press(true)],
                vec![press(false)],
            ]
        };
        frame(&view, vec![]);
        // The fullest is picked first: the one the game is in.
        let (_, out) = frame(&view, vec![]);
        let at = drawn(&out, "Disconnect").expect("its button says Disconnect");
        assert!(drawn(&out, "Join").is_none());
        let mut actions = Vec::new();
        for events in click(at) {
            actions = frame(&view, events).0;
        }
        assert_eq!(actions, [Action::Disconnect]);
        // Enter does what the button says.
        let enter = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&view, vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0))]);
        assert_eq!(
            frame(&view, vec![enter(true), enter(false)]).0,
            [Action::Disconnect]
        );
        // While it is still being joined, the same button cancels the join.
        view.joining = Some("Here");
        let (_, out) = frame(&view, vec![]);
        assert!(drawn(&out, "Disconnect").is_none());
        let at = drawn(&out, "Cancel join").expect("its button says Cancel join");
        for events in click(at) {
            actions = frame(&view, events).0;
        }
        assert_eq!(actions, [Action::Disconnect]);
        view.joining = None;
        // Out of it, the button joins again, live.
        view.connected = None;
        let (_, out) = frame(&view, vec![]);
        assert!(drawn(&out, "Disconnect").is_none());
        assert!(drawn(&out, "Join").is_some());
        // The other server only ever joins.
        view.connected = Some(list::Connected {
            address: "203.0.113.5",
            pin: None,
        });
        view.pad.step = 1;
        frame(&view, vec![]);
        view.pad.step = 0;
        let (_, out) = frame(&view, vec![]);
        assert!(drawn(&out, "Disconnect").is_none());
        let at = drawn(&out, "Join").expect("There joins");
        // Not while another join is under way.
        view.joining = Some("Here");
        for events in click(at) {
            actions = frame(&view, events).0;
        }
        assert!(actions.is_empty());
        view.joining = None;
        for events in click(at) {
            actions = frame(&view, events).0;
        }
        assert_eq!(actions, [Action::Join("There".into())]);
    }
}

const FLUXER_SHARED: &str = "Fluxer required: this server and its players see your Fluxer name and profile.";

/// How long the notice is on screen before Enter or the pad joins.
const NOTICE: f64 = 0.5;

/// Which server's Fluxer notice is drawn, since when, and in which frame last.
struct Notice {
    key: String,
    since: f64,
    frame: u64,
}

impl Notice {
    /// After drawing it for `key`: the time goes on only if the frame before had it too.
    fn shown(before: Option<Self>, key: &str, now: f64, frame: u64) -> Self {
        match before {
            Some(n) if n.key == key && n.frame + 1 >= frame => Self { frame, ..n },
            _ => Self { key: key.to_owned(), since: now, frame },
        }
    }

    /// Whether the player had it in front of them for `key` until now.
    fn read(&self, key: &str, now: f64, frame: u64) -> bool {
        self.key == key && self.frame + 1 >= frame && now - self.since >= NOTICE
    }
}

/// Whether joining shares the player's Fluxer account: said beside every
/// button that does.
fn needs_fluxer(l: &larp_net::list::Listing) -> bool {
    l.tags.iter().any(|t| t == "fluxer-required")
}

/// The top bar's Fluxer part (drawn right to left).
fn fluxer_status(ui: &mut egui::Ui, fluxer: &Fluxer, actions: &mut Vec<Action>) {
    if let Some(account) = fluxer.account {
        if ui.small_button("Sign out").clicked() {
            actions.push(Action::FluxerSignOut);
        }
        if fluxer.name_fits
            && ui
                .small_button("Use as name")
                .on_hover_text("Play under your Fluxer username")
                .clicked()
        {
            actions.push(Action::FluxerName);
        }
        ui.label(RichText::new(account).color(PINK));
        ui.label(RichText::new("Fluxer:").color(DIM));
    } else if fluxer.waiting {
        if ui.small_button("Cancel").clicked() {
            actions.push(Action::FluxerCancel);
        }
        ui.label(RichText::new("Finish signing in in your browser").color(DIM));
        ui.spinner();
    } else if fluxer.finishing {
        if ui.button("Cancel").clicked() {
            actions.push(Action::FluxerCancel);
        }
        ui.label(RichText::new("Signing in...").color(DIM));
        ui.spinner();
    } else if ui
        .button(RichText::new("Sign in with Fluxer").color(PINK))
        .on_hover_text(
            "Opens your browser. Only servers you join with Fluxer receive your account.",
        )
        .clicked()
    {
        actions.push(Action::FluxerSignIn);
    }
}
