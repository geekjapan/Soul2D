//! Typed remote Command Browser requests. Keep effects explicit even when commands share a window.
use serde_json::Value;

pub const PAGE_LIMIT: usize = 16 * 1024;

/// Ask the production dispatcher to validate a request and determine its effect. No execution authority is issued.
pub fn prepare_tool(name: &str, arguments: Value) -> Result<Value, String> {
    crate::mcp::prepare_browser_tool(name, arguments)
}
pub const SECTIONS: &[&str] = &["catalogue", "selection", "search", "arguments", "prepared", "result"];

/// Every native action has exactly one remote operation. A Save without a current path opens Save As.
pub const ROUTES: &[(&str, &str, &[&str])] = &[
    (
        "editor_command_browser_run_view",
        "editor-state",
        &[
            "FileCommand.ShowOpenFileDialog",
            "FileCommand.ShowSaveFileAsDialog",
            "EditCommand.ShowSettingsWindow",
            "EditCommand.ShowCommandBrowserWindow",
            "PaletteCommand.ListCommand",
        ],
    ),
    (
        "editor_command_browser_run_edit",
        "document-edit",
        &[
            "EditCommand.Undo",
            "EditCommand.Redo",
            "NodeCommand.CutNode",
            "NodeCommand.PasteNode",
            "AnimationCommand.KeyAll",
            "AnimationCommand.UnkeyAll",
        ],
    ),
    ("editor_command_browser_run_copy", "session-state", &["NodeCommand.CopyNode"]),
    ("editor_command_browser_run_new", "project-reset", &["FileCommand.NewFile"]),
    ("editor_command_browser_run_save", "file-write", &["FileCommand.ShowSaveFileDialog"]),
];

pub fn route(id: &str) -> Option<(&'static str, &'static str)> {
    ROUTES.iter().find(|(_, _, commands)| commands.contains(&id)).map(|&(name, effect, _)| (name, effect))
}

pub fn effect(name: &str) -> Option<&'static str> {
    match name {
        "editor_command_browser_read" => Some("-"),
        "editor_command_browser_edit" => Some("editor-state"),
        _ => ROUTES.iter().find(|r| r.0 == name).map(|r| r.1),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    Read { section: String, offset: usize, max_bytes: usize },
    Search(String),
    Select(String),
    Arguments(String),
    Refresh,
    Close,
    Run(String),
}

impl Operation {
    pub fn action(&self) -> &'static str {
        match self {
            Self::Read { .. } => "read",
            Self::Search(_) => "search",
            Self::Select(_) => "select",
            Self::Arguments(_) => "arguments",
            Self::Refresh => "refresh",
            Self::Close => "close",
            Self::Run(_) => "run",
        }
    }

    pub fn effect(&self) -> &'static str {
        match self {
            Self::Read { .. } => "-",
            Self::Run(id) => route(id).map_or("unknown", |(_, e)| e),
            _ => "editor-state",
        }
    }
}

#[derive(Debug)]
pub struct Request {
    pub revision: u64,
    pub identity: String,
    pub operation: Operation,
}

impl Request {
    pub fn parse(tool: &str, arguments: &Value) -> Result<Self, String> {
        let args = arguments.as_object().ok_or("Browser arguments must be an object")?;
        let text = |field: &str| {
            args.get(field)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("{field} must be a string"))
        };
        let revision = args
            .get("expectedRevision")
            .and_then(Value::as_u64)
            .filter(|&v| v != u64::MAX)
            .ok_or("expectedRevision must be a live document revision")?;
        let identity = text("expectedViewIdentity")?;
        if identity.is_empty() {
            return Err("expectedViewIdentity must not be empty".into());
        }
        let mut allowed = vec!["expectedRevision", "expectedViewIdentity"];
        let operation = match tool {
            "editor_command_browser_read" => {
                allowed.extend(["section", "offset", "maxBytes"]);
                let section = text("section")?;
                if !SECTIONS.contains(&section.as_str()) {
                    return Err("unknown Browser section".into());
                }
                let number = |key: &str, default| match args.get(key) {
                    None => Ok(default),
                    Some(n) => n
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or_else(|| format!("{key} must be a nonnegative index")),
                };
                let offset = number("offset", 0)?;
                let max_bytes = number("maxBytes", PAGE_LIMIT)?;
                if !(1..=PAGE_LIMIT).contains(&max_bytes) {
                    return Err("maxBytes must be 1 to 16384".into());
                }
                Operation::Read { section, offset, max_bytes }
            }
            "editor_command_browser_edit" => {
                allowed.push("action");
                match text("action")?.as_str() {
                    "search" => {
                        allowed.push("text");
                        let query = text("text")?;
                        if query.contains(['\n', '\r']) {
                            return Err("search must be a single line".into());
                        }
                        Operation::Search(query)
                    }
                    "select" => {
                        allowed.push("id");
                        Operation::Select(text("id")?)
                    }
                    "arguments" => {
                        allowed.push("text");
                        Operation::Arguments(text("text")?)
                    }
                    "refresh" => Operation::Refresh,
                    "close" => Operation::Close,
                    _ => return Err("unknown Browser edit".into()),
                }
            }
            _ => {
                allowed.push("id");
                let id = text("id")?;
                if route(&id).is_none_or(|(name, _)| name != tool) {
                    return Err("wrong Browser command or effect".into());
                }
                Operation::Run(id)
            }
        };
        if args.keys().any(|key| !allowed.contains(&key.as_str())) {
            return Err("unexpected field for this Browser operation".into());
        }
        Ok(Self { revision, identity, operation })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn all_routes_are_effect_bound_and_editor_only() {
        let mut seen = BTreeSet::new();
        let manifest = crate::manifest::build();
        let mut session = crate::Session::new();
        for &(tool, expected, commands) in ROUTES {
            let item = manifest["commands"].as_array().unwrap().iter().find(|t| t["id"] == tool).unwrap();
            assert_eq!(item["effect"], expected);
            assert_eq!(item["headless_ok"], false);
            assert_eq!(item["inputSchema"]["properties"]["id"]["enum"], json!(commands));
            for id in commands {
                assert!(seen.insert(id));
                let args = json!({"id":id,"expectedRevision":0,"expectedViewIdentity":"view"});
                let parsed = Request::parse(tool, &args).unwrap();
                assert_eq!(parsed.operation.effect(), expected);
                for &(other, _, _) in ROUTES {
                    assert_eq!(Request::parse(other, &args).is_ok(), tool == other);
                }
                let response = session
                    .handle_mcp(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                    "params":{"name":tool,"arguments":args}}))
                    .unwrap();
                assert_eq!(response["result"]["isError"], true, "{response}");
            }
        }
        assert_eq!(seen.len(), 14);
        assert_eq!(session.snapshot()["revision"], 0);
    }

    #[test]
    fn literal_edits_are_strict_and_pages_are_bounded() {
        let mut args =
            json!({"action":"arguments","text":"\n  未完成  ","expectedRevision":5,"expectedViewIdentity":"v"});
        let parse = |a: &Value| Request::parse("editor_command_browser_edit", a);
        assert_eq!(parse(&args).unwrap().operation, Operation::Arguments("\n  未完成  ".to_owned()));
        args["action"] = json!("search");
        assert!(parse(&args).is_err());
        args["action"] = json!("close");
        assert!(parse(&args).is_err());
        for (key, value) in [
            ("expectedRevision", json!(u64::MAX)),
            ("expectedViewIdentity", json!("")),
            ("section", json!("combined")),
            ("offset", json!(-1)),
            ("maxBytes", json!(0)),
            ("maxBytes", json!(PAGE_LIMIT + 1)),
        ] {
            let mut args = json!({"section":"arguments","expectedRevision":0,"expectedViewIdentity":"v"});
            args[key] = value;
            assert!(Request::parse("editor_command_browser_read", &args).is_err(), "{args}");
        }
    }
}
