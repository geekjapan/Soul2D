//! `soul2d-core convert|render|export|validate`: one job on a fresh session, then exit.
//!
//! Each job is a fixed sequence of session operations. Its output is made in a private folder beside OUT and moved
//! to OUT when it is complete, so a refusal, a failed encoder or Ctrl-C leaves nothing behind.

use crate::{export, mcp, model_import, normalize_target_path, Session};
use serde_json::{json, Map, Value};
use std::fs::{self, File};
use std::io::{ErrorKind, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub const COMMANDS: [&str; 4] = ["convert", "render", "export", "validate"];

pub const USAGE: &str = "usage: soul2d-core convert IN OUT [--overwrite] [--model FILE]
                           [--units-per-metre N] [--acknowledge-rights] [--iki-prefer-keys] [--report]
       soul2d-core render IN OUT.png [--width N] [--height N] [--value NAME=N[,N]]...
                          [--animation NAME [--frame N]] [--overwrite] [--model FILE]
       soul2d-core export IN OUT.(mp4|webm|mov|gif)|FOLDER/ [--animation NAME] [--fps N]
                          [--width N] [--height N] [--audio FILE] [--overwrite] [--model FILE]
                          [--report]
       soul2d-core validate IN [--model FILE] [--report]

  --overwrite           replace OUT; of a FOLDER, its frame-N.png files
  --model FILE          the .cmo3 or .model3.json of a .can3; default: the file it names, in the same folder
  --units-per-metre N   canvas units in one metre of a .gltf or .glb, default 1000
  --acknowledge-rights  write a .gltf or .glb although the model carries rights data
  --iki-prefer-keys     omit Iki springs and complete chains that override keyed motion outputs
  --width, --height     default 1024; for export, the size of the model's camera when it has one, and always even
  --value NAME=N[,N]    a parameter by name, UUID or Live2D id
  --report              add to the result all that the import and the conversion say, not only the warnings
";

/// What `convert` reads and writes.
const PAIRS: &[(&[&str], &[&str])] = &[
    (&["inx", "inp", "iki"], &["inx", "inp", "iki", "gltf", "glb"]),
    (&["psd", "kra", "model3.json", "folder"], &["inx", "inp", "gltf", "glb"]),
    (&["cmo3"], &["inx", "inp", "gltf", "glb", "cmo3"]),
    (&["can3"], &["inx", "inp", "gltf", "glb"]),
];
const DEFAULT_SIZE: u32 = 1024;
const POLL: Duration = Duration::from_millis(50);

/// Why a job did not finish, and with it the exit status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Exit 2.
    Usage(String),
    /// Exit 1.
    Refused(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Refused(message)
    }
}

/// Runs `args`, whose first word is one of [`COMMANDS`]. The result goes to stdout, `progress` is stderr.
pub fn run(session: &mut Session, args: &[String], progress: &mut dyn Write) -> Result<Value, Failure> {
    let (command, rest) = args.split_first().map_or(("", args), |(command, rest)| (command.as_str(), rest));
    match command {
        "convert" => convert(session, &Args::parse(rest, 2, &["--overwrite", "--acknowledge-rights", "--iki-prefer-keys", "--report"],
            &["--model", "--units-per-metre"])?, progress),
        "render" => render(session, &Args::parse(rest, 2, &["--overwrite"],
            &["--width", "--height", "--value", "--animation", "--frame", "--model"])?, progress),
        "export" => export_clip(session, &Args::parse(rest, 2, &["--overwrite", "--report"],
            &["--animation", "--fps", "--width", "--height", "--audio", "--model"])?, progress),
        "validate" => validate(session, &Args::parse(rest, 1, &["--report"], &["--model"])?, progress),
        _ => Err(usage(format!("expected one of {}", COMMANDS.join(", ")))),
    }
}

fn usage(message: String) -> Failure {
    Failure::Usage(format!("{message}\n{USAGE}"))
}

// ------------------------------------------------------------------------------------------- arguments

struct Args<'a> {
    files: Vec<&'a str>,
    options: Vec<(&'a str, &'a str)>,
}

impl<'a> Args<'a> {
    fn parse(args: &'a [String], files: usize, flags: &[&str], valued: &[&str]) -> Result<Self, Failure> {
        let mut parsed = Self { files: Vec::new(), options: Vec::new() };
        let mut iter = args.iter().map(String::as_str);
        while let Some(arg) = iter.next() {
            if !arg.starts_with('-') {
                parsed.files.push(arg);
                continue;
            }
            let value = if flags.contains(&arg) {
                ""
            } else if valued.contains(&arg) {
                iter.next().ok_or_else(|| usage(format!("missing value for {arg}")))?
            } else {
                return Err(usage(format!("unknown option: {arg}")));
            };
            if arg != "--value" && parsed.has(arg) {
                return Err(usage(format!("{arg} is given twice")));
            }
            parsed.options.push((arg, value));
        }
        if parsed.files.len() != files || parsed.files.contains(&"") {
            return Err(usage(format!("expected {}", if files == 1 { "IN" } else { "IN and OUT" })));
        }
        Ok(parsed)
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        self.options.iter().find(|(option, _)| *option == name).map(|(_, value)| *value)
    }

    fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    fn positive(&self, name: &str) -> Result<Option<u32>, Failure> {
        self.get(name).map(|text| text.parse().ok().filter(|number| *number > 0)
            .ok_or_else(|| usage(format!("{name} must be a positive integer")))).transpose()
    }

    /// IN and its kind. `--model` belongs to a .can3 only.
    fn input(&self) -> Result<(&'a str, &'static str), Failure> {
        let path = self.files[0];
        let kind = input_kind(path).ok_or_else(|| usage(format!("cannot read {path}: IN is one of {}", inputs())))?;
        if self.has("--model") && kind != "can3" {
            return Err(usage("--model is for a .can3".into()));
        }
        Ok((path, kind))
    }
}

fn input_kind(path: &str) -> Option<&'static str> {
    let name = path.to_ascii_lowercase();
    if Path::new(path).is_dir() {
        return Some("folder");
    }
    PAIRS.iter().flat_map(|(from, _)| *from).copied()
        .find(|kind| *kind != "folder" && name.ends_with(&format!(".{kind}")))
}

fn shown(kinds: &[&str]) -> String {
    let name = |kind: &&str| if *kind == "folder" { "a folder of images".into() } else { format!(".{kind}") };
    kinds.iter().map(name).collect::<Vec<_>>().join(", ")
}

fn inputs() -> String {
    PAIRS.iter().map(|(from, _)| shown(from)).collect::<Vec<_>>().join(", ")
}

fn extension(path: &str) -> String {
    Path::new(path).extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------- output

/// Set by Ctrl-C, SIGTERM and a closed terminal.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn interrupt(_signal: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

/// The private folder an output is made in, on the file system of OUT. It goes away with the job.
struct Stage {
    dir: PathBuf,
    /// Held while files move to OUT, so an interrupt cannot fall between two of them. True once they are there, when
    /// it is too late to cancel.
    done: Arc<Mutex<bool>>,
}

impl Stage {
    fn within(folder: &Path) -> Result<Self, String> {
        #[cfg(unix)]
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            let handler = interrupt as extern "C" fn(libc::c_int);
            // SAFETY: the handler only stores to an atomic. A signal the parent told us to ignore stays ignored.
            unsafe {
                if libc::signal(signal, handler as libc::sighandler_t) == libc::SIG_IGN {
                    libc::signal(signal, libc::SIG_IGN);
                }
            }
        }
        let dir = (0..1000).map(|number| folder.join(format!(".soul2d-{}-{number}.tmp", std::process::id())))
            .find_map(|dir| match fs::create_dir(&dir) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => None,
                made => Some(made.map(|()| dir)),
            })
            .unwrap_or_else(|| Err(ErrorKind::AlreadyExists.into()))
            .map_err(|error| format!("cannot write in {}: {error}", folder.display()))?;
        let stage = Self { dir, done: Arc::default() };
        let (dir, done) = (stage.dir.clone(), Arc::clone(&stage.done));
        // The operations of a job do not return for an interrupt, so it is served from here.
        thread::spawn(move || loop {
            thread::sleep(POLL);
            let done = done.lock().unwrap_or_else(PoisonError::into_inner);
            if *done {
                return;
            }
            if INTERRUPTED.load(Ordering::Relaxed) {
                // The job is still writing files by name. Under another name the folder gets no new ones.
                let gone = dir.with_extension("gone");
                let folder = if fs::rename(&dir, &gone).is_ok() { &gone } else { &dir };
                // A file it was just creating can still appear while the others are removed.
                for _ in 0..50 {
                    if fs::remove_dir_all(folder).is_ok() || !folder.exists() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                eprintln!("soul2d-core: cancelled");
                std::process::exit(1);
            }
        });
        Ok(stage)
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// Moves the finished file `made` to `out`.
    fn publish(&self, made: &str, out: &Path, overwrite: bool) -> Result<(), String> {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        claim_and_move(Path::new(made), out, overwrite)?;
        *done = true;
        Ok(())
    }

    /// Moves the frames `made` into `folder` and removes the frames it held. All of it happens, or nothing.
    fn publish_frames(&self, made: &[PathBuf], folder: &Path, overwrite: bool) -> Result<(), String> {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let created = !folder.exists();
        if created {
            fs::create_dir(folder).map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
        }
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let result = (|| {
            for old in frames_in(folder)? {
                if !overwrite {
                    return Err(exists(&old));
                }
                let aside = self.dir.join(format!("old-{}", moved.len()));
                fs::rename(&old, &aside).map_err(|error| format!("cannot replace {}: {error}", old.display()))?;
                moved.push((old, aside));
            }
            for from in made {
                let to = folder.join(from.file_name().ok_or("a frame has no name")?);
                claim_and_move(from, &to, false)?;
                moved.push((from.clone(), to));
            }
            Ok(())
        })();
        if result.is_err() {
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            if created {
                let _ = fs::remove_dir(folder);
            }
        }
        *done = result.is_ok();
        result
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) = true;
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Without `overwrite` the name is taken first, with an empty file, because a rename replaces what is there.
fn claim_and_move(from: &Path, to: &Path, overwrite: bool) -> Result<(), String> {
    let failed = |error: std::io::Error| match error.kind() {
        ErrorKind::AlreadyExists => exists(to),
        _ => format!("cannot write {}: {error}", to.display()),
    };
    if !overwrite {
        File::create_new(to).map_err(failed)?;
    }
    fs::rename(from, to).map_err(|error| {
        if !overwrite {
            let _ = fs::remove_file(to);
        }
        failed(error)
    })
}

fn exists(path: &Path) -> String {
    format!("{} already exists; pass --overwrite to replace it", path.display())
}

/// The `frame-N.png` files in `folder`.
fn frames_in(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let is_frame = |path: &PathBuf| path.file_name().and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("frame-")?.strip_suffix(".png"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
    let entries = fs::read_dir(folder).map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    Ok(entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(is_frame).collect())
}

/// The file OUT names, checked before the work starts. `sources` are the files the job reads.
fn output_file(out: &str, overwrite: bool, sources: &[Option<&str>]) -> Result<PathBuf, String> {
    if out.ends_with(['/', std::path::MAIN_SEPARATOR]) {
        return Err(format!("{out} must name a file"));
    }
    let target = normalize_target_path(Path::new(out))?;
    // Of a folder the job reads every image.
    let is_read = |source: &&str| fs::canonicalize(source).is_ok_and(|source| source == target
        || target.parent() == Some(source.as_path()) && target.exists() && model_import::image_extension(&target).is_some());
    if sources.iter().flatten().any(is_read) {
        return Err(format!("{out} is a file this job reads; choose another name"));
    }
    if target.is_dir() {
        return Err(format!("{out} is a folder"));
    }
    if !overwrite && target.exists() {
        return Err(exists(Path::new(out)));
    }
    Ok(target)
}

fn parent(target: &Path) -> &Path {
    target.parent().unwrap_or(Path::new("."))
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

// ----------------------------------------------------------------------------------------------- input

fn call(session: &mut Session, request: Value) -> Result<Value, String> {
    let mut response = session.handle_request(&request);
    if response["succeeded"] == true {
        return Ok(response["result"].take());
    }
    Err(response["message"].as_str().unwrap_or("request failed").to_owned())
}

/// Opens or imports IN. What the import says about itself goes to `report` under the operation's name.
fn open(
    session: &mut Session, path: &str, kind: &str, model: Option<&str>, report: &mut Map<String, Value>,
    progress: &mut dyn Write,
) -> Result<(), String> {
    let _ = writeln!(progress, "opening {path}");
    let op = match kind {
        "psd" => "import.psd",
        "kra" => "import.kra",
        "iki" => "import.iki",
        "model3.json" => "import.model3",
        "folder" => "import.folder",
        _ => "open",
    };
    let mut opened = call(session, json!({"op": op, "path": path}))?;
    if op != "open" {
        report.insert(op.into(), opened["imported"].take());
        return Ok(());
    }
    let found = session.document.format().trim_start_matches("live2d.");
    if found != kind && (found, kind) != ("inx", "inp") {
        return Err(format!("{path} is a .{found} file, not a .{kind}"));
    }
    if kind == "can3" {
        let attached = match model {
            Some(model) => Some(PathBuf::from(model)),
            // Cubism stores the path on the author's computer.
            None => opened["model"]["resources"][0]["sourceFile"].as_str()
                .and_then(|source| source.rsplit(['/', '\\']).next()).filter(|name| !name.is_empty())
                .map(|name| Path::new(path).with_file_name(name)).filter(|model| model.is_file()),
        };
        if let Some(attached) = attached {
            let attached = attached.to_string_lossy();
            let mut reply = call(session, json!({"op": "live2d.model.attach", "path": attached}))
                .map_err(|error| format!("{attached}: {error}"))?;
            report.insert("live2d.model.attach".into(), json!({"path": attached, "warnings": reply["warnings"].take()}));
        }
    }
    Ok(())
}

fn need_model(session: &Session) -> Result<(), String> {
    if session.document.is_animation() && session.native_playback.model.is_none() {
        let named = session.document.model["resources"][0]["sourceFile"].as_str().unwrap_or("a model");
        return Err(format!("a .can3 holds no model: put {named} in its folder or pass --model FILE"));
    }
    Ok(())
}

/// Turns an open Live2D document into an INX file in the stage.
fn live2d_to_inx(session: &mut Session, stage: &Stage, report: &mut Map<String, Value>) -> Result<String, String> {
    need_model(session)?;
    let made = stage.path("model.inx");
    let mut losses = call(session, json!({"op": "live2d.convert.inx", "path": made}))?;
    if let Some(losses) = losses.as_object_mut() {
        losses.remove("path");
    }
    report.insert("live2d.convert.inx".into(), losses);
    Ok(made)
}

// ------------------------------------------------------------------------------------------------ jobs

fn convert(session: &mut Session, args: &Args, progress: &mut dyn Write) -> Result<Value, Failure> {
    let (input, out) = (args.files[0], args.files[1]);
    let (kind, to) = (input_kind(input), extension(out));
    if !PAIRS.iter().any(|(from, into)| kind.is_some_and(|kind| from.contains(&kind)) && into.contains(&to.as_str())) {
        let pairs: String = PAIRS.iter().map(|(from, into)| format!("\n  {} -> {}", shown(from), shown(into))).collect();
        return Err(usage(format!("cannot convert {input} to {out}; the supported pairs are:{pairs}")));
    }
    let (_, kind) = args.input()?;
    let gltf = matches!(to.as_str(), "gltf" | "glb");
    if to != "iki" && args.has("--iki-prefer-keys") {
        return Err(usage("--iki-prefer-keys requires .iki output".into()));
    }
    if !gltf && (args.has("--units-per-metre") || args.has("--acknowledge-rights")) {
        return Err(usage("--units-per-metre and --acknowledge-rights are for .gltf and .glb".into()));
    }
    let units = match args.get("--units-per-metre") {
        None => 1000.0,
        Some(text) => text.parse().ok().filter(|units: &f64| units.is_finite() && *units > 0.0)
            .ok_or_else(|| usage("--units-per-metre must be a positive number".into()))?,
    };
    let overwrite = args.has("--overwrite");
    let target = output_file(out, overwrite, &[Some(input), args.get("--model")])?;
    let mut report = Map::new();
    open(session, input, kind, args.get("--model"), &mut report, progress)?;
    let stage = Stage::within(parent(&target))?;
    let _ = writeln!(progress, "writing {out}");
    let mut made = stage.path(&format!("out.{to}"));
    if matches!(kind, "cmo3" | "can3") && to != "cmo3" {
        let inx = live2d_to_inx(session, &stage, &mut report)?;
        if to == "inx" {
            made = inx;
        } else {
            call(session, json!({"op": "open", "path": inx}))?;
        }
    }
    match to.as_str() {
        "inp" | "iki" => {
            let operation = format!("export.{to}");
            let mut request = json!({"op":operation,"path":made});
            if args.has("--iki-prefer-keys") {
                request["preferKeys"] = json!(true);
            }
            let mut done = call(session, request)?;
            done.as_object_mut().map(|done| (done.remove("path"), done.remove("bytes")));
            report.insert(operation, done);
        }
        "gltf" | "glb" => {
            let mut done = call(session, json!({"op": "export.gltf", "path": made, "lossy": true,
                "unitsPerMetre": units, "acknowledgeRights": args.has("--acknowledge-rights")}))?;
            if done["applied"] != true {
                return Err(Failure::Refused(format!("the model carries rights data, which {out} would pass on: {}; \
                    pass --acknowledge-rights to write it", done["rights"])));
            }
            done.as_object_mut().map(|done| (done.remove("path"), done.remove("bytes")));
            report.insert("export.gltf".into(), done);
        }
        _ if Path::new(&made).exists() => {}
        _ => drop(call(session, json!({"op": "save", "path": made}))?),
    }
    stage.publish(&made, &target, overwrite)?;
    Ok(reported(args, json!({"path": out, "bytes": size(&target), "from": kind, "to": to}), report))
}

fn render(session: &mut Session, args: &Args, progress: &mut dyn Write) -> Result<Value, Failure> {
    let (input, kind) = args.input()?;
    let out = args.files[1];
    if extension(out) != "png" {
        return Err(usage(format!("render writes a .png, not {out}")));
    }
    let width = args.positive("--width")?.unwrap_or(DEFAULT_SIZE);
    let height = args.positive("--height")?.unwrap_or(DEFAULT_SIZE);
    let animation = args.get("--animation");
    if args.has("--frame") && animation.is_none() {
        return Err(usage("--frame needs --animation".into()));
    }
    let frame = args.get("--frame").unwrap_or("0").parse().ok().filter(|frame: &f64| frame.is_finite() && *frame >= 0.0)
        .ok_or_else(|| usage("--frame must be a number from 0 up".into()))?;
    let values = args.options.iter().filter(|(option, _)| *option == "--value").map(|(_, text)| {
        let (name, numbers) = text.rsplit_once('=')?;
        let numbers: Vec<f64> = numbers.split(',').map(str::parse).collect::<Result<_, _>>().ok()?;
        (!name.is_empty() && numbers.len() <= 2 && numbers.iter().all(|number| number.is_finite())).then_some((name, numbers))
    }).collect::<Option<Vec<_>>>().ok_or_else(|| usage("--value must be NAME=N or NAME=X,Y".into()))?;
    let overwrite = args.has("--overwrite");
    let target = output_file(out, overwrite, &[Some(input), args.get("--model")])?;
    let mut report = Map::new();
    open(session, input, kind, args.get("--model"), &mut report, progress)?;
    need_model(session)?;

    let mut set = Vec::new();
    for (name, numbers) in &values {
        set.push((*name, set_value(session, name, numbers)?));
    }
    if let Some(name) = animation {
        let shown = seek(session, name, frame)?;
        if (shown - frame).abs() > 1e-6 {
            return Err(Failure::Refused(format!("frame {frame} is past the end of {name}, whose last frame is {shown}")));
        }
        let now = session.snapshot_state()["values"].take();
        if let Some((name, _)) = set.iter().find(|(_, (key, value))| now[key] != *value) {
            return Err(Failure::Refused(format!("the animation moves {name} at this frame, so --value cannot set it")));
        }
    }
    let bounds = framed(scene_bounds(session)?, width, height);
    let stage = Stage::within(parent(&target))?;
    let made = stage.path("out.png");
    let _ = writeln!(progress, "rendering {out}");
    let mut done = call(session, json!({"op": "render", "path": made, "width": width, "height": height, "bounds": bounds}))?;
    stage.publish(&made, &target, overwrite)?;
    report.insert("render".into(), json!({"warnings": done["warnings"].take()}));
    Ok(json!({"path": out, "bytes": size(&target), "from": kind, "width": width, "height": height, "bounds": bounds,
        "warnings": warnings(&json!(report))}))
}

/// The parameters, out of their groups.
fn parameters(session: &mut Session) -> Result<Vec<Value>, String> {
    fn leaves(list: &Value, out: &mut Vec<Value>) {
        for item in list.as_array().into_iter().flatten() {
            if item.get("groupUUID").is_some() {
                leaves(&item["children"], out);
            } else {
                out.push(item.clone());
            }
        }
    }
    let mut out = Vec::new();
    leaves(&call(session, json!({"op": "parameters"}))?, &mut out);
    Ok(out)
}

/// Sets a parameter for the preview. Returns its key in the snapshot's `values` and the value stored there.
fn set_value(session: &mut Session, name: &str, numbers: &[f64]) -> Result<(String, Value), String> {
    let live2d = !session.document.is_inx();
    let list = parameters(session)?;
    let key = if live2d { "id" } else { "uuid" };
    let text = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    let named: Vec<&Value> = list.iter()
        .filter(|parameter| parameter["name"] == name || text(&parameter[key]) == name).collect();
    let parameter = match named.as_slice() {
        [parameter] => *parameter,
        [] => return Err(format!("parameter {} was not found; there are: {}", mcp::echoed([name]),
            mcp::known_names(name, list.iter().filter_map(|parameter| parameter[if live2d { "id" } else { "name" }].as_str())))),
        many => return Err(format!("{} parameters are named {name}; use one of {}", many.len(),
            many.iter().map(|parameter| text(&parameter[key])).collect::<Vec<_>>().join(", "))),
    };
    let two = parameter["is_vec2"] == true;
    if numbers.len() == 2 && !two {
        return Err(format!("parameter {name} takes one number"));
    }
    if numbers.len() == 1 && two {
        return Err(format!("parameter {name} takes two numbers, X,Y"));
    }
    let id = text(&parameter[key]);
    call(session, if live2d {
        json!({"op": "live2d.parameter.set", "parameterId": id, "value": numbers[0]})
    } else {
        json!({"op": "value.set", "id": parameter[key], "value": [numbers[0], numbers.get(1).unwrap_or(&0.0)]})
    }).map_err(|error| format!("{name}: {error}"))?;
    let value = session.snapshot_state()["values"][&id].take();
    Ok((id, value))
}

/// The names of the clips, with the GUIDs a CAN3 seeks by.
fn clips(session: &Session) -> Vec<(String, String)> {
    let model = &session.document.model;
    if session.document.is_animation() {
        return model["scenes"].as_array().into_iter().flatten().map(|scene| {
            let field = |name: &str| scene[name].as_str().unwrap_or_default().to_owned();
            (field("name"), field("guid"))
        }).collect();
    }
    model["animations"].as_object().into_iter().flat_map(|clips| clips.keys()).map(|name| (name.clone(), name.clone())).collect()
}

/// The key of the clip `name`, or of the first one.
fn clip(session: &Session, name: Option<&str>) -> Result<String, String> {
    let clips = clips(session);
    let found = clips.iter().find(|(own, key)| name.is_none_or(|name| own == name || key == name));
    found.map(|(_, key)| key.clone()).ok_or_else(|| {
        let names: Vec<&str> = clips.iter().map(|(name, key)| if name.trim().is_empty() { key } else { name }.as_str()).collect();
        match (name, names.is_empty()) {
            (_, true) => "the document has no animation".into(),
            (Some(name), false) => format!("animation {} was not found; there are: {}", mcp::echoed([name]),
                mcp::known_names(name, names.iter().copied())),
            (None, false) => unreachable!("the first clip matches"),
        }
    })
}

/// Shows `frame` of the clip `name`. Returns the frame that is shown, which is never past the end.
fn seek(session: &mut Session, name: &str, frame: f64) -> Result<f64, String> {
    let key = clip(session, Some(name))?;
    let reply = call(session, if session.document.is_animation() {
        json!({"op": "live2d.animation.seek", "sceneGuid": key, "frame": frame, "compact": true})
    } else {
        json!({"op": "animation.seek", "name": key, "frame": frame, "compact": true})
    })?;
    reply["animation"]["frame"].as_f64().or_else(|| reply["nativePlayback"]["active"]["frame"].as_f64())
        .ok_or_else(|| "the preview has no frame".into())
}

fn scene_bounds(session: &mut Session) -> Result<[f64; 4], String> {
    let reply = call(session, json!({"op": "bounds"}))?;
    serde_json::from_value(reply["bounds"].clone()).map_err(|error| format!("scene bounds: {error}"))
}

/// `bounds`, which have a margin already, widened to the shape of the picture.
fn framed(bounds: [f64; 4], width: u32, height: u32) -> [f64; 4] {
    let [x0, y0, x1, y1] = bounds;
    let scale = ((x1 - x0) / f64::from(width)).max((y1 - y0) / f64::from(height));
    let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (half_x, half_y) = (f64::from(width) * scale / 2.0, f64::from(height) * scale / 2.0);
    [x - half_x, y - half_y, x + half_x, y + half_y]
}

fn export_clip(session: &mut Session, args: &Args, progress: &mut dyn Write) -> Result<Value, Failure> {
    let (input, kind) = args.input()?;
    let out = args.files[1];
    let to = extension(out);
    let folder = out.ends_with(['/', std::path::MAIN_SEPARATOR]) || Path::new(out).is_dir();
    let video = matches!(to.as_str(), "mp4" | "webm" | "mov");
    if !folder && !video && to != "gif" {
        return Err(usage(format!("cannot export {out}: OUT is a .mp4, .webm, .mov or .gif file, or a FOLDER/ for PNG frames")));
    }
    let audio = args.get("--audio");
    if audio.is_some() && (folder || !video) {
        return Err(usage("--audio is for .mp4, .webm and .mov".into()));
    }
    let (width, height) = (args.positive("--width")?, args.positive("--height")?);
    let fps = args.positive("--fps")?;
    let overwrite = args.has("--overwrite");
    let target = if folder {
        // Path drops the trailing separator.
        let target = fs::canonicalize(out).or_else(|_| normalize_target_path(Path::new(out)).map_err(std::io::Error::other))
            .map_err(|error| error.to_string())?;
        if target.exists() && !target.is_dir() {
            return Err(Failure::Refused(format!("{out} is not a folder")));
        }
        if let Some(old) = (!overwrite && target.is_dir()).then(|| frames_in(&target)).transpose()?.and_then(|old| old.into_iter().next()) {
            return Err(exists(&old).into());
        }
        target
    } else {
        output_file(out, overwrite, &[Some(input), args.get("--model"), audio])?
    };
    let mut report = Map::new();
    open(session, input, kind, args.get("--model"), &mut report, progress)?;
    let stage = Stage::within(if target.is_dir() { &target } else { parent(&target) })?;
    if !session.document.is_inx() {
        let inx = live2d_to_inx(session, &stage, &mut report)?;
        call(session, json!({"op": "open", "path": inx}))?;
    }
    let animation = clip(session, args.get("--animation"))?;
    set_camera(session, &animation, width, height)?;
    let _ = writeln!(progress, "rendering {animation}");

    let mut request = json!({"animation": animation, "framerate": fps});
    let mut done;
    if folder {
        request["op"] = json!("export.frames");
        request["path"] = json!(stage.path("frame.png"));
        request["transparency"] = json!(true);
        done = call(session, request)?;
        let made: Vec<PathBuf> = (1..=done["frames"].as_u64().unwrap_or(0) as usize)
            .map(|number| export::frame_path(&stage.dir.join("frame.png"), number)).collect();
        for (key, frame) in [("first", made.first()), ("last", made.last())] {
            done[key] = json!(frame.and_then(|frame| frame.file_name()).map(|name| target.join(name)));
        }
        let camera = export::camera_frame(session, None)?;
        (done["width"], done["height"]) = (json!(camera.width), json!(camera.height));
        stage.publish_frames(&made, &target, overwrite)?;
    } else {
        let made = stage.path(&format!("out.{to}"));
        request["path"] = json!(made);
        if video {
            request["op"] = json!("export.video.start");
            request["preset"] = json!(to);
            request["audio"] = json!(audio);
            done = call(session, request)?;
            wait_for_video(session, &done["job"], progress)?;
        } else {
            request["op"] = json!("export.gif");
            done = call(session, request)?;
        }
        stage.publish(&made, &target, overwrite)?;
        done["bytes"] = json!(size(&target));
    }
    done.as_object_mut().map(|done| done.remove("job"));
    done["path"] = json!(out);
    done["from"] = json!(kind);
    done["animation"] = json!(animation);
    Ok(reported(args, done, report))
}

/// Gives the document a camera of `width` by `height` that shows all its first camera does. A document without a
/// camera gets one around everything the clip draws.
fn set_camera(session: &mut Session, animation: &str, width: Option<u32>, height: Option<u32>) -> Result<(), String> {
    let camera = find_camera(&session.document.model["nodes"]).map(|camera| (camera["uuid"].clone(),
        [camera["transform"]["scale"][0].as_f64().unwrap_or(1.0), camera["transform"]["scale"][1].as_f64().unwrap_or(1.0)]));
    let Some((id, scale)) = camera else {
        let (width, height) = (width.unwrap_or(DEFAULT_SIZE), height.unwrap_or(DEFAULT_SIZE));
        let length = session.document.model["animations"][animation]["length"].as_f64().unwrap_or(0.0);
        let mut all = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        // Every frame counts, up to as many as an export can have.
        for frame in 0..=length.min(export::MAX_VIDEO_FRAMES as f64) as usize {
            seek(session, animation, frame as f64)?;
            let [x0, y0, x1, y1] = scene_bounds(session)?;
            all = [all[0].min(x0), all[1].min(y0), all[2].max(x1), all[3].max(y1)];
        }
        call(session, json!({"op": "animation.reset"}))?;
        let [x0, y0, x1, y1] = framed(all, width, height);
        let created = call(session, json!({"op": "node.create", "className": "Camera"}))?;
        let id = &created["created"][0]["uuid"];
        let scale = (x1 - x0) / f64::from(width);
        call(session, json!({"op": "node.property.set", "id": id, "property": "viewport", "value": [width, height]}))?;
        call(session, json!({"op": "node.transform", "id": id, "scale": [scale, scale],
            "translation": [(x0 + x1) / 2.0, (y0 + y1) / 2.0, 0.0]}))?;
        return Ok(());
    };
    if width.is_none() && height.is_none() {
        return Ok(());
    }
    let frame = export::camera_frame(session, None)?;
    let (shown_x, shown_y) = (frame.bounds[2] - frame.bounds[0], frame.bounds[3] - frame.bounds[1]);
    let other = |side: u32, ratio: f64| (f64::from(side) * ratio).round().max(1.0) as u32;
    let width = width.unwrap_or_else(|| other(height.unwrap_or(1), shown_x / shown_y));
    let height = height.unwrap_or_else(|| other(width, shown_y / shown_x));
    let wanted = (shown_x / f64::from(width)).max(shown_y / f64::from(height));
    let factor = |shown: f64, pixels: u32| wanted / (shown / f64::from(pixels));
    call(session, json!({"op": "node.property.set", "id": id, "property": "viewport", "value": [width, height]}))?;
    call(session, json!({"op": "node.transform", "id": id,
        "scale": [scale[0] * factor(shown_x, frame.width), scale[1] * factor(shown_y, frame.height)]}))?;
    Ok(())
}

/// The camera an export takes when none is named.
fn find_camera(node: &Value) -> Option<&Value> {
    if node["type"] == "Camera" {
        return Some(node);
    }
    node["children"].as_array().into_iter().flatten().find_map(find_camera)
}

fn wait_for_video(session: &mut Session, job: &Value, progress: &mut dyn Write) -> Result<(), String> {
    // A log gets a line at each quarter. A person who watches gets one each second.
    let watched = std::io::stderr().is_terminal();
    let (mut told, mut quarter) = (Instant::now(), 0);
    loop {
        let status = call(session, json!({"op": "export.video.status", "job": job}))?;
        match status["state"].as_str() {
            Some("running") => {}
            Some("finished") => return Ok(()),
            _ => return Err(status["error"].as_str().unwrap_or("the video export was cancelled").to_owned()),
        }
        let [done, total] = ["framesDone", "framesTotal"].map(|key| status[key].as_u64().unwrap_or(0));
        let reached = done * 4 / total.max(1);
        if if watched { told.elapsed() >= Duration::from_secs(1) } else { reached > quarter } {
            (told, quarter) = (Instant::now(), reached);
            let _ = writeln!(progress, "frame {} of {}", done, total);
        }
        thread::sleep(POLL);
    }
}

fn validate(session: &mut Session, args: &Args, progress: &mut dyn Write) -> Result<Value, Failure> {
    let (input, kind) = args.input()?;
    let mut report = Map::new();
    open(session, input, kind, args.get("--model"), &mut report, progress)?;
    let mut counts = json!({"parameters": parameters(session)?.len(), "animations": clips(session).len()});
    if session.document.is_inx() {
        let mut types = Map::new();
        count_types(&session.document.model["nodes"], &mut types);
        counts["types"] = json!(types);
        counts["textures"] = json!(session.document.textures().len());
    }
    let (mut problems, mut bounds) = (Vec::new(), Value::Null);
    // An animation without its model has nothing to evaluate.
    if let Err(error) = need_model(session) {
        problems.push(error);
    } else {
        match call(session, json!({"op": "model.statistics"})) {
            Ok(statistics) => counts["nodes"] = statistics["nodes"].clone(),
            Err(error) => problems.push(error),
        }
        match call(session, json!({"op": "bounds"})) {
            Ok(mut reply) => {
                bounds = reply["bounds"].take();
                problems.extend(warnings(&reply));
            }
            Err(error) => problems.push(error),
        }
    }
    let mut done = reported(args, json!({"path": input, "format": kind, "counts": counts, "bounds": bounds}), report);
    let imported = strings(&done["warnings"]).filter(|text| !problems.contains(text)).collect::<Vec<_>>();
    problems.extend(imported);
    done["warnings"] = json!(problems);
    Ok(done)
}

/// `done` with the warnings of `report`, and with all of it when the caller asked for that.
fn reported(args: &Args, mut done: Value, report: Map<String, Value>) -> Value {
    let report = json!(report);
    done["warnings"] = json!(warnings(&report));
    if args.has("--report") {
        done["report"] = report;
    }
    done
}

fn count_types(node: &Value, types: &mut Map<String, Value>) {
    for child in node["children"].as_array().into_iter().flatten() {
        let count = types.entry(child["type"].as_str().unwrap_or("unknown")).or_insert(json!(0));
        *count = json!(count.as_u64().unwrap_or(0) + 1);
        count_types(child, types);
    }
}

fn strings(texts: &Value) -> impl Iterator<Item = String> + '_ {
    texts.as_array().into_iter().flatten().filter_map(|text| text.as_str().map(str::to_owned))
}

/// What the items of a conversion report lose, one text for each kind of loss.
fn losses(items: &Value) -> Vec<String> {
    let mut found: Vec<(String, usize)> = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        let [outcome, feature, reason] = ["outcome", "feature", "reason"].map(|key| item[key].as_str().unwrap_or_default());
        if !matches!(outcome, "dropped" | "approximated" | "refused") {
            continue;
        }
        let text = format!("{feature} {outcome}: {reason}");
        match found.iter_mut().find(|(known, _)| *known == text) {
            Some((_, count)) => *count += 1,
            None => found.push((text, 1)),
        }
    }
    found.into_iter().map(|(text, count)| if count > 1 { format!("{text} ({count} times)") } else { text }).collect()
}

/// Every text under a `warnings` key of `report`, once, and what an import or a conversion says it left out.
fn warnings(report: &Value) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (key, value) in report.as_object().into_iter().flatten() {
        let texts = if key == "warnings" {
            strings(value).collect()
        } else if key == "items" {
            losses(value)
        } else if key == "notConverted" {
            value.as_object().into_iter().flatten()
                .filter(|(_, left)| !(**left == json!(false) || **left == json!(0) || **left == json!([])))
                .map(|(what, left)| format!("not converted: {what} {left}")).collect()
        } else if matches!(key.as_str(), "skippedLayers" | "blendModesNotApplied" | "groupBlendNotApplied") {
            vec![format!("{key}: {value}")]
        } else {
            warnings(value)
        };
        for text in texts {
            if !found.contains(&text) {
                found.push(text);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soul2d-one-shot-unit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        crate::test_scratch::scratch(dir)
    }

    fn write(path: &Path, text: &str) -> PathBuf {
        fs::write(path, text).unwrap();
        path.to_owned()
    }

    #[test]
    fn a_file_that_appears_while_the_job_runs_is_kept() {
        let dir = folder("late");
        let stage = Stage::within(&dir).unwrap();
        let made = stage.path("out.png");
        write(Path::new(&made), "new");
        let out = write(&dir.join("a.png"), "late");
        assert!(stage.publish(&made, &out, false).unwrap_err().contains("already exists"));
        assert_eq!(fs::read_to_string(&out).unwrap(), "late");
        assert!(!*stage.done.lock().unwrap());
        stage.publish(&made, &out, true).unwrap();
        assert!(*stage.done.lock().unwrap(), "an interrupt no longer reports the job as cancelled");
        assert_eq!(fs::read_to_string(&out).unwrap(), "new");
        // The name it took is given back when there is nothing to move.
        assert!(stage.publish(&made, &dir.join("b.png"), false).is_err());
        drop(stage);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn frames_replace_the_old_ones_together_or_not_at_all() {
        let dir = folder("frames");
        let out = dir.join("out");
        fs::create_dir(&out).unwrap();
        let old = [write(&out.join("frame-1.png"), "old 1"), write(&out.join("frame-7.png"), "old 7")];
        let stage = Stage::within(&dir).unwrap();
        let made: Vec<PathBuf> = (1..=2).map(|number| PathBuf::from(stage.path(&format!("frame-{number}.png")))).collect();
        write(&made[0], "new 1");
        assert!(stage.publish_frames(&made, &out, true).is_err(), "the second frame is missing");
        assert_eq!(old.each_ref().map(|path| fs::read_to_string(path).unwrap()), ["old 1", "old 7"]);
        assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
        assert!(stage.publish_frames(&made, &dir.join("fresh"), false).is_err());
        assert!(!dir.join("fresh").exists());
        assert!(!*stage.done.lock().unwrap());
        write(&made[1], "new 2");
        stage.publish_frames(&made, &out, true).unwrap();
        assert!(*stage.done.lock().unwrap());
        assert_eq!(fs::read_to_string(&old[0]).unwrap(), "new 1");
        assert!(!old[1].exists() && out.join("frame-2.png").exists());
    }
}
