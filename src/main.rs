#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]
//! OpenRar – a fast, modern archive manager.

#[macro_use]
mod i18n;
mod app;
mod archive;
mod shell;
mod theme;
mod tree;

use std::path::PathBuf;

fn usage() -> &'static str {
    "OpenRar\n\n\
     Usage: openrar [archive or folder]\n\
     \x20     openrar --extract-here <archive>\n\
     \x20     openrar --add <file...>\n\
     \x20     openrar --zip <file...>\n\
     \x20     openrar --lang <it|en>\n\
     \x20     openrar --screenshot <file.png>\n\
     \x20     openrar --write-icons <folder>\n"
}

fn main() {
    let mut start = app::Startup { open: None, add: Vec::new(), zip: Vec::new(), extract_here: Vec::new(), screenshot: None, lang: None };
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--screenshot") => start.screenshot = args.next().map(PathBuf::from),
            Some("--lang") => start.lang = args.next().map(|s| s.to_string_lossy().to_string()),
            Some("--extract-here") => start.extract_here.extend(args.by_ref().map(PathBuf::from)),
            Some("--add") => start.add.extend(args.by_ref().map(PathBuf::from)),
            Some("--zip") => start.zip.extend(args.by_ref().map(PathBuf::from)),
            Some("--write-icons") => {
                let dir = args.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("assets"));
                if let Err(e) = write_icons(&dir) {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
                return;
            }
            Some("-h") | Some("--help") => {
                print!("{}", usage());
                return;
            }
            _ => start.open = Some(PathBuf::from(a)),
        }
    }
    // Relative screenshot path: resolve against the working folder before the app changes it.
    if let Some(p) = &start.screenshot {
        if p.is_relative() {
            if let Ok(cwd) = std::env::current_dir() {
                start.screenshot = Some(cwd.join(p));
            }
        }
    }
    let shot = start.screenshot.is_some();

    // Explorer starts one OpenRar per selected item: the first one gathers them all.
    if !shot {
        for (mode, list) in [("add", &mut start.add), ("zip", &mut start.zip), ("extract", &mut start.extract_here)] {
            if !list.is_empty() {
                match shell::gather(mode, std::mem::take(list)) {
                    Some(all) => *list = all,
                    None => return,
                }
            }
        }
    }

    let icon = {
        let size = 128;
        egui::IconData { rgba: theme::logo_rgba(size), width: size, height: size }
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("OpenRar")
        .with_app_id("openrar")
        .with_inner_size([1180.0, 720.0])
        .with_min_inner_size([760.0, 460.0])
        .with_drag_and_drop(true)
        .with_icon(std::sync::Arc::new(icon));
    if shot {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, persist_window: !shot, ..Default::default() };
    #[cfg(target_os = "macos")]
    if shot {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    if let Err(e) = eframe::run_native("OpenRar", options, Box::new(move |cc| Ok(Box::new(app::OpenRarApp::new(cc, start))))) {
        eprintln!("OpenRar: {e}");
        std::process::exit(1);
    }
}

/// Writes icon.png (512 px) and icon.ico (16–256 px) for the installers.
fn write_icons(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let png = image::RgbaImage::from_raw(512, 512, theme::logo_rgba(512)).ok_or("logo")?;
    png.save(dir.join("icon.png")).map_err(|e| e.to_string())?;
    for s in [32u32, 128, 256] {
        let img = image::RgbaImage::from_raw(s, s, theme::logo_rgba(s)).ok_or("logo")?;
        let name = if s == 256 { "icon-256.png".to_string() } else { format!("{s}x{s}.png") };
        img.save(dir.join(name)).map_err(|e| e.to_string())?;
    }
    let mut frames = Vec::new();
    for s in [16u32, 24, 32, 48, 64, 128, 256] {
        let rgba = theme::logo_rgba(s);
        frames.push(image::codecs::ico::IcoFrame::as_png(&rgba, s, s, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?);
    }
    let f = std::fs::File::create(dir.join("icon.ico")).map_err(|e| e.to_string())?;
    image::codecs::ico::IcoEncoder::new(f).encode_images(&frames).map_err(|e| e.to_string())?;
    println!("Icons written to {}", dir.display());
    Ok(())
}
