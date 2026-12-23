//! Finding a tool without reading the full list: `tool_search`, `tool_describe`, `tool_call` and the core profile.

use crate::api_error::{ApiError, MISSING_ARGUMENTS, UNKNOWN_ARGUMENTS};
use crate::caller::{Caller, ToolProfile};
use crate::mcp::{closed_schema, tool, ModuleTool};
use crate::{manifest, studio_host, Session};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

const MAX_SEARCH_ITEMS: u64 = 50;
const DEFAULT_SEARCH_ITEMS: u64 = 20;
const MAX_DESCRIBED: usize = 20;
const MAX_SUMMARY_CHARS: usize = 160;

/// The everyday tools `?tools=core` lists, with every Studio tool (see [`in_core_profile`]).
const CORE_TOOLS: &[&str] = &[
    "tool_search", "tool_describe", "tool_call", "wait_for_change", "history_summary", "new", "open", "save",
    "import_psd", "nodes_list", "node_create", "node_rename", "node_transform", "node_property_set", "node_move",
    "node_delete", "parameters_list", "parameter_create", "parameter_get", "values_set", "values_reset",
    "binding_set_trs", "binding_keypoint", "binding_multi_edit", "mesh_edit", "deform_edit", "deformer_set",
    "depth_edit_apply", "edit_batch", "undo", "redo", "scene_pick", "bounds", "render", "animation_create",
    "animation_key_set", "animation_seek", "export_video_start", "export_video_status", "editor_state",
    "editor_dialog_answer", "editor_draft_resolve", "editor_quit",
];

pub fn in_core_profile(name: &str) -> bool {
    CORE_TOOLS.contains(&name) || studio_host::route(name)
}

/// A D command name kept for old clients. Every one starts with a capital, and no other tool does.
fn is_alias(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_uppercase())
}

fn is_editor_tool(tool: &Value) -> bool {
    tool["name"].as_str().is_some_and(crate::mcp::is_editor_tool)
}

/// What `tools/list`, `GET /api` and `/openapi.json` show `caller`. Every other tool stays callable by name: the D
/// aliases and, without a window, the `editor_*` tools, which a modern caller is not shown.
pub fn list(caller: &Caller) -> Vec<Value> {
    let mut tools = crate::mcp::tool_list();
    if caller.modern {
        tools.retain(|tool| !tool["name"].as_str().is_some_and(is_alias) && !(caller.headless && is_editor_tool(tool)));
    }
    if caller.tools == ToolProfile::Core {
        tools.retain(|tool| tool["name"].as_str().is_some_and(in_core_profile));
    }
    tools
}

pub(crate) fn definition(name: &str) -> Option<&'static Value> {
    crate::mcp::tools().iter().find(|tool| tool["name"] == name)
}

/// The manifest's effect of a tool; `-` for one that only reads.
pub(crate) fn effect(definition: &Value) -> &'static str {
    definition["name"].as_str().and_then(manifest::effect_of).unwrap_or("-")
}

/// The tool that a D alias runs, `None` for a name that is no alias or has no tool of its own behind it.
pub(crate) fn alias_target(name: &str) -> Option<&'static str> {
    static TARGETS: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TARGETS.get_or_init(|| {
        let aliases = crate::mcp::tools().iter().filter(|tool| tool["name"].as_str().is_some_and(is_alias));
        aliases.filter_map(|tool| {
            let target = definition(&crate::mcp::operation(tool)?.replace('.', "_"))?;
            Some((tool["name"].as_str()?, target["name"].as_str()?))
        }).collect()
    }).get(name).copied()
}

/// Turns a `tools/call` of `tool_call` into the call it carries. Every transport does this first, so that routing,
/// approval and the revision check see the inner tool. Other messages stay as they are.
pub fn canonical_call(message: &mut Value) -> Result<(), ApiError> {
    if message["method"] != "tools/call" || message["params"]["name"] != "tool_call" {
        return Ok(());
    }
    let refuse = |text: &str| Err(ApiError::new("invalid_argument", text));
    let Some(call) = message["params"]["arguments"].as_object() else {
        return refuse(&format!("{MISSING_ARGUMENTS}tool_call: name"));
    };
    if let Some(key) = call.keys().find(|key| !matches!(key.as_str(), "name" | "arguments")) {
        return refuse(&format!("{UNKNOWN_ARGUMENTS}tool_call: {}", crate::mcp::echoed([key.as_str()])));
    }
    let Some(name) = call.get("name").and_then(Value::as_str) else {
        return refuse(&format!("{MISSING_ARGUMENTS}tool_call: name"));
    };
    if name == "tool_call" {
        return refuse("tool_call cannot call itself");
    }
    let arguments = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let name = name.to_owned();
    message["params"]["name"] = json!(name);
    message["params"]["arguments"] = arguments;
    Ok(())
}

/// [`canonical_call`] for a message that is only borrowed.
pub(crate) fn canonical(message: &Value) -> Result<Cow<'_, Value>, ApiError> {
    if message["params"]["name"] != "tool_call" {
        return Ok(Cow::Borrowed(message));
    }
    let mut message = message.clone();
    canonical_call(&mut message).map(|()| Cow::Owned(message))
}

/// `tool_call` never reaches its operation over MCP or `/api`: [`canonical_call`] has put the inner tool in its place.
/// Its effect is not `-`, or a client could run any tool with it as a read.
pub(crate) const TOOLS: &[ModuleTool] = &[
    ModuleTool { name: "tool_search", op: "tool.search", effect: "-", native: true, animation: true, pending_deform: true },
    ModuleTool { name: "tool_describe", op: "tool.describe", effect: "-", native: true, animation: true, pending_deform: true },
    ModuleTool { name: "tool_call", op: "tool.call", effect: "file-write", native: true, animation: true, pending_deform: true },
];

/// The effects `tool_search` filters by, as the manifest and the Studio name them.
const EFFECTS: &[&str] = &[
    "-", "session-state", "editor-state", "clipboard-write", "document-edit", "import", "project-reset", "file-write",
    "application-lifecycle",
];

pub(crate) fn tools() -> Vec<Value> {
    vec![
        tool("tool_search",
            "Find tools by what they do. Words match in the name first, then in the description; the best matches come \
             first. An empty query lists every tool by name. Read a tool's arguments with tool_describe and run it by name, \
             or with tool_call when your client only knows the tools it was given.",
            closed_schema(&[
                ("query", json!({"type": "string", "description": "Words such as rename node or eye blink."})),
                ("effect", json!({"type": "string", "enum": EFFECTS, "description": "Only tools with this effect; - is a tool that only reads."})),
                ("limit", json!({"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_ITEMS, "description": "Most tools to return, default 20."})),
            ], &[])),
        tool("tool_describe", "Read the full definition of up to 20 tools, with every argument.",
            closed_schema(&[
                ("names", json!({"type": "array", "items": {"type": "string"}, "minItems": 1, "maxItems": MAX_DESCRIBED,
                    "description": "Tool names from tool_search or the tool list."})),
            ], &["names"])),
        tool("tool_call", "Run a tool that is not in your tool list. The answer, the revision check and any approval are \
             those of that tool.",
            closed_schema(&[
                ("name", json!({"type": "string", "description": "Name of the tool to run."})),
                ("arguments", json!({"type": "object", "description": "Arguments of that tool, as tool_describe gives them."})),
            ], &["name"])),
    ]
}

pub(crate) fn dispatch(session: &mut Session, op: &str, request: &Value) -> Option<Result<Value, String>> {
    let result = match op {
        "tool.search" => search(&session.caller, request),
        "tool.describe" => describe(request),
        "tool.call" => Err(ApiError::new("invalid_argument", "tool_call works over MCP and /api: send the operation itself")),
        _ => return None,
    };
    Some(result.map_err(|error| session.fail(error.code, error.message, error.details)))
}

/// The first sentence of a description that says more than "Read only", shortened to [`MAX_SUMMARY_CHARS`].
fn summary(description: &str) -> String {
    let end = description.match_indices(". ").map(|(at, _)| at).find(|at| *at >= 20).unwrap_or(description.len());
    let sentence = description[..end].trim_end_matches('.');
    if sentence.chars().count() <= MAX_SUMMARY_CHARS {
        return sentence.to_owned();
    }
    let cut: String = sentence.chars().take(MAX_SUMMARY_CHARS).collect();
    format!("{}...", cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words))
}

/// `text` in lower case with a space before each word and none of its punctuation.
fn words(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(|word| format!(" {word}")).collect()
}

/// What a search looks at: a tool's name with the names of its aliases, its title and its description, as [`words`].
struct Entry {
    tool: &'static Value,
    name: &'static str,
    texts: [(u32, String); 3],
}

fn index() -> &'static [Entry] {
    static INDEX: OnceLock<Vec<Entry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut names: HashMap<&str, String> = HashMap::new();
        for alias in crate::mcp::tools().iter().filter_map(|tool| tool["name"].as_str()) {
            if let Some(target) = alias_target(alias) {
                *names.entry(target).or_default() += &words(alias);
            }
        }
        let mut entries: Vec<Entry> = crate::mcp::tools().iter().filter_map(|tool| {
            let name = tool["name"].as_str().filter(|name| !is_alias(name))?;
            let text = |key: &str| words(tool[key].as_str().unwrap_or_default());
            let all_names = words(name) + &names.remove(name).unwrap_or_default();
            Some(Entry { tool, name, texts: [(3, all_names), (2, text("title")), (1, text("description"))] })
        }).collect();
        entries.sort_by_key(|entry| entry.name);
        entries
    })
}

fn search(caller: &Caller, request: &Value) -> Result<Value, ApiError> {
    let invalid = |text: String| ApiError::new("invalid_argument", text);
    let query = match &request["query"] {
        Value::Null => String::new(),
        query => query.as_str().ok_or_else(|| invalid("query must be a text".into()))?.to_owned(),
    };
    let wanted = match &request["effect"] {
        Value::Null => None,
        effect => Some(effect.as_str().filter(|effect| EFFECTS.contains(effect))
            .ok_or_else(|| invalid(format!("effect must be one of {}", EFFECTS.join(", "))))?),
    };
    let limit = match &request["limit"] {
        Value::Null => DEFAULT_SEARCH_ITEMS,
        limit => limit.as_u64().filter(|limit| (1..=MAX_SEARCH_ITEMS).contains(limit))
            .ok_or_else(|| invalid(format!("limit must be 1 to {MAX_SEARCH_ITEMS}")))?,
    };
    let query = words(&query);
    // Nearly every description has a word that starts with any one letter.
    let sought: Vec<String> = query.split_whitespace().filter(|word| word.chars().count() > 1).map(|word| format!(" {word}")).collect();
    let mut found: Vec<(u32, &Entry)> = index().iter()
        .filter(|entry| !(caller.headless && is_editor_tool(entry.tool)))
        .filter(|entry| wanted.is_none_or(|wanted| effect(entry.tool) == wanted))
        .map(|entry| {
            let score = |word: &String| entry.texts.iter().filter(|(_, text)| text.contains(word)).map(|(weight, _)| weight).sum::<u32>();
            (sought.iter().map(score).sum(), entry)
        })
        .filter(|(score, _)| *score > 0 || query.is_empty())
        .collect();
    // Stable, so equal matches stay in the order of their names.
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let items: Vec<Value> = found.iter().take(limit as usize).map(|(_, entry)| {
        json!({"name": entry.name, "title": entry.tool["title"], "summary": summary(entry.tool["description"].as_str().unwrap_or_default()),
            "effect": effect(entry.tool),
            "required": entry.tool["inputSchema"].get("required").unwrap_or(&json!([]))})
    }).collect();
    Ok(json!({"items": items, "total": found.len()}))
}

fn describe(request: &Value) -> Result<Value, ApiError> {
    let names = request["names"].as_array().filter(|names| (1..=MAX_DESCRIBED).contains(&names.len()))
        .and_then(|names| names.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
        .ok_or_else(|| ApiError::new("invalid_argument", format!("names must be an array of 1 to {MAX_DESCRIBED} tool names")))?;
    let (found, missing): (Vec<&str>, Vec<&str>) = names.into_iter().partition(|name| definition(name).is_some());
    Ok(json!({
        "items": found.into_iter().filter_map(definition).collect::<Vec<_>>(),
        "missing": missing.into_iter().map(|name| crate::mcp::echoed([name])).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_profile_shortens_the_list_and_the_default_does_not() {
        assert_eq!(list(&Caller::default()), crate::mcp::tool_list());
        let core = list(&Caller { tools: ToolProfile::Core, ..Caller::default() });
        assert!(core.iter().any(|tool| tool["name"] == "node_rename"));
        assert!(core.iter().all(|tool| in_core_profile(tool["name"].as_str().unwrap())));
    }

    #[test]
    fn every_old_name_is_known_with_its_tool() {
        let old: Vec<&str> = crate::mcp::tools().iter().filter_map(|tool| tool["name"].as_str()).filter(|name| is_alias(name)).collect();
        assert_eq!(alias_target("NodeCommand_ToggleVisibility"), Some("node_enabled_toggle"));
        assert_eq!(alias_target("node_rename"), None);
        let without: Vec<&str> = old.into_iter().filter(|name| alias_target(name).is_none()).collect();
        assert_eq!(without, [crate::mcp_aliases::SCOPE_TOOL]);
    }

    #[test]
    fn every_everyday_tool_exists() {
        let missing: Vec<&str> = CORE_TOOLS.iter().copied().filter(|name| definition(name).is_none()).collect();
        assert_eq!(missing, [""; 0]);
    }

    #[test]
    fn a_wrapped_call_becomes_the_inner_call_once() {
        let call = |params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let inner = call(json!({"name": "node_rename", "arguments": {"id": 1, "name": "x"}}));
        let mut message = call(json!({"name": "tool_call", "arguments": inner["params"]}));
        canonical_call(&mut message).unwrap();
        assert_eq!(message, inner);
        canonical_call(&mut message).unwrap();
        assert_eq!(message, inner, "an ordinary call is left alone");
        let mut bare = call(json!({"name": "tool_call", "arguments": {"name": "undo"}}));
        canonical_call(&mut bare).unwrap();
        assert_eq!(bare["params"], json!({"name": "undo", "arguments": {}}));
        for arguments in [json!({}), json!({"name": "tool_call"}), json!({"name": "undo", "argument": {}}), json!(3)] {
            let mut message = call(json!({"name": "tool_call", "arguments": arguments}));
            assert_eq!(canonical_call(&mut message).unwrap_err().code, "invalid_argument", "{arguments}");
        }
    }
}
