//! Explorer right-click menu (Windows) and gathering of multi-selection launches.
//!
//! Explorer starts one process per selected file for a classic menu entry, so every
//! process drops its path in a spool folder and the first one collects them all.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Gathers the paths of every OpenRar started for the same menu command.
/// Returns `None` when another process collects them (this one should exit).
pub fn gather(mode: &str, mine: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
    let dir = std::env::temp_dir().join(format!("openrar-spool-{mode}"));
    if std::fs::create_dir_all(&dir).is_err() {
        return Some(mine);
    }
    let me = dir.join(format!("{}.txt", std::process::id()));
    let text: Vec<String> = mine.iter().map(|p| p.to_string_lossy().to_string()).collect();
    if std::fs::write(&me, text.join("\n")).is_err() {
        return Some(mine);
    }
    let lock = dir.join("leader.lock");
    for _ in 0..2 {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(_) => return Some(collect(&dir, &lock)),
            Err(_) => {
                // A leader older than 10 s crashed: take over.
                let stale = std::fs::metadata(&lock)
                    .and_then(|m| m.modified())
                    .map(|t| t.elapsed().unwrap_or_default() > Duration::from_secs(10))
                    .unwrap_or(true);
                if !stale {
                    return None;
                }
                let _ = std::fs::remove_file(&lock);
            }
        }
    }
    let _ = std::fs::remove_file(&me);
    Some(mine)
}

fn collect(dir: &Path, lock: &Path) -> Vec<PathBuf> {
    // Wait until no new process has appeared for a moment (Explorer starts them one by one).
    let start = Instant::now();
    let mut last_count = 0;
    let mut quiet_since = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(100));
        let n = std::fs::read_dir(dir).map(|r| r.count()).unwrap_or(0);
        if n != last_count {
            last_count = n;
            quiet_since = Instant::now();
        } else if quiet_since.elapsed() > Duration::from_millis(500) {
            break;
        }
    }
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "txt") {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    out.extend(t.lines().filter(|l| !l.is_empty()).map(PathBuf::from));
                }
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let _ = std::fs::remove_file(lock);
    out.sort();
    out.dedup();
    out
}

#[cfg(windows)]
mod imp {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const EXTS: [&str; 6] = ["zip", "7z", "rar", "tar", "gz", "tgz"];

    fn verb(root: &RegKey, base: &str, id: &str, label: &str, exe: &str, args: &str) -> std::io::Result<()> {
        let (k, _) = root.create_subkey(format!(r"{base}\shell\{id}"))?;
        k.set_value("", &label)?;
        k.set_value("MUIVerb", &label)?;
        k.set_value("Icon", &format!("\"{exe}\",0"))?;
        let (c, _) = root.create_subkey(format!(r"{base}\shell\{id}\command"))?;
        c.set_value("", &format!("\"{exe}\" {args}"))?;
        Ok(())
    }

    /// Adds the menu entries for this user (no administrator rights needed).
    /// The names match the installer's, so the two never show twice.
    pub fn register() -> std::io::Result<()> {
        let exe = std::env::current_exe()?.to_string_lossy().to_string();
        let root = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Software\Classes")?.0;
        for base in ["*", "Directory"] {
            verb(&root, base, "openrar.add", tr!("Aggiungi ad archivio… (OpenRar)", "Add to archive… (OpenRar)"), &exe, "--add \"%1\"")?;
            verb(&root, base, "openrar.zip", tr!("Comprimi in ZIP (OpenRar)", "Compress to ZIP (OpenRar)"), &exe, "--zip \"%1\"")?;
        }
        for e in EXTS {
            let base = format!(r"SystemFileAssociations\.{e}");
            verb(&root, &base, "openrar.extract", tr!("Estrai qui (OpenRar)", "Extract here (OpenRar)"), &exe, "--extract-here \"%1\"")?;
            verb(&root, &base, "openrar.open", tr!("Apri con OpenRar", "Open with OpenRar"), &exe, "\"%1\"")?;
        }
        notify();
        Ok(())
    }

    pub fn unregister() -> std::io::Result<()> {
        let root = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(r"Software\Classes", winreg::enums::KEY_ALL_ACCESS)?;
        let mut keys: Vec<String> = Vec::new();
        for base in ["*", "Directory"] {
            keys.push(format!(r"{base}\shell\openrar.add"));
            keys.push(format!(r"{base}\shell\openrar.zip"));
        }
        for e in EXTS {
            keys.push(format!(r"SystemFileAssociations\.{e}\shell\openrar.extract"));
            keys.push(format!(r"SystemFileAssociations\.{e}\shell\openrar.open"));
        }
        for k in keys {
            let _ = root.delete_subkey_all(k);
        }
        notify();
        Ok(())
    }

    /// True when the entries exist and point at this copy of OpenRar.
    pub fn is_registered() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        let want = format!("\"{}\" --zip \"%1\"", exe.to_string_lossy());
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Classes\*\shell\openrar.zip\command")
            .and_then(|k| k.get_value::<String, _>(""))
            .map(|v| v == want)
            .unwrap_or(false)
    }

    fn notify() {
        #[link(name = "shell32")]
        extern "system" {
            fn SHChangeNotify(event: i32, flags: u32, a: *const core::ffi::c_void, b: *const core::ffi::c_void);
        }
        // SHCNE_ASSOCCHANGED, SHCNF_IDLIST
        unsafe { SHChangeNotify(0x0800_0000, 0, core::ptr::null(), core::ptr::null()) };
    }
}

#[cfg(windows)]
pub use imp::{is_registered, register, unregister};

#[cfg(not(windows))]
pub fn register() -> std::io::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn unregister() -> std::io::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn is_registered() -> bool {
    false
}
