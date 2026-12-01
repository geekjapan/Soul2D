use crate::animation_source::escape;
use crate::authoring_edit::{validate_id, validate_name, XmlPatch};
use crate::authoring_graph::Graph;
use crate::authoring_values::{list, required_field, Budget};
use roxmltree::{Document, Node};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// The palette creates a NORMAL parameter in the root group when no group is selected.
pub(crate) fn add(model: &Value, request: &Value, guid: &str) -> Result<Value, String> {
    let parameters = model["parameters"].as_array().ok_or("authoring model lacks parameters")?;
    let used: HashSet<_> = parameters.iter().filter_map(|p| p["id"].as_str()).collect();
    let id = match request.get("id") {
        Some(id) => id.as_str().ok_or("id must be a string")?.to_owned(),
        None => (1..).map(|n| if n == 1 { "Param".into() } else { format!("Param{n}") })
            .find(|id| !used.contains(id.as_str())).unwrap(),
    };
    validate_id(&id)?;
    if used.contains(id.as_str()) { return Err(format!("id {id} is already used")); }
    let name = request.get("name").map_or(Ok(id.as_str()), |v| v.as_str().ok_or("name must be a string"))?;
    validate_name(name)?;
    if name.trim().is_empty() { return Err("name must not be blank".into()); }
    let number = |key, fallback: f32| -> Result<f64, String> {
        let value = match request.get(key) {
            None => fallback,
            Some(v) => v.as_f64().ok_or_else(|| format!("{key} must be a number"))? as f32,
        };
        if !value.is_finite() { return Err(format!("{key} must fit a finite native float")); }
        // The source reader returns the decimal value of the serialized native float.
        value.to_string().parse().map_err(|_| format!("invalid {key}"))
    };
    let (min, max, default) = (number("minimum", -30.)?, number("maximum", 30.)?, number("default", 0.)?);
    if !(min < max && min <= default && default <= max) { return Err("invalid new parameter range or default".into()); }
    let repeat = request.get("repeat").map_or(Ok(false), |v| v.as_bool().ok_or("repeat must be a boolean"))?;
    let mut candidate = model.clone();
    candidate["parameters"].as_array_mut().unwrap().push(json!({"guid":guid, "id":id, "name":name,
        "minimum":min, "maximum":max, "default":default, "repeat":repeat, "parameterType":"NORMAL"}));
    Ok(candidate)
}

/// Give the inserted row a private temporary ID until the opened owner is renamed or removed.
/// An opaque consumer may still own the opened CParameterId even after the parameter is deleted.
pub(super) fn staging_ids<'a>(initial: &Value, model: &'a Value, additions: &[crate::authoring_copy::Addition])
    -> HashMap<&'a str, String> {
    let mut staged = HashMap::new();
    if additions.is_empty() { return staged; }
    let original: HashSet<_> = initial["parameters"].as_array().into_iter().flatten().filter_map(|p| p["id"].as_str()).collect();
    let current = model["parameters"].as_array().into_iter().flatten();
    let added: HashSet<_> = additions.iter().map(|a| a.guid()).collect();
    let mut free = (1..).map(|n| format!("Soul2DTemporary{n}"));
    let reserved: HashSet<_> = current.clone().filter_map(|p| p["id"].as_str()).collect();
    for p in current {
        if let (Some(guid), Some(id)) = (p["guid"].as_str(), p["id"].as_str()) {
            if added.contains(guid) && original.contains(id) {
                staged.insert(guid, free.find(|id| !original.contains(id.as_str()) && !reserved.contains(id.as_str())).unwrap());
            }
        }
    }
    staged
}

pub(super) struct Storage<'d, 'i> {
    pub sources: Node<'d, 'i>,
    pub members: Node<'d, 'i>,
    parent_ref: String,
    insert_at: usize,
    definitions: String,
    existing_guids: HashSet<&'d str>,
}

fn allocate(id: String, taken: &mut HashSet<String>, serial: &mut u64) -> Result<String, String> {
    if !taken.insert(id.clone()) { return Err("new authoring XML identifier already exists".into()); }
    *serial = serial.checked_add(1).ok_or("authoring object serials exhausted")?;
    Ok(id)
}

fn inline<'d, 'i>(owner: Node<'d, 'i>, name: &str, tag: &str) -> Result<Node<'d, 'i>, String> {
    let mut fields = owner.children().filter(|n| n.attribute("xs.n") == Some(name));
    let node = fields.next().filter(|n| n.has_tag_name(tag) && n.attribute("xs.ref").is_none()
        && n.attribute("xs.id").is_none()).ok_or_else(|| format!("{name} requires private {tag} storage"))?;
    if fields.next().is_some() { return Err(format!("ambiguous authoring field {name}")); }
    Ok(node)
}

fn mixed_reference(node: Node<'_, '_>) -> bool {
    node.attribute("xs.ref").is_some() && (node.attributes().any(|a| !matches!(a.name(), "xs.ref" | "xs.n"))
        || node.children().any(|n| n.is_element() || n.is_text() && n.text().is_some_and(|v| !v.trim().is_empty())))
}

impl<'d, 'i> Storage<'d, 'i> {
    pub fn open(text: &str, doc: &'d Document<'i>, graph: &Graph<'d, 'i>, model: Node<'d, 'i>,
        taken: &mut HashSet<String>, serial: &mut u64, patches: &mut Vec<XmlPatch>) -> Result<Self, String> {
        let sources = inline(inline(model, "parameterSourceSet", "CParameterSourceSet")?, "_sources", "carray_list")?;
        let resolve_slot = |owner: Node<'d, 'i>, name: &str, tag: &str| -> Result<Node<'d, 'i>, String> {
            let mut fields = owner.children().filter(|n| n.attribute("xs.n") == Some(name));
            let slot = fields.next().filter(|n| n.has_tag_name(tag)).ok_or_else(|| format!("invalid {name} storage"))?;
            if fields.next().is_some() || mixed_reference(slot) {
                return Err(format!("ambiguous {name} storage"));
            }
            let resolved = graph.resolve(slot)?;
            if !resolved.has_tag_name(tag) { return Err(format!("invalid {name} reference")); }
            Ok(resolved)
        };
        let root = resolve_slot(model, "rootParameterGroup", "CParameterGroup")?;
        let set = required_field(graph, model, "parameterGroupSet")?;
        let group_list = required_field(graph, set, "_groups")?;
        if group_list.children().filter(|n| n.is_element()).any(|n| !n.has_tag_name("CParameterGroup") || mixed_reference(n)) {
            return Err("invalid registered parameter group".into());
        }
        let groups = list(graph, group_list, &mut Budget::new(1_000_000))?;
        if groups.iter().filter(|g| **g == root).count() != 1 {
            return Err("authoring model lacks a unique registered root parameter group".into());
        }
        inline(root, "parentGroupGuid", "null")?;
        let members = inline(root, "_childGuids", "carray_list")?;
        let gid = resolve_slot(root, "guid", "CParameterGroupGuid")?;
        let uuid = gid.attribute("uuid").filter(|v| !v.trim().is_empty()).ok_or("invalid root parameter group GUID")?;
        let mut group_guids = HashSet::from([uuid]);
        for other in groups.into_iter().filter(|g| *g != root) {
            if !other.has_tag_name("CParameterGroup") || !graph.guid(other)?.is_some_and(|g| !g.trim().is_empty() && group_guids.insert(g))
                || crate::authoring_values::guid_field(graph, other, "parentGroupGuid")?.is_none()
                || graph.field(other, "_childGuids")? == Some(members) {
                return Err("ambiguous root parameter group identity or membership".into());
            }
        }
        if let Some(tail) = members.last_element_child().filter(|n| n.has_tag_name("CParameterGuid")) {
            let tail_guid = graph.resolve(tail)?.attribute("uuid").ok_or("root parameter group member lacks a GUID")?;
            let mut matched = false;
            for parameter in graph.source_list(model, "parameterSourceSet")? {
                if graph.guid(parameter)? == Some(tail_guid) {
                    if matched || crate::authoring_values::bool_field(graph, parameter, "combined", false)? {
                        return Err("ambiguous or unpaired last parameter in root group".into());
                    }
                    matched = true;
                }
            }
            if !matched { return Err("unknown last parameter in root group".into()); }
        }
        let mut shared = doc.root_element().children().filter(|n| n.has_tag_name("shared"));
        let shared_node = shared.next().ok_or("authoring model lacks shared GUID storage")?;
        if shared.next().is_some() { return Err("ambiguous shared GUID storage".into()); }
        let insert_at = shared_node.first_element_child().ok_or("authoring shared storage has no definitions")?.range().start;
        let mut definitions = String::new();
        let parent_ref = if gid.parent_element() == Some(shared_node) {
            escape(gid.attribute("xs.id").ok_or("shared root GUID lacks an identifier")?)
        } else {
            // A group without parameters stores its own GUID inline. Cubism resolves references to shared definitions.
            if gid != inline(root, "guid", "CParameterGroupGuid")? { return Err("root GUID is not private inline storage".into()); }
            let range = gid.range();
            let raw = text[range.clone()].strip_suffix("/>").ok_or("root parameter group GUID must be a literal")?;
            let field = gid.attribute_node("xs.n").unwrap().range();
            let id = allocate("#soul2d-root-parameter-guid".into(), taken, serial)?;
            definitions.push_str(&raw[..field.start - range.start]);
            definitions.push_str(&raw[field.end - range.start..]);
            if gid.attribute("xs.idx").is_none() { definitions.push_str(&format!(" xs.idx=\"{serial}\"")); }
            definitions.push_str(&format!(" xs.id=\"{id}\"/>"));
            patches.push(XmlPatch { range, value: format!("<CParameterGroupGuid xs.n=\"guid\" xs.ref=\"{id}\"/>") });
            id
        };
        let imports: Vec<_> = doc.root().children().filter_map(|n| n.pi())
            .filter(|p| p.target == "import").filter_map(|p| p.value.map(str::trim)).collect();
        let mut missing = String::new();
        for class in ["com.live2d.cubism.doc.model.id.CParameterId", "com.live2d.cubism.doc.model.param.CParameterSource",
            "com.live2d.cubism.doc.model.param.CParameterSource$Type", "com.live2d.type.CParameterGuid",
            "com.live2d.type.CParameterGroupGuid"] {
            let tag = class.rsplit(['.', '$']).next().unwrap();
            if imports.iter().any(|other| other.rsplit(['.', '$']).next() == Some(tag) && *other != class) {
                return Err(format!("conflicting authoring class import for {tag}"));
            }
            if !imports.contains(&class) { missing.push_str(&format!("<?import {class}?>\n")); }
        }
        if !missing.is_empty() {
            let start = doc.root_element().range().start;
            patches.push(XmlPatch { range: start..start, value: missing });
        }
        Ok(Self { sources, members, parent_ref, insert_at, definitions,
            existing_guids: doc.descendants().filter_map(|n| n.attribute("uuid")).collect() })
    }

    pub fn parameter(&mut self, entry: &Value, id: &str, taken: &mut HashSet<String>, serial: &mut u64)
        -> Result<(String, String), String> {
        let guid = entry["guid"].as_str().ok_or("new parameter lacks a GUID")?;
        if self.existing_guids.contains(guid) { return Err("new parameter GUID already exists in the CMO3".into()); }
        let note = entry["id"].as_str().ok_or("new parameter lacks an ID")?;
        let name = escape(entry["name"].as_str().ok_or("new parameter lacks a name")?);
        // Physics edits can retain this reference through deletion of an earlier unsaved parameter.
        let alias = allocate(format!("#soul2d-parameter-{guid}"), taken, serial)?;
        self.definitions.push_str(&format!("<CParameterGuid uuid=\"{guid}\" note=\"{note}\" xs.id=\"{alias}\" xs.idx=\"{serial}\"/>"));
        let (min, max, default, repeat) = (&entry["minimum"], &entry["maximum"], &entry["default"], &entry["repeat"]);
        let parent = &self.parent_ref;
        let row = format!("<CParameterSource><i xs.n=\"decimalPlaces\">3</i><CParameterGuid xs.n=\"guid\" xs.ref=\"{alias}\"/>\
            <f xs.n=\"snapEpsilon\">0.001</f><f xs.n=\"minValue\">{min}</f><f xs.n=\"maxValue\">{max}</f>\
            <f xs.n=\"defaultValue\">{default}</f><b xs.n=\"isRepeat\">{repeat}</b><CParameterId xs.n=\"id\" idstr=\"{id}\"/>\
            <Type xs.n=\"paramType\" v=\"NORMAL\"/><s xs.n=\"name\">{name}</s><s xs.n=\"description\"/><b xs.n=\"combined\">false</b>\
            <CParameterGroupGuid xs.n=\"parentGroupGuid\" xs.ref=\"{parent}\"/></CParameterSource>");
        Ok((row, format!("<CParameterGuid xs.ref=\"{alias}\"/>")))
    }

    pub fn definitions_patch(self) -> XmlPatch {
        XmlPatch { range: self.insert_at..self.insert_at, value: self.definitions }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring_copy::Addition;
    use crate::authoring_delete::delete_parameter;
    use crate::authoring_edit::{rewrite_with_copies, set_id, tests::test_container};
    use crate::{authoring_scene, caff::CaffDocument};

    const EMPTY: &str = include_str!("../tests/fixtures/empty-parameter-group.xml");
    fn addition(guid: &str) -> Addition { Addition::Parameter(guid.into()) }

    #[test]
    fn first_parameter_and_unsaved_id_reuse_preserve_external_id_ownership() {
        let empty = test_container(EMPTY);
        let origin = authoring_scene::read(&empty).unwrap();
        let first = add(&origin, &json!({"name":"First & <one>"}), "first-guid").unwrap();
        let bytes = rewrite_with_copies(&empty, &origin, &first, &[addition("first-guid")]).unwrap();
        let source = String::from_utf8(CaffDocument::parse(&bytes).unwrap().main_xml()).unwrap();
        assert!(source.contains("First &amp; &lt;one&gt;"));
        let external = "<CParameterId xs.ref=\"random-pose-id\"/>";
        let original_xml = source.replace("<CParameterId xs.n=\"id\" idstr=\"Param\"/>",
            "<CParameterId xs.n=\"id\" xs.ref=\"random-pose-id\"/>")
            .replace("<shared>", "<shared><CParameterId xs.id=\"random-pose-id\" idstr=\"Param\"/>")
            .replace("</main>", &format!("<RandomPose>{external}</RandomPose></main>"));
        let original = test_container(&original_xml);
        let opened = authoring_scene::read(&original).unwrap();
        assert_eq!(opened, first);
        for (edited, external_id) in [
            (set_id(&opened, &json!({"guid":"first-guid","id":"Renamed"})).unwrap(), "Renamed"),
            (delete_parameter(&opened, &json!({"guid":"first-guid"})).unwrap(), "Param"),
        ] {
            let replacement = add(&edited, &json!({}), "replacement-guid").unwrap();
            let saved = rewrite_with_copies(&original, &opened, &replacement, &[addition("replacement-guid")]).unwrap();
            let saved = CaffDocument::parse(&saved).unwrap();
            assert_eq!(authoring_scene::read(&saved).unwrap(), replacement);
            let xml = String::from_utf8(saved.main_xml()).unwrap();
            assert!(xml.contains(external) && xml.contains(&format!("xs.id=\"random-pose-id\" idstr=\"{external_id}\"")));
            assert!(!xml.contains("Soul2DTemporary"));
        }
    }

    #[test]
    fn removing_an_earlier_unsaved_parameter_keeps_the_survivors_guid_reference() {
        let container = test_container(EMPTY);
        let origin = authoring_scene::read(&container).unwrap();
        let a = add(&origin, &json!({}), "first-guid").unwrap();
        let both = add(&a, &json!({}), "second-guid").unwrap();
        let additions = [addition("first-guid"), addition("second-guid")];
        let survivor = delete_parameter(&both, &json!({"guid":"first-guid"})).unwrap();
        for model in [&both, &survivor] {
            let bytes = rewrite_with_copies(&container, &origin, model, &additions).unwrap();
            let saved = CaffDocument::parse(&bytes).unwrap();
            assert_eq!(authoring_scene::read(&saved).unwrap(), *model);
            let xml = String::from_utf8(saved.main_xml()).unwrap();
            let doc = Document::parse(&xml).unwrap();
            let graph = Graph::new(&doc).unwrap();
            let refs: Vec<_> = doc.descendants().filter(|n| n.attribute("xs.ref") == Some("#soul2d-parameter-second-guid")).collect();
            assert_eq!(refs.len(), 2);
            assert!(refs.iter().all(|n| graph.resolve(*n).unwrap().attribute("uuid") == Some("second-guid")));
        }
    }

    #[test]
    fn refuses_ambiguous_root_and_exhausted_identifiers() {
        let sibling = "<CParameterGroup><CParameterGroupGuid xs.n=\"guid\" uuid=\"other-group\"/><null xs.n=\"parentGroupGuid\"/>\
            <carray_list xs.n=\"_childGuids\" count=\"0\"/></CParameterGroup>";
        for xml in [
            EMPTY.replace("count=\"1\"><CParameterGroup xs.ref=\"root-group\"/>",
                &format!("count=\"2\"><CParameterGroup xs.ref=\"root-group\"/>{sibling}")),
            EMPTY.replace("xs.n=\"rootParameterGroup\" xs.ref", "xs.n=\"rootParameterGroup\" note=\"mixed\" xs.ref"),
            EMPTY.replace("xs.id=\"root-part\"", "xs.id=\"root-part\" xs.idx=\"18446744073709551615\""),
            EMPTY.replace("xs.id=\"root-part\"", "xs.id=\"root-part\" xs.idx=\"broken\""),
        ] {
            let container = test_container(&xml);
            let model = authoring_scene::read(&container).unwrap();
            let next = add(&model, &json!({}), "fresh-guid").unwrap();
            assert!(rewrite_with_copies(&container, &model, &next, &[addition("fresh-guid")]).is_err());
        }
    }
}
