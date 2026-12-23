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

/// Removes the files that killed hosts left. A host that starts calls it.
pub fn remove_stale() {
    if let Ok(dir) = crate::settings::config_dir() {
        let _ = remove_stale_in(&dir);
    }
}

/// The announced hosts of `select` that answer now. The files of hosts whose process is gone are removed.
pub fn live(select: impl Fn(&HostRecord) -> bool) -> Result<Vec<HostRecord>, String> {
    live_in(&crate::settings::config_dir()?, select)
}

fn live_in(dir: &Path, select: impl Fn(&HostRecord) -> bool) -> Result<Vec<HostRecord>, String> {
    remove_stale_in(dir)?;
    let hosts: Vec<HostRecord> = list_in(dir)?.into_iter().filter(select).collect();
    let answers = |host: &HostRecord| {
        crate::njc::health(host.address, HEALTH_LIMIT).is_some_and(|health| health["pid"] == host.pid)
    };
    let alive: Vec<bool> = std::thread::scope(|scope| {
        let probes: Vec<_> = hosts.iter().map(|host| scope.spawn(move || answers(host))).collect();
        probes.into_iter().map(|probe| probe.join().unwrap_or(false)).collect()
    });
    Ok(hosts.into_iter().zip(alive).filter_map(|(host, alive)| alive.then_some(host)).collect())
}

/// Goes by the records only: a token file without one can belong to a running host of an older version.
fn remove_stale_in(dir: &Path) -> Result<(), String> {
    let modified = |path: &Path| std::fs::metadata(path).and_then(|file| file.modified()).ok();
    for host in list_in(dir)?.into_iter().filter(|host| process_alive(host.pid) == Some(false)) {
        let file = |kind: &str| dir.join(format!("mcp-{}.{kind}", host.address.port()));
        let record = file("json");
        // A host writes its token first. A newer one is that of the next host on this port, which may write no record.
        let token = file("token");
        if modified(&token) <= modified(&record) {
            let _ = std::fs::remove_file(token);
        }
        let _ = std::fs::remove_file(file("desk"));
        // The next host may have written its own meanwhile.
        if list_in(dir)?.contains(&host) {
            let _ = std::fs::remove_file(record);
        }
    }
    Ok(())
}

/// Whether the process `pid` runs. `None`: this user may not ask about it, or the system cannot tell.
pub fn process_alive(pid: u32) -> Option<bool> {
    #[cfg(unix)]
    {
        let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0) else { return Some(false) };
        // SAFETY: signal 0 only asks.
        if unsafe { libc::kill(pid, 0) } == 0 {
            return Some(true);
        }
        (std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)).then_some(false)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
            fn WaitForSingleObject(handle: RawHandle, milliseconds: u32) -> u32;
        }
        const SYNCHRONIZE: u32 = 0x0010_0000;
        const ERROR_INVALID_PARAMETER: i32 = 87;
        const WAIT_TIMEOUT: u32 = 258;
        // SAFETY: the handle is checked and closed by its owner. A process that ended stays there while somebody
        // has a handle to it, and then it is signalled.
        unsafe {
            let handle = OpenProcess(SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                let gone = std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER);
                return gone.then_some(false);
            }
            let handle = OwnedHandle::from_raw_handle(handle);
            Some(WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_TIMEOUT)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        None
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

    /// The number of a process that has ended.
    fn ended() -> u32 {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--list")
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        child.wait().unwrap();
        child.id()
    }

    #[test]
    fn a_killed_host_loses_its_files_and_every_other_file_stays() {
        let dir = std::env::temp_dir().join(format!("soul2d-host-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gone = ended();
        assert_eq!((process_alive(gone), process_alive(std::process::id())), (Some(false), Some(true)));
        let write = |name: &str| std::fs::write(dir.join(name), "secret").unwrap();
        let later = || std::thread::sleep(Duration::from_millis(30));
        for (port, pid) in [(1, gone), (2, std::process::id()), (3, gone)] {
            write(&format!("mcp-{port}.token"));
            write(&format!("mcp-{port}.desk"));
            later();
            let address = SocketAddr::from(([127, 0, 0, 1], port));
            std::mem::forget(write_in(&dir, &HostRecord { pid, ..HostRecord::new(HostKind::Studio, address, HostAuth::TokenFile, "") }));
        }
        // A host of an older version took the port of a killed one, and another one listens on a port of its own.
        later();
        write("mcp-3.token");
        write("mcp-4.token");
        remove_stale_in(&dir).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["mcp-2.desk", "mcp-2.json", "mcp-2.token", "mcp-3.token", "mcp-4.token"]);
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
        let gone = ended();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let live = record(serve(own), own);
        // Another process listens on the port of a host that is gone, and one host is there but does not answer.
        let (replaced, silent) = (record(serve(own), gone), record(closed, own));
        let files: Vec<_> = [&live, &replaced, &silent].map(|host| write_in(&dir, host).unwrap()).into();
        assert_eq!(live_in(&dir, |_| true), Ok(vec![live.clone()]));
        assert_eq!(live_in(&dir, |host| host.address != live.address), Ok(Vec::new()));
        let left: Vec<bool> = files.iter().map(|file| file.path().exists()).collect();
        assert_eq!(left, [true, false, true]);
        drop(files);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
