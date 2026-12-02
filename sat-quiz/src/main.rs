#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! sat-quiz — a quiz-card UI for SAT Reading & Writing practice rounds.
//!
//! Usage: `sat-quiz [BASE_DIR]` where BASE_DIR contains `rounds/round-NN/`.

mod claude;
mod data;
mod engine;
mod pipeline;
mod platform;
mod study;

use claude::{Job, JobKind};
use data::{
    AnswersFile, Draft, KeyFile, LETTERS, QuestionsFile, RoundInfo, RoundStatus, SetId,
    fmt_duration,
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Id, Key, Layout, Margin,
    RichText, Sense, Stroke, TextStyle, vec2,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- palette

const BG: Color32 = Color32::from_rgb(0x0f, 0x11, 0x16);
const BAR: Color32 = Color32::from_rgb(0x15, 0x18, 0x20);
const CARD: Color32 = Color32::from_rgb(0x1a, 0x1e, 0x27);
const CARD_BORDER: Color32 = Color32::from_rgb(0x2a, 0x2f, 0x3b);
const CHOICE: Color32 = Color32::from_rgb(0x21, 0x26, 0x31);
const CHOICE_HOVER: Color32 = Color32::from_rgb(0x29, 0x2f, 0x3d);
const CHOICE_BORDER: Color32 = Color32::from_rgb(0x33, 0x3a, 0x48);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xee);
const MUTED: Color32 = Color32::from_rgb(0x95, 0x9e, 0xae);
const ACCENT: Color32 = Color32::from_rgb(0x5b, 0x8c, 0xff);
const ACCENT_BG: Color32 = Color32::from_rgb(0x1d, 0x2a, 0x4a);
const GREEN: Color32 = Color32::from_rgb(0x3f, 0xb9, 0x6a);
const GREEN_BG: Color32 = Color32::from_rgb(0x15, 0x2e, 0x21);
const RED: Color32 = Color32::from_rgb(0xf0, 0x60, 0x62);
const RED_BG: Color32 = Color32::from_rgb(0x38, 0x1b, 0x1e);
const AMBER: Color32 = Color32::from_rgb(0xe3, 0xb3, 0x41);
const AMBER_BG: Color32 = Color32::from_rgb(0x36, 0x2c, 0x14);

const CARD_MAX_W: f32 = 760.0;
const BOLD: &str = "bold";

// ---------------------------------------------------------------- main

/// `sat-quiz --job new-round|practice <t1,t2>|grade <round-NN|drill-NN> [BASE]`
/// runs a pipeline without the GUI (progress on stderr, summary on stdout).
fn run_headless(args: &[String]) -> std::process::ExitCode {
    platform::attach_parent_console();
    let usage =
        "usage: sat-quiz --job new-round|practice <type,type>|grade <round-NN|drill-NN> [BASE]";
    let (kind, rest) = match args {
        [k, rest @ ..] if k == "new-round" => (Some(JobKind::NewRound), rest),
        [k, t, rest @ ..] if k == "practice" => (
            Some(JobKind::Practice(
                t.split(',').map(|x| x.trim().to_string()).collect(),
            )),
            rest,
        ),
        [k, id, rest @ ..] if k == "grade" => {
            let parse = |p: &str, drill| {
                id.strip_prefix(p)?
                    .parse()
                    .ok()
                    .map(|n| SetId { drill, number: n })
            };
            (
                parse("round-", false)
                    .or_else(|| parse("drill-", true))
                    .map(JobKind::Grade),
                rest,
            )
        }
        _ => (None, args),
    };
    let Some(kind) = kind else {
        eprintln!("{usage}");
        return std::process::ExitCode::from(2);
    };
    let base = rest.first().map(PathBuf::from).unwrap_or_else(default_base);
    let base = platform::clean(base.canonicalize().unwrap_or(base));
    let mut job = match Job::start(kind, &base, egui::Context::default()) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let mut shown = 0;
    loop {
        let done = job.poll();
        for a in &job.activity[shown..] {
            eprintln!("[{}] {a}", fmt_duration(job.elapsed_secs()));
        }
        shown = job.activity.len();
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    match job.outcome.take() {
        Some(Ok(s)) => {
            println!("{s}");
            std::process::ExitCode::SUCCESS
        }
        Some(Err(e)) => {
            eprintln!("error: {e}");
            std::process::ExitCode::FAILURE
        }
        None => std::process::ExitCode::FAILURE,
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--job") {
        return run_headless(&args[1..]);
    }
    match run_gui() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run_gui() -> eframe::Result {
    let base = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(default_base);
    let base = platform::clean(base.canonicalize().unwrap_or(base));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SAT Quiz")
            .with_app_id("sat-quiz")
            .with_inner_size([980.0, 860.0])
            .with_min_inner_size([520.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "sat-quiz",
        options,
        Box::new(move |cc| {
            setup_style(&cc.egui_ctx);
            Ok(Box::new(App::new(base)))
        }),
    )
}

/// The current directory if it holds `rounds/`, else the practice folder
/// that contains this binary (`<wr>/sat-quiz/target/release/sat-quiz`).
fn default_base() -> PathBuf {
    let cwd = PathBuf::from(".");
    if cwd.join("rounds").is_dir() {
        return cwd;
    }
    std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map(platform::clean)
        .ok()
        .and_then(|exe| {
            exe.ancestors()
                .find(|d| d.join("rounds").is_dir() && d.join("CLAUDE.md").is_file())
                .map(Path::to_path_buf)
        })
        .unwrap_or(cwd)
}

fn setup_style(ctx: &egui::Context) {
    // Prefer a clean system sans (with a real bold face); fall back to egui's built-ins.
    let candidates = platform::font_candidates();
    let mut fonts = egui::FontDefinitions::default();
    let mut bold_family = vec![];
    for (regular, bold) in candidates {
        if let (Ok(r), Ok(b)) = (std::fs::read(regular), std::fs::read(bold)) {
            fonts
                .font_data
                .insert("ui-regular".into(), egui::FontData::from_owned(r).into());
            fonts
                .font_data
                .insert("ui-bold".into(), egui::FontData::from_owned(b).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "ui-regular".into());
            bold_family.push("ui-bold".to_string());
            break;
        }
    }
    // Bold family: the bold face if found, then the normal fallbacks (emoji, symbols).
    bold_family.extend(
        fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    fonts
        .families
        .insert(FontFamily::Name(BOLD.into()), bold_family);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        use TextStyle::*;
        style.text_styles = [
            (Heading, FontId::proportional(24.0)),
            (Body, FontId::proportional(16.5)),
            (Button, FontId::proportional(16.0)),
            (Small, FontId::proportional(13.0)),
            (Monospace, FontId::monospace(15.0)),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 7.0);
        style.spacing.scroll.bar_width = 8.0;

        let v = &mut style.visuals;
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, CARD_BORDER);
        v.extreme_bg_color = Color32::from_rgb(0x12, 0x15, 0x1c);
        v.faint_bg_color = Color32::from_rgb(0x1f, 0x23, 0x2d);
        v.override_text_color = None;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT_BG;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        let r = CornerRadius::same(8);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_BORDER);
        v.widgets.inactive.weak_bg_fill = CHOICE;
        v.widgets.inactive.bg_fill = CHOICE;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, CHOICE_BORDER);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.corner_radius = r;
        v.widgets.hovered.weak_bg_fill = CHOICE_HOVER;
        v.widgets.hovered.bg_fill = CHOICE_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        v.widgets.hovered.corner_radius = r;
        v.widgets.active.weak_bg_fill = ACCENT_BG;
        v.widgets.active.corner_radius = r;
        v.widgets.open.corner_radius = r;
    });
}

// ---------------------------------------------------------------- state

struct QuizState {
    id: SetId,
    dir: PathBuf,
    qf: QuestionsFile,
    /// Question number (as string) → letter.
    answers: BTreeMap<String, String>,
    current: usize,
    base_secs: u64,
    started: Instant,
    last_saved_secs: u64,
    confirm_submit: bool,
    scroll_to_top: bool,
}

impl QuizState {
    fn elapsed(&self) -> u64 {
        self.base_secs + self.started.elapsed().as_secs()
    }
    fn draft(&self) -> Draft {
        Draft {
            answers: self.answers.clone(),
            current: self.current,
            elapsed_secs: self.elapsed(),
        }
    }
    fn save(&mut self) -> Result<(), String> {
        self.last_saved_secs = self.elapsed();
        data::save_draft(&self.dir, &self.draft())
    }
    fn unanswered(&self) -> Vec<u32> {
        self.qf
            .questions
            .iter()
            .map(|q| q.n)
            .filter(|n| !self.answers.contains_key(&n.to_string()))
            .collect()
    }
    fn goto(&mut self, i: usize) {
        let i = i.min(self.qf.questions.len() - 1);
        if i != self.current {
            self.current = i;
            self.scroll_to_top = true;
        }
    }
}

struct ResultsState {
    id: SetId,
    dir: PathBuf,
    graded: bool,
    qf: QuestionsFile,
    key: KeyFile,
    result: AnswersFile,
    grade_line: String,
    incorrect_only: bool,
    verification: Option<BTreeMap<String, String>>,
    copied_at: Option<Instant>,
}

struct StatusState {
    progress: Result<study::Progress, String>,
}

struct FlashState {
    cards: Vec<study::Card>,
    idx: usize,
    revealed: bool,
    got: usize,
    missed: usize,
}

impl FlashState {
    fn new(base: &Path) -> Self {
        let progress = study::load_progress(base).ok();
        let all = study::load_cards(base);
        Self {
            cards: study::pick_cards(&all, progress.as_ref(), 10),
            idx: 0,
            revealed: false,
            got: 0,
            missed: 0,
        }
    }
}

struct PickerState {
    rounds: Vec<RoundInfo>,
    progress: Option<study::Progress>,
    /// Types ticked in the practice chooser; `Some` while it's open.
    practice: Option<BTreeSet<String>>,
}

enum Screen {
    Picker(Box<PickerState>),
    Quiz(Box<QuizState>),
    Results(Box<ResultsState>),
    Status(Box<StatusState>),
    Flashcards(Box<FlashState>),
}

enum Action {
    None,
    Open(usize),
    OpenSet(SetId),
    ToPicker,
    Submit,
    StartJob(JobKind),
    CancelJob,
    DismissJob,
    ShowStatus,
    ShowFlashcards,
    Obsidian(PathBuf),
}

struct App {
    base: PathBuf,
    screen: Screen,
    error: Option<String>,
    md: CommonMarkCache,
    job: Option<Job>,
    /// Set written by the last successful "new round" / "practice" job.
    ready_round: Option<SetId>,
}

impl App {
    fn new(base: PathBuf) -> Self {
        let mut app = Self {
            base,
            screen: Screen::Picker(Box::new(PickerState {
                rounds: vec![],
                progress: None,
                practice: None,
            })),
            error: None,
            md: CommonMarkCache::default(),
            job: None,
            ready_round: None,
        };
        app.show_picker();
        app
    }

    fn show_picker(&mut self) {
        let rounds = match data::scan_rounds(&self.base) {
            Ok(r) => r,
            Err(e) => {
                self.error = Some(format!(
                    "{e}\nRun `sat-quiz <folder>` where <folder> contains rounds/round-NN/."
                ));
                vec![]
            }
        };
        self.screen = Screen::Picker(Box::new(PickerState {
            rounds,
            progress: study::load_progress(&self.base).ok(),
            practice: None,
        }));
    }

    fn open(&mut self, info: RoundInfo) {
        if let Some(p) = &info.problem {
            self.error = Some(p.clone());
            return;
        }
        let res = match info.status {
            RoundStatus::Done { .. } => self.open_results(&info),
            _ => self.open_quiz(&info),
        };
        if let Err(e) = res {
            self.error = Some(e);
        }
    }

    fn open_quiz(&mut self, info: &RoundInfo) -> Result<(), String> {
        let qf = data::load_questions(&info.dir)?;
        let draft = data::load_draft(&info.dir)
            .map_err(|e| format!("{e}\nDelete draft.json to restart this round."))?
            .unwrap_or_default();
        let current = draft.current.min(qf.questions.len() - 1);
        self.screen = Screen::Quiz(Box::new(QuizState {
            id: info.id,
            dir: info.dir.clone(),
            qf,
            answers: draft.answers,
            current,
            base_secs: draft.elapsed_secs,
            started: Instant::now(),
            last_saved_secs: draft.elapsed_secs,
            confirm_submit: false,
            scroll_to_top: true,
        }));
        Ok(())
    }

    fn open_results(&mut self, info: &RoundInfo) -> Result<(), String> {
        let qf = data::load_questions(&info.dir)?;
        let key = data::load_key(&info.dir, &qf)?;
        let result = data::load_answers(&info.dir)?;
        self.show_results(info.id, info.dir.clone(), qf, key, result);
        Ok(())
    }

    fn show_results(
        &mut self,
        id: SetId,
        dir: PathBuf,
        qf: QuestionsFile,
        key: KeyFile,
        result: AnswersFile,
    ) {
        let grade_line = data::grade_line(&qf, &result.answers);
        let verification = data::load_verification(&dir);
        self.screen = Screen::Results(Box::new(ResultsState {
            graded: dir.join("results.md").exists(),
            id,
            dir,
            qf,
            key,
            result,
            grade_line,
            incorrect_only: false,
            verification,
            copied_at: None,
        }));
    }

    fn submit(&mut self, ctx: &egui::Context) {
        let Screen::Quiz(q) = &mut self.screen else {
            return;
        };
        let elapsed = q.elapsed();
        // key.json is read only now, after the round is submitted.
        let outcome = data::load_key(&q.dir, &q.qf).and_then(|key| {
            data::submit(&q.dir, &q.qf, &q.answers, elapsed, &key).map(|r| (key, r))
        });
        match outcome {
            Ok((key, result)) => {
                let (id, dir, qf) = (q.id, q.dir.clone(), q.qf.clone());
                self.show_results(id, dir, qf, key, result);
                // Hand the submitted round straight to Claude Code for grading.
                self.start_job(JobKind::Grade(id), ctx);
            }
            Err(e) => {
                let _ = q.save();
                q.confirm_submit = false;
                self.error = Some(format!(
                    "Couldn't submit: {e}\nYour answers are kept in draft.json."
                ));
            }
        }
    }

    fn start_job(&mut self, kind: JobKind, ctx: &egui::Context) {
        if self.job.as_ref().is_some_and(Job::running) {
            self.error = Some("Claude Code is still busy with the previous command.".into());
            return;
        }
        self.ready_round = None;
        match Job::start(kind, &self.base, ctx.clone()) {
            Ok(job) => self.job = Some(job),
            Err(e) => self.error = Some(e),
        }
    }

    fn on_job_finished(&mut self) {
        let Some(job) = &self.job else { return };
        let wrote_drill = match job.kind {
            JobKind::NewRound => Some(false),
            JobKind::Practice(_) => Some(true),
            JobKind::Grade(_) => None,
        };
        if let Some(drill) = wrote_drill
            && matches!(job.outcome, Some(Ok(_)))
        {
            self.ready_round = data::scan_rounds(&self.base).ok().and_then(|rs| {
                rs.iter()
                    .filter(|r| {
                        r.id.drill == drill && r.status == RoundStatus::New && r.problem.is_none()
                    })
                    .map(|r| r.id)
                    .max()
            });
        }
        match &mut self.screen {
            Screen::Picker(_) => self.show_picker(),
            Screen::Results(r) => r.graded = r.dir.join("results.md").exists(),
            Screen::Status(s) => s.progress = study::load_progress(&self.base),
            _ => {}
        }
    }

    fn open_set(&mut self, id: SetId) {
        match data::scan_rounds(&self.base) {
            Ok(rs) => match rs.into_iter().find(|r| r.id == id) {
                Some(info) => {
                    self.error = None;
                    self.open(info);
                }
                None => self.error = Some(format!("{} wasn't found.", id.label())),
            },
            Err(e) => self.error = Some(e),
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.job.as_mut().is_some_and(Job::poll) {
            self.on_job_finished();
        }
        if let Some(err) = &self.error {
            let mut dismiss = false;
            egui::Panel::top("error_banner")
                .frame(
                    egui::Frame::new()
                        .fill(RED_BG)
                        .inner_margin(Margin::symmetric(16, 10)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("⚠").color(RED).size(18.0));
                        ui.add(egui::Label::new(RichText::new(err).color(TEXT)).wrap());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            dismiss = ui.button("Dismiss").clicked();
                        });
                    });
                });
            if dismiss {
                self.error = None;
            }
        }

        let mut action = Action::None;
        if let Some(job) = &self.job {
            action = job_panel(ui, job, self.ready_round, &self.base, &mut self.md);
        }
        let job_busy = self.job.as_ref().is_some_and(Job::running);
        let grading = self.job.as_ref().and_then(|j| match j.kind {
            JobKind::Grade(id) if j.running() => Some(id),
            _ => None,
        });

        let mut error = None;
        let screen_action = match &mut self.screen {
            Screen::Picker(p) => picker_ui(ui, &self.base, p, job_busy),
            Screen::Quiz(q) => quiz_ui(ui, q, &mut self.md, &mut error),
            Screen::Results(r) => results_ui(ui, r, &mut self.md, &self.base, grading, job_busy),
            Screen::Status(s) => status_ui(ui, s, &self.base),
            Screen::Flashcards(f) => flashcards_ui(ui, f, &self.base),
        };
        if !matches!(screen_action, Action::None) {
            action = screen_action;
        }
        if error.is_some() {
            self.error = error;
        }
        match action {
            Action::None => {}
            Action::ToPicker => {
                if let Screen::Quiz(q) = &mut self.screen
                    && let Err(e) = q.save()
                {
                    self.error = Some(e);
                }
                self.show_picker();
            }
            Action::Open(i) => {
                if let Screen::Picker(p) = &self.screen
                    && let Some(info) = p.rounds.get(i).cloned()
                {
                    self.error = None;
                    self.open(info);
                }
            }
            Action::Submit => self.submit(&ctx),
            Action::OpenSet(id) => {
                self.job = None;
                self.open_set(id);
            }
            Action::StartJob(kind) => self.start_job(kind, &ctx),
            Action::CancelJob => {
                if let Some(j) = &self.job {
                    j.cancel();
                }
            }
            Action::DismissJob => {
                if !self.job.as_ref().is_some_and(Job::running) {
                    self.job = None;
                }
            }
            Action::ShowStatus => {
                self.screen = Screen::Status(Box::new(StatusState {
                    progress: study::load_progress(&self.base),
                }));
            }
            Action::ShowFlashcards => {
                self.screen = Screen::Flashcards(Box::new(FlashState::new(&self.base)));
            }
            Action::Obsidian(p) => {
                if let Err(e) = study::open_in_obsidian(&p) {
                    self.error = Some(e);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- helpers

/// Lay out `add` in a column of at most `max_w`, centered horizontally.
fn centered<R>(ui: &mut egui::Ui, max_w: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let avail = ui.available_width();
    let w = avail.min(max_w);
    let pad = ((avail - w) / 2.0).max(0.0);
    let spacing = ui.spacing().item_spacing;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = spacing;
            ui.set_width(w);
            add(ui)
        })
        .inner
    })
    .inner
}

fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(14)
        .inner_margin(Margin::same(24))
}

fn bar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BAR)
        .inner_margin(Margin::symmetric(16, 12))
        .stroke(Stroke::new(1.0, CARD_BORDER))
}

fn bold(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .family(FontFamily::Name(BOLD.into()))
        .color(TEXT)
}

fn chip(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(20)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).size(13.5));
        })
        .response
}

fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(bold(text).color(Color32::WHITE))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(10)
        .min_size(vec2(120.0, 40.0))
}

fn secondary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(TEXT))
        .corner_radius(10)
        .min_size(vec2(120.0, 40.0))
}

fn markdown(ui: &mut egui::Ui, md: &mut CommonMarkCache, id: impl egui::AsIdSalt, text: &str) {
    // CommonMark has no underline, so paragraphs with <u>…</u> (SAT "underlined"
    // sentences) are laid out by hand; everything else goes through the viewer.
    if !text.contains("<u>") {
        ui.push_id(id, |ui| {
            CommonMarkViewer::new().show(ui, md, text);
        });
        return;
    }
    ui.push_id(id, |ui| {
        let mut rest = String::new();
        let flush = |ui: &mut egui::Ui, md: &mut CommonMarkCache, rest: &mut String, k: usize| {
            if !rest.trim().is_empty() {
                ui.push_id(k, |ui| CommonMarkViewer::new().show(ui, md, rest));
            }
            rest.clear();
        };
        for (k, para) in text.split("\n\n").enumerate() {
            if para.contains("<u>") {
                flush(ui, md, &mut rest, k);
                ui.label(underlined_job(para.trim()));
                ui.add_space(6.0);
            } else {
                rest.push_str(para);
                rest.push_str("\n\n");
            }
        }
        flush(ui, md, &mut rest, usize::MAX);
    });
}

/// One paragraph with `<u>…</u>` underlined and `**…**` bold.
fn underlined_job(para: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let (mut under, mut bold) = (false, false);
    let push = |job: &mut egui::text::LayoutJob, s: &str, under: bool, bold: bool| {
        if s.is_empty() {
            return;
        }
        let family = if bold { FontFamily::Name(BOLD.into()) } else { FontFamily::Proportional };
        let format = egui::TextFormat {
            font_id: FontId::new(16.5, family),
            color: TEXT,
            underline: if under { Stroke::new(1.5, TEXT) } else { Stroke::NONE },
            ..Default::default()
        };
        job.append(&s.replace('\n', " "), 0.0, format);
    };
    let mut s = para;
    while !s.is_empty() {
        let next = ["<u>", "</u>", "**"]
            .iter()
            .filter_map(|t| s.find(t).map(|i| (i, *t)))
            .min_by_key(|(i, _)| *i);
        match next {
            Some((i, tag)) => {
                push(&mut job, &s[..i], under, bold);
                match tag {
                    "<u>" => under = true,
                    "</u>" => under = false,
                    _ => bold = !bold,
                }
                s = &s[i + tag.len()..];
            }
            None => {
                push(&mut job, s, under, bold);
                s = "";
            }
        }
    }
    job
}

#[derive(Clone, Copy, PartialEq)]
enum ChoiceLook {
    Normal,
    Selected,
    Correct,
    Wrong,
}

/// A full-width answer row: letter badge + wrapped text, optional tag line.
fn choice_row(
    ui: &mut egui::Ui,
    letter: &str,
    text: &str,
    look: ChoiceLook,
    tag: Option<&str>,
    clickable: bool,
) -> egui::Response {
    let (accent, fill) = match look {
        ChoiceLook::Normal => (CHOICE_BORDER, CHOICE),
        ChoiceLook::Selected => (ACCENT, ACCENT_BG),
        ChoiceLook::Correct => (GREEN, GREEN_BG),
        ChoiceLook::Wrong => (RED, RED_BG),
    };
    let mut prepared = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(
            if look == ChoiceLook::Normal { 1.0 } else { 2.0 },
            accent,
        ))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(14, 12))
        .begin(ui);
    {
        let cui = &mut prepared.content_ui;
        cui.set_width(cui.available_width());
        cui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
            let (badge_fill, badge_text) = match look {
                ChoiceLook::Normal => (CHOICE_HOVER, TEXT),
                _ => (accent, Color32::WHITE),
            };
            ui.painter().circle_filled(rect.center(), 15.0, badge_fill);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                letter,
                FontId::new(15.0, FontFamily::Name(BOLD.into())),
                badge_text,
            );
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new(text).color(TEXT))
                        .wrap()
                        .selectable(false),
                );
                if let Some(tag) = tag {
                    ui.label(bold(tag).color(accent).size(13.5));
                }
            });
        });
    }
    let mut resp = prepared.allocate_space(ui);
    if clickable {
        resp = resp
            .interact(Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() && look == ChoiceLook::Normal {
            prepared.frame.fill = CHOICE_HOVER;
            prepared.frame.stroke = Stroke::new(1.0, ACCENT);
        }
    }
    prepared.paint(ui);
    resp
}

// ---------------------------------------------------------------- picker

/// Why "new round" must wait, if it must: CLAUDE.md numbers the next round
/// from progress.json, so an ungraded round would be overwritten. Drills
/// never block it.
fn new_round_blocker(rounds: &[RoundInfo]) -> Option<String> {
    rounds
        .iter()
        .filter(|r| !r.id.drill)
        .find(|r| !r.graded)
        .map(|r| match r.status {
            RoundStatus::Done { .. } => format!("Grade {} first", r.id.label().to_lowercase()),
            _ => format!("Finish {} first", r.id.label().to_lowercase()),
        })
}

/// One round/drill card; returns true when its button is clicked.
fn set_row(ui: &mut egui::Ui, r: &RoundInfo) -> bool {
    card()
        .inner_margin(Margin::symmetric(22, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut clicked = false;
            ui.horizontal(|ui| {
                ui.label(bold(r.id.label()).size(19.0));
                if let Some(d) = &r.difficulty {
                    chip(ui, d, MUTED, CHOICE);
                }
                let (label, fg, bg, btn) = match r.status {
                    RoundStatus::New => ("new".to_string(), ACCENT, ACCENT_BG, "Start"),
                    RoundStatus::InProgress => {
                        ("in progress".to_string(), AMBER, AMBER_BG, "Resume")
                    }
                    RoundStatus::Done { score, total } => {
                        (format!("done {score}/{total}"), GREEN, GREEN_BG, "Review")
                    }
                };
                chip(ui, &label, fg, bg);
                if matches!(r.status, RoundStatus::Done { .. }) {
                    if r.graded {
                        chip(ui, "graded", MUTED, CHOICE);
                    } else {
                        chip(ui, "not graded", AMBER, AMBER_BG);
                    }
                }
                if let Some(v) = &r.verification {
                    let disputed = v.values().filter(|s| *s == "unverified").count();
                    if disputed == 0 {
                        chip(ui, "✔ checked", GREEN, CHOICE).on_hover_text(
                            "Every question was solved blind by a separate session and agreed with the key",
                        );
                    } else {
                        chip(ui, &format!("⚠ {disputed} disputed"), AMBER, AMBER_BG)
                            .on_hover_text("These questions still drew a different answer from the independent check");
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let b = if r.status == RoundStatus::New {
                        primary_button(btn)
                    } else {
                        secondary_button(btn)
                    };
                    clicked = ui.add_enabled(r.problem.is_none(), b).clicked();
                });
            });
            if let Some(t) = &r.title {
                ui.label(RichText::new(t).color(MUTED).size(14.0));
            }
            if let Some(p) = &r.problem {
                ui.add(egui::Label::new(RichText::new(p).color(RED).size(13.5)).wrap());
            }
            clicked
        })
        .inner
}

fn section_heading(
    ui: &mut egui::Ui,
    title: &str,
    sub: &str,
    add_right: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(bold(title).size(22.0));
            ui.label(RichText::new(sub).color(MUTED).size(13.5));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), add_right);
    });
    ui.add_space(8.0);
}

fn picker_ui(ui: &mut egui::Ui, base: &Path, p: &mut PickerState, job_busy: bool) -> Action {
    let mut action = Action::None;
    egui::Panel::top("picker_bar")
        .frame(bar_frame())
        .show(ui, |ui| {
            centered(ui, CARD_MAX_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold("SAT Quiz").size(20.0));
                    ui.label(RichText::new("Reading & Writing").color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("↻").on_hover_text("Refresh").clicked() {
                            action = Action::ToPicker;
                        }
                        if ui.button("Flashcards").clicked() {
                            action = Action::ShowFlashcards;
                        }
                        if ui.button("Status").clicked() {
                            action = Action::ShowStatus;
                        }
                    });
                });
            });
        });
    let busy_text = "Claude Code is busy";
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(20)))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                centered(ui, CARD_MAX_W, |ui| {
                    ui.add_space(8.0);
                    // --- main rounds
                    let blocker = new_round_blocker(&p.rounds);
                    section_heading(
                        ui,
                        "Rounds",
                        "Mixed sets that adapt to your weak types and move your progress forward",
                        |ui| {
                            let resp = ui.add_enabled(
                                blocker.is_none() && !job_busy,
                                primary_button("✦  New round"),
                            );
                            let resp = match (&blocker, job_busy) {
                                (_, true) => resp.on_disabled_hover_text(busy_text),
                                (Some(b), _) => resp.on_disabled_hover_text(b),
                                _ => resp.on_hover_text(
                                    "Claude Code writes the next round, targeting your weak types",
                                ),
                            };
                            if resp.clicked() {
                                action = Action::StartJob(JobKind::NewRound);
                            }
                            if let Some(b) = &blocker {
                                ui.label(RichText::new(b).color(MUTED).size(13.5));
                            }
                        },
                    );
                    let rounds: Vec<(usize, &RoundInfo)> =
                        p.rounds.iter().enumerate().filter(|(_, r)| !r.id.drill).collect();
                    if rounds.is_empty() {
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!(
                                    "No rounds in {} yet. Press \"New round\".",
                                    base.join("rounds").display()
                                ))
                                .color(MUTED),
                            );
                        });
                    }
                    for (i, r) in rounds {
                        if set_row(ui, r) {
                            action = Action::Open(i);
                        }
                        ui.add_space(4.0);
                    }

                    // --- practice drills
                    ui.add_space(18.0);
                    section_heading(
                        ui,
                        "Practice drills",
                        "10 test-level questions on the types you pick; they update your stats, not the round count",
                        |ui| {
                            let resp = ui
                                .add_enabled(!job_busy, primary_button("🎯  Practice"))
                                .on_disabled_hover_text(busy_text);
                            if resp.clicked() {
                                let weak: BTreeSet<String> = study::TYPES
                                    .iter()
                                    .filter(|t| {
                                        p.progress.as_ref().is_some_and(|pr| pr.status_of(t) == "weak")
                                    })
                                    .map(|t| t.to_string())
                                    .collect();
                                p.practice = Some(weak);
                            }
                        },
                    );
                    let drills: Vec<(usize, &RoundInfo)> =
                        p.rounds.iter().enumerate().filter(|(_, r)| r.id.drill).collect();
                    if drills.is_empty() {
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(
                                    "No drills yet. Press \"Practice\" to drill the types you keep missing.",
                                )
                                .color(MUTED),
                            );
                        });
                    }
                    for (i, r) in drills.into_iter().rev() {
                        if set_row(ui, r) {
                            action = Action::Open(i);
                        }
                        ui.add_space(4.0);
                    }
                    ui.add_space(16.0);
                });
            });
        });

    // --- practice chooser
    let mut close = false;
    if let Some(chosen) = &mut p.practice {
        let modal = egui::Modal::new(Id::unique("practice_chooser"))
            .frame(card())
            .show(ui.ctx(), |ui| {
                ui.set_width(460.0);
                ui.label(bold("Practice drill").size(20.0));
                ui.label(
                    RichText::new(
                        "Pick one or more question types. Claude writes 10 questions at real-SAT difficulty, spread across them.",
                    )
                    .color(MUTED)
                    .size(14.0),
                );
                ui.add_space(8.0);
                for t in study::TYPES {
                    ui.horizontal(|ui| {
                        let mut on = chosen.contains(t);
                        if ui.checkbox(&mut on, study::pretty_type(t)).changed() {
                            if on {
                                chosen.insert(t.to_string());
                            } else {
                                chosen.remove(t);
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let st = p.progress.as_ref().map_or("unseen", |pr| pr.status_of(t));
                            let (fg, bg) = status_color(st);
                            chip(ui, st, fg, bg);
                        });
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.small_button("Weak types").clicked() {
                        chosen.clear();
                        chosen.extend(
                            study::TYPES
                                .iter()
                                .filter(|t| {
                                    p.progress.as_ref().is_some_and(|pr| pr.status_of(t) == "weak")
                                })
                                .map(|t| t.to_string()),
                        );
                    }
                    if ui.small_button("Clear").clicked() {
                        chosen.clear();
                    }
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(secondary_button("Cancel")).clicked() {
                        close = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let n = chosen.len();
                        let label = match n {
                            0 => "Pick a type".to_string(),
                            1 => "Write drill".to_string(),
                            _ => format!("Write drill ({n} types)"),
                        };
                        if ui
                            .add_enabled(n > 0 && !job_busy, primary_button(&label))
                            .clicked()
                        {
                            // TYPES order keeps the prompt stable.
                            let types = study::TYPES
                                .iter()
                                .filter(|t| chosen.contains(**t))
                                .map(|t| t.to_string())
                                .collect();
                            action = Action::StartJob(JobKind::Practice(types));
                            close = true;
                        }
                    });
                });
            });
        if modal.should_close() {
            close = true;
        }
    }
    if close {
        p.practice = None;
    }
    action
}

// ---------------------------------------------------------------- quiz

fn quiz_ui(
    ui: &mut egui::Ui,
    q: &mut QuizState,
    md: &mut CommonMarkCache,
    error: &mut Option<String>,
) -> Action {
    let mut action = Action::None;
    let mut changed = false;
    let total = q.qf.questions.len();
    let last = total - 1;
    let ctx = ui.ctx().clone();
    ctx.request_repaint_after(Duration::from_millis(500));

    // --- keyboard (ignored while the confirm dialog is open)
    let mut want_next = false;
    if !q.confirm_submit {
        let (sel, left, right, enter) = ctx.input(|i| {
            let keys = [
                (Key::A, "A"),
                (Key::B, "B"),
                (Key::C, "C"),
                (Key::D, "D"),
                (Key::Num1, "A"),
                (Key::Num2, "B"),
                (Key::Num3, "C"),
                (Key::Num4, "D"),
            ];
            let sel = if i.modifiers.command || i.modifiers.alt {
                None
            } else {
                keys.iter()
                    .find(|(k, _)| i.key_pressed(*k))
                    .map(|(_, l)| *l)
            };
            (
                sel,
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Enter),
            )
        });
        if let Some(l) = sel {
            let n = q.qf.questions[q.current].n.to_string();
            q.answers.insert(n, l.to_string());
            changed = true;
        }
        if left && q.current > 0 {
            q.goto(q.current - 1);
            changed = true;
        }
        if right && q.current < last {
            q.goto(q.current + 1);
            changed = true;
        }
        if enter {
            want_next = true;
        }
    } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
        q.confirm_submit = false;
    }

    // --- top bar
    egui::Panel::top("quiz_bar")
        .frame(bar_frame())
        .show(ui, |ui| {
            centered(ui, CARD_MAX_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold(q.id.label()).size(18.0));
                    ui.label(RichText::new(format!("·  {}", q.qf.difficulty)).color(MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button("Rounds")
                            .on_hover_text("Save and go back to the round list")
                            .clicked()
                        {
                            action = Action::ToPicker;
                        }
                        ui.add_space(8.0);
                        ui.label(bold(fmt_duration(q.elapsed())).size(18.0).color(TEXT));
                        ui.label(RichText::new("⏱").color(MUTED));
                    });
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Question {} of {}", q.current + 1, total))
                            .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        // right-to-left: draw dots in reverse so they read left→right
                        for i in (0..total).rev() {
                            let n = q.qf.questions[i].n;
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                            let c = rect.center();
                            let p = ui.painter();
                            let answered = q.answers.contains_key(&n.to_string());
                            let is_cur = i == q.current;
                            if is_cur {
                                p.circle_filled(c, 11.0, ACCENT_BG);
                                p.circle_stroke(c, 11.0, Stroke::new(2.0, ACCENT));
                            }
                            if answered {
                                p.circle_filled(c, 6.0, if is_cur { ACCENT } else { TEXT });
                            } else {
                                p.circle_stroke(
                                    c,
                                    5.5,
                                    Stroke::new(1.5, if resp.hovered() { TEXT } else { MUTED }),
                                );
                            }
                            let resp = resp
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(format!(
                                    "Question {n}{}",
                                    if answered { " · answered" } else { "" }
                                ));
                            if resp.clicked() {
                                q.goto(i);
                                changed = true;
                            }
                        }
                    });
                });
            });
        });

    // --- bottom bar
    let mut want_prev = false;
    egui::Panel::bottom("quiz_nav")
        .frame(bar_frame())
        .show(ui, |ui| {
            centered(ui, CARD_MAX_W, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(q.current > 0, secondary_button("←  Previous"))
                        .clicked()
                    {
                        want_prev = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if q.current == last {
                            "Submit"
                        } else {
                            "Next  →"
                        };
                        if ui.add(primary_button(label)).clicked() {
                            want_next = true;
                        }
                        let answered = total - q.unanswered().len();
                        ui.label(
                            RichText::new(format!("{answered}/{total} answered"))
                                .color(MUTED)
                                .size(14.0),
                        );
                    });
                });
            });
        });
    if want_prev && q.current > 0 {
        q.goto(q.current - 1);
        changed = true;
    }
    if want_next {
        if q.current < last {
            q.goto(q.current + 1);
            changed = true;
        } else if q.unanswered().is_empty() {
            action = Action::Submit;
        } else {
            q.confirm_submit = true;
        }
    }

    // --- question card
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(Margin::symmetric(20, 16)),
        )
        .show(ui, |ui| {
            let mut scroll = egui::ScrollArea::vertical()
                .auto_shrink(false)
                .id_salt("quiz_scroll");
            if q.scroll_to_top {
                scroll = scroll.vertical_scroll_offset(0.0);
                q.scroll_to_top = false;
            }
            scroll.show(ui, |ui| {
                centered(ui, CARD_MAX_W, |ui| {
                    ui.add_space(6.0);
                    let question = q.qf.questions[q.current].clone();
                    let key = question.n.to_string();
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            bold(format!("QUESTION {}", question.n))
                                .color(ACCENT)
                                .size(13.0),
                        );
                        ui.add_space(6.0);
                        markdown(ui, md, ("passage", q.id, question.n), &question.passage);
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(bold(&question.question).size(17.0)).wrap());
                        ui.add_space(10.0);
                        for l in LETTERS {
                            let selected = q.answers.get(&key).map(String::as_str) == Some(l);
                            let look = if selected {
                                ChoiceLook::Selected
                            } else {
                                ChoiceLook::Normal
                            };
                            if choice_row(ui, l, question.choice(l), look, None, true).clicked() {
                                q.answers.insert(key.clone(), l.to_string());
                                changed = true;
                            }
                            ui.add_space(2.0);
                        }
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Keys: A–D or 1–4 to answer · ←/→ to move · Enter for next",
                            )
                            .color(MUTED)
                            .size(12.5),
                        );
                    });
                    ui.add_space(12.0);
                });
            });
        });

    // --- submit confirmation
    if q.confirm_submit {
        let missing = q.unanswered();
        let modal = egui::Modal::new(Id::unique("confirm_submit"))
            .frame(card())
            .show(&ctx, |ui| {
                ui.set_width(400.0);
                ui.label(bold("Submit with unanswered questions?").size(19.0));
                ui.add_space(4.0);
                let list = missing
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.add(
                    egui::Label::new(RichText::new(format!("Unanswered: {list}")).color(AMBER))
                        .wrap(),
                );
                ui.label(
                    RichText::new("Unanswered questions count as wrong.")
                        .color(MUTED)
                        .size(14.0),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(secondary_button("Keep answering")).clicked() {
                        q.confirm_submit = false;
                        if let Some(first) = missing.first()
                            && let Some(i) = q.qf.questions.iter().position(|x| x.n == *first)
                        {
                            q.goto(i);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary_button("Submit anyway")).clicked() {
                            action = Action::Submit;
                        }
                    });
                });
            });
        if modal.should_close() {
            q.confirm_submit = false;
        }
    }

    // --- autosave on every change, and every 10 s for the timer
    if (changed || q.elapsed() >= q.last_saved_secs + 10)
        && let Err(e) = q.save()
    {
        *error = Some(e);
    }
    action
}

// ---------------------------------------------------------------- results

fn results_ui(
    ui: &mut egui::Ui,
    r: &mut ResultsState,
    md: &mut CommonMarkCache,
    base: &Path,
    grading: Option<SetId>,
    job_busy: bool,
) -> Action {
    let mut action = Action::None;
    let res = &r.result;
    let total = res.total.max(1);
    // Types of the questions missed, in question order, deduplicated.
    let mut missed_types: Vec<String> = vec![];
    for q in &r.qf.questions {
        let n = q.n.to_string();
        if let Some(k) = r.key.answers.get(&n) {
            let mine = res.answers.get(&n).map(|s| s.to_ascii_uppercase());
            if mine.as_deref() != Some(k.answer.trim().to_ascii_uppercase().as_str())
                && !k.qtype.is_empty()
                && !missed_types.contains(&k.qtype)
            {
                missed_types.push(k.qtype.clone());
            }
        }
    }

    egui::Panel::top("results_bar")
        .frame(bar_frame())
        .show(ui, |ui| {
            centered(ui, CARD_MAX_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold(r.id.label()).size(18.0));
                    ui.label(
                        RichText::new(format!("·  {}  ·  results", r.qf.difficulty)).color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("←  Back to rounds").clicked() {
                            action = Action::ToPicker;
                        }
                    });
                });
            });
        });

    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(BG)
                .inner_margin(Margin::symmetric(20, 16)),
        )
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .id_salt("results_scroll")
                .show(ui, |ui| {
                    centered(ui, CARD_MAX_W, |ui| {
                        ui.add_space(6.0);
                        // --- summary
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let pct = res.score * 100 / total;
                            let color = if pct >= 80 {
                                GREEN
                            } else if pct >= 60 {
                                AMBER
                            } else {
                                RED
                            };
                            ui.horizontal(|ui| {
                                ui.label(
                                    bold(format!("{} / {}", res.score, res.total))
                                        .size(46.0)
                                        .color(color),
                                );
                                ui.label(
                                    RichText::new(format!("·  {pct}%")).size(30.0).color(MUTED),
                                );
                            });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                chip(ui, &format!("✔  Correct  {}", res.score), GREEN, GREEN_BG);
                                chip(
                                    ui,
                                    &format!("✖  Incorrect  {}", res.total - res.score),
                                    RED,
                                    RED_BG,
                                );
                                chip(
                                    ui,
                                    &format!("⏱  {}", fmt_duration(res.elapsed_secs)),
                                    MUTED,
                                    CHOICE,
                                );
                            });
                            ui.add_space(14.0);
                            ui.label(
                                RichText::new("Grade line (for Claude Code chat, if you need it):")
                                .color(MUTED)
                                .size(14.0),
                            );
                            ui.horizontal(|ui| {
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(0x12, 0x15, 0x1c))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&r.grade_line)
                                                    .monospace()
                                                    .color(TEXT),
                                            )
                                            .wrap(),
                                        );
                                    });
                                let copied = r
                                    .copied_at
                                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                                if ui
                                    .add(
                                        secondary_button(if copied {
                                            "Copied ✔"
                                        } else {
                                            "Copy"
                                        })
                                        .min_size(vec2(90.0, 36.0)),
                                    )
                                    .clicked()
                                {
                                    ui.ctx().copy_text(r.grade_line.clone());
                                    r.copied_at = Some(Instant::now());
                                }
                                if copied {
                                    ui.ctx().request_repaint_after(Duration::from_millis(300));
                                }
                            });
                        });
                        ui.add_space(14.0);

                        // --- grading by Claude Code + study links
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if r.graded {
                                ui.horizontal(|ui| {
                                    ui.label(bold("✔  Graded").color(GREEN).size(17.0));
                                    ui.label(
                                        RichText::new("progress, notes and flashcards updated")
                                            .color(MUTED),
                                    );
                                });
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.button("Results ↗").on_hover_text("Open results.md in Obsidian").clicked() {
                                        action = Action::Obsidian(r.dir.join("results.md"));
                                    }
                                    for t in &missed_types {
                                        let path = base.join("study/notes").join(format!("{t}.md"));
                                        let resp = ui
                                            .add_enabled(
                                                path.exists(),
                                                egui::Button::new(format!(
                                                    "📖 {} ↗",
                                                    study::pretty_type(t)
                                                )),
                                            )
                                            .on_hover_text("Open the study notes in Obsidian")
                                            .on_disabled_hover_text("No notes file for this type");
                                        if resp.clicked() {
                                            action = Action::Obsidian(path);
                                        }
                                    }
                                    if !missed_types.is_empty() && ui.button("Flashcards").clicked() {
                                        action = Action::ShowFlashcards;
                                    }
                                });
                            } else if grading == Some(r.id) {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().color(ACCENT));
                                    ui.label(bold("Claude is grading this round…"));
                                });
                                ui.label(
                                    RichText::new(
                                        "You can review below meanwhile. Study links appear here when it's done.",
                                    )
                                    .color(MUTED)
                                    .size(14.0),
                                );
                            } else {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(bold("Not graded yet"));
                                        ui.label(
                                            RichText::new(
                                                "Claude Code updates your progress, notes and flashcards.",
                                            )
                                            .color(MUTED)
                                            .size(14.0),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(!job_busy, primary_button("Grade with Claude"))
                                            .on_disabled_hover_text("Claude Code is busy")
                                            .clicked()
                                        {
                                            action = Action::StartJob(JobKind::Grade(r.id));
                                        }
                                    });
                                });
                            }
                        });
                        ui.add_space(14.0);

                        // --- filter
                        ui.horizontal(|ui| {
                            ui.label(bold("Review").size(20.0));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .selectable_label(r.incorrect_only, "Incorrect only")
                                    .clicked()
                                {
                                    r.incorrect_only = true;
                                }
                                if ui.selectable_label(!r.incorrect_only, "All").clicked() {
                                    r.incorrect_only = false;
                                }
                            });
                        });
                        ui.add_space(6.0);

                        // --- per-question review
                        let mut shown = 0;
                        for q in &r.qf.questions {
                            let n = q.n.to_string();
                            let Some(k) = r.key.answers.get(&n) else {
                                continue;
                            };
                            let correct = k.answer.trim().to_ascii_uppercase();
                            let mine = res
                                .answers
                                .get(&n)
                                .map(|s| s.to_ascii_uppercase())
                                .unwrap_or_else(|| "-".into());
                            let is_right = mine == correct;
                            if r.incorrect_only && is_right {
                                continue;
                            }
                            shown += 1;
                            card().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(bold(format!("Question {}", q.n)).size(17.0));
                                    if !k.qtype.is_empty() {
                                        chip(ui, &k.qtype, MUTED, CHOICE);
                                    }
                                    if r.verification.as_ref().and_then(|v| v.get(&n)).is_some_and(|s| s == "unverified") {
                                        chip(ui, "⚠ disputed", AMBER, AMBER_BG).on_hover_text(
                                            "The independent check didn't agree with this key. Treat the explanation with caution.",
                                        );
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if is_right {
                                            chip(ui, "✔ Correct", GREEN, GREEN_BG);
                                        } else if mine == "-" {
                                            chip(ui, "Unanswered", AMBER, AMBER_BG);
                                        } else {
                                            chip(ui, "✖ Incorrect", RED, RED_BG);
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                markdown(ui, md, ("review", r.id, q.n), &q.passage);
                                ui.add_space(8.0);
                                ui.add(egui::Label::new(bold(&q.question).size(17.0)).wrap());
                                ui.add_space(8.0);
                                for l in LETTERS {
                                    let (look, tag) = if l == correct && l == mine {
                                        (ChoiceLook::Correct, Some("Your answer · Correct answer"))
                                    } else if l == correct {
                                        (ChoiceLook::Correct, Some("Correct answer"))
                                    } else if l == mine {
                                        (ChoiceLook::Wrong, Some("Your answer"))
                                    } else {
                                        (ChoiceLook::Normal, None)
                                    };
                                    choice_row(ui, l, q.choice(l), look, tag, false);
                                    ui.add_space(2.0);
                                }
                                if !k.explanation.is_empty() {
                                    ui.add_space(6.0);
                                    egui::Frame::new()
                                        .fill(Color32::from_rgb(0x1f, 0x24, 0x31))
                                        .corner_radius(10)
                                        .inner_margin(Margin::symmetric(14, 10))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.label(bold("Explanation").color(ACCENT).size(13.5));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&k.explanation).color(TEXT),
                                                )
                                                .wrap(),
                                            );
                                        });
                                }
                            });
                            ui.add_space(10.0);
                        }
                        if shown == 0 {
                            card().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new("No incorrect answers — perfect round!")
                                        .color(GREEN),
                                );
                            });
                        }
                        ui.add_space(8.0);
                        if ui.add(secondary_button("←  Back to rounds")).clicked() {
                            action = Action::ToPicker;
                        }
                        ui.add_space(16.0);
                    });
                });
        });
    action
}

// ---------------------------------------------------------------- claude job panel

fn job_panel(
    ui: &mut egui::Ui,
    job: &Job,
    ready_round: Option<SetId>,
    base: &Path,
    md: &mut CommonMarkCache,
) -> Action {
    let mut action = Action::None;
    if job.running() {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    egui::Panel::bottom("job_panel")
        .frame(
            egui::Frame::new()
                .fill(Color32::from_rgb(0x13, 0x17, 0x22))
                .stroke(Stroke::new(1.0, ACCENT_BG))
                .inner_margin(Margin::symmetric(16, 12)),
        )
        .show(ui, |ui| {
            centered(ui, CARD_MAX_W, |ui| {
                ui.horizontal(|ui| {
                    match &job.outcome {
                        None => {
                            ui.add(egui::Spinner::new().color(ACCENT));
                            ui.label(bold(job.kind.running_label()));
                        }
                        Some(Ok(_)) => {
                            let t = match job.kind {
                                JobKind::NewRound | JobKind::Practice(_) => match ready_round {
                                    Some(id) => format!("✔  {} ready", id.label()),
                                    None => "✔  Claude finished".into(),
                                },
                                JobKind::Grade(id) => format!("✔  {} graded", id.label()),
                            };
                            ui.label(bold(t).color(GREEN));
                        }
                        Some(Err(_)) => {
                            ui.label(bold("✖  Claude Code failed").color(RED));
                        }
                    }
                    ui.label(
                        RichText::new(fmt_duration(job.elapsed_secs()))
                            .color(MUTED)
                            .size(14.0),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if job.running() {
                            if ui.button("Cancel").clicked() {
                                action = Action::CancelJob;
                            }
                            return;
                        }
                        if ui.button("Dismiss").clicked() {
                            action = Action::DismissJob;
                        }
                        match (&job.outcome, &job.kind) {
                            (Some(Ok(_)), JobKind::NewRound | JobKind::Practice(_)) => {
                                if let Some(id) = ready_round
                                    && ui
                                        .add(primary_button(&format!(
                                            "Start {}",
                                            id.label().to_lowercase()
                                        )))
                                        .clicked()
                                {
                                    action = Action::OpenSet(id);
                                }
                            }
                            (Some(Ok(_)), JobKind::Grade(id)) => {
                                let p = base.join(id.rel_dir()).join("results.md");
                                if ui.button("Results ↗").clicked() {
                                    action = Action::Obsidian(p);
                                }
                            }
                            (Some(Err(_)), kind) if ui.button("Retry").clicked() => {
                                action = Action::StartJob(kind.clone());
                            }
                            _ => {}
                        }
                    });
                });
                match &job.outcome {
                    None => {
                        for a in job.activity.iter().rev().take(3).rev() {
                            ui.label(RichText::new(format!("›  {a}")).color(MUTED).size(13.5));
                        }
                        if job.activity.is_empty() {
                            ui.label(
                                RichText::new(
                                    "Starting Claude Code… (this can take a few minutes)",
                                )
                                .color(MUTED)
                                .size(13.5),
                            );
                        }
                    }
                    Some(Ok(text)) if !text.trim().is_empty() => {
                        egui::ScrollArea::vertical()
                            .max_height(170.0)
                            .id_salt("job_reply")
                            .show(ui, |ui| markdown(ui, md, "job_reply_md", text));
                    }
                    Some(Err(e)) => {
                        ui.add(egui::Label::new(RichText::new(e).color(TEXT).size(14.0)).wrap());
                    }
                    _ => {}
                }
            });
        });
    action
}

/// Top bar with a title and a back button; returns true when back is clicked.
fn simple_bar(ui: &mut egui::Ui, id: &str, title: &str) -> bool {
    let mut back = false;
    egui::Panel::top(id.to_string())
        .frame(bar_frame())
        .show(ui, |ui| {
            centered(ui, CARD_MAX_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold(title).size(18.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        back = ui.button("←  Rounds").clicked();
                    });
                });
            });
        });
    back
}

fn status_color(status: &str) -> (Color32, Color32) {
    match status {
        "weak" => (RED, RED_BG),
        "ok" => (ACCENT, ACCENT_BG),
        "mastered" => (GREEN, GREEN_BG),
        _ => (MUTED, CHOICE),
    }
}

// ---------------------------------------------------------------- status

fn status_ui(ui: &mut egui::Ui, s: &mut StatusState, base: &Path) -> Action {
    let mut action = Action::None;
    if simple_bar(ui, "status_bar", "Status") {
        action = Action::ToPicker;
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(20, 16)))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                centered(ui, CARD_MAX_W, |ui| {
                    let p = match &s.progress {
                        Ok(p) => p,
                        Err(e) => {
                            ui.add(egui::Label::new(RichText::new(e).color(RED)).wrap());
                            return;
                        }
                    };
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(bold(format!("After round {:02}", p.round)).size(19.0));
                            chip(ui, &p.difficulty, MUTED, CHOICE);
                        });
                        if let Some((lo, hi)) = p.estimate() {
                            ui.label(
                                RichText::new(format!(
                                    "Estimated R&W: {lo}–{hi}  (rough estimate from overall accuracy)"
                                ))
                                .color(MUTED),
                            );
                        }
                        ui.add_space(10.0);
                        egui::Grid::new("status_grid")
                            .num_columns(5)
                            .spacing(vec2(18.0, 10.0))
                            .striped(false)
                            .show(ui, |ui| {
                                for h in ["Type", "Accuracy", "Recent", "Status", ""] {
                                    ui.label(RichText::new(h).color(MUTED).size(13.5));
                                }
                                ui.end_row();
                                for (t, st) in p.rows() {
                                    ui.label(study::pretty_type(&t));
                                    let acc = if st.attempts > 0 {
                                        format!(
                                            "{}/{}  ·  {}%",
                                            st.correct,
                                            st.attempts,
                                            st.correct * 100 / st.attempts
                                        )
                                    } else {
                                        "—".into()
                                    };
                                    ui.label(acc);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        for r in &st.recent {
                                            let (rect, _) =
                                                ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                                            ui.painter().circle_filled(
                                                rect.center(),
                                                4.5,
                                                if *r == 1 { GREEN } else { RED },
                                            );
                                        }
                                    });
                                    let status = if st.status.is_empty() { "unseen" } else { &st.status };
                                    let (fg, bg) = status_color(status);
                                    chip(ui, status, fg, bg);
                                    let notes = base.join("study/notes").join(format!("{t}.md"));
                                    if notes.exists() {
                                        if ui.small_button("Notes ↗").clicked() {
                                            action = Action::Obsidian(notes);
                                        }
                                    } else {
                                        ui.label("");
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                });
            });
        });
    action
}

// ---------------------------------------------------------------- flashcards

fn flashcards_ui(ui: &mut egui::Ui, f: &mut FlashState, base: &Path) -> Action {
    let mut action = Action::None;
    if simple_bar(ui, "flash_bar", "Flashcards") {
        action = Action::ToPicker;
    }
    let total = f.cards.len();
    let done = f.idx >= total;

    // keyboard: Space/Enter reveal, 1/Y got it, 2/N missed
    if total > 0 && !done {
        let (reveal, got, miss) = ui.ctx().input(|i| {
            (
                i.key_pressed(Key::Space) || i.key_pressed(Key::Enter),
                i.key_pressed(Key::Num1) || i.key_pressed(Key::Y),
                i.key_pressed(Key::Num2) || i.key_pressed(Key::N),
            )
        });
        if !f.revealed && reveal {
            f.revealed = true;
        } else if f.revealed && (got || miss) {
            if got {
                f.got += 1;
            } else {
                f.missed += 1;
            }
            f.idx += 1;
            f.revealed = false;
        }
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(20, 16)))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                centered(ui, CARD_MAX_W, |ui| {
                    ui.add_space(6.0);
                    if total == 0 {
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(bold("No flashcards yet"));
                            ui.label(
                                RichText::new(
                                    "Claude Code adds cards for every question you miss when it grades a round.",
                                )
                                .color(MUTED),
                            );
                        });
                        return;
                    }
                    if f.idx >= total {
                        card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(bold(format!("{} / {} recalled", f.got, total)).size(30.0).color(
                                if f.got * 10 >= total * 8 { GREEN } else { AMBER },
                            ));
                            ui.label(
                                RichText::new(format!("{} to revisit", f.missed)).color(MUTED),
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                if ui.add(primary_button("Another set")).clicked() {
                                    *f = FlashState::new(base);
                                }
                                if ui.add(secondary_button("Open in Obsidian")).clicked() {
                                    action = Action::Obsidian(base.join("study/flashcards.md"));
                                }
                            });
                        });
                        return;
                    }
                    let c = f.cards[f.idx].clone();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Card {} of {}", f.idx + 1, total)).color(MUTED),
                        );
                        if !c.qtype.is_empty() {
                            chip(ui, &study::pretty_type(&c.qtype), MUTED, CHOICE);
                        }
                    });
                    ui.add_space(4.0);
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(160.0);
                        ui.add(egui::Label::new(bold(&c.front).size(19.0)).wrap());
                        ui.add_space(12.0);
                        if f.revealed {
                            ui.separator();
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(RichText::new(&c.back).color(TEXT).size(17.0)).wrap());
                        }
                    });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if !f.revealed {
                            if ui.add(primary_button("Show answer")).clicked() {
                                f.revealed = true;
                            }
                            ui.label(RichText::new("Space").color(MUTED).size(13.0));
                        } else {
                            let got = egui::Button::new(bold("✔  Got it").color(Color32::WHITE))
                                .fill(GREEN)
                                .corner_radius(10)
                                .min_size(vec2(120.0, 40.0));
                            let miss = egui::Button::new(bold("✖  Missed").color(Color32::WHITE))
                                .fill(RED)
                                .corner_radius(10)
                                .min_size(vec2(120.0, 40.0));
                            let g = ui.add(got).clicked();
                            let m = ui.add(miss).clicked();
                            ui.label(RichText::new("1 / 2").color(MUTED).size(13.0));
                            if g || m {
                                if g {
                                    f.got += 1;
                                } else {
                                    f.missed += 1;
                                }
                                f.idx += 1;
                                f.revealed = false;
                            }
                        }
                    });
                });
            });
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underlines_only_the_marked_sentence() {
        let job = underlined_job("Trees cool streets. <u>Roots crack **sidewalks**.</u> But\nnot always.");
        let under: String = job
            .sections
            .iter()
            .filter(|s| s.format.underline != Stroke::NONE)
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(under, "Roots crack sidewalks.");
        assert_eq!(job.text, "Trees cool streets. Roots crack sidewalks. But not always.");
    }
}
