//! The window: what is on this PC, which PSdZData to use, what will change, Apply / Undo.

use crate::{all_full, Data, Machine, Plan, Step};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Stroke};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

/// What the window needs from the PC. The real one talks to the registry and the disk; tests use a fake one.
pub trait Backend: Send + Sync + 'static {
    fn scan(&self) -> Scan;
    fn plan(&self, m: &Machine, pick: Option<&Path>) -> Result<Plan, String>;
    fn apply(&self, m: &Machine, plan: &Plan) -> Result<(), String>;
    fn undo(&self) -> Result<Vec<String>, String>;
    fn has_undo(&self) -> bool;
    fn running(&self) -> Vec<String>;
    fn pick_folder(&self) -> Option<PathBuf>;
}

pub struct Scan {
    pub machine: Machine,
    /// ISTA's built-in default from ISTAGUI.exe.config.
    pub config_default: Option<String>,
}

#[derive(Clone, PartialEq)]
enum Choice {
    Found(usize),
    Custom(PathBuf),
    Nothing,
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Good,
    Bad,
}

pub struct App {
    backend: Arc<dyn Backend>,
    scan_rx: Option<mpsc::Receiver<Scan>>,
    scan: Option<Scan>,
    packs: Vec<Data>,
    choice: Choice,
    plan: Option<Result<Plan, String>>,
    busy: Vec<String>,
    has_undo: bool,
    confirm_undo: bool,
    result: Option<(Tone, String, Vec<String>)>,
    styled: bool,
}

const BG: Color32 = Color32::from_rgb(0x12, 0x14, 0x18);
const CARD: Color32 = Color32::from_rgb(0x1b, 0x1e, 0x24);
const LINE: Color32 = Color32::from_rgb(0x2a, 0x2e, 0x36);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xeb);
const DIM: Color32 = Color32::from_rgb(0x8b, 0x92, 0x9c);
const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x81, 0xf7);
const GOOD: Color32 = Color32::from_rgb(0x3f, 0xb9, 0x50);
const WARN: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);
const BAD: Color32 = Color32::from_rgb(0xf8, 0x51, 0x49);

fn tone_color(t: Tone) -> Color32 {
    match t {
        Tone::Good => GOOD,
        Tone::Bad => BAD,
    }
}

/// Segoe UI from Windows when present (it is on every Windows PC); egui's own font otherwise.
fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, file) in [("segoe", r"C:\Windows\Fonts\segoeui.ttf"), ("segoe-sb", r"C:\Windows\Fonts\seguisb.ttf")] {
        if let Ok(bytes) = std::fs::read(file) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
        }
    }
    if fonts.font_data.contains_key("segoe") {
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    let bold = if fonts.font_data.contains_key("segoe-sb") { "segoe-sb" } else { "Ubuntu-Light" };
    fonts.families.insert(FontFamily::Name("bold".into()), vec![bold.into(), "Ubuntu-Light".into()]);
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.override_text_color = Some(TEXT);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x26, 0x2a, 0x31);
    v.widgets.inactive.bg_fill = Color32::from_rgb(0x26, 0x2a, 0x31);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x30, 0x35, 0x3e);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0x36, 0x3c, 0x46);
    v.selection.bg_fill = ACCENT;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 7.0);
        s.spacing.button_padding = egui::vec2(16.0, 8.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(13.0));
    });
}

fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, FontFamily::Name("bold".into())))
}

fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(title, 13.0).color(DIM));
            ui.add_space(4.0);
            add(ui);
        });
    ui.add_space(10.0);
}

fn dot(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.5, c);
}

fn path_text(p: impl AsRef<str>) -> RichText {
    RichText::new(p.as_ref()).monospace().color(DIM)
}

impl App {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        let mut app = Self::empty(backend);
        app.start_scan();
        app
    }

    /// A window that already has its scan (tests and screenshots).
    pub fn with_scan(backend: Arc<dyn Backend>, scan: Scan) -> Self {
        let mut app = Self::empty(backend);
        app.take_scan(scan);
        app
    }

    fn empty(backend: Arc<dyn Backend>) -> Self {
        App {
            backend,
            scan_rx: None,
            scan: None,
            packs: vec![],
            choice: Choice::Nothing,
            plan: None,
            busy: vec![],
            has_undo: false,
            confirm_undo: false,
            result: None,
            styled: false,
        }
    }

    fn start_scan(&mut self) {
        let (tx, rx) = mpsc::channel();
        let b = self.backend.clone();
        std::thread::spawn(move || {
            let _ = tx.send(b.scan());
        });
        self.scan_rx = Some(rx);
        self.scan = None;
        self.plan = None;
    }

    fn take_scan(&mut self, scan: Scan) {
        self.packs = all_full(&scan.machine);
        // Keep a folder the person chose by hand across a fresh look.
        if !matches!(self.choice, Choice::Custom(_)) {
            self.choice = if self.packs.is_empty() { Choice::Nothing } else { Choice::Found(0) };
        }
        self.scan = Some(scan);
        self.refresh();
    }

    fn refresh(&mut self) {
        self.busy = self.backend.running();
        self.has_undo = self.backend.has_undo();
        self.replan();
    }

    fn pick_path(&self) -> Option<PathBuf> {
        match &self.choice {
            Choice::Found(i) => self.packs.get(*i).map(|d| d.dir.clone()),
            Choice::Custom(p) => Some(p.clone()),
            Choice::Nothing => None,
        }
    }

    fn replan(&mut self) {
        self.plan = match (&self.scan, &self.choice) {
            (Some(s), _) if s.machine.ista.is_none() => None,
            (Some(_), Choice::Nothing) => None,
            (Some(s), _) => Some(self.backend.plan(&s.machine, self.pick_path().as_deref())),
            (None, _) => None,
        };
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        if !self.styled {
            style(ui.ctx());
            self.styled = true;
        }
        if let Some(rx) = &self.scan_rx {
            match rx.try_recv() {
                Ok(scan) => {
                    self.scan_rx = None;
                    self.take_scan(scan);
                }
                Err(_) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(22, 18)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold("PSdZData Share", 24.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).small().color(DIM));
                    });
                });
                ui.label(RichText::new("One PSdZData for E-Sys and ISTA. Nothing is copied.").color(DIM));
                ui.add_space(12.0);
                // The buttons stay at the bottom of the window; the rest scrolls above them.
                let footer = if self.result.is_some() { 150.0 } else { 70.0 };
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - footer).max(120.0))
                    .show(ui, |ui| self.body(ui));
                if self.scan.is_some() {
                    ui.add_space(6.0);
                    let has_ista = self.scan.as_ref().map(|s| s.machine.ista.is_some()).unwrap_or(false);
                    self.buttons(ui, has_ista);
                }
            });
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        if self.scan.is_none() {
            card(ui, "THIS PC", |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking for ISTA, E-Sys and PSdZData...");
                });
            });
            return;
        }
        self.pc_card(ui);
        let has_ista = self.scan.as_ref().map(|s| s.machine.ista.is_some()).unwrap_or(false);
        if has_ista {
            self.data_card(ui);
            self.changes_card(ui);
        }
    }

    fn pc_card(&mut self, ui: &mut egui::Ui) {
        let scan = self.scan.as_ref().unwrap();
        let now = self.plan.as_ref().and_then(|p| p.as_ref().ok()).and_then(|p| p.ista_now.clone());
        let esys = scan.machine.esys_installed;
        let ista = scan.machine.ista.clone();
        let cfg = scan.config_default.clone();
        card(ui, "THIS PC", |ui| {
            match &ista {
                Some(i) => {
                    ui.horizontal(|ui| {
                        dot(ui, GOOD);
                        ui.label(bold(format!("ISTA {}", i.version.as_deref().unwrap_or("")), 15.0));
                    });
                    ui.indent("ista", |ui| {
                        ui.label(path_text(i.dir.display().to_string()));
                        let shown = now.clone().or(cfg.clone()).unwrap_or_else(|| "ISTA default".into());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Reads programming data from").color(DIM));
                            let swi = shown.to_ascii_lowercase().contains("data_swi");
                            ui.label(RichText::new(&shown).monospace().color(if swi { WARN } else { TEXT }));
                            if swi {
                                ui.label(RichText::new("(small SWI data, not your full PSdZData)").small().color(WARN));
                            }
                        });
                    });
                }
                None => {
                    ui.horizontal(|ui| {
                        dot(ui, BAD);
                        ui.label(bold("ISTA is not installed on this PC", 15.0));
                    });
                    ui.indent("noista", |ui| {
                        ui.label(RichText::new("Nothing to do here. Run this app on the PC that has ISTA.").color(DIM));
                    });
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                dot(ui, if esys { GOOD } else { DIM });
                ui.label(bold(if esys { "E-Sys found" } else { "E-Sys not found" }, 15.0));
            });
        });
    }

    fn data_card(&mut self, ui: &mut egui::Ui) {
        let mut pick = false;
        let mut changed = false;
        let packs = self.packs.clone();
        let mut choice = self.choice.clone();
        card(ui, "PSDZDATA TO USE", |ui| {
            if packs.is_empty() && !matches!(choice, Choice::Custom(_)) {
                ui.label(RichText::new("No full PSdZData found in the usual places. Choose its folder.").color(WARN));
            }
            for (i, d) in packs.iter().enumerate() {
                let label = format!("{}   {}", d.version.as_deref().unwrap_or("?"), d.dir.display());
                if ui.radio(choice == Choice::Found(i), RichText::new(label)).clicked() {
                    choice = Choice::Found(i);
                    changed = true;
                }
            }
            if let Choice::Custom(p) = &choice {
                let _ = ui.radio(true, RichText::new(format!("Chosen folder   {}", p.display())));
            }
            ui.add_space(2.0);
            if ui.button("Choose folder...").clicked() {
                pick = true;
            }
        });
        if pick {
            if let Some(p) = self.backend.pick_folder() {
                choice = Choice::Custom(p);
                changed = true;
            }
        }
        if changed {
            self.choice = choice;
            self.result = None;
            self.confirm_undo = false;
            self.replan();
        }
    }

    fn changes_card(&mut self, ui: &mut egui::Ui) {
        card(ui, "WHAT WILL CHANGE", |ui| match &self.plan {
            None => {
                ui.label(RichText::new("Pick the PSdZData above.").color(DIM));
            }
            Some(Err(e)) => {
                ui.horizontal_wrapped(|ui| {
                    dot(ui, BAD);
                    ui.label(RichText::new(e).color(BAD));
                });
            }
            Some(Ok(p)) => {
                if p.steps.is_empty() {
                    ui.horizontal(|ui| {
                        dot(ui, GOOD);
                        ui.label("Nothing to change: ISTA already reads this PSdZData.");
                    });
                }
                for (i, s) in p.steps.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(bold(format!("{}.", i + 1), 15.0).color(ACCENT));
                        step_text(ui, s);
                    });
                }
                for n in &p.notes {
                    ui.horizontal_wrapped(|ui| {
                        dot(ui, WARN);
                        ui.label(RichText::new(n).color(WARN));
                    });
                }
            }
        });
    }

    fn buttons(&mut self, ui: &mut egui::Ui, has_ista: bool) {
        if !self.busy.is_empty() {
            ui.horizontal_wrapped(|ui| {
                dot(ui, BAD);
                ui.label(RichText::new(format!("Close these first: {}", self.busy.join(", "))).color(BAD));
            });
        }
        if let Some((tone, msg, lines)) = &self.result {
            egui::Frame::new()
                .fill(tone_color(*tone).gamma_multiply(0.15))
                .stroke(Stroke::new(1.0, tone_color(*tone)))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold(msg, 15.0).color(tone_color(*tone)));
                    for l in lines {
                        ui.label(RichText::new(l).small().color(DIM));
                    }
                });
            ui.add_space(8.0);
        }
        let steps = self.plan.as_ref().and_then(|p| p.as_ref().ok()).map(|p| p.steps.len()).unwrap_or(0);
        let mut apply = false;
        let mut undo = false;
        let mut again = false;
        ui.horizontal(|ui| {
            if has_ista {
                let ok = steps > 0 && self.busy.is_empty();
                let btn = egui::Button::new(bold("Apply changes", 15.0).color(Color32::WHITE))
                    .fill(if ok { ACCENT } else { Color32::from_rgb(0x2a, 0x3a, 0x55) })
                    .min_size(egui::vec2(160.0, 38.0));
                if ui.add_enabled(ok, btn).clicked() {
                    apply = true;
                }
            }
            if self.has_undo {
                let text = if self.confirm_undo { "Click again to undo" } else { "Undo previous changes" };
                if ui.add(egui::Button::new(text).min_size(egui::vec2(0.0, 38.0))).clicked() {
                    undo = true;
                }
            }
            if ui.add(egui::Button::new("Look again").min_size(egui::vec2(0.0, 38.0))).clicked() {
                again = true;
            }
        });
        if apply {
            self.do_apply();
        }
        if undo {
            if self.confirm_undo {
                self.do_undo();
            } else {
                self.confirm_undo = true;
            }
        }
        if again {
            self.result = None;
            self.confirm_undo = false;
            self.start_scan();
        }
    }

    fn do_apply(&mut self) {
        self.busy = self.backend.running();
        if !self.busy.is_empty() {
            return;
        }
        let (Some(scan), Some(Ok(plan))) = (&self.scan, &self.plan) else { return };
        self.result = Some(match self.backend.apply(&scan.machine, plan) {
            Ok(()) => (
                Tone::Good,
                "Done. Start ISTA, then check Administration > Programming data.".into(),
                vec!["To put it all back later, open this app and click Undo previous changes.".into()],
            ),
            Err(e) => (Tone::Bad, format!("Stopped: {e}"), vec!["Click Undo previous changes to put back what was done.".into()]),
        });
        self.refresh();
    }

    fn do_undo(&mut self) {
        self.confirm_undo = false;
        self.busy = self.backend.running();
        if !self.busy.is_empty() {
            return;
        }
        self.result = Some(match self.backend.undo() {
            Ok(lines) => (Tone::Good, "All back as before.".into(), lines),
            Err(e) => (Tone::Bad, format!("Undo stopped: {e}"), vec![]),
        });
        self.refresh();
    }
}

fn step_text(ui: &mut egui::Ui, s: &Step) {
    match s {
        Step::SetIsta { view, from, to } => {
            ui.label(format!("ISTA ({}-bit registry) reads data from", view.tag()));
            ui.label(RichText::new(to).monospace());
            ui.label(RichText::new(format!("(now {})", from.as_deref().unwrap_or("not set"))).small().color(DIM));
        }
        Step::FixRegFile { path, to, .. } => {
            ui.label("Fix ISTA settings file");
            ui.label(path_text(path.display().to_string()));
            ui.label(RichText::new(format!("to {to}, backup kept")).small().color(DIM));
        }
        Step::MoveAside { from, to } => {
            ui.label("Rename the lite data");
            ui.label(path_text(from.display().to_string()));
            ui.label(RichText::new(format!("to {} (kept)", to.file_name().unwrap_or_default().to_string_lossy())).small().color(DIM));
        }
        Step::Link { at, to } => {
            ui.label("Make");
            ui.label(RichText::new(at.display().to_string()).monospace());
            ui.label("a link to");
            ui.label(path_text(to.display().to_string()));
            ui.label(RichText::new("(no copy)").small().color(DIM));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ista, View};
    use std::sync::Mutex;

    /// A PC as it looks on a customer's machine, with tidy paths for the screenshots.
    struct Fake {
        ista: bool,
        applied: Mutex<bool>,
    }

    fn data(dir: &str, version: &str) -> Data {
        Data { dir: dir.into(), real: dir.into(), version: Some(version.into()), full: true, link: false }
    }

    impl Fake {
        fn machine(&self) -> Machine {
            Machine {
                ista: self.ista.then(|| Ista {
                    dir: r"C:\Program Files\BMW\ISPI\TRIC\ISTA".into(),
                    version: Some("4.61.30.33973".into()),
                }),
                esys_dir: r"C:\Data\psdzdata".into(),
                esys_installed: true,
                extra: vec![],
                reg_files: vec![],
                scripts: vec![],
                protected: vec![],
            }
        }
    }

    impl Backend for Fake {
        fn scan(&self) -> Scan {
            Scan { machine: self.machine(), config_default: Some(r"..\..\..\PSdZ\data".into()) }
        }
        fn plan(&self, _m: &Machine, pick: Option<&Path>) -> Result<Plan, String> {
            let pack = pick.map(|p| p.display().to_string()).unwrap_or(r"C:\Data\psdzdata".into());
            let done = *self.applied.lock().unwrap();
            let steps = if done {
                vec![]
            } else {
                vec![
                    Step::SetIsta { view: View::R64, from: Some(r"..\..\..\PSdZ\data_swi".into()), to: r"C:\Data".into() },
                    Step::FixRegFile {
                        path: r"C:\Program Files\BMW\ISPI\TRIC\ISTA\Tools\ISTA settings.reg".into(),
                        from: r"..\..\..\PSdZ\data_swi".into(),
                        to: r"C:\Data".into(),
                    },
                ]
            };
            Ok(Plan {
                data: data(&pack, "4.61.30"),
                ista_now: Some(if done { r"C:\Data" } else { r"..\..\..\PSdZ\data_swi" }.into()),
                steps,
                notes: vec![],
            })
        }
        fn apply(&self, _m: &Machine, _p: &Plan) -> Result<(), String> {
            *self.applied.lock().unwrap() = true;
            Ok(())
        }
        fn undo(&self) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
        fn has_undo(&self) -> bool {
            *self.applied.lock().unwrap()
        }
        fn running(&self) -> Vec<String> {
            vec![]
        }
        fn pick_folder(&self) -> Option<PathBuf> {
            None
        }
    }

    /// The GPU renderer crashes when two tests draw at once: one at a time.
    static GPU: Mutex<()> = Mutex::new(());

    fn harness(app: App) -> egui_kittest::Harness<'static, App> {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(820.0, 760.0))
            .build_ui_state(|ui, app: &mut App| app.draw(ui), app);
        h.run();
        h
    }

    fn fake(ista: bool) -> Arc<Fake> {
        Arc::new(Fake { ista, applied: Mutex::new(false) })
    }

    #[test]
    fn screenshots_and_apply_flow() {
        let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
        use egui_kittest::kittest::Queryable;
        let b = fake(true);
        let scan = b.scan();
        let mut h = harness(App::with_scan(b.clone(), scan));
        // Two packs to choose from, like a PC with E-Sys data and ISTA's own copy.
        h.state_mut().packs = vec![
            data(r"C:\Data\psdzdata", "4.61.30"),
            data(r"D:\BMW\psdzdata 4.61.30", "4.61.30"),
        ];
        h.state_mut().choice = Choice::Found(0);
        h.state_mut().replan();
        h.run();
        h.get_by_label("Apply changes");
        h.snapshot("main");
        h.get_by_label("Apply changes").click();
        h.run();
        h.get_by_label("Done. Start ISTA, then check Administration > Programming data.");
        h.get_by_label("Undo previous changes");
        h.snapshot("done");
    }

    #[test]
    fn screenshot_no_ista() {
        let _gpu = GPU.lock().unwrap_or_else(|e| e.into_inner());
        let b = fake(false);
        let scan = b.scan();
        let mut h = harness(App::with_scan(b, scan));
        use egui_kittest::kittest::Queryable;
        h.get_by_label("ISTA is not installed on this PC");
        h.snapshot("no-ista");
    }
}
