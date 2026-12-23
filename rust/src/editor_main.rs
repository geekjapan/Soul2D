mod editor_agent;
mod editor_binding_values;
mod editor_depth;
mod editor_depth_draw;
mod editor_drafts;
mod editor_inspector;
mod editor_input_epoch;
mod editor_live2d_forms;
mod editor_live2d_objects;
mod editor_mesh_tools;
mod editor_motion3;
mod editor_motion_sync;
mod editor_number_input;
mod editor_part_split;
mod editor_physics_groups;
mod editor_psd_depth;
mod editor_sequence;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod scratch;
#[cfg(test)]
mod editor_test_support;
mod editor_shell;
mod editor_stdio;
mod editor_studio;
mod editor_ui;
mod editor_viewport;
mod editor_windows;

fn portrait_cli(command: &str, paths: &[std::path::PathBuf]) -> Result<(), String> {
    match (command, paths) {
        ("--portrait-guide", [path]) => {
            use std::io::Write;
            std::fs::OpenOptions::new().write(true).create_new(true).open(path)
                .and_then(|mut file| file.write_all(include_bytes!("../../tools/studio/portrait-guide.html")))
                .map_err(|e| format!("Choose a new HTML file. {e}"))?;
            println!("Open {} in your browser to mark a portrait.", path.display());
        }
        ("--portrait", [source, guide, output, layers @ ..]) => {
            let names = layers.iter().map(|p| p.to_str().map(str::to_owned).ok_or("Use UTF-8 layer names"))
                .collect::<Result<Vec<_>, _>>()?;
            println!("{}", soul2d_core::portrait::generate_with_plates(source, guide, output, &names)?);
        }
        _ => return Err("Use --portrait-guide FILE.html or --portrait IMAGE.png GUIDE.json NEW_DIRECTORY [LAYER ...]".into()),
    }
    Ok(())
}

fn main() -> eframe::Result {
    if let Some(command) = std::env::args_os().nth(1).as_deref().and_then(|s| s.to_str()) {
        if matches!(command, "--portrait-guide" | "--portrait") {
            let paths: Vec<_> = std::env::args_os().skip(2).map(std::path::PathBuf::from).collect();
            if let Err(message) = portrait_cli(command, &paths) {
                eprintln!("{message}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--studio")) {
        let code = editor_studio::run(std::env::args_os().skip(2).collect()).unwrap_or_else(|error| {
            eprintln!("VTuber Studio requires Python 3 and the sibling soul2d-core binary. {error}");
            1
        });
        std::process::exit(code);
    }
    soul2d_core::crashdump::install("soul2d-crashdump");
    let mut mcp = false;
    let mut open: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mcp" => mcp = true,
            "--open" => {
                let Some(path) = args.next() else {
                    eprintln!("usage: soul2d-editor [--mcp] [--open <path>]");
                    std::process::exit(2);
                };
                open = Some(path);
            }
            // A bare path is what file associations pass (`soul2d.exe "%1"`).
            path if !path.starts_with('-') => open = Some(path.to_owned()),
            _ => {
                eprintln!("usage: soul2d-editor [--mcp] [--open <path> | <path>]");
                std::process::exit(2);
            }
        }
    }
    // The last window size comes from the settings file (D `WinW`, `WinH`, `WinMax`); reading it here must not
    // move a corrupt file aside, which is the editor's job at startup.
    let geometry = editor_ui::stored_window_geometry();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([geometry.width, geometry.height])
            .with_maximized(geometry.maximized)
            .with_title(soul2d_core::window_shell::APP_NAME),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        soul2d_core::window_shell::APP_NAME,
        options,
        Box::new(move |cc| {
            Ok(Box::new(editor_ui::EditorApp::new(cc, open, mcp)))
        }),
    )
}
