//! The editor's HTTP listener and the files that let a client find it.

use serde_json::{json, Value};
use soul2d_core::caller::{Caller, ToolProfile};
use soul2d_core::events::EventHub;
use soul2d_core::host_registry::{self, HostAuth, HostKind, HostRecord, Registration};
use soul2d_core::http_front::{Front, FrontOptions, Incoming};
use soul2d_core::mcp_http;
use soul2d_core::mcp_listener::{decide_auth, Auth, McpSettings};
use soul2d_core::studio_host::StudioLink;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

/// What the command line of this run says about its hosts.
#[derive(Clone, Debug)]
pub struct Launch {
    /// `--mcp-port`: listen with this instead of the stored `MCP.*` settings.
    pub listen: Option<McpSettings>,
    pub tools: ToolProfile,
    pub local_illustration: bool,
    /// `--agent-command` and `--agent-workdir`, in place of the stored settings.
    pub agent_command: Option<String>,
    pub agent_workdir: Option<String>,
    /// Write the token and host files. Off in tests, which must not touch the user's config directory.
    pub announce: bool,
}

impl Default for Launch {
    fn default() -> Self {
        Self { listen: None, tools: ToolProfile::All, local_illustration: false, agent_command: None, agent_workdir: None,
            announce: false }
    }
}

struct TokenFile(PathBuf);

impl Drop for TokenFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A listening editor. Dropping it closes the listener and removes its files.
pub struct EditorHost {
    // Before `front`, so that nobody finds a host that no longer listens.
    registration: Option<Registration>,
    _token_file: Option<TokenFile>,
    front: Front,
    auth: Auth,
    announce: bool,
    title: String,
}

impl EditorHost {
    pub fn start(settings: &McpSettings, configured: Option<String>, launch: &Launch, events: Arc<EventHub>,
        studio: Arc<StudioLink>, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let auth = decide_auth(settings, configured)?;
        let profile = launch.tools;
        let front = Front::start(FrontOptions {
            host: settings.host.clone(),
            port: settings.port,
            auth: auth.clone(),
            kind: HostKind::Editor,
            events,
            tools: Arc::new(move |caller| soul2d_core::mcp_discovery::list(&with_profile(caller.clone(), profile))),
            studio: Some(studio),
        }, wake)?;
        if launch.announce {
            host_registry::remove_stale();
        }
        let token_file = match &auth {
            Auth::Generated(token) if launch.announce => Some(TokenFile(mcp_http::write_token_file(front.address(), token)?)),
            _ => None,
        };
        let mut host = Self { registration: None, _token_file: token_file, front, auth, announce: launch.announce, title: String::new() };
        host.register()?;
        Ok(host)
    }

    fn register(&mut self) -> Result<(), String> {
        if self.announce {
            let auth = match self.auth {
                Auth::Open => HostAuth::None,
                Auth::Configured(_) => HostAuth::Env,
                Auth::Generated(_) => HostAuth::TokenFile,
            };
            let record = HostRecord::new(HostKind::Editor, self.front.address(), auth, &self.title);
            // Dropping the old registration would remove the file that the new one just replaced.
            std::mem::forget(self.registration.replace(host_registry::write(&record)?));
        }
        Ok(())
    }

    /// Keeps the host file at the open document. A failed write leaves the old title there.
    pub fn set_title(&mut self, title: &str) {
        if self.title != title {
            self.title = title.to_owned();
            if let Err(error) = self.register() {
                let _ = writeln!(io::stderr(), "soul2d-editor: {error}");
            }
        }
    }

    pub fn url(&self) -> &str {
        self.front.url()
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    pub fn next(&self) -> Option<Incoming> {
        self.front.requests().try_recv().ok()
    }

    /// `mcp` of the editor state. It never holds the token.
    pub fn state(&self) -> Value {
        json!({"running": true, "url": self.url(), "error": null,
            "auth": match self.auth { Auth::Open => "none", Auth::Configured(_) => "env", Auth::Generated(_) => "token-file" },
            "hostFile": self.registration.as_ref().map(|registration| registration.path().display().to_string())})
    }
}

/// `--tools core` bounds every client; a client may still ask for `core` itself.
pub fn with_profile(caller: Caller, profile: ToolProfile) -> Caller {
    Caller { tools: if profile == ToolProfile::Core { profile } else { caller.tools }, headless: false, ..caller }
}
