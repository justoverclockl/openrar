//! OpenRar main window.

use crate::archive::{self, AskAnswer, ArcError, CreateOptions, Kind, Listing, Overwrite, Progress, Report};
use crate::shell;
use crate::theme::{self, Icon, Palette};
use crate::tree::{self, Tree};
use chrono::NaiveDateTime;
use egui::{Align, Align2, Color32, CursorIcon, Key, Layout, RichText, Rounding, Sense, Stroke, Vec2};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const APP_KEY: &str = "openrar-settings";

// ---------------------------------------------------------------------------
// Settings kept between runs
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub recent: Vec<PathBuf>,
    pub create: CreateOptions,
    pub overwrite: Overwrite,
    pub keep_paths: bool,
    pub last_folder: Option<PathBuf>,
    pub show_sidebar: bool,
    pub open_after_extract: bool,
    /// Show OpenRar in Explorer's right-click menu (Windows).
    pub shell_menu: bool,
    /// "it", "en", or none to follow the system language.
    pub lang: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            recent: Vec::new(),
            create: CreateOptions::default(),
            overwrite: Overwrite::Ask,
            keep_paths: true,
            last_folder: None,
            show_sidebar: true,
            open_after_extract: false,
            shell_menu: true,
            lang: None,
        }
    }
}

// ---------------------------------------------------------------------------
// What is on screen
// ---------------------------------------------------------------------------

struct ArchiveView {
    path: PathBuf,
    listing: Listing,
    tree: Tree,
    cur: usize,
    password: Option<String>,
}

enum Loc {
    Folder(PathBuf),
    Archive(ArchiveView),
}

#[derive(Clone)]
enum RowKey {
    Parent,
    Fs(PathBuf),
    Node(usize),
}

#[derive(Clone)]
struct Row {
    key: RowKey,
    name: String,
    is_dir: bool,
    is_archive: bool,
    size: Option<u64>,
    packed: Option<u64>,
    modified: Option<NaiveDateTime>,
    crc: Option<u32>,
    type_label: String,
    encrypted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Size,
    Packed,
    Ratio,
    Type,
    Modified,
    Crc,
}

impl Col {
    fn title(self) -> &'static str {
        match self {
            Col::Name => tr!("Nome", "Name"),
            Col::Size => tr!("Dimensione", "Size"),
            Col::Packed => tr!("Compresso", "Packed"),
            Col::Ratio => tr!("Rapporto", "Ratio"),
            Col::Type => tr!("Tipo", "Type"),
            Col::Modified => tr!("Modificato", "Modified"),
            Col::Crc => "CRC32",
        }
    }
}

// ---------------------------------------------------------------------------
// Background work
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterOpen {
    Browse,
    Info,
}

#[derive(Clone)]
enum Action {
    Open { path: PathBuf, after: AfterOpen },
    Extract { archives: Vec<PathBuf>, dest: PathBuf, per_archive_folder: bool, selection: Option<Vec<String>>, strip: String, keep_paths: bool, overwrite: Overwrite, open_after: bool },
    Test { archive: PathBuf },
    View { archive: PathBuf, entry: String },
    Create { sources: Vec<PathBuf>, dest: PathBuf, opts: CreateOptions },
    CreateSeparate { sources: Vec<PathBuf>, folder: PathBuf, opts: CreateOptions },
    AddTo { archive: PathBuf, sources: Vec<PathBuf>, into: String, opts: CreateOptions },
    Delete { archive: PathBuf, paths: Vec<String> },
    Convert { archive: PathBuf, dest: PathBuf, opts: CreateOptions },
}

impl Action {
    fn title(&self) -> String {
        match self {
            Action::Open { path, .. } => trf!("Apertura di {}", "Opening {}", file_name(path)),
            Action::Extract { archives, .. } => {
                if archives.len() == 1 {
                    trf!("Estrazione da {}", "Extracting from {}", file_name(&archives[0]))
                } else {
                    trf!("Estrazione da {} archivi", "Extracting from {} archives", archives.len())
                }
            }
            Action::Test { archive } => trf!("Verifica di {}", "Testing {}", file_name(archive)),
            Action::View { entry, .. } => trf!("Apertura di {}", "Opening {}", tree::name_of(entry)),
            Action::Create { dest, .. } => trf!("Creazione di {}", "Creating {}", file_name(dest)),
            Action::CreateSeparate { sources, .. } => trf!("Creazione di {} archivi", "Creating {} archives", sources.len()),
            Action::AddTo { archive, .. } => trf!("Aggiunta a {}", "Adding to {}", file_name(archive)),
            Action::Delete { archive, .. } => trf!("Eliminazione da {}", "Deleting from {}", file_name(archive)),
            Action::Convert { dest, .. } => trf!("Conversione in {}", "Converting to {}", file_name(dest)),
        }
    }
    /// The archive the action needs a password for, if any.
    fn archive(&self) -> Option<&Path> {
        match self {
            Action::Open { path, .. } => Some(path),
            Action::Extract { archives, .. } => archives.first().map(PathBuf::as_path),
            Action::Test { archive } | Action::View { archive, .. } | Action::Convert { archive, .. } => Some(archive),
            _ => None,
        }
    }
}

enum Outcome {
    Opened(Listing),
    Done(Report),
    Viewed(PathBuf),
}

struct Job {
    action: Action,
    password: Option<String>,
    progress: Progress,
    rx: Receiver<Result<Outcome, ArcError>>,
    ask_rx: Receiver<(PathBuf, Sender<AskAnswer>)>,
    pending_ask: Option<(PathBuf, Sender<AskAnswer>)>,
    started: Instant,
    quiet: bool,
}

fn run_action(
    action: &Action,
    password: Option<String>,
    p: &Progress,
    ask_tx: Sender<(PathBuf, Sender<AskAnswer>)>,
    ctx: egui::Context,
) -> Result<Outcome, ArcError> {
    let pw = password.as_deref();
    match action {
        Action::Open { path, .. } => archive::list(path, pw).map(Outcome::Opened),
        Action::Extract { archives, dest, per_archive_folder, selection, strip, keep_paths, overwrite, .. } => {
            let mut total = Report { output: Some(dest.clone()), ..Default::default() };
            let mut policy = archive::OverwritePolicy {
                mode: *overwrite,
                asker: Some(Box::new(move |path: &Path| {
                    let (tx, rx) = mpsc::channel();
                    if ask_tx.send((path.to_path_buf(), tx)).is_err() {
                        return AskAnswer::Cancel;
                    }
                    ctx.request_repaint();
                    rx.recv().unwrap_or(AskAnswer::Cancel)
                })),
            };
            for a in archives {
                p.done.store(0, Ordering::Relaxed);
                let d = if *per_archive_folder { dest.join(archive_stem(a)) } else { dest.clone() };
                let opts = archive::ExtractOptions {
                    dest: d.clone(),
                    selection: selection.clone(),
                    strip_prefix: strip.clone(),
                    keep_paths: *keep_paths,
                    password: password.clone(),
                };
                let r = archive::extract(a, &opts, &mut policy, p)?;
                total.files += r.files;
                total.bytes += r.bytes;
                total.skipped += r.skipped;
                total.errors.extend(r.errors);
                if archives.len() == 1 {
                    total.output = Some(d);
                }
            }
            Ok(Outcome::Done(total))
        }
        Action::Test { archive } => archive::test(archive, pw, p).map(Outcome::Done),
        Action::View { archive, entry } => archive::extract_for_view(archive, entry, pw, p).map(Outcome::Viewed),
        Action::Create { sources, dest, opts } => archive::create(sources, dest, opts, p).map(Outcome::Done),
        Action::CreateSeparate { sources, folder, opts } => {
            let mut total = Report { output: Some(folder.clone()), ..Default::default() };
            for s in sources {
                p.done.store(0, Ordering::Relaxed);
                let dest = folder.join(format!("{}.{}", archive_stem(s), opts.kind.ext()));
                let r = archive::create(std::slice::from_ref(s), &dest, opts, p)?;
                total.files += r.files;
                total.bytes += r.bytes;
                total.errors.extend(r.errors);
            }
            Ok(Outcome::Done(total))
        }
        Action::AddTo { archive, sources, into, opts } => archive::add_to(archive, sources, into, opts, p).map(Outcome::Done),
        Action::Delete { archive, paths } => archive::delete(archive, paths, p).map(Outcome::Done),
        Action::Convert { archive, dest, opts } => archive::convert(archive, pw, dest, opts, p).map(Outcome::Done),
    }
}

// ---------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------

struct AddDialog {
    sources: Vec<PathBuf>,
    name: String,
    opts: CreateOptions,
    password: String,
    password2: String,
    show_pw: bool,
    use_password: bool,
    /// Adding into an already open archive (path, folder inside it).
    into: Option<(PathBuf, String)>,
}

struct ExtractDialog {
    archives: Vec<PathBuf>,
    selection: Option<Vec<String>>,
    strip: String,
    dest: String,
    overwrite: Overwrite,
    keep_paths: bool,
    open_after: bool,
    password: Option<String>,
}

struct ConvertDialog {
    archive: PathBuf,
    password: Option<String>,
    opts: CreateOptions,
    pw_text: String,
    use_password: bool,
}

enum Dialog {
    Add(AddDialog),
    Extract(ExtractDialog),
    Convert(ConvertDialog),
    Password { action: Action, text: String, wrong: bool, show: bool },
    Confirm { title: String, text: String, action: Option<Action>, trash: Vec<PathBuf> },
    Message { title: String, text: String, error: bool, list: Vec<String> },
    Info,
    About,
}

struct Toast {
    text: String,
    ok: bool,
    open: Option<PathBuf>,
    until: Instant,
}

struct Shot {
    path: PathBuf,
    frames: u32,
    requested: bool,
}

// ---------------------------------------------------------------------------
// The app
// ---------------------------------------------------------------------------

pub struct Startup {
    pub open: Option<PathBuf>,
    pub add: Vec<PathBuf>,
    pub zip: Vec<PathBuf>,
    pub extract_here: Vec<PathBuf>,
    pub screenshot: Option<PathBuf>,
    pub lang: Option<String>,
}

pub struct OpenRarApp {
    s: Settings,
    loc: Loc,
    back: Vec<PathBuf>,
    rows: Vec<Row>,
    selected: HashSet<usize>,
    anchor: Option<usize>,
    sort: (Col, bool),
    search: String,
    focus_search: bool,
    dialog: Option<Dialog>,
    job: Option<Job>,
    toast: Option<Toast>,
    shot: Option<Shot>,
    places: Vec<(Icon, String, PathBuf)>,
    drives: Vec<PathBuf>,
    path_edit: Option<String>,
    applied_dark: Option<bool>,
}

impl OpenRarApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start: Startup) -> Self {
        let mut s: Settings = if start.screenshot.is_none() {
            cc.storage.and_then(|st| eframe::get_value(st, APP_KEY)).unwrap_or_default()
        } else {
            Settings::default()
        };
        s.recent.retain(|p| p.exists());
        if start.lang.is_some() {
            s.lang = start.lang.clone();
        }
        crate::i18n::apply(s.lang.as_deref());
        let folder = if start.screenshot.is_some() {
            std::env::current_dir().ok()
        } else {
            s.last_folder.clone().filter(|p| p.is_dir()).or_else(dirs::home_dir)
        }
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"));
        let mut app = Self {
            s,
            loc: Loc::Folder(folder),
            back: Vec::new(),
            rows: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            sort: (Col::Name, true),
            search: String::new(),
            focus_search: false,
            dialog: None,
            job: None,
            toast: None,
            shot: start.screenshot.map(|path| Shot { path, frames: 0, requested: false }),
            places: places(),
            drives: drives(),
            path_edit: None,
            applied_dark: None,
        };
        theme::apply(&cc.egui_ctx, app.s.dark);
        app.applied_dark = Some(app.s.dark);
        app.refresh();
        if let Some(p) = start.open {
            app.open_path(&cc.egui_ctx, p);
        }
        if !start.add.is_empty() {
            app.open_add_dialog(start.add);
        }
        // Started from the right-click menu: show the folder the files are in.
        if let Some(first) = start.extract_here.first().or(start.zip.first()) {
            if let Some(par) = first.parent().filter(|p| p.is_dir()) {
                app.loc = Loc::Folder(par.to_path_buf());
                app.refresh();
            }
        }
        if !start.extract_here.is_empty() {
            let dest = start.extract_here[0].parent().map(Path::to_path_buf).unwrap_or_default();
            app.spawn(
                &cc.egui_ctx,
                Action::Extract {
                    archives: start.extract_here,
                    dest,
                    per_archive_folder: true,
                    selection: None,
                    strip: String::new(),
                    keep_paths: true,
                    overwrite: Overwrite::Ask,
                    open_after: false,
                },
                None,
            );
        } else if !start.zip.is_empty() {
            let mut opts = app.s.create.clone();
            opts.kind = Kind::Zip;
            opts.password = None;
            opts.delete_after = false;
            opts.separate = false;
            let d = app.new_add_dialog(start.zip.clone());
            let mut dest = PathBuf::from(set_ext(&d.name, app.s.create.kind, Kind::Zip));
            if dest.exists() {
                dest = archive::unique_name(&dest);
            }
            app.spawn(&cc.egui_ctx, Action::Create { sources: start.zip, dest, opts }, None);
        }
        if app.shot.is_none() {
            app.sync_shell_menu();
        }        app
    }

    /// Keeps the Explorer menu entries in step with the setting (and with where OpenRar is now).
    fn sync_shell_menu(&mut self) {
        if !cfg!(windows) {
            return;
        }
        let r = if self.s.shell_menu {
            if shell::is_registered() { Ok(()) } else { shell::register() }
        } else {
            shell::unregister()
        };
        if let Err(e) = r {
            self.toast(&trf!("Menu del tasto destro non aggiornato: {e}", "Right-click menu not updated: {e}"), false, None);
        }
    }

    fn pal(&self) -> Palette {
        theme::palette(self.s.dark)
    }

    // ----- navigation -------------------------------------------------------

    fn open_path(&mut self, ctx: &egui::Context, p: PathBuf) {
        if p.is_dir() {
            self.go_folder(p);
        } else if archive::detect(&p).is_some() {
            self.spawn(ctx, Action::Open { path: p, after: AfterOpen::Browse }, None);
        } else if p.is_file() {
            archive::open_with_system(&p);
        }
    }

    fn go_folder(&mut self, p: PathBuf) {
        if let Loc::Folder(cur) = &self.loc {
            if *cur != p {
                self.back.push(cur.clone());
            }
        } else if let Loc::Archive(a) = &self.loc {
            if let Some(par) = a.path.parent() {
                self.back.push(par.to_path_buf());
            }
        }
        self.s.last_folder = Some(p.clone());
        self.loc = Loc::Folder(p);
        self.search.clear();
        self.refresh();
    }

    fn go_up(&mut self) {
        match &mut self.loc {
            Loc::Folder(p) => {
                if let Some(par) = p.parent().map(Path::to_path_buf) {
                    self.go_folder(par);
                }
            }
            Loc::Archive(a) => {
                if a.cur == 0 {
                    let par = a.path.parent().map(Path::to_path_buf).unwrap_or_default();
                    self.loc = Loc::Folder(par);
                } else {
                    a.cur = a.tree.nodes[a.cur].parent;
                }
                self.search.clear();
                self.refresh();
            }
        }
    }

    fn go_back(&mut self) {
        if let Loc::Archive(a) = &self.loc {
            if a.cur != 0 {
                self.go_up();
                return;
            }
        }
        if let Some(p) = self.back.pop() {
            self.loc = Loc::Folder(p);
            self.search.clear();
            self.refresh();
        } else {
            self.go_up();
        }
    }

    fn add_recent(&mut self, p: &Path) {
        self.s.recent.retain(|r| r != p);
        self.s.recent.insert(0, p.to_path_buf());
        self.s.recent.truncate(8);
    }

    // ----- rows -------------------------------------------------------------

    fn refresh(&mut self) {
        self.selected.clear();
        self.anchor = None;
        let q = self.search.trim().to_lowercase();
        let mut rows = Vec::new();
        match &self.loc {
            Loc::Folder(dir) => {
                if dir.parent().is_some() && q.is_empty() {
                    rows.push(parent_row());
                }
                if let Ok(rd) = std::fs::read_dir(dir) {
                    for e in rd.flatten() {
                        let name = e.file_name().to_string_lossy().to_string();
                        if !q.is_empty() && !name.to_lowercase().contains(&q) {
                            continue;
                        }
                        let path = e.path();
                        let meta = match e.metadata() {
                            Ok(m) => m,
                            Err(_) => continue,
                        };
                        let is_dir = meta.is_dir();
                        let is_archive = !is_dir && archive::looks_like_archive(&path);
                        rows.push(Row {
                            key: RowKey::Fs(path),
                            type_label: type_label(&name, is_dir, is_archive),
                            name,
                            is_dir,
                            is_archive,
                            size: if is_dir { None } else { Some(meta.len()) },
                            packed: None,
                            modified: meta.modified().ok().and_then(archive::naive_from_system),
                            crc: None,
                            encrypted: false,
                        });
                    }
                }
            }
            Loc::Archive(a) => {
                let ids: Vec<usize> = if q.is_empty() {
                    rows.push(parent_row());
                    a.tree.nodes[a.cur].children.clone()
                } else {
                    (1..a.tree.nodes.len()).filter(|&i| a.tree.nodes[i].name.to_lowercase().contains(&q)).collect()
                };
                for id in ids {
                    let n = &a.tree.nodes[id];
                    rows.push(Row {
                        key: RowKey::Node(id),
                        name: if q.is_empty() { n.name.clone() } else { n.path.clone() },
                        is_dir: n.is_dir,
                        is_archive: !n.is_dir && archive::looks_like_archive(Path::new(&n.name)),
                        size: Some(n.size),
                        packed: n.packed,
                        modified: n.modified,
                        crc: n.crc,
                        type_label: type_label(&n.name, n.is_dir, !n.is_dir && archive::looks_like_archive(Path::new(&n.name))),
                        encrypted: n.encrypted,
                    });
                }
            }
        }
        self.rows = rows;
        self.sort_rows();
    }

    fn sort_rows(&mut self) {
        let (col, asc) = self.sort;
        let start = usize::from(matches!(self.rows.first().map(|r| &r.key), Some(RowKey::Parent)));
        self.rows[start..].sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let o = match col {
                    Col::Name => natural_cmp(&a.name, &b.name),
                    Col::Size => a.size.cmp(&b.size),
                    Col::Packed => a.packed.cmp(&b.packed),
                    Col::Ratio => ratio(a).partial_cmp(&ratio(b)).unwrap_or(std::cmp::Ordering::Equal),
                    Col::Type => a.type_label.cmp(&b.type_label).then_with(|| natural_cmp(&a.name, &b.name)),
                    Col::Modified => a.modified.cmp(&b.modified),
                    Col::Crc => a.crc.cmp(&b.crc),
                };
                if asc { o } else { o.reverse() }
            })
        });
        self.selected.clear();
    }

    fn selected_rows(&self) -> Vec<&Row> {
        let mut v: Vec<usize> = self.selected.iter().copied().collect();
        v.sort_unstable();
        v.into_iter().filter_map(|i| self.rows.get(i)).filter(|r| !matches!(r.key, RowKey::Parent)).collect()
    }

    fn selected_fs(&self) -> Vec<PathBuf> {
        self.selected_rows()
            .iter()
            .filter_map(|r| if let RowKey::Fs(p) = &r.key { Some(p.clone()) } else { None })
            .collect()
    }

    fn selected_nodes(&self) -> Vec<String> {
        let Loc::Archive(a) = &self.loc else { return Vec::new() };
        self.selected_rows()
            .iter()
            .filter_map(|r| if let RowKey::Node(i) = r.key { Some(a.tree.nodes[i].path.clone()) } else { None })
            .collect()
    }

    fn selected_archives(&self) -> Vec<PathBuf> {
        self.selected_fs().into_iter().filter(|p| p.is_file() && archive::detect(p).is_some()).collect()
    }

    fn activate(&mut self, ctx: &egui::Context, idx: usize) {
        let Some(row) = self.rows.get(idx).cloned() else { return };
        match row.key {
            RowKey::Parent => self.go_up(),
            RowKey::Fs(p) => self.open_path(ctx, p),
            RowKey::Node(id) => {
                if let Loc::Archive(a) = &mut self.loc {
                    if a.tree.nodes[id].is_dir {
                        a.cur = id;
                        self.search.clear();
                        self.refresh();
                    } else {
                        let action = Action::View { archive: a.path.clone(), entry: a.tree.nodes[id].path.clone() };
                        let pw = a.password.clone();
                        self.spawn(ctx, action, pw);
                    }
                }
            }
        }
    }

    // ----- jobs -------------------------------------------------------------

    fn spawn(&mut self, ctx: &egui::Context, action: Action, password: Option<String>) {
        if self.job.is_some() {
            return;
        }
        let progress = Progress::new();
        let (tx, rx) = mpsc::channel();
        let (ask_tx, ask_rx) = mpsc::channel();
        let p = progress.clone();
        let a = action.clone();
        let pw = password.clone();
        let c = ctx.clone();
        std::thread::Builder::new()
            .name("openrar-job".into())
            .spawn(move || {
                let r = run_action(&a, pw, &p, ask_tx, c.clone());
                let _ = tx.send(r);
                c.request_repaint();
            })
            .expect("thread");
        self.job = Some(Job {
            quiet: matches!(action, Action::Open { .. } | Action::View { .. }),
            action,
            password,
            progress,
            rx,
            ask_rx,
            pending_ask: None,
            started: Instant::now(),
        });
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.job else { return };
        if job.pending_ask.is_none() {
            if let Ok(ask) = job.ask_rx.try_recv() {
                job.pending_ask = Some(ask);
            }
        }
        let Ok(result) = job.rx.try_recv() else {
            ctx.request_repaint_after(Duration::from_millis(60));
            return;
        };
        let job = self.job.take().unwrap();
        let elapsed = job.started.elapsed();
        match result {
            Ok(Outcome::Opened(listing)) => {
                if let Action::Open { path, after } = job.action {
                    self.add_recent(&path);
                    if let Some(par) = path.parent() {
                        if let Loc::Folder(cur) = &self.loc {
                            if cur != par {
                                self.back.push(cur.clone());
                            }
                        }
                        self.s.last_folder = Some(par.to_path_buf());
                    }
                    let tree = Tree::build(&listing.entries);
                    self.loc = Loc::Archive(ArchiveView { path, listing, tree, cur: 0, password: job.password });
                    self.search.clear();
                    self.refresh();
                    if after == AfterOpen::Info {
                        self.dialog = Some(Dialog::Info);
                    }
                }
            }
            Ok(Outcome::Viewed(p)) => archive::open_with_system(&p),
            Ok(Outcome::Done(r)) => self.job_done(ctx, job.action, job.password, r, elapsed),
            Err(ArcError::NeedPassword) => {
                let wrong = job.password.is_some();
                self.dialog = Some(Dialog::Password { action: job.action, text: String::new(), wrong, show: false });
            }
            Err(ArcError::BadPassword) => {
                self.dialog = Some(Dialog::Password { action: job.action, text: String::new(), wrong: true, show: false });
            }
            Err(ArcError::Cancelled) => self.toast(tr!("Operazione annullata.", "Operation cancelled."), false, None),
            Err(ArcError::Msg(m)) => {
                self.dialog = Some(Dialog::Message { title: tr!("Si è verificato un problema", "Something went wrong").into(), text: m, error: true, list: vec![] });
                self.reload_archive();
            }
        }
    }

    fn job_done(&mut self, ctx: &egui::Context, action: Action, password: Option<String>, r: Report, elapsed: Duration) {
        let secs = elapsed.as_secs_f64().max(0.001);
        let speed = format!("{}/s", human(((r.bytes as f64) / secs) as u64));
        match action {
            Action::Test { archive } => {
                if r.errors.is_empty() {
                    self.dialog = Some(Dialog::Message {
                        title: tr!("Verifica completata", "Test complete").into(),
                        text: trf!(
                            "Nessun errore trovato in {}.\n{} file controllati ({}) in {:.1} s.", "No errors found in {}.\n{} files checked ({}) in {:.1} s.",
                            file_name(&archive),
                            r.files,
                            human(r.bytes),
                            secs
                        ),
                        error: false,
                        list: vec![],
                    });
                } else {
                    self.dialog = Some(Dialog::Message {
                        title: tr!("Errori trovati", "Errors found").into(),
                        text: trf!("{} contiene {} errori:", "{} has {} errors:", file_name(&archive), r.errors.len()),
                        error: true,
                        list: r.errors,
                    });
                }
            }
            Action::Extract { open_after, .. } => {
                if !r.errors.is_empty() {
                    self.dialog = Some(Dialog::Message {
                        title: tr!("Estrazione completata con errori", "Extraction finished with errors").into(),
                        text: trf!("{} file estratti, {} errori:", "{} files extracted, {} errors:", r.files, r.errors.len()),
                        error: true,
                        list: r.errors.clone(),
                    });
                }
                let skipped = if r.skipped > 0 { trf!(", {} saltati", ", {} skipped", r.skipped) } else { String::new() };
                self.toast(&trf!("Estratti {} file ({}){skipped} · {speed}", "Extracted {} files ({}){skipped} · {speed}", r.files, human(r.bytes)), true, r.output.clone());
                if open_after {
                    if let Some(o) = &r.output {
                        archive::open_with_system(o);
                    }
                }
                if let Loc::Folder(_) = self.loc {
                    self.refresh();
                }
            }
            Action::Create { dest, opts, .. } | Action::Convert { dest, opts, .. } => {
                let out = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                let pct = if r.bytes > 0 { out as f64 * 100.0 / r.bytes as f64 } else { 100.0 };
                self.toast(
                    &trf!(
                        "Creato {} · {} compressi in {} ({:.0}%) · {speed}", "Created {} · {} packed into {} ({:.0}%) · {speed}",
                        file_name(&dest),
                        human(r.bytes),
                        human(out),
                        pct
                    ),
                    true,
                    dest.parent().map(Path::to_path_buf),
                );
                self.remember_create(&opts);
                if !r.errors.is_empty() {
                    self.dialog = Some(Dialog::Message {
                        title: tr!("Archivio creato, ma la verifica ha trovato errori", "Archive created, but the test found errors").into(),
                        text: String::new(),
                        error: true,
                        list: r.errors,
                    });
                }
                self.refresh();
            }
            Action::CreateSeparate { sources, opts, .. } => {
                self.toast(&trf!("Creati {} archivi ({} file) · {speed}", "Created {} archives ({} files) · {speed}", sources.len(), r.files), true, r.output.clone());
                self.remember_create(&opts);
                self.refresh();
            }
            Action::AddTo { archive, .. } => {
                self.toast(&trf!("Aggiunti {} file a {}", "Added {} files to {}", r.files, file_name(&archive)), true, None);
                self.reload_archive();
            }
            Action::Delete { archive, .. } => {
                self.toast(&trf!("Eliminati {} elementi da {}", "Deleted {} items from {}", r.files, file_name(&archive)), true, None);
                self.reload_archive();
            }
            _ => {}
        }
        let _ = (ctx, password);
    }

    fn remember_create(&mut self, opts: &CreateOptions) {
        let mut o = opts.clone();
        o.password = None;
        o.delete_after = false;
        self.s.create = o;
    }

    /// Re-read the open archive after it changed, staying in the same folder.
    fn reload_archive(&mut self) {
        let Loc::Archive(a) = &mut self.loc else { return };
        let cur_path = a.tree.nodes[a.cur].path.clone();
        if let Ok(l) = archive::list(&a.path, a.password.as_deref()) {
            a.tree = Tree::build(&l.entries);
            a.listing = l;
            a.cur = a.tree.find(&cur_path).unwrap_or(0);
        }
        self.refresh();
    }

    fn toast(&mut self, text: &str, ok: bool, open: Option<PathBuf>) {
        self.toast = Some(Toast { text: text.to_string(), ok, open, until: Instant::now() + Duration::from_secs(7) });
    }

    // ----- commands (toolbar) ------------------------------------------------

    fn cmd_add(&mut self) {
        match &self.loc {
            Loc::Folder(_) => {
                let mut src = self.selected_fs();
                if src.is_empty() {
                    if let Some(files) = rfd::FileDialog::new().set_title(tr!("Scegli i file da archiviare", "Choose the files to archive")).pick_files() {
                        src = files;
                    }
                }
                if !src.is_empty() {
                    self.open_add_dialog(src);
                }
            }
            Loc::Archive(a) => {
                if !a.listing.kind.can_modify() {
                    let k = a.listing.kind.label();
                    self.dialog = Some(Dialog::Message {
                        title: tr!("Archivio di sola lettura", "Read-only archive").into(),
                        text: trf!(
                            "OpenRar non può aggiungere file a un archivio {k}.\nUsa «Converti» per trasformarlo in ZIP, poi aggiungi i file.", "OpenRar can't add files to a {k} archive.\nUse “Convert” to turn it into a ZIP, then add the files."
                        ),
                        error: false,
                        list: vec![],
                    });
                    return;
                }
                if let Some(files) = rfd::FileDialog::new().set_title(tr!("Scegli i file da aggiungere", "Choose the files to add")).pick_files() {
                    let into = a.tree.nodes[a.cur].path.clone();
                    let path = a.path.clone();
                    let mut d = self.new_add_dialog(files);
                    d.opts.kind = a.listing.kind;
                    d.into = Some((path, into));
                    self.dialog = Some(Dialog::Add(d));
                }
            }
        }
    }

    fn new_add_dialog(&self, sources: Vec<PathBuf>) -> AddDialog {
        let opts = self.s.create.clone();
        let base = if sources.len() == 1 {
            archive_stem(&sources[0])
        } else {
            sources[0].parent().map(|p| file_name(p)).filter(|s| !s.is_empty()).unwrap_or_else(|| tr!("Archivio", "Archive").into())
        };
        let folder = sources[0].parent().map(Path::to_path_buf).unwrap_or_default();
        let name = folder.join(format!("{base}.{}", opts.kind.ext())).to_string_lossy().to_string();
        AddDialog {
            sources,
            name,
            opts,
            password: String::new(),
            password2: String::new(),
            show_pw: false,
            use_password: false,
            into: None,
        }
    }

    fn open_add_dialog(&mut self, sources: Vec<PathBuf>) {
        let d = self.new_add_dialog(sources);
        self.dialog = Some(Dialog::Add(d));
    }

    fn cmd_extract(&mut self, here: bool, ctx: &egui::Context) {
        let (archives, selection, strip, password, default_dest) = match &self.loc {
            Loc::Archive(a) => {
                let sel = self.selected_nodes();
                let strip = a.tree.nodes[a.cur].path.clone();
                let par = a.path.parent().map(Path::to_path_buf).unwrap_or_default();
                let dest = par.join(archive_stem(&a.path));
                (vec![a.path.clone()], if sel.is_empty() { None } else { Some(sel) }, strip, a.password.clone(), dest)
            }
            Loc::Folder(dir) => {
                let list = self.selected_archives();
                if list.is_empty() {
                    self.toast(tr!("Seleziona prima uno o più archivi.", "Select one or more archives first."), false, None);
                    return;
                }
                let dest = if list.len() == 1 { dir.join(archive_stem(&list[0])) } else { dir.clone() };
                (list, None, String::new(), None, dest)
            }
        };
        if here {
            let multi = archives.len() > 1;
            let dest = if multi { default_dest } else { default_dest };
            self.spawn(
                ctx,
                Action::Extract {
                    archives,
                    dest,
                    per_archive_folder: multi,
                    selection,
                    strip,
                    keep_paths: true,
                    overwrite: self.s.overwrite,
                    open_after: false,
                },
                password,
            );
        } else {
            self.dialog = Some(Dialog::Extract(ExtractDialog {
                archives,
                selection,
                strip,
                dest: default_dest.to_string_lossy().to_string(),
                overwrite: self.s.overwrite,
                keep_paths: self.s.keep_paths,
                open_after: self.s.open_after_extract,
                password,
            }));
        }
    }

    fn cmd_test(&mut self, ctx: &egui::Context) {
        match &self.loc {
            Loc::Archive(a) => {
                let (p, pw) = (a.path.clone(), a.password.clone());
                self.spawn(ctx, Action::Test { archive: p }, pw);
            }
            Loc::Folder(_) => match self.selected_archives().into_iter().next() {
                Some(p) => self.spawn(ctx, Action::Test { archive: p }, None),
                None => self.toast(tr!("Seleziona un archivio da verificare.", "Select an archive to test."), false, None),
            },
        }
    }

    fn cmd_view(&mut self, ctx: &egui::Context) {
        let first = self.selected.iter().min().copied();
        match first {
            Some(i) => self.activate(ctx, i),
            None => self.toast(tr!("Seleziona un file da visualizzare.", "Select a file to view."), false, None),
        }
    }

    fn cmd_delete(&mut self) {
        match &self.loc {
            Loc::Archive(a) => {
                let sel = self.selected_nodes();
                if sel.is_empty() {
                    self.toast(tr!("Seleziona i file da eliminare dall'archivio.", "Select the files to delete from the archive."), false, None);
                    return;
                }
                if !a.listing.kind.can_modify() {
                    self.dialog = Some(Dialog::Message {
                        title: tr!("Archivio di sola lettura", "Read-only archive").into(),
                        text: trf!("Non si possono eliminare file da un archivio {}.", "Files can't be deleted from a {} archive.", a.listing.kind.label()),
                        error: false,
                        list: vec![],
                    });
                    return;
                }
                let text = if sel.len() == 1 {
                    trf!("Eliminare «{}» dall'archivio?", "Delete “{}” from the archive?", tree::name_of(&sel[0]))
                } else {
                    trf!("Eliminare {} elementi dall'archivio?", "Delete {} items from the archive?", sel.len())
                };
                let action = Action::Delete { archive: a.path.clone(), paths: sel };
                self.dialog = Some(Dialog::Confirm { title: tr!("Elimina", "Delete").into(), text, action: Some(action), trash: vec![] });
            }
            Loc::Folder(_) => {
                let sel = self.selected_fs();
                if sel.is_empty() {
                    self.toast(tr!("Seleziona i file da eliminare.", "Select the files to delete."), false, None);
                    return;
                }
                let text = if sel.len() == 1 {
                    trf!("Spostare «{}» nel cestino?", "Move “{}” to the trash?", file_name(&sel[0]))
                } else {
                    trf!("Spostare {} elementi nel cestino?", "Move {} items to the trash?", sel.len())
                };
                self.dialog = Some(Dialog::Confirm { title: tr!("Elimina", "Delete").into(), text, action: None, trash: sel });
            }
        }
    }

    fn cmd_info(&mut self, ctx: &egui::Context) {
        match &self.loc {
            Loc::Archive(_) => self.dialog = Some(Dialog::Info),
            Loc::Folder(_) => match self.selected_archives().into_iter().next() {
                Some(p) => self.spawn(ctx, Action::Open { path: p, after: AfterOpen::Info }, None),
                None => self.dialog = Some(Dialog::About),
            },
        }
    }

    fn cmd_convert(&mut self) {
        let (archive, password) = match &self.loc {
            Loc::Archive(a) => (a.path.clone(), a.password.clone()),
            Loc::Folder(_) => match self.selected_archives().into_iter().next() {
                Some(p) => (p, None),
                None => {
                    self.toast(tr!("Seleziona un archivio da convertire.", "Select an archive to convert."), false, None);
                    return;
                }
            },
        };
        let mut opts = self.s.create.clone();
        if archive::detect(&archive) == Some(opts.kind) {
            opts.kind = if opts.kind == Kind::Zip { Kind::SevenZ } else { Kind::Zip };
        }
        self.dialog = Some(Dialog::Convert(ConvertDialog { archive, password, opts, pw_text: String::new(), use_password: false }));
    }

    // ----- input ------------------------------------------------------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.job.is_some() || self.path_edit.is_some() {
            return;
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        let (enter, back, del, sel_all, find, up, down, add, ext, tst) = ctx.input(|i| {
            (
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Backspace) || (i.modifiers.alt && i.key_pressed(Key::ArrowLeft)),
                i.key_pressed(Key::Delete),
                i.modifiers.command && i.key_pressed(Key::A),
                (i.modifiers.command && i.key_pressed(Key::F)) || i.key_pressed(Key::F3),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.modifiers.alt && i.key_pressed(Key::A),
                i.modifiers.alt && i.key_pressed(Key::E),
                i.modifiers.alt && i.key_pressed(Key::T),
            )
        });
        if find {
            self.focus_search = true;
        }
        if typing {
            return;
        }
        if enter {
            if let Some(i) = self.selected.iter().min().copied() {
                self.activate(ctx, i);
            }
        } else if back {
            self.go_back();
        } else if del {
            self.cmd_delete();
        } else if add {
            self.cmd_add();
        } else if ext {
            self.cmd_extract(false, ctx);
        } else if tst {
            self.cmd_test(ctx);
        } else if sel_all {
            self.selected = (0..self.rows.len()).filter(|&i| !matches!(self.rows[i].key, RowKey::Parent)).collect();
        } else if (up || down) && !self.rows.is_empty() {
            let cur = self.anchor.unwrap_or(0) as i64;
            let n = (cur + if down { 1 } else { -1 }).clamp(0, self.rows.len() as i64 - 1) as usize;
            self.selected = [n].into();
            self.anchor = Some(n);
        }
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if dropped.is_empty() || self.job.is_some() {
            return;
        }
        if let Loc::Archive(a) = &self.loc {
            if a.listing.kind.can_modify() {
                let mut d = self.new_add_dialog(dropped);
                d.opts.kind = a.listing.kind;
                d.into = Some((a.path.clone(), a.tree.nodes[a.cur].path.clone()));
                self.dialog = Some(Dialog::Add(d));
                return;
            }
        }
        if dropped.len() == 1 && dropped[0].is_file() && archive::detect(&dropped[0]).is_some() {
            let p = dropped[0].clone();
            self.open_path(ctx, p);
        } else {
            self.open_add_dialog(dropped);
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

impl eframe::App for OpenRarApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.shot.is_none() {
            eframe::set_value(storage, APP_KEY, &self.s);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.applied_dark != Some(self.s.dark) {
            theme::apply(ctx, self.s.dark);
            self.applied_dark = Some(self.s.dark);
        }
        self.poll_job(ctx);
        self.handle_drop(ctx);
        self.handle_keys(ctx);
        let pal = self.pal();

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::none().fill(pal.panel).inner_margin(egui::Margin::symmetric(14.0, 10.0)))
            .show_separator_line(false)
            .show(ctx, |ui| self.ui_header(ui, ctx, &pal));
        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::none()
                    .fill(pal.panel)
                    .inner_margin(egui::Margin { left: 10.0, right: 10.0, top: 2.0, bottom: 10.0 })
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show_separator_line(false)
            .show(ctx, |ui| self.ui_toolbar(ui, ctx, &pal));
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::none().fill(pal.panel).inner_margin(egui::Margin::symmetric(14.0, 6.0)).stroke(Stroke::new(1.0_f32, pal.border)))
            .show_separator_line(false)
            .show(ctx, |ui| self.ui_status(ui, &pal));
        if self.s.show_sidebar {
            egui::SidePanel::left("sidebar")
                .resizable(true)
                .default_width(206.0)
                .width_range(160.0..=320.0)
                .frame(egui::Frame::none().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(10.0, 12.0)))
                .show_separator_line(false)
                .show(ctx, |ui| self.ui_sidebar(ui, ctx, &pal));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.bg).inner_margin(egui::Margin { left: 8.0, right: 8.0, top: 6.0, bottom: 0.0 }))
            .show(ctx, |ui| self.ui_table(ui, ctx, &pal));

        self.ui_drop_overlay(ctx, &pal);
        self.ui_dialogs(ctx, &pal);
        self.ui_job(ctx, &pal);
        self.ui_toast(ctx, &pal);
        self.screenshot(ctx);
    }
}

impl OpenRarApp {
    fn ui_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        ui.horizontal(|ui| {
            // logo
            let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            draw_logo(ui.painter(), r);
            ui.add_space(2.0);
            ui.label(RichText::new("OpenRar").size(18.0).strong().color(pal.text));
            ui.add_space(14.0);

            let can_back = !self.back.is_empty() || matches!(&self.loc, Loc::Archive(_));
            if nav_button(ui, Icon::Back, tr!("Indietro (Backspace)", "Back (Backspace)"), can_back, pal).clicked() {
                self.go_back();
            }
            if nav_button(ui, Icon::Up, tr!("Cartella superiore", "Parent folder"), true, pal).clicked() {
                self.go_up();
            }
            ui.add_space(4.0);

            // right side: search + theme
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let theme_icon = if self.s.dark { Icon::Sun } else { Icon::Moon };
                let tip = if self.s.dark { tr!("Tema chiaro", "Light theme") } else { tr!("Tema scuro", "Dark theme") };
                if nav_button(ui, theme_icon, tip, true, pal).clicked() {
                    self.s.dark = !self.s.dark;
                }
                let other = if crate::i18n::en() { "IT" } else { "EN" };
                let lang_tip = if crate::i18n::en() { "Passa all'italiano" } else { "Switch to English" };
                let lb = ui.add(egui::Button::new(RichText::new(other).size(12.0).strong().color(pal.dim)).frame(false).min_size(Vec2::new(30.0, 30.0)));
                if lb.on_hover_text(lang_tip).clicked() {
                    let en = !crate::i18n::en();
                    self.s.lang = Some(if en { "en" } else { "it" }.to_string());
                    crate::i18n::set_english(en);
                    self.refresh();
                    if self.s.shell_menu && cfg!(windows) {
                        let _ = shell::register();
                    }
                }
                if nav_button(ui, Icon::Info, tr!("Informazioni su OpenRar", "About OpenRar"), true, pal).clicked() {
                    self.dialog = Some(Dialog::About);
                }
                ui.add_space(6.0);
                let resp = egui::Frame::none()
                    .fill(ui.visuals().extreme_bg_color)
                    .rounding(Rounding::same(8.0))
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            draw_icon(ui.painter(), ir, Icon::Find, pal.dim);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .hint_text(tr!("Cerca…  (Ctrl+F)", "Search…  (Ctrl+F)"))
                                    .frame(false)
                                    .desired_width(200.0),
                            )
                        })
                        .inner
                    })
                    .inner;
                if self.focus_search {
                    resp.request_focus();
                    self.focus_search = false;
                }
                if resp.changed() {
                    self.refresh();
                }
                if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.search.clear();
                    self.refresh();
                }
                ui.add_space(8.0);
                // breadcrumb fills the middle
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| self.ui_breadcrumb(ui, ctx, pal));
            });
        });
    }

    fn ui_breadcrumb(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        let avail = ui.available_width();
        let frame = egui::Frame::none()
            .fill(ui.visuals().extreme_bg_color)
            .rounding(Rounding::same(8.0))
            .stroke(Stroke::new(1.0_f32, pal.border))
            .inner_margin(egui::Margin::symmetric(8.0, 3.0));
        frame.show(ui, |ui| {
            ui.set_width(avail - 20.0);
            ui.set_height(24.0);
            if let Some(text) = &mut self.path_edit {
                let r = ui.add(egui::TextEdit::singleline(text).frame(false).desired_width(f32::INFINITY));
                r.request_focus();
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    let p = PathBuf::from(text.trim());
                    self.path_edit = None;
                    if p.exists() {
                        self.open_path(ctx, p);
                    } else {
                        self.toast(tr!("Percorso non trovato.", "Path not found."), false, None);
                    }
                } else if ui.input(|i| i.key_pressed(Key::Escape)) || r.lost_focus() {
                    self.path_edit = None;
                }
                return;
            }
            let mut crumbs: Vec<(String, Option<PathBuf>, Option<usize>, Icon)> = Vec::new();
            match &self.loc {
                Loc::Folder(p) => {
                    let mut acc = PathBuf::new();
                    for c in p.components() {
                        acc.push(c.as_os_str());
                        let label = match c {
                            std::path::Component::Prefix(px) => px.as_os_str().to_string_lossy().to_string(),
                            std::path::Component::RootDir => continue,
                            other => other.as_os_str().to_string_lossy().to_string(),
                        };
                        let mut target = acc.clone();
                        if matches!(c, std::path::Component::Prefix(_)) {
                            target.push(std::path::MAIN_SEPARATOR_STR);
                        }
                        crumbs.push((label, Some(target), None, Icon::Drive));
                    }
                    if crumbs.is_empty() {
                        crumbs.push(("/".into(), Some(PathBuf::from("/")), None, Icon::Drive));
                    }
                }
                Loc::Archive(a) => {
                    if let Some(par) = a.path.parent() {
                        crumbs.push((file_name(par), Some(par.to_path_buf()), None, Icon::Folder));
                    }
                    crumbs.push((file_name(&a.path), None, Some(0), Icon::Archive));
                    let mut chain = Vec::new();
                    let mut c = a.cur;
                    while c != 0 {
                        chain.push(c);
                        c = a.tree.nodes[c].parent;
                    }
                    for id in chain.into_iter().rev() {
                        crumbs.push((a.tree.nodes[id].name.clone(), None, Some(id), Icon::Folder));
                    }
                }
            }
            let n = crumbs.len();
            // Show only the last few crumbs when the path is long.
            let skip = n.saturating_sub(6);
            let mut go: Option<(Option<PathBuf>, Option<usize>)> = None;
            let resp = ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if skip > 0 {
                    ui.label(RichText::new("…").color(pal.dim));
                }
                for (i, (label, path, node, icon)) in crumbs.into_iter().enumerate().skip(skip) {
                    if i > skip || skip > 0 {
                        ui.label(RichText::new("›").color(pal.dim));
                    }
                    let last = i + 1 == n;
                    let color = if last { pal.text } else { pal.dim };
                    if i == 0 || icon == Icon::Archive {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                        let ic = if icon == Icon::Archive { pal.archive } else { pal.dim };
                        draw_icon(ui.painter(), r, icon, ic);
                    }
                    let b = ui.add(egui::Button::new(RichText::new(label).color(color)).frame(false));
                    if b.clicked() && !last {
                        go = Some((path, node));
                    }
                }
            });
            // Click on the empty part of the bar to type a path.
            let bg = ui.interact(resp.response.rect.union(ui.max_rect()), ui.id().with("crumb-bg"), Sense::click());
            if bg.double_clicked() {
                let cur = match &self.loc {
                    Loc::Folder(p) => p.to_string_lossy().to_string(),
                    Loc::Archive(a) => a.path.to_string_lossy().to_string(),
                };
                self.path_edit = Some(cur);
            }
            if let Some((path, node)) = go {
                match (path, node) {
                    (Some(p), _) => self.go_folder(p),
                    (None, Some(id)) => {
                        if let Loc::Archive(a) = &mut self.loc {
                            a.cur = id;
                        }
                        self.search.clear();
                        self.refresh();
                    }
                    _ => {}
                }
            }
        });
    }

    fn ui_toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        let in_archive = matches!(self.loc, Loc::Archive(_));
        let has_sel_archive = !in_archive && self.selected_rows().iter().any(|r| r.is_archive);
        let can_extract = in_archive || has_sel_archive;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if tool_button(ui, Icon::Add, tr!("Aggiungi", "Add"), tr!("Crea un archivio o aggiungi file (Alt+A)", "Create an archive or add files (Alt+A)"), true, pal.accent, pal).clicked() {
                self.cmd_add();
            }
            if tool_button(ui, Icon::Extract, tr!("Estrai in…", "Extract to…"), tr!("Estrai in una cartella a scelta (Alt+E)", "Extract to a folder of your choice (Alt+E)"), can_extract, pal.accent2, pal).clicked() {
                self.cmd_extract(false, ctx);
            }
            if tool_button(ui, Icon::ExtractHere, tr!("Estrai qui", "Extract here"), tr!("Estrai in una cartella con il nome dell'archivio", "Extract to a folder named after the archive"), can_extract, pal.accent2, pal).clicked() {
                self.cmd_extract(true, ctx);
            }
            if tool_button(ui, Icon::Test, tr!("Verifica", "Test"), tr!("Controlla che l'archivio non sia danneggiato (Alt+T)", "Check that the archive isn't damaged (Alt+T)"), can_extract, pal.ok, pal).clicked() {
                self.cmd_test(ctx);
            }
            if tool_button(ui, Icon::View, tr!("Visualizza", "View"), tr!("Apri il file selezionato", "Open the selected file"), !self.selected.is_empty(), pal.text, pal).clicked() {
                self.cmd_view(ctx);
            }
            if tool_button(ui, Icon::Delete, tr!("Elimina", "Delete"), tr!("Elimina gli elementi selezionati (Canc)", "Delete the selected items (Del)"), !self.selected_rows().is_empty(), pal.danger, pal).clicked() {
                self.cmd_delete();
            }
            separator(ui, pal);
            if tool_button(ui, Icon::Find, tr!("Trova", "Find"), tr!("Cerca per nome (Ctrl+F)", "Search by name (Ctrl+F)"), true, pal.text, pal).clicked() {
                self.focus_search = true;
            }
            if tool_button(ui, Icon::Info, "Info", tr!("Informazioni sull'archivio", "Archive information"), true, pal.text, pal).clicked() {
                self.cmd_info(ctx);
            }
            if tool_button(ui, Icon::Convert, tr!("Converti", "Convert"), tr!("Converti in un altro formato", "Convert to another format"), can_extract, pal.warn, pal).clicked() {
                self.cmd_convert();
            }
        });
    }

    fn ui_sidebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let cur = match &self.loc {
                Loc::Folder(p) => Some(p.clone()),
                Loc::Archive(_) => None,
            };
            section_title(ui, tr!("POSIZIONI", "PLACES"), pal);
            let mut go = None;
            for (icon, label, path) in &self.places {
                if side_item(ui, *icon, label, cur.as_ref() == Some(path), pal.accent, pal).clicked() {
                    go = Some(path.clone());
                }
            }
            if !self.drives.is_empty() {
                ui.add_space(8.0);
                section_title(ui, tr!("UNITÀ", "DRIVES"), pal);
                for d in &self.drives {
                    let label = d.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
                    let label = if label.is_empty() { "/".to_string() } else { trf!("Disco ({label})", "Drive ({label})") };
                    if side_item(ui, Icon::Drive, &label, cur.as_ref() == Some(d), pal.dim, pal).clicked() {
                        go = Some(d.clone());
                    }
                }
            }
            if let Some(p) = go {
                self.go_folder(p);
            }
            ui.add_space(8.0);
            section_title(ui, tr!("ARCHIVI RECENTI", "RECENT ARCHIVES"), pal);
            if self.s.recent.is_empty() {
                ui.label(RichText::new(tr!("Nessun archivio aperto di recente", "No recently opened archives")).small().color(pal.dim));
            }
            let open_now = if let Loc::Archive(a) = &self.loc { Some(a.path.clone()) } else { None };
            let mut open = None;
            for r in &self.s.recent {
                let resp = side_item(ui, Icon::Archive, &file_name(r), open_now.as_ref() == Some(r), pal.archive, pal)
                    .on_hover_text(r.to_string_lossy());
                if resp.clicked() {
                    open = Some(r.clone());
                }
            }
            if let Some(p) = open {
                self.open_path(ctx, p);
            }
        });
    }

    fn columns(&self) -> Vec<Col> {
        match self.loc {
            Loc::Folder(_) => vec![Col::Name, Col::Size, Col::Type, Col::Modified],
            Loc::Archive(ref a) => {
                if a.listing.entries.iter().any(|e| e.packed.is_some()) {
                    vec![Col::Name, Col::Size, Col::Packed, Col::Ratio, Col::Type, Col::Modified, Col::Crc]
                } else {
                    vec![Col::Name, Col::Size, Col::Type, Col::Modified, Col::Crc]
                }
            }
        }
    }

    fn ui_table(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        if self.rows.iter().all(|r| matches!(r.key, RowKey::Parent)) {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.28);
                let (r, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                draw_icon(ui.painter(), r, if self.search.is_empty() { Icon::FolderOpen } else { Icon::Find }, pal.dim.gamma_multiply(0.6));
                ui.add_space(10.0);
                let t = if self.search.is_empty() { tr!("Questa cartella è vuota", "This folder is empty") } else { tr!("Nessun risultato", "No results") };
                ui.label(RichText::new(t).size(16.0).color(pal.text));
                ui.label(RichText::new(tr!("Trascina qui file e cartelle per creare un archivio, oppure un archivio per aprirlo.", "Drop files and folders here to create an archive, or an archive to open it.")).color(pal.dim));
            });
            // still allow going up
            if self.rows.is_empty() {
                return;
            }
        }
        let cols = self.columns();
        let in_archive = matches!(self.loc, Loc::Archive(_));
        let row_h = 26.0;
        let mut clicked: Option<(usize, egui::Modifiers)> = None;
        let mut double: Option<usize> = None;
        let mut menu_action: Option<(usize, &'static str)> = None;
        let mut sort_click: Option<Col> = None;
        let rows = &self.rows;
        let selected = &self.selected;
        let sort = self.sort;

        let mut tb = TableBuilder::new(ui)
            .striped(false)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .min_scrolled_height(0.0)
            .auto_shrink([false, false]);
        for (i, c) in cols.iter().enumerate() {
            let last = i + 1 == cols.len();
            let col = match c {
                Col::Name => Column::initial(if cols.len() > 5 { 250.0 } else { 380.0 }).at_least(160.0).clip(true),
                Col::Size | Col::Packed => Column::initial(92.0).at_least(60.0),
                Col::Ratio => Column::initial(84.0).at_least(60.0),
                Col::Type => Column::initial(if cols.len() > 5 { 110.0 } else { 150.0 }).at_least(70.0).clip(true),
                Col::Modified => Column::initial(136.0).at_least(90.0),
                Col::Crc => Column::initial(86.0).at_least(60.0),
            };
            tb = tb.column(if last { Column::remainder().at_least(80.0) } else { col });
        }
        tb.header(28.0, |mut header| {
            for c in &cols {
                header.col(|ui| {
                    let active = sort.0 == *c;
                    let txt = RichText::new(c.title()).size(12.5).color(if active { pal.text } else { pal.dim }).strong();
                    let r = ui.add(egui::Label::new(txt).sense(Sense::click()));
                    if active {
                        let (ar, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                        triangle(ui.painter(), ar, sort.1, pal.accent);
                    }
                    if r.clicked() {
                        sort_click = Some(*c);
                    }
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(row_h, rows.len(), |mut row| {
                let i = row.index();
                let r = &rows[i];
                row.set_selected(selected.contains(&i));
                for c in &cols {
                    row.col(|ui| match c {
                        Col::Name => {
                            ui.add_space(4.0);
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            let (icon, color) = row_icon(r, pal);
                            draw_icon(ui.painter(), ir, icon, color);
                            ui.add_space(4.0);
                            let name = if matches!(r.key, RowKey::Parent) { "..".to_string() } else { r.name.clone() };
                            ui.add(egui::Label::new(RichText::new(name).color(pal.text)).truncate().selectable(false));
                            if r.encrypted {
                                let (lr, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                                draw_icon(ui.painter(), lr, Icon::Lock, pal.warn);
                            }
                        }
                        Col::Size => {
                            right(ui, r.size.filter(|_| !matches!(r.key, RowKey::Parent)).map(human).unwrap_or_default(), pal.text)
                        }
                        Col::Packed => right(ui, r.packed.filter(|_| !matches!(r.key, RowKey::Parent)).map(human).unwrap_or_default(), pal.dim),
                        Col::Ratio => {
                            if let (Some(s), Some(p)) = (r.size, r.packed) {
                                if s > 0 && !matches!(r.key, RowKey::Parent) {
                                    ratio_bar(ui, p as f32 / s as f32, pal);
                                }
                            }
                        }
                        Col::Type => {
                            ui.add(egui::Label::new(RichText::new(&r.type_label).color(pal.dim)).truncate().selectable(false));
                        }
                        Col::Modified => {
                            let t = r.modified.map(|d| d.format(tr!("%d/%m/%Y %H:%M", "%Y-%m-%d %H:%M")).to_string()).unwrap_or_default();
                            ui.add(egui::Label::new(RichText::new(t).color(pal.dim)).selectable(false));
                        }
                        Col::Crc => {
                            let t = r.crc.map(|c| format!("{c:08X}")).unwrap_or_default();
                            ui.add(egui::Label::new(RichText::new(t).monospace().size(12.0).color(pal.dim)).selectable(false));
                        }
                    });
                }
                let resp = row.response();
                if resp.double_clicked() {
                    double = Some(i);
                } else if resp.clicked() {
                    clicked = Some((i, resp.ctx.input(|inp| inp.modifiers)));
                }
                if resp.secondary_clicked() && !selected.contains(&i) {
                    clicked = Some((i, egui::Modifiers::NONE));
                }
                if !matches!(r.key, RowKey::Parent) {
                    resp.context_menu(|ui| {
                        ui.set_min_width(190.0);
                        let open_label = if r.is_dir || r.is_archive { tr!("Apri", "Open") } else { tr!("Visualizza", "View") };
                        if ui.button(open_label).clicked() {
                            menu_action = Some((i, "open"));
                            ui.close_menu();
                        }
                        if in_archive || r.is_archive {
                            if ui.button(tr!("Estrai in…", "Extract to…")).clicked() {
                                menu_action = Some((i, "extract"));
                                ui.close_menu();
                            }
                            if ui.button(tr!("Estrai qui", "Extract here")).clicked() {
                                menu_action = Some((i, "extract_here"));
                                ui.close_menu();
                            }
                        }
                        if !in_archive && r.is_archive && ui.button(tr!("Verifica", "Test")).clicked() {
                            menu_action = Some((i, "test"));
                            ui.close_menu();
                        }
                        if !in_archive && ui.button(tr!("Aggiungi ad archivio…", "Add to archive…")).clicked() {
                            menu_action = Some((i, "add"));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(RichText::new(tr!("Elimina", "Delete")).color(pal.danger)).clicked() {
                            menu_action = Some((i, "delete"));
                            ui.close_menu();
                        }
                    });
                }
            });
        });

        if let Some(c) = sort_click {
            self.sort = if self.sort.0 == c { (c, !self.sort.1) } else { (c, true) };
            self.sort_rows();
        }
        if let Some((i, m)) = clicked {
            if m.shift {
                let a = self.anchor.unwrap_or(i);
                let (lo, hi) = (a.min(i), a.max(i));
                if !m.command {
                    self.selected.clear();
                }
                self.selected.extend(lo..=hi);
            } else if m.command {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
                self.anchor = Some(i);
            } else {
                self.selected = [i].into();
                self.anchor = Some(i);
            }
        }
        if let Some(i) = double {
            self.activate(ctx, i);
        }
        if let Some((i, what)) = menu_action {
            if !self.selected.contains(&i) {
                self.selected = [i].into();
            }
            match what {
                "open" => self.activate(ctx, i),
                "extract" => self.cmd_extract(false, ctx),
                "extract_here" => self.cmd_extract(true, ctx),
                "test" => self.cmd_test(ctx),
                "add" => self.cmd_add(),
                "delete" => self.cmd_delete(),
                _ => {}
            }
        }
    }

    fn ui_status(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            match &self.loc {
                Loc::Archive(a) => {
                    badge(ui, a.listing.kind.label(), pal.archive);
                    if a.listing.solid {
                        badge(ui, tr!("Solido", "Solid"), pal.accent2);
                    }
                    if a.listing.any_encrypted() {
                        badge(ui, tr!("Protetto", "Protected"), pal.warn);
                    }
                    if !a.listing.kind.can_modify() {
                        badge(ui, tr!("Sola lettura", "Read-only"), pal.dim);
                    }
                    let total = a.listing.total_size();
                    let pct = if total > 0 { a.listing.archive_size as f64 * 100.0 / total as f64 } else { 100.0 };
                    ui.label(
                        RichText::new(trf!(
                            "{} file, {} cartelle · {} compressi in {} ({:.0}%)", "{} files, {} folders · {} packed into {} ({:.0}%)",
                            a.listing.file_count(),
                            a.tree.dir_count(),
                            human(total),
                            human(a.listing.archive_size),
                            pct
                        ))
                        .color(pal.dim),
                    );
                }
                Loc::Folder(_) => {
                    let files = self.rows.iter().filter(|r| !r.is_dir).count();
                    let dirs = self.rows.iter().filter(|r| r.is_dir && !matches!(r.key, RowKey::Parent)).count();
                    let bytes: u64 = self.rows.iter().filter_map(|r| r.size).sum();
                    ui.label(RichText::new(trf!("{dirs} cartelle, {files} file · {}", "{dirs} folders, {files} files · {}", human(bytes))).color(pal.dim));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let sel = self.selected_rows();
                if !sel.is_empty() {
                    let bytes: u64 = sel.iter().filter_map(|r| r.size).sum();
                    ui.label(RichText::new(trf!("Selezionati: {} ({})", "Selected: {} ({})", sel.len(), human(bytes))).color(pal.text));
                }
                let side = if self.s.show_sidebar { tr!("Nascondi pannello", "Hide sidebar") } else { tr!("Mostra pannello", "Show sidebar") };
                if ui.add(egui::Button::new(RichText::new(side).small().color(pal.dim)).frame(false)).clicked() {
                    self.s.show_sidebar = !self.s.show_sidebar;
                }
            });
        });
    }

    fn ui_drop_overlay(&self, ctx: &egui::Context, pal: &Palette) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(150));
        let card = egui::Rect::from_center_size(screen.center(), Vec2::new(420.0, 170.0));
        painter.rect(card, Rounding::same(18.0), pal.card, Stroke::new(2.0_f32, pal.accent));
        draw_icon(&painter, egui::Rect::from_center_size(card.center() - Vec2::new(0.0, 28.0), Vec2::splat(44.0)), Icon::Add, pal.accent);
        let msg = match &self.loc {
            Loc::Archive(a) if a.listing.kind.can_modify() => trf!("Rilascia per aggiungere a {}", "Drop to add to {}", file_name(&a.path)),
            _ => tr!("Rilascia per creare un archivio o aprirlo", "Drop to create an archive or open it").to_string(),
        };
        painter.text(card.center() + Vec2::new(0.0, 34.0), Align2::CENTER_CENTER, msg, egui::FontId::proportional(16.0), pal.text);
    }

    fn ui_toast(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(t) = &self.toast else { return };
        if Instant::now() > t.until {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let mut close = false;
        let mut open = None;
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -44.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, if t.ok { pal.ok.gamma_multiply(0.7) } else { pal.border }))
                    .rounding(Rounding::same(12.0))
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_max_width(460.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            draw_icon(ui.painter(), r, if t.ok { Icon::Test } else { Icon::Info }, if t.ok { pal.ok } else { pal.warn });
                            ui.label(RichText::new(&t.text).color(pal.text));
                            if let Some(p) = &t.open {
                                if ui.link(tr!("Apri cartella", "Open folder")).clicked() {
                                    open = Some(p.clone());
                                }
                            }
                            if ui.add(egui::Button::new(RichText::new("×").size(16.0).color(pal.dim)).frame(false)).clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if let Some(p) = open {
            archive::open_with_system(&p);
            close = true;
        }
        if close {
            self.toast = None;
        }
    }

    fn ui_job(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(job) = &mut self.job else { return };
        // Quick jobs finish before anything is shown, so the window doesn't flicker.
        if job.started.elapsed() < Duration::from_millis(220) && job.pending_ask.is_none() {
            return;
        }
        if job.quiet && job.started.elapsed() < Duration::from_millis(700) && job.pending_ask.is_none() {
            return;
        }
        dim_background(ctx, "job-dim");
        let title = job.action.title();
        let p = job.progress.clone();
        let mut answer: Option<AskAnswer> = None;
        let pending = job.pending_ask.as_ref().map(|(path, _)| path.clone());
        egui::Window::new("job")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(480.0, 0.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                if let Some(path) = &pending {
                    ui.label(RichText::new(tr!("Il file esiste già", "The file already exists")).size(18.0).strong());
                    ui.add_space(6.0);
                    ui.label(RichText::new(path.to_string_lossy()).color(pal.dim));
                    if let Ok(m) = std::fs::metadata(path) {
                        let when = m.modified().ok().and_then(archive::naive_from_system).map(|d| d.format(tr!("%d/%m/%Y %H:%M", "%Y-%m-%d %H:%M")).to_string()).unwrap_or_default();
                        ui.label(RichText::new(trf!("File esistente: {} · {}", "Existing file: {} · {}", human(m.len()), when)).color(pal.dim));
                    }
                    ui.add_space(10.0);
                    ui.label(tr!("Vuoi sostituirlo con quello dell'archivio?", "Replace it with the one from the archive?"));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if primary_button(ui, tr!("Sì", "Yes"), pal).clicked() {
                            answer = Some(AskAnswer::Yes);
                        }
                        if ui.button(tr!("Sì a tutti", "Yes to all")).clicked() {
                            answer = Some(AskAnswer::YesAll);
                        }
                        if ui.button("No").clicked() {
                            answer = Some(AskAnswer::No);
                        }
                        if ui.button(tr!("No a tutti", "No to all")).clicked() {
                            answer = Some(AskAnswer::NoAll);
                        }
                        if ui.button(tr!("Rinomina", "Rename")).clicked() {
                            answer = Some(AskAnswer::Rename);
                        }
                        if ui.button(tr!("Annulla", "Cancel")).clicked() {
                            answer = Some(AskAnswer::Cancel);
                        }
                    });
                    return;
                }
                ui.label(RichText::new(&title).size(17.0).strong());
                ui.add_space(4.0);
                let cur = p.current.lock().map(|c| c.clone()).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(if cur.is_empty() { tr!("Preparazione…", "Preparing…").into() } else { cur }).color(pal.dim)).truncate());
                ui.add_space(10.0);
                let f = p.fraction();
                ui.add(egui::ProgressBar::new(f).desired_height(10.0).fill(pal.accent).rounding(Rounding::same(5.0)));
                ui.add_space(6.0);
                let done = p.done.load(Ordering::Relaxed);
                let total = p.total.load(Ordering::Relaxed);
                let secs = job.started.elapsed().as_secs_f64().max(0.01);
                let speed = done as f64 / secs;
                let eta = if speed > 0.0 && total > done { ((total - done) as f64 / speed) as u64 } else { 0 };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(trf!("{:.0}%  ·  {} di {}", "{:.0}%  ·  {} of {}", f * 100.0, human(done), human(total))).color(pal.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let files = p.files.load(Ordering::Relaxed);
                        ui.label(
                            RichText::new(trf!("{}/s · {} file · rimanenti {}", "{}/s · {} files · {} left", human(speed as u64), files, mmss(eta))).color(pal.dim),
                        );
                    });
                });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancelling = p.is_cancelled();
                    if ui.add_enabled(!cancelling, egui::Button::new(if cancelling { tr!("Annullamento…", "Cancelling…") } else { tr!("Annulla", "Cancel") })).clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
            });
        if let Some(a) = answer {
            if let Some((_, tx)) = job.pending_ask.take() {
                let _ = tx.send(a);
            }
        }
    }

    fn ui_dialogs(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(mut dialog) = self.dialog.take() else { return };
        if self.job.is_some() {
            self.dialog = Some(dialog);
            return;
        }
        dim_background(ctx, "dialog-dim");
        let mut keep = true;
        let mut run: Option<(Action, Option<String>)> = None;
        let mut menu_changed = false;
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        match &mut dialog {
            Dialog::Add(d) => {
                let title = if d.into.is_some() { tr!("Aggiungi all'archivio", "Add to archive") } else { tr!("Nome e parametri dell'archivio", "Archive name and options") };
                modal(ctx, title, 560.0, |ui| {
                    let summary = if d.sources.len() == 1 {
                        file_name(&d.sources[0])
                    } else {
                        trf!("{} elementi selezionati", "{} items selected", d.sources.len())
                    };
                    ui.label(RichText::new(summary).color(pal.dim));
                    ui.add_space(8.0);
                    if let Some((arch, into)) = &d.into {
                        let dest = if into.is_empty() { String::new() } else { format!(" / {into}") };
                        ui.label(trf!("Destinazione: {}{dest}", "Destination: {}{dest}", file_name(arch)));
                    } else {
                        ui.label(RichText::new(tr!("Nome dell'archivio", "Archive name")).strong());
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(400.0));
                            if ui.button(tr!("Sfoglia…", "Browse…")).clicked() {
                                let p = PathBuf::from(&d.name);
                                let mut fd = rfd::FileDialog::new().set_title(tr!("Salva archivio come", "Save archive as"));
                                if let Some(dir) = p.parent() {
                                    fd = fd.set_directory(dir);
                                }
                                if let Some(f) = p.file_name() {
                                    fd = fd.set_file_name(f.to_string_lossy());
                                }
                                if let Some(sel) = fd.save_file() {
                                    d.name = sel.to_string_lossy().to_string();
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.label(RichText::new(tr!("Formato", "Format")).strong());
                        ui.horizontal(|ui| {
                            for k in archive::CREATE_KINDS {
                                if ui.selectable_label(d.opts.kind == k, format!("  {}  ", k.label())).clicked() && d.opts.kind != k {
                                    d.name = set_ext(&d.name, d.opts.kind, k);
                                    d.opts.kind = k;
                                }
                            }
                        });
                        ui.label(RichText::new(format_hint(d.opts.kind)).small().color(pal.dim));
                    }
                    ui.add_space(8.0);
                    egui::Grid::new("add-grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                        if d.opts.kind != Kind::Tar {
                            ui.label(tr!("Livello di compressione", "Compression level"));
                            egui::ComboBox::from_id_salt("level")
                                .width(200.0)
                                .selected_text(archive::level_name(d.opts.level))
                                .show_ui(ui, |ui| {
                                    for i in 0..archive::LEVEL_NAMES.len() {
                                        ui.selectable_value(&mut d.opts.level, i, archive::level_name(i));
                                    }
                                });
                            ui.end_row();
                        }
                        if d.opts.kind.supports_dictionary() && d.into.is_none() {
                            ui.label(tr!("Dimensione dizionario", "Dictionary size"));
                            egui::ComboBox::from_id_salt("dict")
                                .width(200.0)
                                .selected_text(dict_label(d.opts.dict_mb))
                                .show_ui(ui, |ui| {
                                    for mb in archive::DICT_CHOICES_MB {
                                        ui.selectable_value(&mut d.opts.dict_mb, mb, dict_label(mb));
                                    }
                                });
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr!("Opzioni", "Options")).strong());
                    if d.into.is_none() {
                        if d.opts.kind.supports_solid() {
                            ui.checkbox(&mut d.opts.solid, tr!("Crea un archivio solido (più compatto)", "Create a solid archive (smaller)"));
                        }
                        if d.sources.len() > 1 {
                            ui.checkbox(&mut d.opts.separate, tr!("Metti ogni elemento in un archivio separato", "Put each item in a separate archive"));
                        }
                        ui.checkbox(&mut d.opts.test_after, tr!("Verifica i file dopo la compressione", "Test files after compressing"));
                        ui.checkbox(&mut d.opts.delete_after, tr!("Elimina i file originali dopo l'archiviazione", "Delete the original files after archiving"));
                    }
                    if d.opts.kind.supports_password() && d.into.is_none() {
                        ui.checkbox(&mut d.use_password, tr!("Proteggi con password (AES-256)", "Protect with a password (AES-256)"));
                        if d.use_password {
                            egui::Grid::new("pw-grid").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                                ui.label("Password");
                                ui.add(egui::TextEdit::singleline(&mut d.password).password(!d.show_pw).desired_width(240.0));
                                ui.end_row();
                                ui.label(tr!("Ripeti password", "Repeat password"));
                                ui.add(egui::TextEdit::singleline(&mut d.password2).password(!d.show_pw).desired_width(240.0));
                                ui.end_row();
                            });
                            ui.checkbox(&mut d.show_pw, tr!("Mostra la password", "Show password"));
                            if d.opts.kind == Kind::SevenZ {
                                ui.checkbox(&mut d.opts.encrypt_names, tr!("Cifra anche i nomi dei file", "Encrypt file names too"));
                            }
                            if !d.password.is_empty() && d.password != d.password2 {
                                ui.label(RichText::new(tr!("Le due password non coincidono.", "The two passwords don't match.")).color(pal.danger));
                            }
                        }
                    }
                    ui.add_space(12.0);
                    let pw_ok = !d.use_password || (!d.password.is_empty() && d.password == d.password2);
                    let name_ok = d.into.is_some() || !d.name.trim().is_empty();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = ui.add_enabled(pw_ok && name_ok, primary(if d.into.is_some() { tr!("Aggiungi", "Add") } else { tr!("Crea archivio", "Create archive") }, pal));
                        if ui.button(tr!("Annulla", "Cancel")).clicked() || esc {
                            keep = false;
                        }
                        if ok.clicked() {
                            let mut opts = d.opts.clone();
                            opts.password = if d.use_password && d.opts.kind.supports_password() { Some(d.password.clone()) } else { None };
                            let action = if let Some((arch, into)) = &d.into {
                                Action::AddTo { archive: arch.clone(), sources: d.sources.clone(), into: into.clone(), opts }
                            } else if opts.separate && d.sources.len() > 1 {
                                let folder = PathBuf::from(&d.name).parent().map(Path::to_path_buf).unwrap_or_default();
                                Action::CreateSeparate { sources: d.sources.clone(), folder, opts }
                            } else {
                                let mut dest = PathBuf::from(d.name.trim());
                                if dest.is_relative() {
                                    if let Some(par) = d.sources[0].parent() {
                                        dest = par.join(dest);
                                    }
                                }
                                Action::Create { sources: d.sources.clone(), dest, opts }
                            };
                            run = Some((action, None));
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Extract(d) => {
                modal(ctx, tr!("Percorso e opzioni di estrazione", "Extraction path and options"), 540.0, |ui| {
                    let what = match &d.selection {
                        Some(s) => trf!("{} elementi selezionati da {}", "{} items selected from {}", s.len(), file_name(&d.archives[0])),
                        None if d.archives.len() == 1 => trf!("Tutto il contenuto di {}", "Everything in {}", file_name(&d.archives[0])),
                        None => trf!("{} archivi (ognuno nella propria cartella)", "{} archives (each in its own folder)", d.archives.len()),
                    };
                    ui.label(RichText::new(what).color(pal.dim));
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr!("Cartella di destinazione", "Destination folder")).strong());
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut d.dest).desired_width(390.0));
                        if ui.button(tr!("Sfoglia…", "Browse…")).clicked() {
                            if let Some(f) = rfd::FileDialog::new().set_title(tr!("Estrai in", "Extract to")).set_directory(&d.dest).pick_folder() {
                                d.dest = f.to_string_lossy().to_string();
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.columns(2, |cols| {
                        cols[0].label(RichText::new(tr!("Se il file esiste già", "If the file already exists")).strong());
                        cols[0].radio_value(&mut d.overwrite, Overwrite::Ask, tr!("Chiedi prima di sovrascrivere", "Ask before overwriting"));
                        cols[0].radio_value(&mut d.overwrite, Overwrite::Always, tr!("Sovrascrivi tutti i file", "Overwrite all files"));
                        cols[0].radio_value(&mut d.overwrite, Overwrite::Skip, tr!("Salta i file esistenti", "Skip existing files"));
                        cols[0].radio_value(&mut d.overwrite, Overwrite::Rename, tr!("Rinomina automaticamente", "Rename automatically"));
                        cols[1].label(RichText::new(tr!("Varie", "Other")).strong());
                        cols[1].checkbox(&mut d.keep_paths, tr!("Mantieni le cartelle", "Keep folders"));
                        cols[1].checkbox(&mut d.open_after, tr!("Apri la cartella al termine", "Open the folder when done"));
                    });
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = ui.add_enabled(!d.dest.trim().is_empty(), primary(tr!("Estrai", "Extract"), pal));
                        if ui.button(tr!("Annulla", "Cancel")).clicked() || esc {
                            keep = false;
                        }
                        if ok.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                            let multi = d.archives.len() > 1;
                            run = Some((
                                Action::Extract {
                                    archives: d.archives.clone(),
                                    dest: PathBuf::from(d.dest.trim()),
                                    per_archive_folder: multi,
                                    selection: d.selection.clone(),
                                    strip: d.strip.clone(),
                                    keep_paths: d.keep_paths,
                                    overwrite: d.overwrite,
                                    open_after: d.open_after,
                                },
                                d.password.clone(),
                            ));
                            keep = false;
                        }
                    });
                });
                if !keep {
                    self.s.overwrite = d.overwrite;
                    self.s.keep_paths = d.keep_paths;
                    self.s.open_after_extract = d.open_after;
                }
            }
            Dialog::Convert(d) => {
                modal(ctx, tr!("Converti archivio", "Convert archive"), 500.0, |ui| {
                    ui.label(RichText::new(trf!("Converti {} in:", "Convert {} to:", file_name(&d.archive))).color(pal.dim));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        for k in archive::CREATE_KINDS {
                            ui.selectable_value(&mut d.opts.kind, k, format!("  {}  ", k.label()));
                        }
                    });
                    ui.add_space(6.0);
                    egui::ComboBox::from_label(tr!("Livello di compressione", "Compression level"))
                        .selected_text(archive::level_name(d.opts.level))
                        .show_ui(ui, |ui| {
                            for i in 0..archive::LEVEL_NAMES.len() {
                                ui.selectable_value(&mut d.opts.level, i, archive::level_name(i));
                            }
                        });
                    if d.opts.kind.supports_solid() {
                        ui.checkbox(&mut d.opts.solid, tr!("Archivio solido", "Solid archive"));
                    }
                    if d.opts.kind.supports_password() {
                        ui.checkbox(&mut d.use_password, tr!("Proteggi con password (AES-256)", "Protect with a password (AES-256)"));
                        if d.use_password {
                            ui.add(egui::TextEdit::singleline(&mut d.pw_text).password(true).hint_text("Password").desired_width(260.0));
                        }
                    }
                    let dest = convert_dest(&d.archive, d.opts.kind);
                    ui.add_space(6.0);
                    ui.label(RichText::new(trf!("Nuovo file: {}", "New file: {}", file_name(&dest))).color(pal.dim));
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = ui.add_enabled(!d.use_password || !d.pw_text.is_empty(), primary(tr!("Converti", "Convert"), pal));
                        if ui.button(tr!("Annulla", "Cancel")).clicked() || esc {
                            keep = false;
                        }
                        if ok.clicked() {
                            let mut opts = d.opts.clone();
                            opts.password = if d.use_password { Some(d.pw_text.clone()) } else { None };
                            run = Some((Action::Convert { archive: d.archive.clone(), dest, opts }, d.password.clone()));
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Password { action, text, wrong, show } => {
                modal(ctx, tr!("Password richiesta", "Password required"), 420.0, |ui| {
                    let name = action.archive().map(file_name).unwrap_or_default();
                    ui.label(trf!("Inserisci la password per «{name}»", "Enter the password for “{name}”"));
                    if *wrong {
                        ui.label(RichText::new(tr!("La password non è corretta. Riprova.", "The password is wrong. Try again.")).color(pal.danger));
                    }
                    ui.add_space(6.0);
                    let r = ui.add(egui::TextEdit::singleline(text).password(!*show).desired_width(f32::INFINITY));
                    r.request_focus();
                    ui.checkbox(show, tr!("Mostra la password", "Show password"));
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = ui.add_enabled(!text.is_empty(), primary("OK", pal));
                        if ui.button(tr!("Annulla", "Cancel")).clicked() || esc {
                            keep = false;
                        }
                        if (ok.clicked() || ui.input(|i| i.key_pressed(Key::Enter))) && !text.is_empty() {
                            run = Some((action.clone(), Some(text.clone())));
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Confirm { title, text, action, trash } => {
                modal(ctx, title, 420.0, |ui| {
                    ui.label(text.as_str());
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ok = ui.add(egui::Button::new(RichText::new(tr!("Elimina", "Delete")).color(Color32::WHITE)).fill(pal.danger));
                        if ui.button(tr!("Annulla", "Cancel")).clicked() || esc {
                            keep = false;
                        }
                        if ok.clicked() {
                            if let Some(a) = action.take() {
                                let pw = if let Loc::Archive(av) = &self.loc { av.password.clone() } else { None };
                                run = Some((a, pw));
                            } else {
                                let n = trash.len();
                                match trash::delete_all(trash.iter()) {
                                    Ok(()) => self.toast = Some(Toast { text: trf!("{n} elementi spostati nel cestino", "{n} items moved to the trash"), ok: true, open: None, until: Instant::now() + Duration::from_secs(5) }),
                                    Err(e) => self.toast = Some(Toast { text: trf!("Impossibile eliminare: {e}", "Couldn't delete: {e}"), ok: false, open: None, until: Instant::now() + Duration::from_secs(7) }),
                                }
                                self.refresh();
                            }
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Message { title, text, error, list } => {
                modal(ctx, title, 460.0, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                        draw_icon(ui.painter(), r, if *error { Icon::Info } else { Icon::Test }, if *error { pal.danger } else { pal.ok });
                        ui.label(text.as_str());
                    });
                    if !list.is_empty() {
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                            for l in list.iter() {
                                ui.label(RichText::new(l).small().color(pal.dim));
                            }
                        });
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary("OK", pal)).clicked() || esc || ui.input(|i| i.key_pressed(Key::Enter)) {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Info => {
                if let Loc::Archive(a) = &self.loc {
                    modal(ctx, tr!("Informazioni sull'archivio", "Archive information"), 460.0, |ui| {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                            draw_icon(ui.painter(), r, Icon::Archive, pal.archive);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(file_name(&a.path)).size(16.0).strong());
                                ui.label(RichText::new(a.path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()).small().color(pal.dim));
                            });
                        });
                        ui.add_space(10.0);
                        let total = a.listing.total_size();
                        let ratio = if total > 0 { a.listing.archive_size as f32 / total as f32 } else { 1.0 };
                        egui::Grid::new("info").num_columns(2).spacing([20.0, 6.0]).show(ui, |ui| {
                            let mut row = |k: &str, v: String| {
                                ui.label(RichText::new(k).color(pal.dim));
                                ui.label(v);
                                ui.end_row();
                            };
                            row(tr!("Formato", "Format"), a.listing.kind.label().to_string());
                            row(tr!("Metodo", "Method"), a.listing.method.clone());
                            row(tr!("Solido", "Solid"), yes_no(a.listing.solid));
                            row("Password", yes_no(a.listing.any_encrypted()));
                            row(tr!("Nomi cifrati", "Encrypted names"), yes_no(a.listing.headers_encrypted));
                            row("File", a.listing.file_count().to_string());
                            row(tr!("Cartelle", "Folders"), a.tree.dir_count().to_string());
                            row(tr!("Dimensione originale", "Original size"), format!("{} ({} byte)", human(total), thousands(total)));
                            row(tr!("Dimensione archivio", "Archive size"), format!("{} ({} byte)", human(a.listing.archive_size), thousands(a.listing.archive_size)));
                            row(tr!("Rapporto", "Ratio"), format!("{:.1}%", ratio * 100.0));
                        });
                        ui.add_space(8.0);
                        ui.add(egui::ProgressBar::new(ratio.min(1.0)).fill(pal.accent).desired_height(8.0).rounding(Rounding::same(4.0)));
                        ui.label(RichText::new(trf!("Spazio risparmiato: {}", "Space saved: {}", human(total.saturating_sub(a.listing.archive_size)))).small().color(pal.dim));
                        ui.add_space(10.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(primary(tr!("Chiudi", "Close"), pal)).clicked() || esc {
                                keep = false;
                            }
                        });
                    });
                } else {
                    keep = false;
                }
            }
            Dialog::About => {
                modal(ctx, "OpenRar", 420.0, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                        draw_logo(ui.painter(), r);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("OpenRar").size(20.0).strong());
                            ui.label(RichText::new(trf!("Versione {}", "Version {}", env!("CARGO_PKG_VERSION"))).color(pal.dim));
                        });
                    });
                    ui.add_space(8.0);
                    ui.label(tr!("Gestore di archivi veloce e moderno, scritto in Rust.", "Fast, modern archive manager written in Rust."));
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr!("Apre: ZIP, 7Z, RAR (fino a RAR 7), TAR, TAR.GZ, GZ", "Opens: ZIP, 7Z, RAR (up to RAR 7), TAR, TAR.GZ, GZ")).color(pal.dim));
                    ui.label(RichText::new(tr!("Crea: ZIP, 7Z, TAR, TAR.GZ · Cifratura AES-256", "Creates: ZIP, 7Z, TAR, TAR.GZ · AES-256 encryption")).color(pal.dim));
                    ui.label(RichText::new(trf!("Compressione su {} core in parallelo", "Compresses on {} cores in parallel", rayon::current_num_threads())).color(pal.dim));
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr!("La lettura dei file RAR usa la libreria gratuita UnRAR di Alexander Roshal.", "RAR files are read with the free UnRAR library by Alexander Roshal.")).small().color(pal.dim));
                    if cfg!(windows) {
                        ui.add_space(8.0);
                        if ui.checkbox(&mut self.s.shell_menu, tr!("Mostra OpenRar nel menu del tasto destro", "Show OpenRar in the right-click menu")).changed() {
                            menu_changed = true;
                        }
                        ui.label(
                            RichText::new(tr!("Su file e cartelle: «Aggiungi ad archivio…» e «Comprimi in ZIP»; sugli archivi: «Estrai qui». In Windows 11 sono in «Mostra altre opzioni».", "On files and folders: “Add to archive…” and “Compress to ZIP”; on archives: “Extract here”. In Windows 11 they are under “Show more options”."))
                                .small()
                                .color(pal.dim),
                        );
                    }
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary(tr!("Chiudi", "Close"), pal)).clicked() || esc {
                            keep = false;
                        }
                    });
                });
            }
        }
        if keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
        if menu_changed {
            self.sync_shell_menu();
            let msg = if self.s.shell_menu { tr!("Voci aggiunte al menu del tasto destro.", "Right-click menu entries added.") } else { tr!("Voci tolte dal menu del tasto destro.", "Right-click menu entries removed.") };
            self.toast(msg, true, None);
        }
        if let Some((action, pw)) = run {
            self.spawn(ctx, action, pw);
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint();
        shot.frames += 1;
        if shot.frames >= 120 && !shot.requested {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None })
        });
        if let Some(img) = image {
            let [w, h] = img.size;
            let mut bytes = Vec::with_capacity(w * h * 4);
            for px in &img.pixels {
                bytes.extend_from_slice(&px.to_srgba_unmultiplied());
            }
            if let Some(par) = shot.path.parent() {
                let _ = std::fs::create_dir_all(par);
            }
            match image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                Some(buf) => {
                    if let Err(e) = buf.save(&shot.path) {
                        eprintln!("screenshot: {e}");
                    }
                }
                None => eprintln!("screenshot: bad image"),
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

// ---------------------------------------------------------------------------
// Small widgets
// ---------------------------------------------------------------------------

fn draw_icon(p: &egui::Painter, r: egui::Rect, icon: Icon, c: Color32) {
    theme::draw(p, r, icon, c);
}

fn draw_logo(p: &egui::Painter, r: egui::Rect) {
    let ctx = p.ctx().clone();
    let id = egui::Id::new("openrar-logo");
    let tex = ctx.data_mut(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
        let size = 128usize;
        let img = egui::ColorImage::from_rgba_unmultiplied([size, size], &theme::logo_rgba(size as u32));
        let t = ctx.load_texture("openrar-logo", img, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    p.image(tex.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
}

fn nav_button(ui: &mut egui::Ui, icon: Icon, tip: &str, enabled: bool, pal: &Palette) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(30.0), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.hovered() {
        ui.painter().rect_filled(r, Rounding::same(8.0), pal.hover);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let c = if enabled { pal.text } else { pal.dim.gamma_multiply(0.5) };
    draw_icon(ui.painter(), r.shrink(7.0), icon, c);
    resp.on_hover_text(tip)
}

fn tool_button(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str, enabled: bool, color: Color32, pal: &Palette) -> egui::Response {
    let size = Vec2::new(82.0, 58.0);
    let (r, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.painter().rect_filled(r, Rounding::same(10.0), pal.hover);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if enabled && resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(r, Rounding::same(10.0), pal.selected);
    }
    let alpha = if enabled { 1.0 } else { 0.35 };
    let chip = egui::Rect::from_center_size(egui::pos2(r.center().x, r.top() + 20.0), Vec2::splat(30.0));
    ui.painter().rect_filled(chip, Rounding::same(9.0), color.gamma_multiply(0.16 * alpha));
    draw_icon(ui.painter(), chip.shrink(6.0), icon, color.gamma_multiply(alpha));
    ui.painter().text(
        egui::pos2(r.center().x, r.bottom() - 10.0),
        Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.5),
        pal.text.gamma_multiply(if enabled { 1.0 } else { 0.4 }),
    );
    resp.on_hover_text(tip)
}

fn separator(ui: &mut egui::Ui, pal: &Palette) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 46.0), Sense::hover());
    ui.painter().line_segment([r.center_top(), r.center_bottom()], Stroke::new(1.0_f32, pal.border));
}

fn section_title(ui: &mut egui::Ui, t: &str, pal: &Palette) {
    ui.add_space(2.0);
    ui.label(RichText::new(t).size(11.0).strong().color(pal.dim));
    ui.add_space(2.0);
}

fn side_item(ui: &mut egui::Ui, icon: Icon, label: &str, active: bool, color: Color32, pal: &Palette) -> egui::Response {
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    if active {
        ui.painter().rect_filled(r, Rounding::same(8.0), pal.selected);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, Rounding::same(8.0), pal.hover);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let ir = egui::Rect::from_center_size(egui::pos2(r.left() + 18.0, r.center().y), Vec2::splat(16.0));
    draw_icon(ui.painter(), ir, icon, if active { pal.accent } else { color });
    let galley = ui.painter().layout(label.to_string(), egui::FontId::proportional(13.5), pal.text, w - 44.0);
    let galley = if galley.size().x > w - 44.0 {
        ui.painter().layout_no_wrap(truncate(label, ((w - 44.0) / 7.5) as usize), egui::FontId::proportional(13.5), pal.text)
    } else {
        galley
    };
    ui.painter().galley(egui::pos2(r.left() + 34.0, r.center().y - galley.size().y / 2.0), galley, pal.text);
    resp
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::none()
        .fill(color.gamma_multiply(0.16))
        .rounding(Rounding::same(6.0))
        .inner_margin(egui::Margin::symmetric(7.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).strong().color(color));
        });
}

fn primary(label: &str, pal: &Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(Color32::WHITE).strong())
        .fill(pal.accent)
        .min_size(Vec2::new(96.0, 30.0))
}

fn primary_button(ui: &mut egui::Ui, label: &str, pal: &Palette) -> egui::Response {
    ui.add(primary(label, pal))
}

fn right(ui: &mut egui::Ui, text: String, color: Color32) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(text).color(color)).selectable(false));
    });
}

fn ratio_bar(ui: &mut egui::Ui, f: f32, pal: &Palette) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(80.0), 18.0), Sense::hover());
    let bar = egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - 2.0), Vec2::new(34.0, 4.0));
    ui.painter().rect_filled(bar, 2.0, pal.border);
    let mut fill = bar;
    fill.set_width(bar.width() * f.clamp(0.0, 1.0));
    let c = if f < 0.5 { pal.ok } else if f < 0.9 { pal.accent2 } else { pal.dim };
    ui.painter().rect_filled(fill, 2.0, c);
    ui.painter().text(egui::pos2(bar.right() + 6.0, r.center().y), Align2::LEFT_CENTER, format!("{:.0}%", f * 100.0), egui::FontId::proportional(12.0), pal.dim);
}

fn triangle(p: &egui::Painter, r: egui::Rect, up: bool, c: Color32) {
    let (a, b, d) = if up {
        (egui::pos2(r.center().x, r.top() + 2.0), egui::pos2(r.right() - 1.0, r.bottom() - 2.0), egui::pos2(r.left() + 1.0, r.bottom() - 2.0))
    } else {
        (egui::pos2(r.left() + 1.0, r.top() + 2.0), egui::pos2(r.right() - 1.0, r.top() + 2.0), egui::pos2(r.center().x, r.bottom() - 2.0))
    };
    p.add(egui::Shape::convex_polygon(vec![a, b, d], c, Stroke::NONE));
}

fn dim_background(ctx: &egui::Context, id: &str) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new(id))
        .fixed_pos(screen.min)
        .order(egui::Order::Middle)
        .interactable(true)
        .show(ctx, |ui| {
            let (_r, _resp) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(120));
        });
}

fn modal(ctx: &egui::Context, title: &str, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    egui::Window::new(RichText::new(title).size(17.0).strong())
        .id(egui::Id::new("modal").with(title))
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .fixed_size(Vec2::new(width, 0.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.add_space(4.0);
            add(ui);
        });
}

fn row_icon(r: &Row, pal: &Palette) -> (Icon, Color32) {
    if matches!(r.key, RowKey::Parent) {
        (Icon::Up, pal.dim)
    } else if r.is_dir {
        (Icon::Folder, pal.folder)
    } else if r.is_archive {
        (Icon::Archive, pal.archive)
    } else {
        (Icon::File, theme::file_color(&r.name, pal))
    }
}

fn parent_row() -> Row {
    Row {
        key: RowKey::Parent,
        name: "..".into(),
        is_dir: true,
        is_archive: false,
        size: None,
        packed: None,
        modified: None,
        crc: None,
        type_label: tr!("Cartella superiore", "Parent folder").into(),
        encrypted: false,
    }
}

// ---------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------

pub fn human(b: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let s = if v >= 100.0 { format!("{v:.0}") } else if v >= 10.0 { format!("{v:.1}") } else { format!("{v:.2}") };
    let s = if crate::i18n::en() { s } else { s.replace('.', ",") };
    format!("{} {}", s, U[i])
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(if crate::i18n::en() { ',' } else { '.' });
        }
        out.push(ch);
    }
    out
}

fn mmss(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

fn yes_no(b: bool) -> String {
    if b { tr!("Sì", "Yes").into() } else { "No".into() }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>())
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string_lossy().to_string())
}

/// Name without archive extensions ("foto.tar.gz" → "foto").
fn archive_stem(p: &Path) -> String {
    let n = file_name(p);
    let lower = n.to_lowercase();
    for ext in [".tar.gz", ".tgz", ".zip", ".7z", ".rar", ".tar", ".gz", ".jar", ".cbz", ".cbr"] {
        if lower.ends_with(ext) && n.len() > ext.len() {
            return n[..n.len() - ext.len()].to_string();
        }
    }
    if p.is_dir() {
        return n;
    }
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(n)
}

fn set_ext(name: &str, old: Kind, new: Kind) -> String {
    let old_ext = format!(".{}", old.ext());
    match name.strip_suffix(&old_ext) {
        Some(base) => format!("{base}.{}", new.ext()),
        None => format!("{name}.{}", new.ext()),
    }
}

fn convert_dest(src: &Path, kind: Kind) -> PathBuf {
    let par = src.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut p = par.join(format!("{}.{}", archive_stem(src), kind.ext()));
    if p == src || p.exists() {
        p = archive::unique_name(&p);
    }
    p
}

fn format_hint(k: Kind) -> &'static str {
    match k {
        Kind::Zip => tr!("Compatibile con tutti i sistemi. Password AES-256.", "Works on every system. AES-256 passwords."),
        Kind::SevenZ => tr!("Compressione migliore (LZMA2), archivio solido e cifratura dei nomi.", "Best compression (LZMA2), solid archives and encrypted names."),
        Kind::Tar => tr!("Raccoglie i file senza comprimerli (Linux, macOS).", "Bundles files without compressing them (Linux, macOS)."),
        Kind::TarGz => tr!("Formato tipico di Linux e macOS, compresso con gzip.", "Common on Linux and macOS, compressed with gzip."),
        _ => "",
    }
}

fn dict_label(mb: u64) -> String {
    if mb >= 1024 { format!("{} GB", mb / 1024) } else { format!("{mb} MB") }
}

fn type_label(name: &str, is_dir: bool, is_archive: bool) -> String {
    if is_dir {
        return tr!("Cartella", "Folder").into();
    }
    let lower = name.to_lowercase();
    if is_archive {
        let k = if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            "TAR.GZ".to_string()
        } else {
            lower.rsplit('.').next().unwrap_or("").to_uppercase()
        };
        return trf!("Archivio {k}", "{k} archive");
    }
    match name.rsplit_once('.') {
        Some((_, e)) if !e.is_empty() && e.len() <= 8 => format!("File {}", e.to_uppercase()),
        _ => "File".into(),
    }
}

fn ratio(r: &Row) -> f32 {
    match (r.size, r.packed) {
        (Some(s), Some(p)) if s > 0 => p as f32 / s as f32,
        _ => 2.0,
    }
}

/// Natural order: "file2" before "file10", ignoring case.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = ai.peek().filter(|c| c.is_ascii_digit()) {
                    na.push(*c);
                    ai.next();
                }
                let mut nb = String::new();
                while let Some(c) = bi.peek().filter(|c| c.is_ascii_digit()) {
                    nb.push(*c);
                    bi.next();
                }
                let o = na.trim_start_matches('0').len().cmp(&nb.trim_start_matches('0').len()).then(na.trim_start_matches('0').cmp(nb.trim_start_matches('0')));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn places() -> Vec<(Icon, String, PathBuf)> {
    let mut v = Vec::new();
    let mut push = |icon, label: &str, p: Option<PathBuf>| {
        if let Some(p) = p.filter(|p| p.is_dir()) {
            if !v.iter().any(|(_, _, q): &(Icon, String, PathBuf)| *q == p) {
                v.push((icon, label.to_string(), p));
            }
        }
    };
    push(Icon::Home, "Home", dirs::home_dir());
    push(Icon::Desktop, "Desktop", dirs::desktop_dir());
    push(Icon::Documents, tr!("Documenti", "Documents"), dirs::document_dir());
    push(Icon::Download, "Download", dirs::download_dir());
    push(Icon::Pictures, tr!("Immagini", "Pictures"), dirs::picture_dir());
    v
}

fn drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .map(|c| PathBuf::from(format!("{}:\\", c as char)))
            .filter(|p| p.exists())
            .collect()
    }
    #[cfg(not(windows))]
    {
        let mut v = vec![PathBuf::from("/")];
        for base in ["/media", "/run/media", "/Volumes", "/mnt"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        v.push(p);
                    }
                }
            }
        }
        v
    }
}
