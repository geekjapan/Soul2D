use super::{
    check_curve_keys, check_segment, emit_inserts, escape, expand_links, finite, free_storage_id,
    image_visual_attribute, linked, list, list_end, raw_inherited_field, read, required, rewrite, select_guid,
    select_json, strict_keys, topology_count_patch, track_definition_ownership, values, visual_key_changes,
    xml_document, Budget, CaffDocument, Graph, LinkedFamily, NativeAdditions, SoundVolumeDb,
};
use roxmltree::Node;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ops::Range;

pub(crate) fn edit_channel(model: &Value, request: &Value) -> Result<Value, String> {
    let op = request["op"].as_str().ok_or("missing channel operation")?;
    strict_keys(request, op, &["op", "sceneGuid", "trackGuid", "curveId", "expectedRevision"])?;
    let add = match op {
        "live2d.animation.channel.add" => true,
        "live2d.animation.channel.delete" => false,
        _ => return Err("unknown channel operation".into()),
    };
    let mut candidate = model.clone();
    let scene = select_json(&mut candidate["scenes"], "guid", request, "sceneGuid")?;
    let mut families = LinkedFamily::ALL.into_iter().filter(|family| {
        scene[family.field()]
            .as_array()
            .is_some_and(|tracks| tracks.iter().any(|track| track["guid"] == request["trackGuid"]))
    });
    let family = families.next().ok_or("channel editing requires an Image or Sound track")?;
    if families.next().is_some() {
        return Err("animation trackGuid is ambiguous".into());
    }
    let track = select_json(&mut scene[family.field()], "guid", request, "trackGuid")?;
    let id = request["curveId"].as_str().ok_or("curveId is required")?;
    match family {
        LinkedFamily::Sound => {
            if model["soul2dAnimationVersion"] != 1 {
                return Err(
                    "Sound automation requires a new Soul2D project. Existing CAN3 supports fixed volume.".into()
                );
            }
            if id != "volume" {
                return Err("the Sound channel must be volume".into());
            }
            SoundVolumeDb::parse(finite(&track["fixedVolumeDb"])?)?;
            let present = track.get("soundCurves").is_some();
            if add == present {
                return Err("Sound volume channel already in the requested state".into());
            }
            if add {
                track["soundCurves"] = json!([volume_curve()]);
            } else {
                track.as_object_mut().unwrap().remove("soundCurves");
            }
        }
        LinkedFamily::Image => {
            let channel = linked::visual_channel(id)?;
            let curves = track[channel.field()].as_array_mut().ok_or("Image channel list is missing")?;
            if let Some(index) = curves.iter().position(|curve| curve["id"] == id) {
                if add {
                    return Err("Image channel already exists".into());
                }
                curves.remove(index);
            } else if add {
                curves.push(channel.empty());
                curves.sort_by_key(|curve| linked::VISUAL.iter().position(|entry| entry.id == curve["id"]));
            } else {
                return Err("Image channel is missing".into());
            }
        }
        LinkedFamily::Guide => return Err("Guide channels are required by the Guide layout".into()),
    }
    Ok(candidate)
}

struct ImageChange<'a> {
    scene: &'a Value,
    track: &'a Value,
    added: Vec<linked::Channel>,
    removed: Vec<linked::Channel>,
}

fn changed_channels<'a>(initial: &'a Value, model: &Value) -> Result<Vec<ImageChange<'a>>, String> {
    let mut changes = Vec::new();
    let scenes: HashMap<_, _> = model["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|scene| Some((scene["guid"].as_str()?, scene)))
        .collect();
    for scene in initial["scenes"].as_array().into_iter().flatten() {
        let Some(current) = scene["guid"].as_str().and_then(|guid| scenes.get(guid)) else { continue };
        let tracks: HashMap<_, _> = current["imageTracks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|track| Some((track["guid"].as_str()?, track)))
            .collect();
        for track in scene["imageTracks"].as_array().into_iter().flatten() {
            let Some(after) = track["guid"].as_str().and_then(|id| tracks.get(id)) else { continue };
            let mut change = ImageChange { scene, track, added: Vec::new(), removed: Vec::new() };
            for field in ["visualCurves", "pointChannels"] {
                let old = track[field].as_array().ok_or("missing Image channels")?;
                let new = after[field].as_array().ok_or("missing Image channels")?;
                for channel in linked::VISUAL.into_iter().filter(|channel| channel.field() == field) {
                    let had = old.iter().any(|curve| curve["id"] == channel.id);
                    let has = new.iter().any(|curve| curve["id"] == channel.id);
                    if has == had {
                        continue;
                    }
                    linked::visual_channel(channel.id)?;
                    if has {
                        change.added.push(channel);
                    } else {
                        change.removed.push(channel);
                    }
                }
            }
            if !change.added.is_empty() || !change.removed.is_empty() {
                changes.push(change);
            }
        }
    }
    Ok(changes)
}

pub(super) fn rewrite_images(container: &CaffDocument, initial: &Value, model: &Value) -> Result<Vec<u8>, String> {
    let changes = changed_channels(initial, model)?;
    if changes.is_empty() {
        return rewrite(container, initial, model);
    }
    if read(container)? != *initial {
        return Err("animation template differs from initial source".into());
    }
    let xml = container.main_xml();
    let text = std::str::from_utf8(&xml).map_err(|_| "animation XML is not UTF-8")?;
    let document = xml_document(text)?;
    let graph = Graph::new(&document)?;
    let shared = document
        .root_element()
        .children()
        .find(|node| node.has_tag_name("shared"))
        .ok_or("animation XML lacks a shared section")?;
    let animation = graph.resolve(
        document
            .root_element()
            .children()
            .find(|node| node.has_tag_name("main"))
            .and_then(|node| node.children().find(Node::is_element))
            .ok_or("animation main is missing")?,
    )?;
    let mut budget = Budget::new(5_000_000);
    let mut additions = NativeAdditions::linked(&document)?;
    let mut patches = Vec::new();
    let mut base = initial.clone();
    for change in changes {
        let scene = select_guid(&graph, list(&graph, animation, "_scenes", &mut budget)?, &change.scene["guid"])?;
        let sources = raw_inherited_field(required(&graph, scene, "trackSourceSet")?, "_sources")?;
        let track = select_guid(&graph, values::list(&graph, sources, &mut budget)?, &change.track["guid"])?;
        let owner = sources
            .children()
            .find(|node| node.is_element() && node.attribute("xs.ref") == track.attribute("xs.id"))
            .ok_or("Image track lacks direct membership")?;
        track_definition_ownership(&graph, owner, scene, shared, change.track, &mut budget)?;
        image_patches(text, &graph, track, &change, &mut additions, &mut patches, &mut budget)?;
        let scene = select_json(&mut base["scenes"], "guid", change.scene, "guid")?;
        let row = select_json(&mut scene["imageTracks"], "guid", change.track, "guid")?;
        for channel in &change.removed {
            row[channel.field()].as_array_mut().unwrap().retain(|curve| curve["id"] != channel.id);
        }
        for channel in &change.added {
            let curves = row[channel.field()].as_array_mut().unwrap();
            curves.push(channel.empty());
            curves.sort_by_key(|curve| linked::VISUAL.iter().position(|entry| entry.id == curve["id"]));
        }
    }
    if !additions.definitions.is_empty() {
        emit_inserts(
            &mut patches,
            [None].into_iter(),
            &[],
            &list_end(shared, text)?,
            [additions.definitions].into_iter(),
        );
    }
    let expanded = expand_links(container, text, patches)?;
    rewrite(&expanded, &base, model)
}

fn image_patches(
    text: &str,
    graph: &Graph<'_, '_>,
    track: Node<'_, '_>,
    change: &ImageChange<'_>,
    additions: &mut NativeAdditions,
    patches: &mut Vec<(Range<usize>, String)>,
    budget: &mut Budget,
) -> Result<(), String> {
    let track_id = escape(track.attribute("xs.id").ok_or("Image track lacks shared storage")?);
    let effect = required(graph, track, "visualEffect")?;
    let members = raw_inherited_field(effect, "attrList")?;
    let map = raw_inherited_field(effect, "attrMap")?;
    if !effect.has_tag_name("CMvEffect_VisualDefault")
        || !members.has_tag_name("array")
        || !map.has_tag_name("hash_map")
        || map.attribute("keyType") == Some("string")
    {
        return Err("Image channel editing requires a VisualDefault attribute list and CAttrId map".into());
    }
    let mut indexed = HashMap::new();
    for member in members.children().filter(Node::is_element) {
        let attribute = graph.resolve(member)?;
        let id = required(graph, attribute, "id")?.attribute("idstr").ok_or("Image channel lacks an ID")?;
        if indexed.insert(id, (member, attribute, None)).is_some() {
            return Err("duplicate Image channel membership".into());
        }
    }
    for entry in map.children().filter(Node::is_element) {
        let id = required(graph, entry, "key")?.attribute("idstr").ok_or("Image map key is missing")?;
        let (_, target, slot) = indexed.get_mut(id).ok_or("Image map key has no matching list member")?;
        if *target != required(graph, entry, "value")? || slot.replace(entry).is_some() {
            return Err("Image map differs from its attribute list".into());
        }
    }
    if indexed.values().any(|(_, _, entry)| entry.is_none()) {
        return Err("Image channel has no map entry".into());
    }
    for channel in &change.removed {
        let (member, attribute, entry) = indexed.get(channel.id).ok_or("Image channel has no storage")?;
        if image_visual_attribute(graph, track, channel.id, budget)? != *attribute {
            return Err("Image channel storage differs from its membership".into());
        }
        let named = raw_inherited_field(effect, channel.name)?;
        for node in [*member, *attribute, entry.unwrap(), named] {
            patches.push((node.range(), String::new()));
        }
    }
    let mut listed = String::new();
    let mut mapped = String::new();
    let mut named = String::new();
    for &channel in &change.added {
        let (id, name, tag) = (channel.id, channel.name, channel.tag());
        if indexed.contains_key(id) || effect.descendants().any(|node| node.attribute("xs.n") == Some(name)) {
            return Err("Image channel is present in unsupported or incomplete storage".into());
        }
        let storage = escape(&free_storage_id(&mut additions.reserved, &format!("soul2d-channel-{track_id}-{id}")));
        let serial = additions.serial()?;
        additions.definitions.push_str(&channel.definition(LinkedFamily::Image, &track_id, &storage, &serial));
        listed.push_str(&format!(r#"<{tag} xs.ref="{storage}"/>"#));
        mapped.push_str(&format!(
            r#"<entry><CAttrId xs.n="key" idstr="{id}"/><{tag} xs.n="value" xs.ref="{storage}"/></entry>"#
        ));
        named.push_str(&format!(r#"<{tag} xs.n="{name}" xs.ref="{storage}"/>"#));
    }
    let count = indexed.len() - change.removed.len() + change.added.len();
    for (node, xml) in [(members, listed), (map, mapped), (effect, named)] {
        if node != effect {
            patches.push(topology_count_patch(node, count)?);
        }
        if !xml.is_empty() {
            emit_inserts(patches, [None].into_iter(), &[], &list_end(node, text)?, [xml].into_iter());
        }
    }
    Ok(())
}

fn volume_curve() -> Value {
    json!({"id":"volume","points":[],"curveTypes":[]})
}

fn validate_volume(curves: &Value) -> Result<(), String> {
    let [curve] = curves.as_array().ok_or("volume channel must be a list")?.as_slice() else {
        return Err("Sound supports one volume curve".into());
    };
    check_curve_keys(curve)?;
    visual_key_changes(&volume_curve(), curve, "Sound")?;
    for (index, point) in curve["points"].as_array().unwrap().iter().enumerate() {
        if point["anchor"]["frame"].as_i64().and_then(|v| i32::try_from(v).ok()).is_none() {
            return Err("Sound frame must fit signed i32".into());
        }
        for side in ["anchor", "previous", "next"] {
            SoundVolumeDb::parse(finite(&point[side]["value"])?)?;
        }
        check_segment(curve, index)?;
    }
    Ok(())
}

fn volume_field<'d, 'i>(track: Node<'d, 'i>) -> Result<Option<Node<'d, 'i>>, String> {
    let mut fields = track
        .children()
        .filter(|node| node.has_tag_name("Soul2DVolume") || node.attribute("xs.n") == Some("soul2dVolume"));
    let Some(field) = fields.next() else { return Ok(None) };
    if fields.next().is_some()
        || !field.has_tag_name("Soul2DVolume")
        || field.attributes().count() != 2
        || field.attribute("xs.n") != Some("soul2dVolume")
        || field.attribute("version") != Some("1")
        || field.children().count() != 1
        || !field.first_child().is_some_and(|child| child.is_text())
    {
        return Err("unsupported Soul2D volume storage".into());
    }
    Ok(Some(field))
}

pub(super) fn read_volume(track: Node<'_, '_>, entry: &mut Value, budget: &mut Budget) -> Result<(), String> {
    if let Some(field) = volume_field(track)? {
        let raw = field.text().ok_or("missing Soul2D volume keys")?;
        budget.consume(raw.len())?;
        let curves = serde_json::from_str(raw).map_err(|_| "invalid Soul2D volume keys")?;
        validate_volume(&curves)?;
        entry["soundCurves"] = curves;
    }
    Ok(())
}

pub(super) fn volume_patch(
    text: &str,
    track: Node<'_, '_>,
    old: &Value,
    new: &Value,
    patches: &mut Vec<(Range<usize>, String)>,
) -> Result<(), String> {
    let curves = new.get("soundCurves");
    if old.get("soundCurves") == curves {
        return Ok(());
    }
    if track.document().root_element().attribute("soul2dAnimationVersion") != Some("1") {
        return Err("Sound automation requires a new Soul2D project".into());
    }
    let xml = if let Some(curves) = curves {
        validate_volume(curves)?;
        format!(r#"<Soul2DVolume xs.n="soul2dVolume" version="1">{}</Soul2DVolume>"#, escape(&curves.to_string()))
    } else {
        String::new()
    };
    if let Some(storage) = volume_field(track)? {
        patches.push((storage.range(), xml));
    } else if curves.is_some() {
        emit_inserts(patches, [None].into_iter(), &[], &list_end(track, text)?, [xml].into_iter());
    }
    Ok(())
}

pub(super) fn project_volume(source: &Value, target: &mut Value) {
    if let Some(curves) = source.get("soundCurves") {
        target["soundCurves"] = curves.clone();
    } else if let Some(fields) = target.as_object_mut() {
        fields.remove("soundCurves");
    }
}
