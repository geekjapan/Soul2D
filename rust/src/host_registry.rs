//! `mcp-<port>.json` in the config directory: how a client finds the hosts that listen on this computer.
//! It lies beside `mcp-<port>.token` (`mcp_http::token_file`) and holds no secret. The Studio writes the same file.

use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA: u32 = 1;
/// A host answers `/health` without waiting for its session.
const HEALTH_LIMIT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    Core,
    Editor,
    Studio,
}

/// Where a client gets the bearer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostAuth {
    TokenFile,
    /// The host got it from `SOUL2D_MCP_BEARER`; the client must have it too.
    Env,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRecord {
    pub kind: HostKind,
    pub pid: u32,
    pub address: SocketAddr,
    pub url: String,
    pub auth: HostAuth,
    pub version: String,
    pub title: String,
    /// RFC 3339, UTC.
    pub started_at: String,
}

impl HostRecord {
    /// This process, listening on `address` since now. `title` is the file name of the open document.
    pub fn new(kind: HostKind, address: SocketAddr, auth: HostAuth, title: &str) -> Self {
        // YYYYMMDDTHHMMSS and a fraction.
        let now = crate::settings::iso_timestamp_utc();
        Self {
            kind,
            pid: std::process::id(),
            address,
            url: format!("http://{address}/mcp"),
            auth,
            version: env!("CARGO_PKG_VERSION").into(),
            title: title.into(),
            started_at: format!("{}-{}-{}T{}:{}:{}Z", &now[..4], &now[4..6], &now[6..8], &now[9..11], &now[11..13], &now[13..15]),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct HostFile {
    schema: u32,
    #[serde(flatten)]
    record: HostRecord,
}

/// Removes the host file when dropped.
#[derive(Debug)]
pub struct Registration(PathBuf);

impl Registration {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Announces a host. Call it once the listener accepts, and keep the result until the listener closes.
pub fn write(record: &HostRecord) -> Result<Registration, String> {
    write_in(&crate::settings::config_dir()?, record)
}

/// The announced hosts by port. A host that was killed leaves its file; [`live`] sorts those out.
pub fn list() -> Result<Vec<HostRecord>, String> {
    list_in(&crate::settings::config_dir()?)
}

/// The announced hosts of `select` that answer now. The file of a host that no longer exists is removed.
pub fn live(select: impl Fn(&HostRecord) -> bool) -> Result<Vec<HostRecord>, String> {
    live_in(&crate::settings::config_dir()?, select)
}

fn live_in(dir: &Path, select: impl Fn(&HostRecord) -> bool) -> Result<Vec<HostRecord>, String> {
    let hosts: Vec<HostRecord> = list_in(dir)?.into_iter().filter(select).collect();
    let answers = |host: &HostRecord| {
        crate::njc::health(host.address, HEALTH_LIMIT).is_some_and(|health| health["pid"] == host.pid)
    };
    let alive: Vec<bool> = std::thread::scope(|scope| {
        let probes: Vec<_> = hosts.iter().map(|host| scope.spawn(move || answers(host))).collect();
        probes.into_iter().map(|probe| probe.join().unwrap_or(false)).collect()
    });
    for (host, _) in hosts.iter().zip(&alive).filter(|(host, alive)| !**alive && !process_exists(host.pid)) {
        // Another host may have taken the port and the file meanwhile.
        if list_in(dir)?.contains(host) {
            let _ = std::fs::remove_file(dir.join(format!("mcp-{}.json", host.address.port())));
        }
    }
    Ok(hosts.into_iter().zip(alive).filter_map(|(host, alive)| alive.then_some(host)).collect())
}

/// True also where the system cannot tell.
fn process_exists(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // Signal 0 only asks. Not permitted means that the process is there.
        let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
        pid <= 0 || unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

fn write_in(dir: &Path, record: &HostRecord) -> Result<Registration, String> {
    let port = record.address.port();
    let path = dir.join(format!("mcp-{port}.json"));
    let swap = dir.join(format!("mcp-{port}.json.{}.tmp", std::process::id()));
    let text = serde_json::to_string(&HostFile { schema: SCHEMA, record: record.clone() }).map_err(|error| error.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| match std::fs::remove_file(&swap) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        })
        .and_then(|()| options.open(&swap))
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&swap, &path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&swap);
        return Err(format!("cannot write {}: {error}", path.display()));
    }
    Ok(Registration(path))
}

fn list_in(dir: &Path) -> Result<Vec<HostRecord>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot read {}: {error}", dir.display())),
    };
    let mut hosts: Vec<HostRecord> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let port: u16 = name.to_str()?.strip_prefix("mcp-")?.strip_suffix(".json")?.parse().ok()?;
            let file: HostFile = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
            (file.schema == SCHEMA && file.record.address.port() == port).then_some(file.record)
        })
        .collect();
    hosts.sort_by_key(|host| host.address.port());
    Ok(hosts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn a_new_record_describes_this_process() {
        let record = HostRecord::new(HostKind::Editor, "[::1]:8088".parse().unwrap(), HostAuth::None, "face.inx");
        assert_eq!((record.pid, record.url.as_str()), (std::process::id(), "http://[::1]:8088/mcp"));
        let shape: String = record.started_at.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "0000-00-00T00:00:00Z");
    }

    #[test]
    fn a_host_is_listed_until_its_registration_is_dropped() {
        let dir = std::env::temp_dir().join(format!("soul2d-host-registry-{}", std::process::id()));
        let record = HostRecord {
            kind: HostKind::Core,
            pid: 123,
            address: "127.0.0.1:18088".parse().unwrap(),
            url: "http://127.0.0.1:18088/mcp".into(),
            auth: HostAuth::TokenFile,
            version: "0.9.1".into(),
            title: "face.inx".into(),
            started_at: "2026-12-23T10:00:00Z".into(),
        };
        assert_eq!(list_in(&dir), Ok(Vec::new()));
        let registration = write_in(&dir, &record).unwrap();
        let stored: Value = serde_json::from_slice(&std::fs::read(registration.path()).unwrap()).unwrap();
        assert_eq!(stored, json!({"schema": 1, "kind": "core", "pid": 123, "address": "127.0.0.1:18088",
            "url": "http://127.0.0.1:18088/mcp", "auth": "token-file", "version": "0.9.1", "title": "face.inx",
            "startedAt": "2026-12-23T10:00:00Z"}));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(registration.path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(dir.join("mcp-9.json"), "not JSON").unwrap();
        assert_eq!(list_in(&dir), Ok(vec![record]));
        drop(registration);
        assert_eq!(list_in(&dir), Ok(Vec::new()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_hosts_that_answer_with_their_pid_are_live_and_dead_ones_lose_their_file() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("soul2d-host-live-{}", std::process::id()));
        // Answers /health for the process `pid`, for as long as the test runs.
        let serve = |pid: u32| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = [0; 1024];
                let count = stream.read(&mut head).unwrap();
                assert!(head[..count].starts_with(b"GET /health HTTP/1.1\r\n"));
                let body = json!({"service": "soul2d", "kind": "core", "pid": pid}).to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            });
            address
        };
        let record = |address, pid| HostRecord { pid, ..HostRecord::new(HostKind::Core, address, HostAuth::None, "") };
        let own = std::process::id();
        let gone = {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--list")
                .stdout(std::process::Stdio::null()).spawn().unwrap();
            child.wait().unwrap();
            child.id()
        };
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let live = record(serve(own), own);
        // Another process listens on the port of a host that is gone, and one host is there but does not answer.
        let (replaced, silent) = (record(serve(own), gone), record(closed, own));
        let files: Vec<_> = [&live, &replaced, &silent].map(|host| write_in(&dir, host).unwrap()).into();
        assert_eq!(live_in(&dir, |_| true), Ok(vec![live.clone()]));
        assert_eq!(live_in(&dir, |host| host.address != live.address), Ok(Vec::new()));
        let left: Vec<bool> = files.iter().map(|file| file.path().exists()).collect();
        assert_eq!(left, [true, cfg!(not(unix)), true]);
        drop(files);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
