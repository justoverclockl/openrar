//! OpenRar archive engine: list, extract, test, create, modify and convert archives.
//!
//! Reading: ZIP, 7Z, RAR (v1.5–v7 via the free UnRAR library), TAR, TAR.GZ, GZ.
//! Writing: ZIP (Deflate, AES-256), 7Z (LZMA2, AES-256), TAR, TAR.GZ.

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const CANCEL_MARK: &str = "__openrar_cancelled__";
const IO_BUF: usize = 256 * 1024;

// ---------------------------------------------------------------------------
// Formats
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Hash)]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
    Tar,
    TarGz,
    Gz,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "ZIP",
            Kind::SevenZ => "7Z",
            Kind::Rar => "RAR",
            Kind::Tar => "TAR",
            Kind::TarGz => "TAR.GZ",
            Kind::Gz => "GZ",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Zip => "zip",
            Kind::SevenZ => "7z",
            Kind::Rar => "rar",
            Kind::Tar => "tar",
            Kind::TarGz => "tar.gz",
            Kind::Gz => "gz",
        }
    }
    /// Formats OpenRar can add files to or delete files from.
    pub fn can_modify(self) -> bool {
        matches!(self, Kind::Zip | Kind::Tar | Kind::TarGz)
    }
    pub fn supports_password(self) -> bool {
        matches!(self, Kind::Zip | Kind::SevenZ)
    }
    pub fn supports_dictionary(self) -> bool {
        matches!(self, Kind::SevenZ)
    }
    pub fn supports_solid(self) -> bool {
        matches!(self, Kind::SevenZ)
    }
}

/// Formats OpenRar can create (RAR compression is proprietary and is read-only).
pub const CREATE_KINDS: [Kind; 4] = [Kind::Zip, Kind::SevenZ, Kind::Tar, Kind::TarGz];

/// Archive extensions recognised in the file browser.
pub fn looks_like_archive(path: &Path) -> bool {
    let n = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    [".zip", ".7z", ".rar", ".tar", ".tgz", ".tar.gz", ".gz", ".jar", ".cbz", ".cbr"]
        .iter()
        .any(|e| n.ends_with(e))
}

/// Recognise an archive by its first bytes (then by name for gzip/tar).
pub fn detect(path: &Path) -> Option<Kind> {
    let mut f = File::open(path).ok()?;
    let mut buf = [0u8; 512];
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    let b = &buf[..n];
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if b.starts_with(b"Rar!\x1a\x07") {
        Some(Kind::Rar)
    } else if b.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        Some(Kind::SevenZ)
    } else if b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06") || b.starts_with(b"PK\x07\x08") {
        Some(Kind::Zip)
    } else if b.starts_with(&[0x1f, 0x8b]) {
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Some(Kind::TarGz)
        } else {
            Some(Kind::Gz)
        }
    } else if n >= 262 && &b[257..262] == b"ustar" {
        Some(Kind::Tar)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Entry {
    /// Path inside the archive, with `/` separators and no trailing slash.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed: Option<u64>,
    pub modified: Option<NaiveDateTime>,
    pub crc: Option<u32>,
    pub encrypted: bool,
}

#[derive(Clone, Debug)]
pub struct Listing {
    pub kind: Kind,
    pub entries: Vec<Entry>,
    pub solid: bool,
    pub archive_size: u64,
    pub headers_encrypted: bool,
    pub method: String,
}

impl Listing {
    pub fn total_size(&self) -> u64 {
        self.entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum()
    }
    pub fn file_count(&self) -> usize {
        self.entries.iter().filter(|e| !e.is_dir).count()
    }
    pub fn any_encrypted(&self) -> bool {
        self.headers_encrypted || self.entries.iter().any(|e| e.encrypted)
    }
}

#[derive(Debug, Clone)]
pub enum ArcError {
    NeedPassword,
    BadPassword,
    Cancelled,
    Msg(String),
}

impl fmt::Display for ArcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArcError::NeedPassword => f.write_str(tr!("L'archivio è protetto: serve la password.", "The archive is protected: a password is needed.")),
            ArcError::BadPassword => f.write_str(tr!("Password errata, oppure l'archivio è danneggiato.", "Wrong password, or the archive is damaged.")),
            ArcError::Cancelled => f.write_str(tr!("Operazione annullata.", "Operation cancelled.")),
            ArcError::Msg(m) => write!(f, "{m}"),
        }
    }
}

impl From<io::Error> for ArcError {
    fn from(e: io::Error) -> Self {
        if e.to_string().contains(CANCEL_MARK) {
            ArcError::Cancelled
        } else {
            ArcError::Msg(trf!("Errore di lettura/scrittura: {e}", "Read/write error: {e}"))
        }
    }
}

impl From<zip::result::ZipError> for ArcError {
    fn from(e: zip::result::ZipError) -> Self {
        use zip::result::ZipError;
        match e {
            ZipError::InvalidPassword => ArcError::BadPassword,
            ZipError::Io(io) => io.into(),
            ZipError::UnsupportedArchive(m) if m.to_lowercase().contains("password") => ArcError::NeedPassword,
            other => {
                let s = other.to_string();
                if s.contains(CANCEL_MARK) {
                    ArcError::Cancelled
                } else {
                    ArcError::Msg(trf!("Archivio ZIP non valido: {s}", "Invalid ZIP archive: {s}"))
                }
            }
        }
    }
}

fn sevenz_err(e: sevenz_rust::Error, had_password: bool) -> ArcError {
    use sevenz_rust::Error as E;
    match e {
        E::PasswordRequired => {
            if had_password {
                ArcError::BadPassword
            } else {
                ArcError::NeedPassword
            }
        }
        E::MaybeBadPassword(_) => ArcError::BadPassword,
        other => {
            let s = other.to_string();
            if s.contains(CANCEL_MARK) {
                ArcError::Cancelled
            } else if !had_password && s.to_lowercase().contains("password") {
                ArcError::NeedPassword
            } else {
                ArcError::Msg(trf!("Archivio 7Z non valido: {s}", "Invalid 7Z archive: {s}"))
            }
        }
    }
}

fn rar_err(e: unrar::error::UnrarError, had_password: bool) -> ArcError {
    use unrar::error::Code;
    match e.code {
        Code::MissingPassword => ArcError::NeedPassword,
        Code::BadPassword => ArcError::BadPassword,
        Code::BadData if had_password => ArcError::BadPassword,
        Code::BadData => ArcError::Msg(tr!("Dati danneggiati (errore CRC) nell'archivio RAR.", "Damaged data (CRC error) in the RAR archive.").into()),
        Code::BadArchive | Code::UnknownFormat => ArcError::Msg(tr!("Archivio RAR non valido o danneggiato.", "Invalid or damaged RAR archive.").into()),
        Code::EOpen => ArcError::Msg(tr!("Impossibile aprire l'archivio (o un suo volume).", "Couldn't open the archive (or one of its volumes).").into()),
        Code::ECreate => ArcError::Msg(tr!("Impossibile creare un file di destinazione.", "Couldn't create a destination file.").into()),
        Code::EWrite => ArcError::Msg(tr!("Errore di scrittura sul disco.", "Disk write error.").into()),
        Code::NoMemory => ArcError::Msg(tr!("Memoria insufficiente.", "Not enough memory.").into()),
        c => ArcError::Msg(trf!("Errore RAR: {c:?}", "RAR error: {c:?}")),
    }
}

fn cancelled_io() -> io::Error {
    io::Error::new(io::ErrorKind::Other, CANCEL_MARK)
}

// ---------------------------------------------------------------------------
// Progress, shared between a worker thread and the window
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct Progress {
    pub total: Arc<AtomicU64>,
    pub done: Arc<AtomicU64>,
    pub files: Arc<AtomicU64>,
    pub current: Arc<Mutex<String>>,
    pub cancel: Arc<AtomicBool>,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_total(&self, n: u64) {
        self.total.store(n, Ordering::Relaxed);
    }
    pub fn add(&self, n: u64) {
        self.done.fetch_add(n, Ordering::Relaxed);
    }
    pub fn file_done(&self) {
        self.files.fetch_add(1, Ordering::Relaxed);
    }
    pub fn set_current(&self, s: &str) {
        if let Ok(mut c) = self.current.lock() {
            c.clear();
            c.push_str(s);
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<(), ArcError> {
        if self.is_cancelled() {
            Err(ArcError::Cancelled)
        } else {
            Ok(())
        }
    }
    pub fn fraction(&self) -> f32 {
        let t = self.total.load(Ordering::Relaxed);
        if t == 0 {
            0.0
        } else {
            (self.done.load(Ordering::Relaxed) as f64 / t as f64).min(1.0) as f32
        }
    }
}

struct ProgressReader<R> {
    inner: R,
    p: Progress,
}

impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.p.is_cancelled() {
            return Err(cancelled_io());
        }
        let n = self.inner.read(buf)?;
        self.p.add(n as u64);
        Ok(n)
    }
}

struct ProgressWriter<W> {
    inner: W,
    p: Progress,
}

impl<W: Write> Write for ProgressWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.p.is_cancelled() {
            return Err(cancelled_io());
        }
        let n = self.inner.write(buf)?;
        self.p.add(n as u64);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Opens its file only when first read (keeps file handles low for solid 7z).
struct LazyFile {
    path: PathBuf,
    file: Option<BufReader<File>>,
    p: Progress,
}

impl Read for LazyFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.p.is_cancelled() {
            return Err(cancelled_io());
        }
        if self.file.is_none() {
            self.file = Some(BufReader::with_capacity(IO_BUF, File::open(&self.path)?));
        }
        let n = self.file.as_mut().unwrap().read(buf)?;
        self.p.add(n as u64);
        Ok(n)
    }
}

// ---------------------------------------------------------------------------
// Time helpers
// ---------------------------------------------------------------------------

fn naive_from_unix(secs: i64) -> Option<NaiveDateTime> {
    Local.timestamp_opt(secs, 0).single().map(|d| d.naive_local())
}

pub fn naive_from_system(t: SystemTime) -> Option<NaiveDateTime> {
    let secs = match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    naive_from_unix(secs)
}

fn naive_from_dos(dos: u32) -> Option<NaiveDateTime> {
    let date = (dos >> 16) as u16;
    let time = (dos & 0xffff) as u16;
    let y = 1980 + (date >> 9) as i32;
    let m = ((date >> 5) & 0xf) as u32;
    let d = (date & 0x1f) as u32;
    let h = (time >> 11) as u32;
    let mi = ((time >> 5) & 0x3f) as u32;
    let s = ((time & 0x1f) * 2) as u32;
    NaiveDate::from_ymd_opt(y, m, d)?.and_hms_opt(h, mi, s.min(59))
}

fn naive_from_zip(dt: zip::DateTime) -> Option<NaiveDateTime> {
    NaiveDate::from_ymd_opt(dt.year() as i32, dt.month() as u32, dt.day() as u32)?.and_hms_opt(
        dt.hour() as u32,
        dt.minute() as u32,
        (dt.second() as u32).min(59),
    )
}

fn zip_time(t: Option<NaiveDateTime>) -> zip::DateTime {
    t.and_then(|n| {
        zip::DateTime::from_date_and_time(
            n.year().clamp(1980, 2107) as u16,
            n.month() as u8,
            n.day() as u8,
            n.hour() as u8,
            n.minute() as u8,
            n.second() as u8,
        )
        .ok()
    })
    .unwrap_or_default()
}

fn unix_from_naive(n: NaiveDateTime) -> Option<i64> {
    Local.from_local_datetime(&n).earliest().map(|d| d.timestamp())
}

fn set_mtime(path: &Path, t: Option<NaiveDateTime>) {
    if let Some(secs) = t.and_then(unix_from_naive) {
        let _ = filetime::set_file_mtime(path, filetime::FileTime::from_unix_time(secs, 0));
    }
}

fn filetime_to_naive(raw: u64) -> Option<NaiveDateTime> {
    if raw == 0 {
        return None;
    }
    let secs = (raw / 10_000_000) as i64 - 11_644_473_600;
    naive_from_unix(secs)
}

fn norm(name: &str) -> String {
    name.replace('\\', "/").trim_end_matches('/').trim_start_matches("./").to_string()
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

pub fn list(path: &Path, password: Option<&str>) -> Result<Listing, ArcError> {
    let kind = detect(path).ok_or_else(|| ArcError::Msg(tr!("Formato di archivio non riconosciuto.", "Unrecognised archive format.").into()))?;
    let archive_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut listing = Listing {
        kind,
        entries: Vec::new(),
        solid: false,
        archive_size,
        headers_encrypted: false,
        method: String::new(),
    };
    match kind {
        Kind::Zip => {
            let mut za = zip::ZipArchive::new(BufReader::new(File::open(path)?))?;
            let mut methods = std::collections::BTreeSet::new();
            for i in 0..za.len() {
                let f = za.by_index_raw(i)?;
                methods.insert(format!("{}", f.compression()));
                listing.entries.push(Entry {
                    path: norm(f.name()),
                    is_dir: f.is_dir(),
                    size: f.size(),
                    packed: Some(f.compressed_size()),
                    modified: f.last_modified().and_then(naive_from_zip),
                    crc: if f.is_dir() { None } else { Some(f.crc32()) },
                    encrypted: f.encrypted(),
                });
            }
            listing.method = methods.into_iter().collect::<Vec<_>>().join(", ");
        }
        Kind::SevenZ => {
            let pw = sevenz_rust::Password::from(password.unwrap_or(""));
            let r = sevenz_rust::SevenZReader::open(path, pw).map_err(|e| sevenz_err(e, password.is_some()))?;
            let a = r.archive();
            let streams = a.files.iter().filter(|f| f.has_stream).count();
            listing.solid = a.folders.len() < streams;
            listing.headers_encrypted = password.is_some()
                && sevenz_rust::SevenZReader::open(path, sevenz_rust::Password::empty()).is_err();
            listing.method = "LZMA2".into();
            for f in &a.files {
                listing.entries.push(Entry {
                    path: norm(&f.name),
                    is_dir: f.is_directory,
                    size: f.size,
                    packed: if f.compressed_size > 0 { Some(f.compressed_size) } else { None },
                    modified: if f.has_last_modified_date {
                        filetime_to_naive(f.last_modified_date.to_raw())
                    } else {
                        None
                    },
                    crc: if f.has_crc { Some(f.crc as u32) } else { None },
                    encrypted: password.is_some(),
                });
            }
        }
        Kind::Rar => {
            let pw = password.unwrap_or("").to_string();
            let arc = if password.is_some() {
                unrar::Archive::with_password(path, pw.as_bytes())
            } else {
                unrar::Archive::new(path)
            };
            let open = arc.open_for_listing().map_err(|e| rar_err(e, password.is_some()))?;
            listing.solid = open.is_solid();
            listing.headers_encrypted = open.has_encrypted_headers();
            listing.method = "RAR".into();
            for e in open {
                let h = e.map_err(|e| rar_err(e, password.is_some()))?;
                if h.is_split_before() {
                    continue;
                }
                listing.entries.push(Entry {
                    path: norm(&h.filename.to_string_lossy()),
                    is_dir: h.is_directory(),
                    size: h.unpacked_size,
                    packed: None,
                    modified: naive_from_dos(h.file_time),
                    crc: if h.is_directory() { None } else { Some(h.file_crc) },
                    encrypted: h.is_encrypted(),
                });
            }
        }
        Kind::Tar | Kind::TarGz => {
            let reader = open_tar_stream(path, kind)?;
            let mut ar = tar::Archive::new(reader);
            listing.method = if kind == Kind::Tar { "Store".into() } else { "Deflate (gzip)".into() };
            listing.solid = kind == Kind::TarGz;
            for e in ar.entries()? {
                let e = e?;
                let h = e.header();
                let p = e.path()?.to_string_lossy().to_string();
                let is_dir = h.entry_type().is_dir();
                if !(h.entry_type().is_file() || is_dir) {
                    continue;
                }
                listing.entries.push(Entry {
                    path: norm(&p),
                    is_dir,
                    size: e.size(),
                    packed: None,
                    modified: h.mtime().ok().and_then(|t| naive_from_unix(t as i64)),
                    crc: None,
                    encrypted: false,
                });
            }
        }
        Kind::Gz => {
            let mut f = File::open(path)?;
            let mut size = 0u64;
            if archive_size >= 4 {
                f.seek(SeekFrom::End(-4))?;
                let mut b = [0u8; 4];
                f.read_exact(&mut b)?;
                size = u32::from_le_bytes(b) as u64;
            }
            listing.method = "Deflate (gzip)".into();
            listing.entries.push(Entry {
                path: gz_inner_name(path),
                is_dir: false,
                size,
                packed: Some(archive_size),
                modified: fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(naive_from_system),
                crc: None,
                encrypted: false,
            });
        }
    }
    Ok(listing)
}

fn gz_inner_name(path: &Path) -> String {
    let n = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    n.strip_suffix(".gz").or_else(|| n.strip_suffix(".GZ")).unwrap_or(&n).to_string()
}

fn open_tar_stream(path: &Path, kind: Kind) -> Result<Box<dyn Read>, ArcError> {
    let f = BufReader::with_capacity(IO_BUF, File::open(path)?);
    Ok(if kind == Kind::TarGz {
        Box::new(flate2::read::MultiGzDecoder::new(f))
    } else {
        Box::new(f)
    })
}

// ---------------------------------------------------------------------------
// Extraction
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Overwrite {
    Ask,
    Always,
    Skip,
    Rename,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AskAnswer {
    Yes,
    YesAll,
    No,
    NoAll,
    Rename,
    Cancel,
}

pub type Asker = Box<dyn FnMut(&Path) -> AskAnswer + Send>;

pub struct OverwritePolicy {
    pub mode: Overwrite,
    pub asker: Option<Asker>,
}

impl OverwritePolicy {
    /// Decide where (and whether) to write a file that may already exist.
    fn resolve(&mut self, out: PathBuf) -> Result<Option<PathBuf>, ArcError> {
        if !out.exists() || out.is_dir() {
            return Ok(Some(out));
        }
        match self.mode {
            Overwrite::Always => Ok(Some(out)),
            Overwrite::Skip => Ok(None),
            Overwrite::Rename => Ok(Some(unique_name(&out))),
            Overwrite::Ask => {
                let answer = match self.asker.as_mut() {
                    Some(a) => a(&out),
                    None => AskAnswer::Yes,
                };
                match answer {
                    AskAnswer::Yes => Ok(Some(out)),
                    AskAnswer::YesAll => {
                        self.mode = Overwrite::Always;
                        Ok(Some(out))
                    }
                    AskAnswer::No => Ok(None),
                    AskAnswer::NoAll => {
                        self.mode = Overwrite::Skip;
                        Ok(None)
                    }
                    AskAnswer::Rename => Ok(Some(unique_name(&out))),
                    AskAnswer::Cancel => Err(ArcError::Cancelled),
                }
            }
        }
    }
}

pub fn unique_name(p: &Path) -> PathBuf {
    let parent = p.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    // Keep double extensions such as .tar.gz together.
    let (stem, ext) = match name.find('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.clone(), String::new()),
    };
    let mut i = 2;
    loop {
        let cand = parent.join(format!("{stem} ({i}){ext}"));
        if !cand.exists() {
            return cand;
        }
        i += 1;
    }
}

pub struct ExtractOptions {
    pub dest: PathBuf,
    /// Archive paths to extract (a folder selects its whole subtree). None = everything.
    pub selection: Option<Vec<String>>,
    /// Archive folder the selection was made in; removed from output paths.
    pub strip_prefix: String,
    pub keep_paths: bool,
    pub password: Option<String>,
}

#[derive(Default, Debug, Clone)]
pub struct Report {
    pub files: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub errors: Vec<String>,
    pub output: Option<PathBuf>,
}

fn is_selected(sel: &Option<Vec<String>>, path: &str) -> bool {
    match sel {
        None => true,
        Some(list) => list.iter().any(|s| {
            s.is_empty()
                || path == s
                || (path.len() > s.len() && path.starts_with(s.as_str()) && path.as_bytes()[s.len()] == b'/')
        }),
    }
}

/// Safe relative output path for an archive entry (no `..`, no drive letters).
fn out_rel(path: &str, strip: &str, keep_paths: bool) -> Option<PathBuf> {
    let p = if !strip.is_empty() && path.starts_with(strip) {
        path[strip.len()..].trim_start_matches('/')
    } else {
        path
    };
    let parts: Vec<&str> = p
        .split('/')
        .filter(|c| !c.is_empty() && *c != "." && *c != "..")
        .map(|c| c.trim_end_matches(':'))
        .filter(|c| !c.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let mut out = PathBuf::new();
    if keep_paths {
        for c in parts {
            out.push(sanitize_component(c));
        }
    } else {
        out.push(sanitize_component(parts.last().unwrap()));
    }
    if out.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(out)
}

fn sanitize_component(c: &str) -> String {
    c.chars()
        .map(|ch| {
            if matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\') || (ch as u32) < 32 {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

pub fn extract(path: &Path, opts: &ExtractOptions, policy: &mut OverwritePolicy, p: &Progress) -> Result<Report, ArcError> {
    let kind = detect(path).ok_or_else(|| ArcError::Msg(tr!("Formato di archivio non riconosciuto.", "Unrecognised archive format.").into()))?;
    fs::create_dir_all(&opts.dest)?;
    let mut report = Report { output: Some(opts.dest.clone()), ..Default::default() };
    let pw = opts.password.clone();
    match kind {
        Kind::Zip => extract_zip(path, opts, policy, p, &mut report)?,
        Kind::SevenZ => extract_7z(path, opts, policy, p, &mut report)?,
        Kind::Rar => {
            let listing = list(path, pw.as_deref())?;
            p.set_total(
                listing.entries.iter().filter(|e| is_selected(&opts.selection, &e.path)).map(|e| e.size).sum(),
            );
            let pwd = pw.clone().unwrap_or_default();
            let arc = if pw.is_some() {
                unrar::Archive::with_password(path, pwd.as_bytes())
            } else {
                unrar::Archive::new(path)
            };
            let mut open = arc.open_for_processing().map_err(|e| rar_err(e, pw.is_some()))?;
            loop {
                p.check()?;
                let Some(h) = open.read_header().map_err(|e| rar_err(e, pw.is_some()))? else { break };
                let e = h.entry();
                let name = norm(&e.filename.to_string_lossy());
                let size = e.unpacked_size;
                let mtime = naive_from_dos(e.file_time);
                let is_dir = e.is_directory();
                let is_file = e.is_file();
                let wanted = is_selected(&opts.selection, &name) && !e.is_split_before();
                let rel = if wanted { out_rel(&name, &opts.strip_prefix, opts.keep_paths) } else { None };
                open = match rel {
                    Some(rel) if is_dir => {
                        if opts.keep_paths {
                            fs::create_dir_all(opts.dest.join(rel))?;
                        }
                        h.skip().map_err(|e| rar_err(e, pw.is_some()))?
                    }
                    Some(rel) if is_file => {
                        p.set_current(&name);
                        match policy.resolve(opts.dest.join(rel))? {
                            Some(out) => {
                                if let Some(par) = out.parent() {
                                    fs::create_dir_all(par)?;
                                }
                                let next = h.extract_to(&out).map_err(|e| rar_err(e, pw.is_some()))?;
                                set_mtime(&out, mtime);
                                report.files += 1;
                                report.bytes += size;
                                p.add(size);
                                p.file_done();
                                next
                            }
                            None => {
                                report.skipped += 1;
                                p.add(size);
                                h.skip().map_err(|e| rar_err(e, pw.is_some()))?
                            }
                        }
                    }
                    _ => h.skip().map_err(|e| rar_err(e, pw.is_some()))?,
                };
            }
        }
        Kind::Tar | Kind::TarGz => {
            let listing = list(path, None)?;
            p.set_total(
                listing.entries.iter().filter(|e| is_selected(&opts.selection, &e.path)).map(|e| e.size).sum(),
            );
            let mut ar = tar::Archive::new(open_tar_stream(path, kind)?);
            for e in ar.entries()? {
                p.check()?;
                let mut e = e?;
                let name = norm(&e.path()?.to_string_lossy());
                let et = e.header().entry_type();
                if !(et.is_file() || et.is_dir()) || !is_selected(&opts.selection, &name) {
                    continue;
                }
                let Some(rel) = out_rel(&name, &opts.strip_prefix, opts.keep_paths) else { continue };
                if et.is_dir() {
                    if opts.keep_paths {
                        fs::create_dir_all(opts.dest.join(rel))?;
                    }
                    continue;
                }
                p.set_current(&name);
                let mtime = e.header().mtime().ok().and_then(|t| naive_from_unix(t as i64));
                let size = e.size();
                match policy.resolve(opts.dest.join(rel))? {
                    Some(out) => {
                        if let Some(par) = out.parent() {
                            fs::create_dir_all(par)?;
                        }
                        let mut w = ProgressWriter {
                            inner: BufWriter::with_capacity(IO_BUF, File::create(&out)?),
                            p: p.clone(),
                        };
                        io::copy(&mut e, &mut w)?;
                        w.flush()?;
                        drop(w);
                        set_mtime(&out, mtime);
                        report.files += 1;
                        report.bytes += size;
                        p.file_done();
                    }
                    None => {
                        report.skipped += 1;
                        p.add(size);
                    }
                }
            }
        }
        Kind::Gz => {
            let name = gz_inner_name(path);
            let listing = list(path, None)?;
            p.set_total(listing.entries[0].size);
            p.set_current(&name);
            if let Some(out) = policy.resolve(opts.dest.join(sanitize_component(&name)))? {
                let mut dec = flate2::read::MultiGzDecoder::new(BufReader::with_capacity(IO_BUF, File::open(path)?));
                let mut w = ProgressWriter { inner: BufWriter::with_capacity(IO_BUF, File::create(&out)?), p: p.clone() };
                report.bytes = io::copy(&mut dec, &mut w)?;
                w.flush()?;
                report.files = 1;
            }
        }
    }
    Ok(report)
}

fn extract_7z(
    path: &Path,
    opts: &ExtractOptions,
    policy: &mut OverwritePolicy,
    p: &Progress,
    report: &mut Report,
) -> Result<(), ArcError> {
    let pw = opts.password.clone();
    let password = sevenz_rust::Password::from(pw.as_deref().unwrap_or(""));
    let mut reader = sevenz_rust::SevenZReader::open(path, password).map_err(|e| sevenz_err(e, pw.is_some()))?;
    let total: u64 = reader
        .archive()
        .files
        .iter()
        .filter(|f| is_selected(&opts.selection, &norm(&f.name)))
        .map(|f| f.size)
        .sum();
    p.set_total(total);
    let mut first_err: Option<ArcError> = None;
    let res = reader.for_each_entries(|entry, r| {
        let name = norm(&entry.name);
        let wanted = is_selected(&opts.selection, &name);
        let target = if wanted { out_rel(&name, &opts.strip_prefix, opts.keep_paths) } else { None };
        match target {
            Some(rel) if entry.is_directory => {
                if opts.keep_paths {
                    let _ = fs::create_dir_all(opts.dest.join(rel));
                }
                Ok(true)
            }
            Some(rel) => {
                p.set_current(&name);
                let out = match policy.resolve(opts.dest.join(rel)) {
                    Ok(o) => o,
                    Err(e) => {
                        first_err = Some(e);
                        return Err(sevenz_rust::Error::io(cancelled_io()));
                    }
                };
                match out {
                    Some(out) => {
                        if let Some(par) = out.parent() {
                            fs::create_dir_all(par).map_err(sevenz_rust::Error::io)?;
                        }
                        let f = File::create(&out).map_err(sevenz_rust::Error::io)?;
                        let mut w = ProgressWriter { inner: BufWriter::with_capacity(IO_BUF, f), p: p.clone() };
                        io::copy(r, &mut w).map_err(sevenz_rust::Error::io)?;
                        w.flush().map_err(sevenz_rust::Error::io)?;
                        drop(w);
                        if entry.has_last_modified_date {
                            set_mtime(&out, filetime_to_naive(entry.last_modified_date.to_raw()));
                        }
                        report.files += 1;
                        report.bytes += entry.size;
                        p.file_done();
                    }
                    None => {
                        report.skipped += 1;
                        io::copy(r, &mut io::sink()).map_err(sevenz_rust::Error::io)?;
                        p.add(entry.size);
                    }
                }
                Ok(true)
            }
            None => {
                if entry.has_stream && entry.size > 0 {
                    io::copy(r, &mut io::sink()).map_err(sevenz_rust::Error::io)?;
                }
                Ok(true)
            }
        }
    });
    if let Some(e) = first_err {
        return Err(e);
    }
    res.map_err(|e| sevenz_err(e, pw.is_some()))
}

fn extract_zip(
    path: &Path,
    opts: &ExtractOptions,
    policy: &mut OverwritePolicy,
    p: &Progress,
    report: &mut Report,
) -> Result<(), ArcError> {
    let mut za = zip::ZipArchive::new(BufReader::new(File::open(path)?))?;
    // 1) Plan: decide every output path first (asking the person when needed),
    //    so the decompression itself can run on all CPU cores.
    struct Job {
        index: usize,
        out: PathBuf,
        size: u64,
        mtime: Option<NaiveDateTime>,
        encrypted: bool,
    }
    let mut jobs = Vec::new();
    for i in 0..za.len() {
        p.check()?;
        let f = za.by_index_raw(i)?;
        let name = norm(f.name());
        if !is_selected(&opts.selection, &name) {
            continue;
        }
        let Some(rel) = out_rel(&name, &opts.strip_prefix, opts.keep_paths) else { continue };
        if f.is_dir() {
            if opts.keep_paths {
                fs::create_dir_all(opts.dest.join(&rel))?;
            }
            continue;
        }
        let size = f.size();
        let mtime = f.last_modified().and_then(naive_from_zip);
        let encrypted = f.encrypted();
        drop(f);
        match policy.resolve(opts.dest.join(rel))? {
            Some(out) => jobs.push(Job { index: i, out, size, mtime, encrypted }),
            None => report.skipped += 1,
        }
    }
    if jobs.iter().any(|j| j.encrypted) && opts.password.is_none() {
        return Err(ArcError::NeedPassword);
    }
    p.set_total(jobs.iter().map(|j| j.size).sum());
    // 2) Decompress in parallel; each worker keeps its own handle on the archive.
    let pw = opts.password.clone();
    let results: Vec<Result<u64, ArcError>> = jobs
        .par_iter()
        .map_init(
            || File::open(path).ok().and_then(|f| zip::ZipArchive::new(BufReader::new(f)).ok()),
            |za, job| {
                let za = za.as_mut().ok_or_else(|| ArcError::Msg(tr!("Impossibile riaprire l'archivio.", "Couldn't reopen the archive.").into()))?;
                if p.is_cancelled() {
                    return Err(ArcError::Cancelled);
                }
                let mut f = match (&pw, job.encrypted) {
                    (Some(pw), true) => za.by_index_decrypt(job.index, pw.as_bytes())?,
                    _ => za.by_index(job.index)?,
                };
                p.set_current(f.name());
                if let Some(par) = job.out.parent() {
                    fs::create_dir_all(par)?;
                }
                let mut w = ProgressWriter {
                    inner: BufWriter::with_capacity(IO_BUF, File::create(&job.out)?),
                    p: p.clone(),
                };
                let n = io::copy(&mut f, &mut w).map_err(|e| {
                    let s = e.to_string();
                    if s.contains(CANCEL_MARK) {
                        ArcError::Cancelled
                    } else if job.encrypted {
                        ArcError::BadPassword
                    } else {
                        ArcError::Msg(format!("{}: {s}", job.out.display()))
                    }
                })?;
                w.flush()?;
                drop(w);
                set_mtime(&job.out, job.mtime);
                p.file_done();
                Ok(n)
            },
        )
        .collect();
    for r in results {
        match r {
            Ok(n) => {
                report.files += 1;
                report.bytes += n;
            }
            Err(ArcError::Msg(m)) => report.errors.push(m),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Testing
// ---------------------------------------------------------------------------

pub fn test(path: &Path, password: Option<&str>, p: &Progress) -> Result<Report, ArcError> {
    let kind = detect(path).ok_or_else(|| ArcError::Msg(tr!("Formato di archivio non riconosciuto.", "Unrecognised archive format.").into()))?;
    let listing = list(path, password)?;
    p.set_total(listing.total_size());
    let mut report = Report::default();
    match kind {
        Kind::Zip => {
            if listing.entries.iter().any(|e| e.encrypted) && password.is_none() {
                return Err(ArcError::NeedPassword);
            }
            let n = listing.entries.len();
            let results: Vec<Result<Option<(String, u64)>, ArcError>> = (0..n)
                .into_par_iter()
                .map_init(
                    || File::open(path).ok().and_then(|f| zip::ZipArchive::new(BufReader::new(f)).ok()),
                    |za, i| {
                        let za = za.as_mut().ok_or_else(|| ArcError::Msg(tr!("Impossibile riaprire l'archivio.", "Couldn't reopen the archive.").into()))?;
                        p.check()?;
                        let enc = za.by_index_raw(i)?.encrypted();
                        let mut f = match (password, enc) {
                            (Some(pw), true) => za.by_index_decrypt(i, pw.as_bytes())?,
                            _ => za.by_index(i)?,
                        };
                        if f.is_dir() {
                            return Ok(None);
                        }
                        let name = f.name().to_string();
                        p.set_current(&name);
                        let mut w = ProgressWriter { inner: io::sink(), p: p.clone() };
                        match io::copy(&mut f, &mut w) {
                            Ok(n) => {
                                p.file_done();
                                Ok(Some((String::new(), n)))
                            }
                            Err(e) if e.to_string().contains(CANCEL_MARK) => Err(ArcError::Cancelled),
                            Err(e) => Ok(Some((format!("{name}: {e}"), 0))),
                        }
                    },
                )
                .collect();
            for r in results {
                if let Some((err, n)) = r? {
                    if err.is_empty() {
                        report.files += 1;
                        report.bytes += n;
                    } else {
                        report.errors.push(err);
                    }
                }
            }
        }
        Kind::SevenZ => {
            let pw = sevenz_rust::Password::from(password.unwrap_or(""));
            let mut reader = sevenz_rust::SevenZReader::open(path, pw).map_err(|e| sevenz_err(e, password.is_some()))?;
            let mut errors = Vec::new();
            let res = reader.for_each_entries(|entry, r| {
                if entry.is_directory || !entry.has_stream {
                    return Ok(true);
                }
                p.set_current(&entry.name);
                let mut h = crc32fast::Hasher::new();
                let mut buf = vec![0u8; IO_BUF];
                loop {
                    if p.is_cancelled() {
                        return Err(sevenz_rust::Error::io(cancelled_io()));
                    }
                    let n = r.read(&mut buf).map_err(sevenz_rust::Error::io)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                    p.add(n as u64);
                }
                if entry.has_crc && h.finalize() != entry.crc as u32 {
                    errors.push(trf!("{}: errore CRC", "{}: CRC error", entry.name));
                } else {
                    report.files += 1;
                    report.bytes += entry.size;
                }
                p.file_done();
                Ok(true)
            });
            res.map_err(|e| sevenz_err(e, password.is_some()))?;
            report.errors = errors;
        }
        Kind::Rar => {
            let pwd = password.unwrap_or("").to_string();
            let arc = if password.is_some() {
                unrar::Archive::with_password(path, pwd.as_bytes())
            } else {
                unrar::Archive::new(path)
            };
            let mut open = arc.open_for_processing().map_err(|e| rar_err(e, password.is_some()))?;
            loop {
                p.check()?;
                let Some(h) = open.read_header().map_err(|e| rar_err(e, password.is_some()))? else { break };
                let name = h.entry().filename.to_string_lossy().to_string();
                let size = h.entry().unpacked_size;
                if h.entry().is_file() {
                    p.set_current(&name);
                    match h.test() {
                        Ok(next) => {
                            report.files += 1;
                            report.bytes += size;
                            p.add(size);
                            p.file_done();
                            open = next;
                        }
                        Err(e) => {
                            let e = rar_err(e, password.is_some());
                            if matches!(e, ArcError::BadPassword | ArcError::NeedPassword) {
                                return Err(e);
                            }
                            report.errors.push(format!("{name}: {e}"));
                            break;
                        }
                    }
                } else {
                    open = h.skip().map_err(|e| rar_err(e, password.is_some()))?;
                }
            }
        }
        Kind::Gz => {
            let mut dec = flate2::read::MultiGzDecoder::new(BufReader::new(File::open(path)?));
            let mut w = ProgressWriter { inner: io::sink(), p: p.clone() };
            match io::copy(&mut dec, &mut w) {
                Ok(n) => {
                    report.files = 1;
                    report.bytes = n;
                }
                Err(e) => report.errors.push(e.to_string()),
            }
        }
        Kind::Tar | Kind::TarGz => {
            let mut ar = tar::Archive::new(open_tar_stream(path, kind)?);
            for e in ar.entries()? {
                p.check()?;
                let mut e = match e {
                    Ok(e) => e,
                    Err(err) => {
                        report.errors.push(err.to_string());
                        break;
                    }
                };
                if !e.header().entry_type().is_file() {
                    continue;
                }
                let name = e.path().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                p.set_current(&name);
                let mut w = ProgressWriter { inner: io::sink(), p: p.clone() };
                match io::copy(&mut e, &mut w) {
                    Ok(n) => {
                        report.files += 1;
                        report.bytes += n;
                        p.file_done();
                    }
                    Err(err) => report.errors.push(format!("{name}: {err}")),
                }
            }
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// Creation
// ---------------------------------------------------------------------------

/// The six compression levels of the original (MECHANICS.md):
/// Memorizzazione, Più veloce, Veloce, Normale, Buono, Migliore.
pub const LEVEL_NAMES: [&str; 6] = ["Memorizzazione", "Più veloce", "Veloce", "Normale", "Buono", "Migliore"];
pub const LEVEL_NAMES_EN: [&str; 6] = ["Store", "Fastest", "Fast", "Normal", "Good", "Best"];

/// The name of a compression level (0-5) in the current language.
pub fn level_name(i: usize) -> &'static str {
    let i = i.min(5);
    if crate::i18n::en() { LEVEL_NAMES_EN[i] } else { LEVEL_NAMES[i] }
}
pub const DEFAULT_LEVEL: usize = 3;
pub const DEFAULT_DICT_MB: u64 = 32;
pub const DICT_CHOICES_MB: [u64; 11] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024];

const ZIP_LEVELS: [i64; 6] = [0, 1, 3, 6, 8, 9];
const LZMA_PRESETS: [u32; 6] = [0, 1, 3, 5, 7, 9];
const GZ_LEVELS: [u32; 6] = [0, 1, 3, 6, 8, 9];

/// Dictionary rule from the original (function 0x14015fc90): round down to a power of
/// two up to 4 GB, keep it between 1 MB and 64 GB, above 4 GB round down to whole GB.
pub fn normalize_dictionary(bytes: u64) -> u64 {
    const GB: u64 = 1 << 30;
    let mut d = bytes;
    if d <= 4 * GB && d != 0 && !d.is_power_of_two() {
        d = 1u64 << (63 - d.leading_zeros());
    }
    d = d.clamp(1 << 20, 64 * GB);
    if d > 4 * GB {
        d -= d % GB;
    }
    d
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreateOptions {
    pub kind: Kind,
    pub level: usize,
    pub dict_mb: u64,
    pub solid: bool,
    #[serde(skip)]
    pub password: Option<String>,
    pub encrypt_names: bool,
    pub delete_after: bool,
    pub test_after: bool,
    pub separate: bool,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            kind: Kind::Zip,
            level: DEFAULT_LEVEL,
            dict_mb: DEFAULT_DICT_MB,
            solid: false,
            password: None,
            encrypt_names: false,
            delete_after: false,
            test_after: false,
            separate: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub abs: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<NaiveDateTime>,
}

/// Expand files and folders into archive items named relative to their parent folder.
pub fn collect_items(sources: &[PathBuf], prefix: &str, exclude: Option<&Path>) -> Result<Vec<Item>, ArcError> {
    let mut items = Vec::new();
    let prefix = norm(prefix);
    let join = |rel: &str| if prefix.is_empty() { rel.to_string() } else { format!("{prefix}/{rel}") };
    let exclude = exclude.and_then(|e| e.canonicalize().ok());
    for src in sources {
        let base = src.parent().map(Path::to_path_buf).unwrap_or_default();
        for e in walkdir::WalkDir::new(src).follow_links(false) {
            let e = e.map_err(|e| ArcError::Msg(trf!("Impossibile leggere {}: {e}", "Couldn't read {}: {e}", src.display())))?;
            let abs = e.path().to_path_buf();
            if let Some(ex) = &exclude {
                if abs.canonicalize().ok().as_ref() == Some(ex) {
                    continue;
                }
            }
            let rel = abs.strip_prefix(&base).unwrap_or(&abs);
            let rel = norm(&rel.to_string_lossy());
            if rel.is_empty() {
                continue;
            }
            let meta = e.metadata().map_err(|e| ArcError::Msg(e.to_string()))?;
            if !(meta.is_file() || meta.is_dir()) {
                continue;
            }
            items.push(Item {
                abs,
                name: join(&rel),
                is_dir: meta.is_dir(),
                size: if meta.is_file() { meta.len() } else { 0 },
                mtime: meta.modified().ok().and_then(naive_from_system),
            });
        }
    }
    Ok(items)
}

fn temp_sibling(dest: &Path) -> PathBuf {
    let name = dest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "archivio".into());
    dest.with_file_name(format!(".{name}.openrar-{}.tmp", std::process::id()))
}

fn finish_temp(tmp: &Path, dest: &Path) -> Result<(), ArcError> {
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    fs::rename(tmp, dest)?;
    Ok(())
}

/// Create a new archive at `dest` (replacing it) from files and folders.
pub fn create(sources: &[PathBuf], dest: &Path, opts: &CreateOptions, p: &Progress) -> Result<Report, ArcError> {
    let items = collect_items(sources, "", Some(dest))?;
    if items.is_empty() {
        return Err(ArcError::Msg(tr!("Nessun file da archiviare.", "No files to archive.").into()));
    }
    p.set_total(items.iter().map(|i| i.size).sum());
    let tmp = temp_sibling(dest);
    match write_new(&items, &[], None, &tmp, opts, p) {
        Ok(()) => finish_temp(&tmp, dest)?,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    let mut report = Report {
        files: items.iter().filter(|i| !i.is_dir).count() as u64,
        bytes: items.iter().map(|i| i.size).sum(),
        output: Some(dest.to_path_buf()),
        ..Default::default()
    };
    after_write(dest, sources, opts, p, &mut report)?;
    Ok(report)
}

fn after_write(dest: &Path, sources: &[PathBuf], opts: &CreateOptions, p: &Progress, report: &mut Report) -> Result<(), ArcError> {
    if opts.test_after {
        p.done.store(0, Ordering::Relaxed);
        p.set_current(tr!("Verifica dell'archivio…", "Testing the archive…"));
        let t = test(dest, opts.password.as_deref(), p)?;
        report.errors.extend(t.errors);
    }
    if opts.delete_after && report.errors.is_empty() {
        for s in sources {
            if s.is_dir() {
                let _ = fs::remove_dir_all(s);
            } else {
                let _ = fs::remove_file(s);
            }
        }
    }
    Ok(())
}

/// Write a brand-new archive containing `items`, plus (for rewrites) entries kept
/// from `keep_from` whose names are in `keep`.
fn write_new(items: &[Item], keep: &[String], keep_from: Option<&Path>, out: &Path, opts: &CreateOptions, p: &Progress) -> Result<(), ArcError> {
    match opts.kind {
        Kind::Zip => write_zip(items, keep, keep_from, out, opts, p),
        Kind::SevenZ => write_7z(items, out, opts, p),
        Kind::Tar | Kind::TarGz => write_tar(items, keep, keep_from, out, opts, p),
        _ => Err(ArcError::Msg(trf!("OpenRar non può creare archivi {}.", "OpenRar can't create {} archives.", opts.kind.label()))),
    }
}

fn zip_options(opts: &CreateOptions, item: &Item) -> zip::write::SimpleFileOptions {
    let level = opts.level.min(5);
    let method = if level == 0 { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
    let mut o = zip::write::SimpleFileOptions::default()
        .compression_method(method)
        .last_modified_time(zip_time(item.mtime))
        .large_file(item.size >= 0xFFFF_0000);
    if level > 0 {
        o = o.compression_level(Some(ZIP_LEVELS[level]));
    }
    o
}

fn write_zip(items: &[Item], keep: &[String], keep_from: Option<&Path>, out: &Path, opts: &CreateOptions, p: &Progress) -> Result<(), ArcError> {
    let mut zw = zip::ZipWriter::new(BufWriter::with_capacity(IO_BUF, File::create(out)?));
    // Entries kept from the archive being rewritten are copied without recompressing.
    if let Some(src) = keep_from {
        let keep: std::collections::HashSet<&str> = keep.iter().map(String::as_str).collect();
        let mut za = zip::ZipArchive::new(BufReader::new(File::open(src)?))?;
        for i in 0..za.len() {
            p.check()?;
            let f = za.by_index_raw(i)?;
            if keep.contains(norm(f.name()).as_str()) {
                zw.raw_copy_file(f)?;
            }
        }
    }
    let password = opts.password.as_deref().filter(|s| !s.is_empty());
    if let Some(pw) = password {
        // Encrypted: stream one file after another (AES-256).
        for it in items {
            p.check()?;
            if it.is_dir {
                zw.add_directory(it.name.clone(), zip_options(opts, it))?;
                continue;
            }
            p.set_current(&it.name);
            let o = zip_options(opts, it).with_aes_encryption(zip::AesMode::Aes256, pw);
            zw.start_file(it.name.clone(), o)?;
            let mut r = ProgressReader { inner: BufReader::with_capacity(IO_BUF, File::open(&it.abs)?), p: p.clone() };
            io::copy(&mut r, &mut zw)?;
            p.file_done();
        }
    } else {
        // Not encrypted: compress small files on every CPU core in memory, in batches,
        // then copy the finished entries into the archive in order. Big files stream.
        const SMALL: u64 = 32 << 20;
        const BATCH_BYTES: u64 = 256 << 20;
        let mut i = 0;
        while i < items.len() {
            p.check()?;
            let it = &items[i];
            if it.is_dir {
                zw.add_directory(it.name.clone(), zip_options(opts, it))?;
                i += 1;
                continue;
            }
            if it.size > SMALL {
                p.set_current(&it.name);
                zw.start_file(it.name.clone(), zip_options(opts, it))?;
                let mut r = ProgressReader { inner: BufReader::with_capacity(IO_BUF, File::open(&it.abs)?), p: p.clone() };
                io::copy(&mut r, &mut zw)?;
                p.file_done();
                i += 1;
                continue;
            }
            let start = i;
            let mut bytes = 0;
            while i < items.len() && !items[i].is_dir && items[i].size <= SMALL && bytes < BATCH_BYTES && i - start < 2048 {
                bytes += items[i].size;
                i += 1;
            }
            let packed: Vec<Result<Vec<u8>, ArcError>> = items[start..i]
                .par_iter()
                .map(|it| {
                    if p.is_cancelled() {
                        return Err(ArcError::Cancelled);
                    }
                    p.set_current(&it.name);
                    let mut mem = zip::ZipWriter::new(io::Cursor::new(Vec::with_capacity(it.size as usize / 2 + 256)));
                    mem.start_file(it.name.clone(), zip_options(opts, it))?;
                    let mut r = ProgressReader { inner: BufReader::with_capacity(64 * 1024, File::open(&it.abs)?), p: p.clone() };
                    io::copy(&mut r, &mut mem)?;
                    p.file_done();
                    Ok(mem.finish()?.into_inner())
                })
                .collect();
            for bytes in packed {
                let bytes = bytes?;
                let mut one = zip::ZipArchive::new(io::Cursor::new(bytes))?;
                let f = one.by_index_raw(0)?;
                zw.raw_copy_file(f)?;
            }
        }
    }
    let mut w = zw.finish()?;
    w.flush()?;
    Ok(())
}

fn write_7z(items: &[Item], out: &Path, opts: &CreateOptions, p: &Progress) -> Result<(), ArcError> {
    use sevenz_rust::{SevenZArchiveEntry, SevenZMethod, SevenZMethodConfiguration, SevenZWriter};
    let mut sz = SevenZWriter::create(out).map_err(|e| sevenz_err(e, false))?;
    let level = opts.level.min(5);
    let mut methods: Vec<SevenZMethodConfiguration> = Vec::new();
    let password = opts.password.as_deref().filter(|s| !s.is_empty());
    if let Some(pw) = password {
        methods.push(sevenz_rust::AesEncoderOptions::new(sevenz_rust::Password::from(pw)).into());
    }
    if level == 0 {
        methods.push(SevenZMethod::COPY.into());
    } else {
        let mut lz = sevenz_rust::lzma::LZMA2Options::with_preset(LZMA_PRESETS[level]);
        lz.dict_size = normalize_dictionary(opts.dict_mb << 20).min(1536 << 20) as u32;
        methods.push(lz.into());
    }
    sz.set_content_methods(methods);
    sz.set_encrypt_header(password.is_some() && opts.encrypt_names);
    let to_err = |e: sevenz_rust::Error| sevenz_err(e, false);
    for it in items.iter().filter(|i| i.is_dir) {
        let e = SevenZArchiveEntry::from_path(&it.abs, it.name.clone());
        sz.push_archive_entry::<File>(e, None).map_err(to_err)?;
    }
    let files: Vec<&Item> = items.iter().filter(|i| !i.is_dir).collect();
    // Empty files carry no data stream; push them on their own.
    let (empty, full): (Vec<&Item>, Vec<&Item>) = files.into_iter().partition(|i| i.size == 0);
    for it in empty {
        let e = SevenZArchiveEntry::from_path(&it.abs, it.name.clone());
        sz.push_archive_entry::<File>(e, None).map_err(to_err)?;
        p.file_done();
    }
    if opts.solid && full.len() > 1 {
        let entries: Vec<SevenZArchiveEntry> =
            full.iter().map(|it| SevenZArchiveEntry::from_path(&it.abs, it.name.clone())).collect();
        let readers: Vec<sevenz_rust::SourceReader<LazyFile>> = full
            .iter()
            .map(|it| sevenz_rust::SourceReader::new(LazyFile { path: it.abs.clone(), file: None, p: p.clone() }))
            .collect();
        p.set_current(tr!("Compressione solida…", "Solid compression…"));
        sz.push_archive_entries(entries, sevenz_rust::SeqReader::new(readers)).map_err(to_err)?;
        p.files.fetch_add(full.len() as u64, Ordering::Relaxed);
    } else {
        for it in full {
            p.check()?;
            p.set_current(&it.name);
            let e = SevenZArchiveEntry::from_path(&it.abs, it.name.clone());
            let r = ProgressReader { inner: BufReader::with_capacity(IO_BUF, File::open(&it.abs)?), p: p.clone() };
            sz.push_archive_entry(e, Some(r)).map_err(to_err)?;
            p.file_done();
        }
    }
    sz.finish()?;
    Ok(())
}

fn write_tar(items: &[Item], keep: &[String], keep_from: Option<&Path>, out: &Path, opts: &CreateOptions, p: &Progress) -> Result<(), ArcError> {
    let file = BufWriter::with_capacity(IO_BUF, File::create(out)?);
    let w: Box<dyn Write> = if opts.kind == Kind::TarGz {
        let lvl = GZ_LEVELS[opts.level.min(5)];
        Box::new(flate2::write::GzEncoder::new(file, flate2::Compression::new(lvl)))
    } else {
        Box::new(file)
    };
    let mut b = tar::Builder::new(w);
    b.mode(tar::HeaderMode::Complete);
    if let Some(src) = keep_from {
        let keep: std::collections::HashSet<&str> = keep.iter().map(String::as_str).collect();
        let kind = detect(src).unwrap_or(Kind::Tar);
        let mut ar = tar::Archive::new(open_tar_stream(src, kind)?);
        for e in ar.entries()? {
            p.check()?;
            let mut e = e?;
            let name = norm(&e.path()?.to_string_lossy());
            if keep.contains(name.as_str()) {
                let mut h = e.header().clone();
                b.append(&mut h, &mut e)?;
            }
        }
    }
    for it in items {
        p.check()?;
        if it.is_dir {
            b.append_dir(&it.name, &it.abs)?;
            continue;
        }
        p.set_current(&it.name);
        let meta = fs::metadata(&it.abs)?;
        let mut h = tar::Header::new_gnu();
        h.set_metadata(&meta);
        let r = ProgressReader { inner: BufReader::with_capacity(IO_BUF, File::open(&it.abs)?), p: p.clone() };
        b.append_data(&mut h, &it.name, r)?;
        p.file_done();
    }
    let mut w = b.into_inner()?;
    w.flush()?;
    drop(w); // finishes the gzip stream
    Ok(())
}

// ---------------------------------------------------------------------------
// Modifying an existing archive (add / replace / delete)
// ---------------------------------------------------------------------------

/// Add files into an open archive (replacing entries with the same name), placing
/// them in the archive folder `into`.
pub fn add_to(archive: &Path, sources: &[PathBuf], into: &str, opts: &CreateOptions, p: &Progress) -> Result<Report, ArcError> {
    let kind = detect(archive).ok_or_else(|| ArcError::Msg(tr!("Formato di archivio non riconosciuto.", "Unrecognised archive format.").into()))?;
    if !kind.can_modify() {
        return Err(ArcError::Msg(trf!(
            "Gli archivi {} non si possono modificare. Usa «Converti» per trasformarlo in ZIP.", "{} archives can't be changed. Use “Convert” to turn it into a ZIP.",
            kind.label()
        )));
    }
    let items = collect_items(sources, into, Some(archive))?;
    let listing = list(archive, None)?;
    let new_names: std::collections::HashSet<&str> = items.iter().map(|i| i.name.as_str()).collect();
    let keep: Vec<String> = listing
        .entries
        .iter()
        .filter(|e| !new_names.contains(e.path.as_str()))
        .map(|e| e.path.clone())
        .collect();
    p.set_total(items.iter().map(|i| i.size).sum());
    let mut o = opts.clone();
    o.kind = kind;
    let tmp = temp_sibling(archive);
    match write_new(&items, &keep, Some(archive), &tmp, &o, p) {
        Ok(()) => finish_temp(&tmp, archive)?,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(Report {
        files: items.iter().filter(|i| !i.is_dir).count() as u64,
        bytes: items.iter().map(|i| i.size).sum(),
        output: Some(archive.to_path_buf()),
        ..Default::default()
    })
}

/// Delete entries (folders delete their subtree) from a ZIP or TAR archive.
pub fn delete(archive: &Path, paths: &[String], p: &Progress) -> Result<Report, ArcError> {
    let kind = detect(archive).ok_or_else(|| ArcError::Msg(tr!("Formato di archivio non riconosciuto.", "Unrecognised archive format.").into()))?;
    if !kind.can_modify() {
        return Err(ArcError::Msg(trf!(
            "Non si possono eliminare file da un archivio {}. Usa «Converti» per trasformarlo in ZIP.", "Files can't be deleted from a {} archive. Use “Convert” to turn it into a ZIP.",
            kind.label()
        )));
    }
    let listing = list(archive, None)?;
    let sel = Some(paths.to_vec());
    let keep: Vec<String> = listing
        .entries
        .iter()
        .filter(|e| !is_selected(&sel, &e.path))
        .map(|e| e.path.clone())
        .collect();
    let removed = listing.entries.len() - keep.len();
    let opts = CreateOptions { kind, ..Default::default() };
    let tmp = temp_sibling(archive);
    match write_new(&[], &keep, Some(archive), &tmp, &opts, p) {
        Ok(()) => finish_temp(&tmp, archive)?,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(Report { files: removed as u64, output: Some(archive.to_path_buf()), ..Default::default() })
}

/// Convert any readable archive into a new one in another format.
pub fn convert(src: &Path, password: Option<&str>, dest: &Path, opts: &CreateOptions, p: &Progress) -> Result<Report, ArcError> {
    let work = std::env::temp_dir().join(format!(
        "openrar-convert-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
    ));
    fs::create_dir_all(&work)?;
    let result = (|| {
        let eo = ExtractOptions {
            dest: work.clone(),
            selection: None,
            strip_prefix: String::new(),
            keep_paths: true,
            password: password.map(str::to_string),
        };
        let mut policy = OverwritePolicy { mode: Overwrite::Always, asker: None };
        extract(src, &eo, &mut policy, p)?;
        p.done.store(0, Ordering::Relaxed);
        let sources: Vec<PathBuf> = fs::read_dir(&work)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        create(&sources, dest, opts, p)
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

// ---------------------------------------------------------------------------
// Helpers for the window
// ---------------------------------------------------------------------------

/// Open a file or folder with the system's default program.
pub fn open_with_system(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").arg(path).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// Extract one entry to a private temporary folder and return its path (for «Visualizza»).
pub fn extract_for_view(archive: &Path, entry: &str, password: Option<&str>, p: &Progress) -> Result<PathBuf, ArcError> {
    let dir = std::env::temp_dir().join(format!("openrar-view-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let strip = entry.rsplit_once('/').map(|(a, _)| a.to_string()).unwrap_or_default();
    let eo = ExtractOptions {
        dest: dir.clone(),
        selection: Some(vec![entry.to_string()]),
        strip_prefix: strip,
        keep_paths: false,
        password: password.map(str::to_string),
    };
    let mut policy = OverwritePolicy { mode: Overwrite::Always, asker: None };
    extract(archive, &eo, &mut policy, p)?;
    let name = entry.rsplit('/').next().unwrap_or(entry);
    Ok(dir.join(sanitize_component(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_rule() {
        assert_eq!(normalize_dictionary(3 << 20), 2 << 20);
        assert_eq!(normalize_dictionary(100), 1 << 20);
        assert_eq!(normalize_dictionary(32 << 20), 32 << 20);
        assert_eq!(normalize_dictionary((5u64 << 30) + 12345), 5 << 30);
        assert_eq!(normalize_dictionary(100u64 << 30), 64 << 30);
    }

    #[test]
    fn safe_paths() {
        assert_eq!(out_rel("../../etc/passwd", "", true), Some(PathBuf::from("etc").join("passwd")));
        assert_eq!(out_rel("a/b/c.txt", "a", true), Some(PathBuf::from("b").join("c.txt")));
        assert_eq!(out_rel("a/b/c.txt", "", false), Some(PathBuf::from("c.txt")));
    }

    /// Set OPENRAR_TEST_RAR to a .rar file to check reading, testing, extracting and converting it.
    #[test]
    fn rar_when_available() {
        let Ok(rar) = std::env::var("OPENRAR_TEST_RAR") else { return };
        let rar = PathBuf::from(rar);
        assert_eq!(detect(&rar), Some(Kind::Rar));
        let l = list(&rar, None).unwrap();
        assert!(l.file_count() > 0);
        let t = test(&rar, None, &Progress::new()).unwrap();
        assert!(t.errors.is_empty(), "{:?}", t.errors);
        let out = std::env::temp_dir().join(format!("openrar-rar-{}", std::process::id()));
        let opts = ExtractOptions { dest: out.clone(), selection: None, strip_prefix: String::new(), keep_paths: true, password: None };
        let mut pol = OverwritePolicy { mode: Overwrite::Always, asker: None };
        let r = extract(&rar, &opts, &mut pol, &Progress::new()).unwrap();
        assert_eq!(r.files as usize, l.file_count());
        let zip = out.with_extension("zip");
        let c = convert(&rar, None, &zip, &CreateOptions::default(), &Progress::new()).unwrap();
        assert_eq!(c.files as usize, l.file_count());
        assert_eq!(list(&zip, None).unwrap().file_count(), l.file_count());
        let _ = fs::remove_dir_all(&out);
        let _ = fs::remove_file(&zip);
    }

    #[test]
    fn roundtrip_all_writers() {
        let base = std::env::temp_dir().join(format!("openrar-test-{}", std::process::id()));
        let src = base.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        for i in 0..20 {
            fs::write(src.join(format!("f{i}.txt")), format!("hello {i} ").repeat(500)).unwrap();
        }
        fs::write(src.join("sub").join("deep.bin"), vec![7u8; 100_000]).unwrap();
        fs::write(src.join("empty.txt"), b"").unwrap();
        for (kind, solid, pw) in [
            (Kind::Zip, false, None),
            (Kind::Zip, false, Some("segreto")),
            (Kind::SevenZ, true, None),
            (Kind::SevenZ, false, Some("segreto")),
            (Kind::Tar, false, None),
            (Kind::TarGz, false, None),
        ] {
            let dest = base.join(format!("out-{}-{}.{}", solid, pw.is_some(), kind.ext()));
            let opts = CreateOptions { kind, solid, password: pw.map(str::to_string), ..Default::default() };
            create(&[src.clone()], &dest, &opts, &Progress::new()).unwrap();
            let l = list(&dest, pw).unwrap();
            assert_eq!(l.file_count(), 22, "{kind:?}");
            let t = test(&dest, pw, &Progress::new()).unwrap();
            assert!(t.errors.is_empty(), "{kind:?} {:?}", t.errors);
            if pw.is_some() {
                assert!(matches!(test(&dest, Some("sbagliata"), &Progress::new()), Err(_)) || kind == Kind::Zip);
            }
            let out = base.join(format!("x-{}-{}-{}", kind.ext(), solid, pw.is_some()));
            let eo = ExtractOptions {
                dest: out.clone(),
                selection: None,
                strip_prefix: String::new(),
                keep_paths: true,
                password: pw.map(str::to_string),
            };
            let mut pol = OverwritePolicy { mode: Overwrite::Always, asker: None };
            extract(&dest, &eo, &mut pol, &Progress::new()).unwrap();
            assert_eq!(fs::read(out.join("src").join("sub").join("deep.bin")).unwrap().len(), 100_000);
            assert_eq!(fs::read_to_string(out.join("src").join("f3.txt")).unwrap(), "hello 3 ".repeat(500));
            if kind.can_modify() && pw.is_none() {
                delete(&dest, &["src/sub".to_string()], &Progress::new()).unwrap();
                assert_eq!(list(&dest, None).unwrap().file_count(), 21);
                add_to(&dest, &[src.join("f1.txt")], "src/new", &opts, &Progress::new()).unwrap();
                assert_eq!(list(&dest, None).unwrap().file_count(), 22);
            }
        }
        let _ = fs::remove_dir_all(&base);
    }
}
