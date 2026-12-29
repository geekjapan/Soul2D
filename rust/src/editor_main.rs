mod editor_agent;
mod editor_binding_values;
mod editor_depth;
mod editor_depth_draw;
mod editor_host;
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
mod editor_ui;
mod editor_viewport;
mod editor_windows;

use soul2d_core::caller::ToolProfile;
use soul2d_core::mcp_listener::{McpSettings, DEFAULT_HOST};
use soul2d_core::window_shell::WindowGeometry;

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

/// Exit status: 2 for wrong arguments, 1 for a refusal.
fn settings_cli(arguments: &[String]) -> i32 {
    match soul2d_core::settings::app_config_dir().and_then(|dir| editor_windows::settings_cli(&dir, arguments)) {
        Ok(answer) => { println!("{answer:#}"); 0 }
        Err(message) => {
            eprintln!("{message}");
            if message == editor_windows::SETTINGS_USAGE { 2 } else { 1 }
        }
    }
}

const USAGE: &str = "usage: soul2d-editor [--mcp] [--mcp-port <port> [--mcp-host <host>] [--no-auth]] [--tools core|all]
                     [--illustration-provider local-v1] [--agent-command <command>] [--agent-workdir <directory>]
                     [--open <path> | <path>]
       soul2d-editor --settings list | get KEY | set KEY VALUE | set KEY @FILE
       soul2d-editor --studio [--help | studio options]
       soul2d-editor --portrait-guide FILE.html
       soul2d-editor --portrait IMAGE.png GUIDE.json NEW_DIRECTORY [LAYER ...]
       soul2d-editor --version | --help

  --settings          read or write the stored settings without a window, while no editor is open
  --studio            run a VTuber Studio in the foreground; --studio --help lists its options
  --portrait-guide, --portrait
                      write the page that marks a portrait; build an avatar from the picture and that guide
  --mcp               serve MCP on stdin and stdout
  --mcp-port <port>   listen for MCP and HTTP clients during this run, whatever the settings say; 0 picks a free port
  --mcp-host <host>   bind address, default 127.0.0.1; a non-loopback host requires SOUL2D_MCP_BEARER
  --no-auth           serve a loopback host without a bearer token
  --tools core        list only the most used tools; every tool stays callable by name
  --illustration-provider local-v1
                      allow the built-in offline illustration provider during this run
  --agent-command, --agent-workdir
                      the coding agent of this run, in place of the stored settings
SOUL2D_MCP_BEARER, when set, is the bearer token of every HTTP request. Without it a random token is written to
mcp-<port>.token in the config directory, where njc finds it.";

fn information(option: &str) -> Option<&'static str> {
    match option {
        "--help" | "-h" => Some(USAGE),
        "--version" => Some(concat!("soul2d-editor ", env!("CARGO_PKG_VERSION"))),
        _ => None,
    }
}

#[derive(Debug, Default)]
struct Options {
    mcp: bool,
    open: Option<String>,
    launch: editor_host::Launch,
}

impl Options {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self { launch: editor_host::Launch { announce: true, ..Default::default() }, ..Default::default() };
        let (mut port, mut host, mut auth) = (None, None, true);
        let mut args = args;
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("missing value for {arg}"));
            match arg.as_str() {
                "--mcp" => options.mcp = true,
                "--mcp-port" => port = Some(value()?.parse::<u16>().map_err(|_| "--mcp-port must be 0..65535")?),
                "--mcp-host" => host = Some(value()?),
                "--no-auth" => auth = false,
                "--tools" => options.launch.tools = match value()?.as_str() {
                    "core" => ToolProfile::Core,
                    "all" => ToolProfile::All,
                    _ => return Err("--tools must be core or all".into()),
                },
                "--illustration-provider" => match value()?.as_str() {
                    "local-v1" => options.launch.local_illustration = true,
                    _ => return Err("expected provider local-v1".into()),
                },
                "--agent-command" => options.launch.agent_command = Some(value()?),
                "--agent-workdir" => options.launch.agent_workdir = Some(value()?),
                "--open" => options.open = Some(value()?),
                // A bare path is what file associations pass (`soul2d.exe "%1"`).
                path if !path.starts_with('-') => options.open = Some(path.to_owned()),
                _ => return Err(format!("unknown option: {arg}")),
            }
        }
        match port {
            Some(port) => options.launch.listen = Some(McpSettings {
                enabled: true, host: host.unwrap_or_else(|| DEFAULT_HOST.into()), port, auth }),
            None if host.is_some() || !auth => return Err("--mcp-host and --no-auth need --mcp-port".into()),
            None => {}
        }
        Ok(options)
    }
}

fn native_options(geometry: WindowGeometry) -> eframe::NativeOptions {
    let mut options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([geometry.width, geometry.height])
            .with_maximized(geometry.maximized)
            .with_title(soul2d_core::window_shell::APP_NAME),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    if geometry.is_default() {
        // eframe clamps to the monitor before this hook. Fit before first paint to avoid a Weston/Pixman resize crash.
        let limit = eframe::egui::Vec2::from(WindowGeometry::fit_limit());
        options.viewport = options.viewport.with_inner_size(limit);
        options.window_builder = Some(Box::new(move |viewport| {
            let screen = viewport.inner_size.unwrap_or(limit);
            viewport.with_inner_size(WindowGeometry::first_size((screen.x, screen.y)))
        }));
    }
    options
}

fn main() -> eframe::Result {
    soul2d_core::crashdump::install("soul2d-crashdump");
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
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--settings")) {
        let arguments: Vec<String> = std::env::args_os().skip(2).map(|text| text.to_string_lossy().into_owned()).collect();
        std::process::exit(settings_cli(&arguments));
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--studio")) {
        std::process::exit(soul2d_core::studio_host::run_cli(std::env::args_os().skip(2).collect()));
    }
    if let Some(text) = std::env::args_os().nth(1).as_deref().and_then(|arg| information(arg.to_str()?)) {
        println!("{text}");
        return Ok(());
    }
    let options = Options::parse(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("soul2d-editor: {error}\n{USAGE}");
        std::process::exit(2);
    });
    let Options { mcp, open, launch } = options;
    // The last window size comes from the settings file (D `WinW`, `WinH`, `WinMax`); reading it here must not
    // move a corrupt file aside, which is the editor's job at startup.
    eframe::run_native(
        soul2d_core::window_shell::APP_NAME,
        native_options(editor_ui::stored_window_geometry()),
        Box::new(move |cc| {
            let asked = launch.listen.is_some();
            let app = editor_ui::EditorApp::new(cc, open, mcp, launch);
            // The app has already said why on stderr.
            if asked && app.mcp_error().is_some() {
                std::process::exit(1);
            }
            app.end_on_signal();
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn fit_the_default_window_before_the_first_frame() {
        use eframe::egui::vec2;
        let geometry = WindowGeometry::load(&soul2d_core::settings::Settings::empty());
        for (screen, expected) in [
            (vec2(1280.0, 800.0), vec2(1088.0, 680.0)),
            (vec2(1920.0, 1080.0), vec2(1632.0, 918.0)),
            (vec2(2560.0, 1600.0), vec2(1920.0, 1200.0)),
        ] {
            let options = native_options(geometry);
            let size = options.viewport.inner_size.unwrap().min(screen);
            let viewport = options.window_builder.unwrap()(options.viewport.with_inner_size(size));
            assert_eq!(viewport.inner_size, Some(expected));
        }
        let saved = native_options(WindowGeometry { width: 900.0, height: 700.0, maximized: false });
        assert!(saved.window_builder.is_none());
        assert_eq!(saved.viewport.inner_size, Some(vec2(900.0, 700.0)));
    }

    #[test]
    fn help_names_every_command_and_option() {
        let help = information("--help").unwrap();
        assert_eq!(information("-h"), Some(help));
        assert!(information("--version").unwrap().ends_with(env!("CARGO_PKG_VERSION")));
        for name in ["--settings", "--studio", "--portrait-guide", "--portrait IMAGE", "--version", "--help", "--mcp-port",
            "--mcp-host", "--no-auth", "--tools", "--illustration-provider", "--agent-command", "--agent-workdir", "--open"] {
            assert!(help.contains(name), "{name}");
        }
        assert_eq!(information("face.inx"), None);
    }

    #[test]
    fn the_command_line_sets_up_the_hosts_of_this_run() {
        let options = parse(&["--mcp", "--mcp-port", "0", "--no-auth", "--tools", "core", "--agent-command", "agent acp", "face.inx"]).unwrap();
        assert!(options.mcp && options.open.as_deref() == Some("face.inx"));
        assert_eq!(options.launch.listen, Some(McpSettings { enabled: true, host: DEFAULT_HOST.into(), port: 0, auth: false }));
        assert_eq!(options.launch.tools, ToolProfile::Core);
        assert_eq!(options.launch.agent_command.as_deref(), Some("agent acp"));
        assert!(parse(&["--mcp-port", "8090"]).unwrap().launch.listen.unwrap().auth, "a token by default");
        assert!(parse(&["--open", "a.inx"]).unwrap().launch.listen.is_none(), "the settings decide");
        for wrong in [&["--mcp-port"][..], &["--mcp-port", "70000"], &["--no-auth"], &["--tools", "few"], &["--port", "1"]] {
            parse(wrong).unwrap_err();
        }
    }
}
