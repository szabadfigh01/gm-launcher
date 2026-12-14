//! Felület: az "A" elrendezés (oldalsáv + vezérlőpult) a "C" konzol-stílusával.

use crate::content::{self, Catalog, Preset};
use crate::runner::{self, Event, Job, JobKind, Run};
use crate::update;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontData, FontFamily, FontId, Frame, Layout,
    RichText, ScrollArea, Stroke, TextStyle, Ui, Vec2,
};
use notify::Watcher;
use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(0x0a, 0x0c, 0x0b);
const PANEL: Color32 = Color32::from_rgb(0x12, 0x16, 0x14);
const LOG_BG: Color32 = Color32::from_rgb(0x06, 0x08, 0x07);
const BORDER: Color32 = Color32::from_rgb(0x27, 0x30, 0x2b);
const TEXT: Color32 = Color32::from_rgb(0xd5, 0xdd, 0xd8);
const MUTED: Color32 = Color32::from_rgb(0x7c, 0x8a, 0x82);
const GREEN: Color32 = Color32::from_rgb(0x8f, 0xe3, 0x88);
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xb4, 0x5a);
const RED: Color32 = Color32::from_rgb(0xff, 0x9b, 0x8e);
const INK: Color32 = Color32::from_rgb(0x06, 0x12, 0x0a);

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Overview,
    Apps,
    Installers,
    Debloat,
    Log,
}

#[link(name = "shell32")]
extern "system" {
    fn IsUserAnAdmin() -> i32;
}

pub struct App {
    root: PathBuf,
    catalog: Catalog,
    page: Page,
    filter: String,
    apps: HashSet<String>,
    scripts: HashSet<PathBuf>,
    dry_run: bool,
    admin: bool,
    run: Option<Run>,
    log: Vec<String>,
    confirm: Option<Preset>,
    logo: egui::TextureHandle,
    dirty: Arc<AtomicBool>,
    dirty_since: Option<Instant>,
    watcher: Option<notify::RecommendedWatcher>,
    update_rx: Receiver<update::Status>,
    update_text: (String, Color32),
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        apply_style(&cc.egui_ctx);

        let png = image::load_from_memory(include_bytes!("../assets/logo.png"))
            .expect("beágyazott logó")
            .thumbnail(300, 300)
            .to_rgba8();
        let size = [png.width() as usize, png.height() as usize];
        let logo = cc.egui_ctx.load_texture(
            "logo",
            egui::ColorImage::from_rgba_unmultiplied(size, png.as_raw()),
            egui::TextureOptions::LINEAR,
        );

        let (tx, update_rx) = channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(update::check_and_apply());
            ctx.request_repaint();
        });

        let mut app = App {
            catalog: Catalog::default(),
            page: Page::Overview,
            filter: String::new(),
            apps: HashSet::new(),
            scripts: HashSet::new(),
            // Tesztidőszakban szándékosan bekapcsolva indul.
            dry_run: true,
            admin: unsafe { IsUserAnAdmin() } != 0,
            run: None,
            log: Vec::new(),
            confirm: None,
            logo,
            dirty: Arc::new(AtomicBool::new(false)),
            dirty_since: None,
            watcher: None,
            update_rx,
            update_text: ("Frissítés keresése…".into(), MUTED),
            root,
        };
        app.reload(&cc.egui_ctx);
        app
    }

    fn reload(&mut self, ctx: &egui::Context) {
        self.catalog = content::load(&self.root);
        self.apps.retain(|n| self.catalog.apps.iter().any(|a| &a.name == n));
        self.scripts.retain(|p| self.catalog.scripts.iter().any(|s| &s.path == p));
        self.watch(ctx);
    }

    /// Valós idejű figyelés: a bemásolt fájlok újraindítás nélkül megjelennek.
    fn watch(&mut self, ctx: &egui::Context) {
        let (dirty, ctx) = (self.dirty.clone(), ctx.clone());
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !e.kind.is_access()) {
                dirty.store(true, Ordering::SeqCst);
                ctx.request_repaint();
            }
        });
        self.watcher = watcher.ok().map(|mut w| {
            let _ = w.watch(&self.root, notify::RecursiveMode::NonRecursive);
            for dir in ["PowerShell_Scripts", "Software", "Apps", "Debloat"] {
                let _ = w.watch(&self.root.join(dir), notify::RecursiveMode::Recursive);
            }
            w
        });
    }

    fn busy(&self) -> bool {
        self.run.as_ref().is_some_and(|r| !r.done)
    }

    fn start(&mut self, ctx: &egui::Context, jobs: Vec<Job>) {
        if self.busy() || jobs.is_empty() {
            return;
        }
        let ctx = ctx.clone();
        self.log.clear();
        self.run = Some(runner::start(jobs, self.root.clone(), self.dry_run, move || {
            ctx.request_repaint()
        }));
        self.page = Page::Log;
    }

    fn selected_jobs(&self, page: Page) -> Vec<Job> {
        match page {
            Page::Apps => self
                .catalog
                .apps
                .iter()
                .filter(|a| self.apps.contains(&a.name))
                .map(|a| Job {
                    title: a.name.clone(),
                    kind: JobKind::App { winget: a.winget.clone(), choco: a.choco.clone() },
                })
                .collect(),
            Page::Installers => self
                .catalog
                .scripts
                .iter()
                .filter(|s| self.scripts.contains(&s.path))
                .map(|s| Job {
                    title: s.name.clone(),
                    kind: JobKind::Script {
                        path: s.path.clone(),
                        args: Vec::new(),
                        own_window: s.own_window,
                    },
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn preset_jobs(&self, preset: &Preset) -> Vec<Job> {
        let base = content::debloat_dir(&self.root);
        preset
            .step
            .iter()
            .map(|s| Job {
                title: s.name.clone().unwrap_or_else(|| s.script.clone()),
                kind: JobKind::Script {
                    path: base.join(s.script.replace('/', "\\")),
                    args: s.args.clone(),
                    own_window: false,
                },
            })
            .collect()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Ok(status) = self.update_rx.try_recv() {
            self.update_text = match status {
                update::Status::Disabled => ("Önfrissítés: nincs beállítva".into(), MUTED),
                update::Status::UpToDate => ("Naprakész".into(), GREEN),
                update::Status::Updated(v) => (format!("{v} letöltve, indítsd újra"), AMBER),
                update::Status::Failed(e) => (format!("Frissítés sikertelen: {e}"), RED),
            };
        }
        if let Some(run) = self.run.as_mut() {
            while let Ok(event) = run.events.try_recv() {
                match event {
                    Event::Line(l) => self.log.push(l),
                    Event::Started(i) => run.current = i,
                    Event::Failed => run.failed += 1,
                    Event::Finished => run.done = true,
                }
            }
        }
        // 400 ms csend után olvassuk újra, hogy a másolás közbeni félkész fájlokat ne kapkodjuk el.
        if self.dirty.swap(false, Ordering::SeqCst) {
            self.dirty_since = Some(Instant::now());
        }
        if let Some(since) = self.dirty_since {
            let wait = Duration::from_millis(400);
            if since.elapsed() >= wait {
                self.dirty_since = None;
                self.reload(ctx);
            } else {
                ctx.request_repaint_after(wait - since.elapsed());
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(150.0)));
        });
        for (page, label) in [
            (Page::Overview, "Áttekintés"),
            (Page::Apps, "Kis alkalmazások"),
            (Page::Installers, "Telepítők"),
            (Page::Debloat, "Debloat"),
            (Page::Log, "Napló"),
        ] {
            let active = self.page == page;
            let text = RichText::new(label).color(if active { INK } else { TEXT });
            let button = Button::new(text)
                .fill(if active { GREEN } else { Color32::TRANSPARENT })
                .stroke(Stroke::NONE)
                .min_size(Vec2::new(ui.available_width(), 36.0));
            if ui.add(button).clicked() {
                self.page = page;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            card(ui, |ui| {
                ui.colored_label(MUTED, format!("gm-launcher {}", env!("CARGO_PKG_VERSION")));
                ui.colored_label(self.update_text.1, &self.update_text.0);
            });
        });
    }

    fn header(&mut self, ui: &mut Ui, title: &str) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(22.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.admin {
                    ui.colored_label(GREEN, "ADMIN");
                } else if ui.button(RichText::new("NEM ADMIN · újraindítás").color(AMBER)).clicked() {
                    relaunch_elevated(ui.ctx(), &self.root);
                }
                ui.checkbox(&mut self.dry_run, "Próbaüzem");
            });
        });
        if self.dry_run {
            ui.colored_label(AMBER, "Próbaüzem: semmi nem települ és nem módosul, a napló megmutatja, mi futna.");
        }
        ui.add_space(8.0);
    }

    fn overview(&mut self, ui: &mut Ui) {
        self.header(ui, "Új gép előkészítése");
        let featured: Vec<Preset> = self.catalog.presets.iter().filter(|p| p.featured).cloned().collect();
        for preset in featured {
            self.preset_card(ui, &preset);
        }
        ui.columns(3, |cols| {
            let installers = self.catalog.scripts.len();
            for (col, (title, value, page)) in cols.iter_mut().zip([
                ("KIS ALKALMAZÁSOK", self.catalog.apps.len(), Page::Apps),
                ("TELEPÍTŐK", installers, Page::Installers),
                ("DEBLOAT PRESETEK", self.catalog.presets.len(), Page::Debloat),
            ]) {
                card(col, |ui| {
                    ui.colored_label(MUTED, title);
                    ui.label(RichText::new(value.to_string()).size(30.0).strong());
                    if ui.button("Megnyitás").clicked() {
                        self.page = page;
                    }
                });
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new("Állapot").strong());
            ui.colored_label(MUTED, format!("Tartalom: {}", self.root.display()));
            let mut problems = 0;
            for e in &self.catalog.errors {
                ui.colored_label(RED, e);
                problems += 1;
            }
            for s in self.catalog.scripts.iter().filter(|s| !s.missing.is_empty()) {
                ui.colored_label(AMBER, format!("{}: hiányzik {}", s.name, s.missing.join(", ")));
                problems += 1;
            }
            if problems == 0 {
                ui.colored_label(GREEN, "Minden szükséges fájl megvan.");
            }
        });
    }

    fn preset_card(&mut self, ui: &mut Ui, preset: &Preset) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 150.0).max(200.0));
                    ui.label(RichText::new(&preset.name).size(18.0).strong().color(AMBER));
                    ui.colored_label(MUTED, &preset.description);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, !self.busy(), "INDÍTÁS") {
                        if self.dry_run {
                            let jobs = self.preset_jobs(preset);
                            self.start(ui.ctx(), jobs);
                        } else {
                            self.confirm = Some(preset.clone());
                        }
                    }
                });
            });
            ui.collapsing(format!("{} lépés ({})", preset.step.len(), preset.name), |ui| {
                for (i, s) in preset.step.iter().enumerate() {
                    ui.label(format!("{}. {}", i + 1, s.name.as_deref().unwrap_or(&s.script)));
                }
            });
        });
    }

    fn selection_page(&mut self, ui: &mut Ui, page: Page) {
        let title = if page == Page::Apps { "Kis alkalmazások" } else { "Telepítők" };
        self.header(ui, title);
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("/ szűrés…")
                .desired_width(f32::INFINITY),
        );
        let needle = self.filter.to_lowercase();
        let count = if page == Page::Apps { self.apps.len() } else { self.scripts.len() };

        let list_height = (ui.available_height() - 56.0).max(100.0);
        ScrollArea::vertical().max_height(list_height).auto_shrink([false, false]).show(ui, |ui| {
            let mut last = String::new();
            let mut heading = |ui: &mut Ui, category: &str| {
                if last != category {
                    ui.add_space(8.0);
                    ui.colored_label(AMBER, format!("{category}/"));
                    last = category.to_string();
                }
            };
            if page == Page::Apps {
                let mut apps: Vec<_> = self.catalog.apps.iter().filter(|a| a.name.to_lowercase().contains(&needle)).collect();
                apps.sort_by(|a, b| a.category.cmp(&b.category));
                for a in apps {
                    heading(ui, &a.category);
                    toggle(ui, &mut self.apps, &a.name, &a.name);
                }
                if self.catalog.apps.is_empty() {
                    ui.colored_label(MUTED, "Nincs alkalmazáslista. Tegyél egy .toml fájlt az Apps mappába.");
                }
            } else {
                for s in self.catalog.scripts.iter().filter(|s| s.name.to_lowercase().contains(&needle)) {
                    heading(ui, &s.category);
                    ui.horizontal(|ui| {
                        toggle(ui, &mut self.scripts, &s.path, &s.name);
                        if !s.missing.is_empty() {
                            ui.colored_label(RED, format!("hiányzik: {}", s.missing.join(", ")));
                        } else if !s.requires.is_empty() {
                            ui.colored_label(GREEN, "[megvan]");
                        }
                    });
                    if !s.description.is_empty() {
                        ui.indent(&s.path, |ui| ui.colored_label(MUTED, &s.description));
                    }
                }
                if self.catalog.scripts.is_empty() {
                    ui.colored_label(MUTED, "Nincs script. Tegyél .ps1 fájlt a PowerShell_Scripts mappába.");
                }
            }
        });

        ui.add_space(8.0);
        let enabled = !self.busy() && count > 0;
        if primary(ui, enabled, &format!("FUTTATÁS ({count}) — F5"))
            || (enabled && ui.input(|i| i.key_pressed(egui::Key::F5)))
        {
            let jobs = self.selected_jobs(page);
            self.start(ui.ctx(), jobs);
        }
    }

    fn debloat(&mut self, ui: &mut Ui) {
        self.header(ui, "Debloat");
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for preset in self.catalog.presets.clone() {
                self.preset_card(ui, &preset);
            }
            if self.catalog.presets.is_empty() {
                ui.colored_label(MUTED, "Nincs preset. Tegyél .toml fájlt a Debloat\\Presets mappába.");
            }
            ui.add_space(8.0);
            ui.colored_label(AMBER, "Eszközök  (Debloat\\Tools)");
            for tool in self.catalog.tools.clone() {
                ui.horizontal(|ui| {
                    ui.label(&tool.name);
                    ui.colored_label(MUTED, &tool.version);
                    if let Some(script) = &tool.update_script {
                        if ui.add_enabled(!self.busy(), Button::new("Frissítés a netről")).clicked() {
                            let job = Job {
                                title: format!("{} frissítése", tool.name),
                                kind: JobKind::Script { path: script.clone(), args: Vec::new(), own_window: false },
                            };
                            self.start(ui.ctx(), vec![job]);
                        }
                    }
                });
            }
        });
    }

    fn log_page(&mut self, ui: &mut Ui) {
        self.header(ui, "Napló");
        Frame::new().fill(LOG_BG).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(12.0).show(ui, |ui| {
            let row = ui.text_style_height(&TextStyle::Body);
            ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show_rows(
                ui,
                row,
                self.log.len(),
                |ui, range| {
                    for line in &self.log[range] {
                        let color = if line.contains("HIBA") {
                            RED
                        } else if line.contains("  OK  ") {
                            GREEN
                        } else {
                            TEXT
                        };
                        ui.add(egui::Label::new(RichText::new(line).color(color)).truncate());
                    }
                },
            );
        });
    }

    fn progress_bar(&mut self, ui: &mut Ui) {
        let Some(run) = &self.run else { return };
        let total = run.titles.len().max(1);
        let finished = if run.done { total } else { run.current };
        ui.horizontal(|ui| {
            let text = if !run.done {
                format!("{}/{total}  {}", run.current + 1, run.titles[run.current])
            } else if run.failed > 0 {
                format!("Kész, {} hibával", run.failed)
            } else {
                "Kész".to_string()
            };
            ui.colored_label(if run.failed > 0 { RED } else { TEXT }, text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !run.done && ui.button(RichText::new("Leállítás").color(RED)).clicked() {
                    run.stop();
                }
                ui.add(
                    egui::ProgressBar::new(finished as f32 / total as f32)
                        .desired_width(ui.available_width().min(360.0))
                        .desired_height(8.0)
                        .fill(GREEN),
                );
            });
        });
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(preset) = self.confirm.clone() else { return };
        egui::Modal::new(egui::Id::new("confirm")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(&preset.name).size(18.0).color(AMBER));
            ui.label("Ez módosítja ezt a Windowst (registry, szolgáltatások, beépített alkalmazások). Biztosan futtassam?");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if primary(ui, true, "Igen, futtasd") {
                    self.confirm = None;
                    let jobs = self.preset_jobs(&preset);
                    self.start(ui.ctx(), jobs);
                }
                if ui.button("Mégse").clicked() {
                    self.confirm = None;
                }
            });
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        egui::SidePanel::left("nav")
            .exact_width(210.0)
            .resizable(false)
            .frame(Frame::new().fill(Color32::BLACK).inner_margin(12.0))
            .show(ctx, |ui| self.sidebar(ui));
        if self.run.is_some() {
            egui::TopBottomPanel::bottom("progress")
                .frame(Frame::new().fill(PANEL).inner_margin(12.0))
                .show(ctx, |ui| self.progress_bar(ui));
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(24.0))
            .show(ctx, |ui| match self.page {
                Page::Overview => {
                    ScrollArea::vertical().show(ui, |ui| self.overview(ui));
                }
                Page::Apps | Page::Installers => self.selection_page(ui, self.page),
                Page::Debloat => self.debloat(ui),
                Page::Log => self.log_page(ui),
            });
        self.confirm_dialog(ctx);
    }
}

fn toggle<T: std::hash::Hash + Eq + Clone>(ui: &mut Ui, set: &mut HashSet<T>, key: &T, label: &str) {
    let mut on = set.contains(key);
    if ui.checkbox(&mut on, label).changed() {
        if on {
            set.insert(key.clone());
        } else {
            set.remove(key);
        }
    }
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    ui.add_space(8.0);
}

fn primary(ui: &mut Ui, enabled: bool, label: &str) -> bool {
    let button = Button::new(RichText::new(label).strong().color(INK))
        .fill(GREEN)
        .min_size(Vec2::new(130.0, 40.0));
    ui.add_enabled(enabled, button).clicked()
}

fn relaunch_elevated(ctx: &egui::Context, root: &std::path::Path) {
    let Ok(exe) = std::env::current_exe() else { return };
    let q = |p: &std::path::Path| p.to_string_lossy().replace('\'', "''");
    let command = format!(
        "Start-Process -FilePath '{}' -ArgumentList '--root \"{}\"' -Verb RunAs",
        q(&exe),
        q(root)
    );
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &command])
        .creation_flags(runner::CREATE_NO_WINDOW)
        .status();
    if status.is_ok_and(|s| s.success()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

fn apply_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Consolas minden Windowsban van; ha mégsem, marad a beépített monospace.
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts.font_data.insert("consolas".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "consolas".into());
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    for (text_style, size) in [
        (TextStyle::Body, 14.0),
        (TextStyle::Button, 14.0),
        (TextStyle::Small, 12.0),
        (TextStyle::Heading, 22.0),
        (TextStyle::Monospace, 13.0),
    ] {
        style.text_styles.insert(text_style, FontId::new(size, FontFamily::Monospace));
    }
    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = None;
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = PANEL;
    v.selection.bg_fill = Color32::from_rgb(0x2f, 0x5a, 0x35);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::ZERO;
        w.fg_stroke.color = TEXT;
        w.bg_stroke = Stroke::new(1.0_f32, BORDER);
    }
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, GREEN);
    ctx.set_style(style);
}
