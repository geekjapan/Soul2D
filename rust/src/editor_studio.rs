//! Start the isolated Studio host with the web application shipped in this editor.
//! Only the selected saved path crosses the boundary. The host monitors stdin for editor shutdown.
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

const BOOT: &str = r#"
import json, os, sys, types
payload = bytearray()
while b"\n" not in payload:
    chunk = os.read(0, 65536)
    if not chunk:
        sys.exit(1)
    payload.extend(chunk)
line, _, initial = payload.partition(b"\n")
files = json.loads(line)
for name in ("signals", "takes", "recording", "broadcast", "control"):
    module = sys.modules[name] = types.ModuleType(name)
    exec(compile(files.pop(name+".py"), name+".py", "exec"), module.__dict__)
exec(compile(files.pop("host.py"), "host.py", "exec"))
sender = files.pop("publish.py")
main({k:v.encode() for k,v in files.items()}, managed=True, sender=sender, initial=bytes(initial))
"#;

fn launch(args: &[OsString], interactive: bool) -> io::Result<Child> {
    let core = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "soul2d-core.exe"
    } else {
        "soul2d-core"
    });
    if !core.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Build soul2d-core alongside the editor",
        ));
    }
    let python = if cfg!(windows) {
        "python.exe"
    } else {
        "python3"
    };
    let mut child = Command::new(python)
        .args(["-I", "-c", BOOT])
        .arg("--core")
        .arg(core)
        .args(args)
        .stdout(if interactive {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .stdin(Stdio::piped())
        .spawn()?;
    let files = serde_json::json!({
        "signals.py": include_str!("../../tools/studio/signals.py"),
        "control.py": include_str!("../../tools/studio/control.py"),
        "takes.py": include_str!("../../tools/studio/takes.py"),
        "recording.py": include_str!("../../tools/studio/recording.py"),
        "broadcast.py": include_str!("../../tools/studio/broadcast.py"),
        "publish.py": include_str!("../../tools/studio/publish.py"),
        "host.py": include_str!("../../tools/studio/host.py"),
        "index.html": include_str!("../../tools/studio/index.html"),
        "studio.css": include_str!("../../tools/studio/studio.css"),
        "desk.js": include_str!("../../tools/studio/desk.js"),
        "motion.js": include_str!("../../tools/studio/motion.js"),
        "visemes.js": include_str!("../../tools/studio/visemes.js"),
        "hands.js": include_str!("../../tools/studio/hands.js"),
        "wardrobe.js": include_str!("../../tools/studio/wardrobe.js"),
        "wardrobe_ui.js": include_str!("../../tools/studio/wardrobe_ui.js"),
        "peer.js": include_str!("../../tools/studio/peer.js"),
        "remote_motion.js": include_str!("../../tools/studio/remote_motion.js"),
        "guest.js": include_str!("../../tools/studio/guest.js"),
        "performance.js": include_str!("../../tools/studio/performance.js"),
        "performance_ui.js": include_str!("../../tools/studio/performance_ui.js"),
        "stage.js": include_str!("../../tools/studio/stage.js"),
        "vision.js": include_str!("../../tools/studio/vision.js"),
        "camera.js": include_str!("../../tools/studio/camera.js"),
        "audio.js": include_str!("../../tools/studio/audio.js"),
        "media.js": include_str!("../../tools/studio/media.js"),
        "webm.js": include_str!("../../tools/studio/webm.js"),
        "live.js": include_str!("../../tools/studio/live.js"),
    });
    if let Err(error) = writeln!(child.stdin.as_mut().unwrap(), "{files}") {
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

pub fn run(args: Vec<OsString>) -> io::Result<i32> {
    let mut child = launch(&args, true)?;
    // The pipe doubles as the lifetime signal. Only a stdio MCP launch forwards input.
    let mut guard = child.stdin.take();
    if args.iter().any(|arg| arg == "--mcp") {
        let mut input = guard.take().unwrap();
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut input);
        });
    }
    Ok(child.wait()?.code().unwrap_or(1))
}

#[derive(Default)]
pub struct Studio(Option<Child>);

impl Studio {
    pub fn running(&mut self) -> bool {
        if let Some(child) = &mut self.0 {
            if matches!(child.try_wait(), Ok(None)) {
                return true;
            }
            self.0 = None;
        }
        false
    }

    pub fn start(&mut self, model: &Path) -> io::Result<()> {
        let mut args = Vec::new();
        if let Some(assets) = std::env::var_os("SOUL2D_STUDIO_ASSETS") {
            args.push("--assets".into());
            args.push(assets);
        }
        args.push(model.canonicalize()?.into_os_string());
        self.0 = Some(launch(&args, false)?);
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.0.take() {
            drop(child.stdin.take());
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.stop();
    }
}
