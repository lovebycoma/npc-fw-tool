//! Screen runtime (crossterm, pages + numbered menu) shared by both installers.
//!
//! - Main page: device status, current state, numbered steps and tools; one key selects (no Enter).
//!   Enter runs the first unfinished step in order. 0 = quit (also Ctrl+C twice).
//! - Step page: description + "1. Run  0. Back".
//! - Run page: the log streams as plain terminal output (kept in scrollback); progress and device-wait status
//!   rewrite the bottom line with \r. When done, shows the result; any key returns to the main page.
//! - Steps run on a separate thread and talk to the UI via `Ctx` (log, progress, questions, panels, terminal suspend).
//!   Questions appear inline: single choice (key), multi-select (key toggles, Enter confirms) or text input (+Enter).
//!   Results between steps live in the app state S.
//! - Ctrl+C/Esc while running asks whether to abort instead of exiting; abort happens at the step's `ctx.check()`
//!   (device writes have no check, so they always complete).
//! - Raw mode stays on while running (keys must be read), so line endings are \r\n.
//! - Everything is also logged to output/logs/<app>-<time>.log, created on the first step run; the latest 20 are kept.

use crate::device::usb;
use crate::{fmt, i18n, paths, tr};
use anyhow::Result;
use crossterm::cursor::{Hide, MoveTo, MoveToColumn, MoveUp, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, disable_raw_mode, enable_raw_mode};
use crossterm::{execute, queue};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

// ------------------------------------------------------------ Public API ---

/// One step. S is the app state (results passed between steps).
pub struct Step<S> {
    /// i18n keys: title, description
    pub title: &'static str,
    pub desc: &'static str,
    pub run: fn(&Ctx, &mut S) -> Result<Vec<String>>,
}

pub struct App<S> {
    /// Log file name prefix ("lineageos")
    pub id: &'static str,
    /// i18n key: title line
    pub title: &'static str,
    /// Ordered steps (Enter = first unfinished step)
    pub steps: Vec<Step<S>>,
    /// Order-independent tools (restore, diagnostics …)
    pub tools: Vec<Step<S>>,
    /// Current state shown below the description (recomputed after each step)
    pub status: fn(&S) -> Vec<String>,
}

/// Error a step returns when the user aborts.
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(i18n::get("job-cancelled"))
    }
}
impl std::error::Error for Cancelled {}

/// Guidance shown instead of the log.
#[derive(Clone, Debug)]
pub enum Panel {
    /// Device connection guide (with live device status)
    Connect,
    /// Windows WinUSB driver guide
    Driver,
    /// Title, body
    Text(String, String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StepState {
    Pending,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Head,
    Info,
    Ok,
    Warn,
}

enum Question {
    YesNo {
        text: String,
        default: bool,
    },
    Word {
        text: String,
        word: String,
    },
    Choice {
        text: String,
        options: Vec<String>,
        default: usize,
    },
    /// Multi-select: sel = currently checked items
    Many {
        text: String,
        options: Vec<String>,
        sel: Vec<bool>,
    },
}

enum Answer {
    Bool(bool),
    Choice(Option<usize>),
    Many(Option<Vec<bool>>),
}

struct Prog {
    label: String,
    done: u64,
    total: u64,
}

enum Msg {
    Log(Level, String),
    Progress(Option<Prog>),
    Panel(Option<Panel>),
    Ask(Question, Sender<Answer>),
    Suspend(Box<dyn FnOnce() + Send>, Sender<()>),
    /// Err((message, cancelled by user))
    Done(Result<Vec<String>, (String, bool)>),
}

/// Step-thread handle.
pub struct Ctx {
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    log: Arc<Mutex<LogFile>>,
    last_prog: Mutex<Instant>,
}

/// Number of log files kept in output/logs.
const LOG_KEEP: usize = 20;

/// Run log file, created on first write (no file if no step ran).
struct LogFile {
    /// None = no logging (headless)
    path: Option<std::path::PathBuf>,
    header: String,
    file: Option<std::fs::File>,
    opened: bool,
}

impl LogFile {
    fn none() -> Self {
        LogFile { path: None, header: String::new(), file: None, opened: true }
    }

    fn write(&mut self, line: &str) {
        if !self.opened {
            self.opened = true;
            if let Some(path) = &self.path
                && let Some(dir) = path.parent()
            {
                self.file = std::fs::create_dir_all(dir).ok().and_then(|_| std::fs::File::create(path).ok());
                if let Some(f) = self.file.as_mut() {
                    let _ = writeln!(f, "{}", self.header);
                }
                prune_logs(dir, LOG_KEEP);
            }
        }
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Keeps only the newest `keep` *.log files in dir (by mtime, then name = time).
fn prune_logs(dir: &std::path::Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort_by_key(|p| (std::fs::metadata(p).and_then(|m| m.modified()).ok(), p.file_name().map(|n| n.to_owned())));
    let n = logs.len().saturating_sub(keep);
    for p in &logs[..n] {
        let _ = std::fs::remove_file(p);
    }
}

impl Ctx {
    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
    }

    fn write_log(&self, prefix: &str, s: &str) {
        if let Ok(mut g) = self.log.lock() {
            g.write(&format!("{} {prefix}{s}", fmt::now()));
        }
    }

    fn log_at(&self, l: Level, s: impl AsRef<str>) {
        let s = s.as_ref();
        let p = match l {
            Level::Head => "==> ",
            Level::Info => "    ",
            Level::Ok => " ok ",
            Level::Warn => " !! ",
        };
        self.write_log(p, s);
        self.send(Msg::Log(l, s.to_string()));
    }
    pub fn head(&self, s: impl AsRef<str>) {
        self.log_at(Level::Head, s)
    }
    pub fn info(&self, s: impl AsRef<str>) {
        self.log_at(Level::Info, s)
    }
    pub fn ok(&self, s: impl AsRef<str>) {
        self.log_at(Level::Ok, s)
    }
    pub fn warn(&self, s: impl AsRef<str>) {
        self.log_at(Level::Warn, s)
    }
    /// Log file only (not shown on screen).
    pub fn detail(&self, s: impl AsRef<str>) {
        for l in s.as_ref().lines() {
            self.write_log("  | ", l);
        }
    }

    /// Byte progress (total 0 = unknown).
    pub fn progress(&self, label: &str, done: u64, total: u64) {
        let mut last = self.last_prog.lock().unwrap();
        if done < total && last.elapsed() < Duration::from_millis(100) {
            return;
        }
        *last = Instant::now();
        self.send(Msg::Progress(Some(Prog { label: label.into(), done, total })));
    }
    pub fn progress_clear(&self) {
        self.send(Msg::Progress(None));
    }

    pub fn panel(&self, p: Option<Panel>) {
        self.send(Msg::Panel(p));
    }

    fn ask(&self, q: Question) -> Result<Answer> {
        let (tx, rx) = channel();
        self.send(Msg::Ask(q, tx));
        rx.recv().map_err(|_| anyhow::Error::new(Cancelled))
    }
    pub fn yes_no(&self, text: impl AsRef<str>, default: bool) -> Result<bool> {
        let text = text.as_ref();
        self.write_log("? ", text);
        let b = matches!(self.ask(Question::YesNo { text: text.into(), default })?, Answer::Bool(true));
        self.write_log("  answer: ", if b { "yes" } else { "no" });
        Ok(b)
    }
    /// True only if exactly `word` is typed.
    pub fn confirm_word(&self, text: impl AsRef<str>, word: &str) -> Result<bool> {
        let text = text.as_ref();
        self.write_log("? ", text);
        let ok = matches!(self.ask(Question::Word { text: text.into(), word: word.into() })?, Answer::Bool(true));
        self.write_log("  confirmed: ", if ok { "yes" } else { "no" });
        Ok(ok)
    }
    pub fn choice(&self, text: impl AsRef<str>, options: Vec<String>) -> Result<Option<usize>> {
        self.choice_default(text, options, 0)
    }
    /// `default` is preselected.
    pub fn choice_default(&self, text: impl AsRef<str>, options: Vec<String>, default: usize) -> Result<Option<usize>> {
        let text = text.as_ref();
        self.write_log("? ", text);
        match self.ask(Question::Choice { text: text.into(), options, default })? {
            Answer::Choice(c) => {
                self.write_log("  choice: ", &format!("{c:?}"));
                Ok(c)
            }
            _ => Ok(None),
        }
    }
    /// Multi-select: a key toggles its item, Enter confirms, 0/Esc cancels (None).
    /// `defaults` are initially checked (missing entries are off).
    pub fn choose_many(&self, text: impl AsRef<str>, options: Vec<String>, defaults: Vec<bool>) -> Result<Option<Vec<bool>>> {
        let text = text.as_ref();
        self.write_log("? ", text);
        let sel: Vec<bool> = (0..options.len()).map(|i| defaults.get(i).copied().unwrap_or(false)).collect();
        let names = options.clone();
        match self.ask(Question::Many { text: text.into(), options, sel })? {
            Answer::Many(Some(v)) => {
                let on: Vec<&str> = names.iter().zip(&v).filter(|x| *x.1).map(|x| x.0.as_str()).collect();
                self.write_log("  selected: ", &format!("[{}]", on.join(", ")));
                Ok(Some(v))
            }
            _ => {
                self.write_log("  selected: ", "None (cancelled)");
                Ok(None)
            }
        }
    }

    /// Err(Cancelled) if the user asked to abort. Call only at safe points.
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) { Err(Cancelled.into()) } else { Ok(()) }
    }

    pub fn sleep(&self, d: Duration) -> Result<()> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            self.check()?;
            std::thread::sleep(Duration::from_millis(100).min(end - Instant::now()));
        }
        Ok(())
    }

    /// Temporarily restores the normal terminal to run f (e.g. a sudo password prompt).
    pub fn suspend<R: Send + 'static>(&self, f: impl FnOnce() -> R + Send + 'static) -> Result<R> {
        let slot: Arc<Mutex<Option<R>>> = Arc::new(Mutex::new(None));
        let s2 = slot.clone();
        let (tx, rx) = channel();
        self.send(Msg::Suspend(Box::new(move || *s2.lock().unwrap() = Some(f())), tx));
        rx.recv().map_err(|_| anyhow::Error::new(Cancelled))?;
        let r = slot.lock().unwrap().take();
        r.ok_or_else(|| anyhow::anyhow!("suspend failed"))
    }
}

// ---------------------------------------------------------------- Output ---

#[derive(Clone, Copy, PartialEq, Eq)]
struct Sty {
    fg: Option<Color>,
    bold: bool,
}

const ACCENT: Color = Color::Cyan;
const PLAIN: Sty = Sty { fg: None, bold: false };
const STRONG: Sty = Sty { fg: None, bold: true };
const DIM: Sty = fg(Color::DarkGrey);

const fn fg(c: Color) -> Sty {
    Sty { fg: Some(c), bold: false }
}
const fn bold(c: Color) -> Sty {
    Sty { fg: Some(c), bold: true }
}

/// A line = differently styled segments.
type Segs = Vec<(String, Sty)>;

fn seg(s: impl Into<String>, st: Sty) -> (String, Sty) {
    (s.into(), st)
}

/// Wrap/display width (capped at 100 columns for readability).
fn width() -> usize {
    terminal::size().map(|(w, _)| w as usize).unwrap_or(80).saturating_sub(1).clamp(20, 100)
}

/// Truncates to display width w (so the rewritten line never wraps).
fn fit(segs: &Segs, w: usize) -> Segs {
    let mut left = w;
    let mut out = Vec::new();
    for (s, st) in segs {
        let mut t = String::new();
        for ch in s.chars() {
            let cw = ch.width().unwrap_or(0);
            if cw > left {
                left = 0;
                break;
            }
            left -= cw;
            t.push(ch);
        }
        out.push((t, *st));
        if left == 0 {
            break;
        }
    }
    out
}

/// Terminal output. The bottom live line (progress, device wait, typed input) is rewritten with \r.
struct Out {
    live: Option<Segs>,
    /// Last line was blank (avoid double blanks).
    blank: bool,
}

impl Out {
    fn put(segs: &Segs) {
        let mut o = std::io::stdout();
        for (s, st) in segs {
            if let Some(c) = st.fg {
                let _ = queue!(o, SetForegroundColor(c));
            }
            if st.bold {
                let _ = queue!(o, SetAttribute(Attribute::Bold));
            }
            let _ = queue!(o, Print(s));
            if st.fg.is_some() || st.bold {
                let _ = queue!(o, SetAttribute(Attribute::Reset), ResetColor);
            }
        }
    }

    fn flush() {
        let _ = std::io::stdout().flush();
    }

    fn clear_live(&mut self) {
        if self.live.take().is_some() {
            let _ = queue!(std::io::stdout(), MoveToColumn(0), Clear(ClearType::CurrentLine));
        }
    }

    fn line(&mut self, segs: Segs) {
        let live = self.live.clone();
        self.clear_live();
        self.blank = segs.iter().all(|(s, _)| s.trim().is_empty());
        Self::put(&segs);
        let _ = queue!(std::io::stdout(), Print("\r\n"));
        if let Some(l) = live {
            self.set_live(Some(l));
        }
        Self::flush();
    }

    fn blank(&mut self) {
        if !self.blank {
            self.line(Vec::new());
        }
    }

    /// Wrapped output: indent before the first line, same-width spaces before the rest.
    fn text(&mut self, s: &str, indent: &str, st: Sty) {
        let rest = " ".repeat(indent.chars().count());
        for (i, l) in wrap(s, width().saturating_sub(rest.len())).into_iter().enumerate() {
            self.line(vec![seg(format!("{}{l}", if i == 0 { indent } else { &rest }), st)]);
        }
    }

    fn set_live(&mut self, l: Option<Segs>) {
        if self.live == l {
            return;
        }
        self.clear_live();
        if let Some(l) = l {
            Self::put(&fit(&l, width()));
            self.live = Some(l);
        }
        Self::flush();
    }

    fn clear_screen(&mut self) {
        self.live = None;
        self.blank = true;
        let _ = queue!(std::io::stdout(), Clear(ClearType::All), MoveTo(0, 0));
    }

    /// Pushes the current screen into scrollback (so the log stays viewable).
    fn scroll_out(&mut self) {
        self.clear_live();
        let rows = terminal::size().map(|(_, h)| h).unwrap_or(24);
        let _ = queue!(std::io::stdout(), Print("\r\n".repeat(rows as usize)));
        self.clear_screen();
        Self::flush();
    }
}

// ------------------------------------------------------------------- Run ---

fn term_enter() {
    let _ = enable_raw_mode();
    let _ = execute!(std::io::stdout(), Hide);
}

fn term_leave() {
    let _ = disable_raw_mode();
    let _ = execute!(std::io::stdout(), SetAttribute(Attribute::Reset), ResetColor, Show);
}

/// Runs the app; afterwards restores the terminal and reverts temporary system changes.
pub fn run<S: Send + 'static>(app: App<S>, state: S) -> Result<()> {
    let _ = paths::get().ensure();
    // Step-thread panics are shown as errors; only a main-thread panic restores the terminal.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("main") {
            term_leave();
            crate::host::cleanup();
            default_hook(info);
        }
    }));
    term_enter();
    let r = Ui::new(app, state).main();
    term_leave();
    println!();
    crate::host::cleanup();
    r
}

struct Item {
    state: StepState,
    result: Option<Result<Vec<String>, (String, bool)>>,
}

enum Input {
    Key(KeyEvent),
    /// One Ctrl+C (another within 2 s = Quit)
    CtrlC,
    Quit,
    /// Needs redraw (device status or window size changed)
    Redraw,
}

fn is_ctrl_c(k: &KeyEvent) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c')
}

/// Item index → key (1-9, then a-z)
fn key_char(i: usize) -> char {
    if i < 9 { (b'1' + i as u8) as char } else { (b'a' + (i - 9) as u8) as char }
}

fn key_index(c: char, n: usize) -> Option<usize> {
    let i = match c {
        '1'..='9' => c as usize - '1' as usize,
        'a'..='z' => c as usize - 'a' as usize + 9,
        _ => return None,
    };
    (i < n).then_some(i)
}

fn item_step<S>(app: &App<S>, i: usize) -> &Step<S> {
    if i < app.steps.len() { &app.steps[i] } else { &app.tools[i - app.steps.len()] }
}

fn mark(s: StepState) -> (&'static str, Sty) {
    match s {
        StepState::Pending => (" ", PLAIN),
        StepState::Done => ("✓", fg(Color::Green)),
        StepState::Failed => ("✗", bold(Color::Red)),
        StepState::Stopped => ("–", fg(Color::Yellow)),
    }
}

fn device_segs(m: usb::Mode) -> Segs {
    let color = match m {
        usb::Mode::Preloader | usb::Mode::Brom => Color::Green,
        usb::Mode::None => Color::DarkGrey,
        _ => Color::Yellow,
    };
    vec![seg(format!("{}: ", tr!("device-label")), PLAIN), seg(i18n::get(m.key()), bold(color))]
}

fn result_segs(r: &Result<Vec<String>, (String, bool)>) -> Vec<Segs> {
    let (head, color, rest): (&str, Color, Vec<String>) = match r {
        Ok(v) => (tr!("job-done"), Color::Green, v.clone()),
        Err((e, true)) => (tr!("job-stopped"), Color::Yellow, vec![e.clone()]),
        Err((e, false)) => (tr!("job-failed"), Color::Red, vec![e.clone()]),
    };
    let mut out = vec![vec![seg(head, bold(color))]];
    for s in rest {
        for l in wrap(&s, width().saturating_sub(2)) {
            out.push(vec![seg(format!("  {l}"), fg(color))]);
        }
    }
    out
}

struct Ask {
    q: Question,
    reply: Sender<Answer>,
    input: String,
    /// Lines to redraw (multi-select: items + hint)
    lines: usize,
}

/// Run page state.
struct Run {
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    prog: Option<(Prog, Instant, u64)>,
    panel: Option<Panel>,
    panel_since: Instant,
    trouble_shown: bool,
    ask: Option<Ask>,
    /// Asking "Abort?"
    confirm: bool,
    last_detect: Instant,
}

struct Ui<S> {
    app: Arc<App<S>>,
    state: Arc<Mutex<S>>,
    items: Vec<Item>,
    status: Vec<String>,
    device: usb::Mode,
    log: Arc<Mutex<LogFile>>,
    log_path: std::path::PathBuf,
    last_ctrl_c: Option<Instant>,
    out: Out,
}

impl<S: Send + 'static> Ui<S> {
    fn new(app: App<S>, state: S) -> Self {
        let n = app.steps.len() + app.tools.len();
        let p = paths::get();
        let log_path = p.logs.join(format!("{}-{}.log", app.id, fmt::stamp()));
        let header = format!(
            "{} {} {} ({} {})",
            fmt::now(),
            i18n::get(app.title),
            env!("CARGO_PKG_VERSION"),
            crate::host::os_name(),
            std::env::consts::ARCH
        );
        let file = LogFile { path: Some(log_path.clone()), header, file: None, opened: false };
        Ui {
            status: (app.status)(&state),
            app: Arc::new(app),
            state: Arc::new(Mutex::new(state)),
            items: (0..n).map(|_| Item { state: StepState::Pending, result: None }).collect(),
            device: usb::detect(),
            log: Arc::new(Mutex::new(file)),
            log_path,
            last_ctrl_c: None,
            out: Out { live: None, blank: true },
        }
    }

    fn next_index(&self) -> Option<usize> {
        (0..self.app.steps.len()).find(|&i| self.items[i].state != StepState::Done)
    }

    /// Waits for a key; with watch_device, returns Redraw when the device status changes.
    fn wait_key(&mut self, watch_device: bool) -> Result<Input> {
        let mut last = Instant::now();
        loop {
            if event::poll(Duration::from_millis(100))? {
                match event::read()? {
                    Event::Key(k) if k.kind == KeyEventKind::Press => {
                        if !is_ctrl_c(&k) {
                            return Ok(Input::Key(k));
                        }
                        if self.last_ctrl_c.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                            return Ok(Input::Quit);
                        }
                        self.last_ctrl_c = Some(Instant::now());
                        return Ok(Input::CtrlC);
                    }
                    Event::Resize(..) => return Ok(Input::Redraw),
                    _ => {}
                }
            } else if watch_device && last.elapsed() > Duration::from_millis(800) {
                last = Instant::now();
                let m = usb::detect();
                if m != self.device {
                    self.device = m;
                    return Ok(Input::Redraw);
                }
            }
        }
    }

    fn ctrl_c_hint(&mut self) {
        self.out.line(vec![seg(tr!("ui-ctrl-c-again"), fg(Color::Yellow))]);
    }

    fn header(&mut self) {
        self.out.clear_screen();
        self.out.line(vec![seg(format!(" {} ", i18n::get(self.app.title)), bold(ACCENT)), seg(env!("CARGO_PKG_VERSION"), DIM)]);
        let mut d = vec![seg(" ", PLAIN)];
        d.extend(device_segs(self.device));
        self.out.line(d);
        self.out.blank();
    }

    fn item_line(&mut self, i: usize) {
        let (m, st) = mark(self.items[i].state);
        let title = i18n::get(item_step(&self.app, i).title);
        self.out.line(vec![seg(format!("   {}. ", key_char(i)), bold(ACCENT)), seg(format!("{m} "), st), seg(title, PLAIN)]);
    }

    fn page_main(&mut self) {
        self.header();
        if !self.status.is_empty() {
            self.out.line(vec![seg(format!(" {}", tr!("menu-status")), bold(ACCENT))]);
            for s in self.status.clone() {
                self.out.text(&s, "   ", PLAIN);
            }
            self.out.blank();
        }
        self.out.line(vec![seg(format!(" {}", tr!("ui-steps")), bold(ACCENT))]);
        for i in 0..self.app.steps.len() {
            self.item_line(i);
        }
        if !self.app.tools.is_empty() {
            self.out.blank();
            self.out.line(vec![seg(format!(" {}", tr!("ui-tools")), bold(ACCENT))]);
            for i in self.app.steps.len()..self.items.len() {
                self.item_line(i);
            }
        }
        self.out.blank();
        match self.next_index() {
            Some(i) => {
                let t = format!("{} → {}. {}", tr!("ui-next"), key_char(i), i18n::get(self.app.steps[i].title));
                self.out.line(vec![seg("   Enter  ", bold(ACCENT)), seg(t, STRONG)]);
            }
            None => self.out.line(vec![seg("   ", PLAIN), seg(tr!("ui-all-done"), fg(Color::Green))]),
        }
        self.out.line(vec![seg("   0      ", bold(ACCENT)), seg(tr!("ui-quit"), PLAIN)]);
        self.out.blank();
        self.out.text(tr!("ui-main-hint"), " ", DIM);
    }

    fn page_step(&mut self, i: usize) {
        self.header();
        let step = item_step(&self.app, i);
        let (title, desc) = (i18n::get(step.title), i18n::get(step.desc));
        self.out.line(vec![seg(format!(" {}. {title}", key_char(i)), bold(ACCENT))]);
        self.out.blank();
        self.out.text(desc, "   ", PLAIN);
        if let Some(r) = &self.items[i].result {
            self.out.blank();
            for l in result_segs(r) {
                let mut s = vec![seg("   ", PLAIN)];
                s.extend(l);
                self.out.line(s);
            }
        }
        self.out.blank();
        self.out.line(vec![
            seg("   1. ", bold(ACCENT)),
            seg(tr!("ui-run"), STRONG),
            seg("     0. ", bold(ACCENT)),
            seg(tr!("ui-back"), PLAIN),
        ]);
    }

    fn main(mut self) -> Result<()> {
        let mut redraw = true;
        loop {
            if redraw {
                self.page_main();
            }
            redraw = true;
            match self.wait_key(true)? {
                Input::Quit => return Ok(()),
                Input::Redraw => {}
                Input::CtrlC => {
                    self.ctrl_c_hint();
                    redraw = false;
                }
                Input::Key(k) => match k.code {
                    KeyCode::Char('0') => return Ok(()),
                    KeyCode::Enter => match self.next_index() {
                        Some(i) => self.run_step(i)?,
                        None => redraw = false,
                    },
                    KeyCode::Char(c) => match key_index(c, self.items.len()) {
                        Some(i) => {
                            if self.step_page(i)? {
                                return Ok(());
                            }
                        }
                        None => redraw = false,
                    },
                    _ => redraw = false,
                },
            }
        }
    }

    /// Step page. true = quit.
    fn step_page(&mut self, i: usize) -> Result<bool> {
        let mut redraw = true;
        loop {
            if redraw {
                self.page_step(i);
            }
            redraw = true;
            match self.wait_key(false)? {
                Input::Quit => return Ok(true),
                Input::Redraw => {}
                Input::CtrlC => {
                    self.ctrl_c_hint();
                    redraw = false;
                }
                Input::Key(k) => match k.code {
                    KeyCode::Char('1') | KeyCode::Enter => {
                        self.run_step(i)?;
                        return Ok(false);
                    }
                    KeyCode::Char('0') | KeyCode::Esc | KeyCode::Backspace => return Ok(false),
                    _ => redraw = false,
                },
            }
        }
    }

    fn spawn(&mut self, idx: usize) -> Run {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let ctx = Ctx {
            tx: tx.clone(),
            cancel: cancel.clone(),
            log: self.log.clone(),
            last_prog: Mutex::new(Instant::now() - Duration::from_secs(1)),
        };
        ctx.write_log("### ", i18n::get(item_step(&self.app, idx).title));
        let state = self.state.clone();
        let app = self.app.clone();
        std::thread::Builder::new()
            .name("step".into())
            .spawn(move || {
                let run = item_step(&app, idx).run;
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                    run(&ctx, &mut s)
                }));
                let r = match r {
                    Ok(Ok(v)) => Ok(v),
                    Ok(Err(e)) => Err((format!("{e:#}"), e.is::<Cancelled>())),
                    Err(p) => {
                        let s = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
                        Err((format!("internal error: {}", s.unwrap_or_default()), false))
                    }
                };
                match &r {
                    Ok(v) => ctx.write_log("=== done: ", &v.join(" / ")),
                    Err((e, _)) => ctx.write_log("=== failed: ", e),
                }
                let _ = tx.send(Msg::Done(r));
            })
            .expect("spawn step thread");
        Run {
            rx,
            cancel,
            prog: None,
            panel: None,
            panel_since: Instant::now(),
            trouble_shown: false,
            ask: None,
            confirm: false,
            last_detect: Instant::now(),
        }
    }

    /// Run page: runs the step streaming its log, then shows the result and waits for a key.
    fn run_step(&mut self, idx: usize) -> Result<()> {
        self.device = usb::detect();
        self.header();
        let title = i18n::get(item_step(&self.app, idx).title);
        self.out.line(vec![seg(format!(" ▶ {}. {title}", key_char(idx)), bold(ACCENT))]);
        self.out.text(tr!("ui-running-hint"), "   ", DIM);
        self.out.blank();
        self.items[idx].result = None;
        let mut r = self.spawn(idx);
        let res = loop {
            if let Some(res) = self.pump(&mut r) {
                break res;
            }
            if matches!(r.panel, Some(Panel::Connect)) && !r.trouble_shown && r.panel_since.elapsed() > Duration::from_secs(45) {
                r.trouble_shown = true;
                let os = if cfg!(windows) { "connect-trouble-windows" } else { "connect-trouble-linux" };
                self.out.blank();
                self.out.text(&format!("{}\n{}", i18n::get("connect-trouble"), i18n::get(os)), "  ", fg(Color::Yellow));
            }
            if matches!(r.panel, Some(Panel::Connect | Panel::Driver)) && r.last_detect.elapsed() > Duration::from_millis(800) {
                r.last_detect = Instant::now();
                self.device = usb::detect();
            }
            self.out.set_live(self.live(&r));
            if event::poll(Duration::from_millis(80))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                self.run_key(&mut r, k);
            }
        };
        // Done: result
        self.out.set_live(None);
        let item = &mut self.items[idx];
        item.state = match &res {
            Ok(_) => StepState::Done,
            Err((_, true)) => StepState::Stopped,
            Err(_) => StepState::Failed,
        };
        let failed = matches!(res, Err((_, false)));
        let lines = result_segs(&res);
        item.result = Some(res);
        if let Ok(s) = self.state.lock() {
            self.status = (self.app.status)(&s);
        }
        self.out.blank();
        for l in lines {
            self.out.line(l);
        }
        if failed {
            self.out.text(&tr!("job-logfile", &paths::get().rel(&self.log_path)), "", DIM);
        }
        self.out.blank();
        self.out.line(vec![seg(tr!("ui-press-any"), DIM)]);
        while event::poll(Duration::ZERO)? {
            let _ = event::read()?;
        }
        loop {
            if let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                break;
            }
        }
        self.out.scroll_out();
        Ok(())
    }

    /// Handles step-thread messages; returns the result when finished.
    fn pump(&mut self, r: &mut Run) -> Option<Result<Vec<String>, (String, bool)>> {
        while let Ok(m) = r.rx.try_recv() {
            match m {
                Msg::Log(l, s) => self.log_line(l, &s),
                Msg::Progress(p) => {
                    r.prog = p.map(|p| match r.prog.take() {
                        Some((old, t, d0)) if old.label == p.label => (p, t, d0),
                        _ => {
                            let d0 = p.done;
                            (p, Instant::now(), d0)
                        }
                    })
                }
                Msg::Panel(p) => {
                    if let Some(p) = &p {
                        self.panel_text(p);
                    }
                    r.panel = p;
                    r.panel_since = Instant::now();
                    r.trouble_shown = false;
                }
                Msg::Ask(q, reply) => {
                    if r.confirm {
                        r.confirm = false;
                        self.out.blank();
                    }
                    let lines = self.ask_print(&q);
                    r.ask = Some(Ask { q, reply, input: String::new(), lines });
                    return None;
                }
                Msg::Suspend(f, done) => {
                    self.out.set_live(None);
                    term_leave();
                    f();
                    term_enter();
                    let _ = done.send(());
                }
                Msg::Done(res) => return Some(res),
            }
        }
        None
    }

    fn log_line(&mut self, l: Level, s: &str) {
        let (prefix, st) = match l {
            Level::Head => ("▸ ", bold(ACCENT)),
            Level::Info => ("  ", PLAIN),
            Level::Ok => ("✓ ", fg(Color::Green)),
            Level::Warn => ("! ", fg(Color::Yellow)),
        };
        for (i, part) in wrap(s, width().saturating_sub(3)).into_iter().enumerate() {
            self.out.line(vec![seg(if i == 0 { prefix } else { "  " }, st), seg(part, st)]);
        }
    }

    fn panel_text(&mut self, p: &Panel) {
        let (title, body) = match p {
            Panel::Connect => (tr!("connect-title"), i18n::get("connect-body")),
            Panel::Driver => (tr!("driver-title"), i18n::get("driver-body")),
            Panel::Text(t, b) => (t.as_str(), b.as_str()),
        };
        self.out.blank();
        self.out.line(vec![seg(format!("■ {title}"), bold(ACCENT))]);
        self.out.text(body, "  ", PLAIN);
        self.out.blank();
    }

    /// Bottom rewritten line.
    fn live(&self, r: &Run) -> Option<Segs> {
        if let Some(a) = &r.ask {
            let typed = match &a.q {
                Question::Word { .. } => a.input.clone(),
                Question::Choice { options, .. } if options.len() > 9 => a.input.clone(),
                _ => return None,
            };
            return Some(vec![seg("> ", bold(ACCENT)), seg(format!("{typed}_"), STRONG)]);
        }
        if r.confirm {
            return None;
        }
        if let Some((p, t0, d0)) = &r.prog {
            return Some(prog_segs(p, *t0, *d0));
        }
        if matches!(r.panel, Some(Panel::Connect | Panel::Driver)) {
            let mut s = vec![seg("  ", PLAIN)];
            s.extend(device_segs(self.device));
            s.push(seg(format!("   {}", tr!("connect-waiting", &fmt::duration(r.panel_since.elapsed().as_secs()))), DIM));
            return Some(s);
        }
        None
    }

    /// Prints a question; returns the lines to redraw on key press (multi-select only).
    fn ask_print(&mut self, q: &Question) -> usize {
        let text = match q {
            Question::YesNo { text, .. } | Question::Word { text, .. } | Question::Choice { text, .. } | Question::Many { text, .. } => {
                text
            }
        };
        self.out.blank();
        self.out.text(text, "? ", bold(Color::Yellow));
        let enter = |n: String| seg(format!("   ({})", tr!("ask-enter", &n)), DIM);
        match q {
            Question::YesNo { default, .. } => {
                let d = if *default { i18n::get("common-yes") } else { i18n::get("common-no") };
                self.out.line(vec![
                    seg("   1. ", bold(ACCENT)),
                    seg(i18n::get("common-yes"), PLAIN),
                    seg("     2. ", bold(ACCENT)),
                    seg(i18n::get("common-no"), PLAIN),
                    enter(d.to_string()),
                ]);
            }
            Question::Word { word, .. } => self.out.line(vec![seg(format!("  {}", tr!("ask-type-word", word)), fg(Color::Yellow))]),
            Question::Choice { options, default, .. } => {
                for (i, o) in options.iter().enumerate() {
                    for (k, l) in wrap(o, width().saturating_sub(7)).into_iter().enumerate() {
                        let n = if k == 0 { format!("{:>4}. ", i + 1) } else { "      ".into() };
                        self.out.line(vec![seg(n, bold(ACCENT)), seg(l, PLAIN)]);
                    }
                }
                self.out.line(vec![
                    seg(format!("{:>4}. ", 0), bold(ACCENT)),
                    seg(tr!("ask-cancel"), PLAIN),
                    enter((default + 1).to_string()),
                ]);
                if options.len() > 9 {
                    self.out.line(vec![seg(format!("  {}", tr!("ask-input")), DIM)]);
                }
            }
            Question::Many { options, sel, .. } => {
                let lines = many_segs(options, sel);
                let n = lines.len();
                for l in lines {
                    self.out.line(l);
                }
                return n;
            }
        }
        0
    }

    /// Redraws the multi-select list in place (moving up over the n lines just printed).
    fn many_redraw(&mut self, n: usize, options: &[String], sel: &[bool]) -> usize {
        let rows = terminal::size().map(|(_, h)| h as usize).unwrap_or(24);
        self.out.clear_live();
        if n > 0 && n < rows {
            let _ = queue!(std::io::stdout(), MoveToColumn(0), MoveUp(n as u16), Clear(ClearType::FromCursorDown));
        } else {
            self.out.blank();
        }
        let lines = many_segs(options, sel);
        let n = lines.len();
        for l in lines {
            self.out.line(l);
        }
        n
    }

    fn run_key(&mut self, r: &mut Run, k: KeyEvent) {
        let ctrl_c = is_ctrl_c(&k);
        if let Some(a) = r.ask.take() {
            r.ask = self.ask_key(a, k, ctrl_c);
            return;
        }
        if r.confirm {
            match k.code {
                KeyCode::Char('1') | KeyCode::Char('y') => {
                    r.confirm = false;
                    r.cancel.store(true, Ordering::Relaxed);
                    self.out.line(vec![seg(format!("  → {}", i18n::get("common-yes")), DIM)]);
                    self.log_line(Level::Warn, tr!("job-cancel-requested"));
                }
                KeyCode::Char('2') | KeyCode::Char('n') | KeyCode::Char('0') | KeyCode::Esc => {
                    r.confirm = false;
                    self.out.line(vec![seg(format!("  → {}", i18n::get("common-no")), DIM)]);
                    self.out.blank();
                }
                _ => {}
            }
            return;
        }
        if ctrl_c || matches!(k.code, KeyCode::Esc | KeyCode::Char('q')) {
            if r.cancel.load(Ordering::Relaxed) {
                self.log_line(Level::Warn, tr!("job-cancel-requested"));
                return;
            }
            r.confirm = true;
            self.out.set_live(None);
            self.out.blank();
            self.out.text(&format!("{} — {}", tr!("cancel-title"), tr!("cancel-body")), "? ", bold(Color::Yellow));
            self.out.line(vec![
                seg("   1. ", bold(ACCENT)),
                seg(i18n::get("common-yes"), PLAIN),
                seg("     2. ", bold(ACCENT)),
                seg(i18n::get("common-no"), PLAIN),
            ]);
        }
    }

    /// Handles a key for a question; None once answered (question closed).
    fn ask_key(&mut self, mut a: Ask, k: KeyEvent, ctrl_c: bool) -> Option<Ask> {
        let cancel = k.code == KeyCode::Esc || ctrl_c;
        let echo = |out: &mut Out, s: String| {
            out.set_live(None);
            out.text(&s, "  → ", DIM);
            out.blank();
        };
        let yes_no = |b: bool| i18n::get(if b { "common-yes" } else { "common-no" }).to_string();
        if let Question::Many { options, sel, .. } = &mut a.q {
            let answer = match k.code {
                _ if cancel => None,
                KeyCode::Char('0') => None,
                KeyCode::Enter => Some(sel.clone()),
                KeyCode::Char(c) => {
                    if let Some(i) = key_index(c, options.len()) {
                        sel[i] = !sel[i];
                        a.lines = self.many_redraw(a.lines, options, sel);
                    }
                    return Some(a);
                }
                _ => return Some(a),
            };
            let shown = match &answer {
                Some(v) => {
                    let on: Vec<&str> = options.iter().zip(v).filter(|x| *x.1).map(|x| x.0.as_str()).collect();
                    if on.is_empty() { tr!("ask-none").to_string() } else { on.join(", ") }
                }
                None => tr!("ask-cancel").to_string(),
            };
            echo(&mut self.out, shown);
            let _ = a.reply.send(Answer::Many(answer));
            return None;
        }
        let answer = match &a.q {
            Question::YesNo { default, .. } => match k.code {
                KeyCode::Char('1') | KeyCode::Char('y') => Answer::Bool(true),
                KeyCode::Char('2') | KeyCode::Char('n') | KeyCode::Char('0') => Answer::Bool(false),
                KeyCode::Enter => Answer::Bool(*default),
                _ if cancel => Answer::Bool(false),
                _ => return Some(a),
            },
            Question::Word { word, .. } => match k.code {
                KeyCode::Enter => Answer::Bool(a.input.trim() == word),
                _ if cancel => Answer::Bool(false),
                KeyCode::Backspace => {
                    a.input.pop();
                    return Some(a);
                }
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) && a.input.chars().count() < 64 => {
                    a.input.push(c);
                    return Some(a);
                }
                _ => return Some(a),
            },
            Question::Choice { options, default, .. } if options.len() > 9 => match k.code {
                KeyCode::Enter if a.input.is_empty() => Answer::Choice(Some(*default)),
                KeyCode::Enter => match a.input.parse::<usize>() {
                    Ok(0) => Answer::Choice(None),
                    Ok(n) if n <= options.len() => Answer::Choice(Some(n - 1)),
                    _ => {
                        a.input.clear();
                        return Some(a);
                    }
                },
                _ if cancel => Answer::Choice(None),
                KeyCode::Backspace => {
                    a.input.pop();
                    return Some(a);
                }
                KeyCode::Char(c) if c.is_ascii_digit() && a.input.len() < 4 => {
                    a.input.push(c);
                    return Some(a);
                }
                _ => return Some(a),
            },
            Question::Choice { options, default, .. } => match k.code {
                KeyCode::Char('0') => Answer::Choice(None),
                KeyCode::Char(c) if c.is_ascii_digit() && (c as usize - '1' as usize) < options.len() => {
                    Answer::Choice(Some(c as usize - '1' as usize))
                }
                KeyCode::Enter => Answer::Choice(Some(*default)),
                _ if cancel => Answer::Choice(None),
                _ => return Some(a),
            },
            Question::Many { .. } => return Some(a),
        };
        let shown = match (&a.q, &answer) {
            (Question::Word { .. }, _) => a.input.clone(),
            (_, Answer::Bool(b)) => yes_no(*b),
            (Question::Choice { options, .. }, Answer::Choice(Some(i))) => format!("{}. {}", i + 1, options[*i]),
            _ => tr!("ask-cancel").to_string(),
        };
        echo(&mut self.out, shown);
        let _ = a.reply.send(answer);
        None
    }
}

/// Multi-select list: "   1. [x] item" …, "   0. Cancel   (Enter = confirm)", hint
fn many_segs(options: &[String], sel: &[bool]) -> Vec<Segs> {
    let mut out = Vec::new();
    for (i, o) in options.iter().enumerate() {
        let on = sel.get(i).copied().unwrap_or(false);
        let (m, st) = if on { ("[x] ", bold(Color::Green)) } else { ("[ ] ", DIM) };
        for (k, l) in wrap(o, width().saturating_sub(11)).into_iter().enumerate() {
            let line = if k == 0 {
                vec![seg(format!("{:>4}. ", key_char(i)), bold(ACCENT)), seg(m, st), seg(l, if on { STRONG } else { PLAIN })]
            } else {
                vec![seg("          ", PLAIN), seg(l, if on { STRONG } else { PLAIN })]
            };
            out.push(line);
        }
    }
    out.push(vec![
        seg(format!("{:>4}. ", 0), bold(ACCENT)),
        seg(tr!("ask-cancel"), PLAIN),
        seg(format!("   ({})", tr!("ask-enter", tr!("ask-confirm"))), DIM),
    ]);
    out.push(vec![seg(format!("  {}", tr!("ask-toggle-hint")), DIM)]);
    out
}

fn prog_segs(p: &Prog, t0: Instant, d0: u64) -> Segs {
    let mut label = if p.total > 0 { format!("{} / {}", fmt::bytes(p.done), fmt::bytes(p.total)) } else { fmt::bytes(p.done) };
    let el = t0.elapsed().as_secs_f64();
    if el > 2.0 && p.done > d0 {
        let rate = (p.done - d0) as f64 / el;
        label += &format!("  {}/s", fmt::bytes(rate as u64));
        if p.total > p.done && rate > 0.0 {
            label += &format!("  {}", tr!("job-eta", &fmt::duration(((p.total - p.done) as f64 / rate) as u64)));
        }
    }
    let mut s = vec![seg(format!("  {} ", p.label), STRONG)];
    if p.total > 0 {
        let ratio = (p.done as f64 / p.total as f64).clamp(0.0, 1.0);
        const N: usize = 24;
        let f = (ratio * N as f64).round() as usize;
        s.push(seg(format!("[{}{}] {:>3}%", "#".repeat(f), "-".repeat(N - f), (ratio * 100.0) as u32), fg(ACCENT)));
    }
    s.push(seg(format!("  {label}"), PLAIN));
    s
}

// --------------------------------------------------------------- Helpers ---

/// Wraps by display width (prefers breaking at spaces).
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(4);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let indent: String = raw.chars().take_while(|c| *c == ' ').collect();
        let mut line = String::new();
        let mut w = 0;
        let mut last_space: Option<(usize, usize)> = None; // (byte offset, width so far)
        for ch in raw.chars() {
            let cw = ch.width().unwrap_or(0);
            if w + cw > width && !line.is_empty() {
                match last_space {
                    Some((pos, pw)) if pw > indent.len() => {
                        let rest = line[pos + 1..].to_string();
                        out.push(line[..pos].to_string());
                        line = format!("{indent}{rest}");
                    }
                    _ => {
                        out.push(std::mem::take(&mut line));
                        line = indent.clone();
                    }
                }
                w = line.chars().map(|c| c.width().unwrap_or(0)).sum();
                last_space = None;
            }
            if ch == ' ' {
                last_space = Some((line.len(), w));
            }
            line.push(ch);
            w += cw;
        }
        out.push(line);
    }
    out
}

/// Runs steps without a screen (tests): log to stderr, questions get defaults (confirm words are refused).
pub fn headless<R>(f: impl FnOnce(&Ctx) -> R) -> R {
    let (tx, rx) = channel::<Msg>();
    let ctx = Ctx {
        tx,
        cancel: Arc::new(AtomicBool::new(false)),
        log: Arc::new(Mutex::new(LogFile::none())),
        last_prog: Mutex::new(Instant::now()),
    };
    let printer = std::thread::spawn(move || {
        for m in rx {
            match m {
                Msg::Log(_, s) => eprintln!("  {s}"),
                Msg::Ask(q, reply) => {
                    let _ = reply.send(match q {
                        Question::YesNo { default, .. } => Answer::Bool(default),
                        Question::Word { .. } => Answer::Bool(false),
                        Question::Choice { default, .. } => Answer::Choice(Some(default)),
                        Question::Many { sel, .. } => Answer::Many(Some(sel)),
                    });
                }
                Msg::Suspend(f, done) => {
                    f();
                    let _ = done.send(());
                }
                _ => {}
            }
        }
    });
    let r = f(&ctx);
    drop(ctx);
    let _ = printer.join();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_many_headless_answers_defaults() {
        let opts = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let got = headless(|ctx| ctx.choose_many("q", opts.clone(), vec![true, false, true]).unwrap());
        assert_eq!(got, Some(vec![true, false, true]));
        // Short `defaults` leave the rest off.
        let got = headless(|ctx| ctx.choose_many("q", opts.clone(), vec![true]).unwrap());
        assert_eq!(got, Some(vec![true, false, false]));
    }

    #[test]
    fn many_list_marks() {
        let lines = many_segs(&["a".to_string(), "b".to_string()], &[true, false]);
        let text: Vec<String> = lines.iter().map(|l| l.iter().map(|s| s.0.as_str()).collect()).collect();
        assert_eq!(text[0], "   1. [x] a");
        assert_eq!(text[1], "   2. [ ] b");
        assert!(text[2].starts_with("   0. "));
        assert_eq!(lines.len(), 4);
    }
}
