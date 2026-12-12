use super::{
    direct_reference, escape, free_storage_id, group_children, list, raw_inherited_field, required, Budget, Graph,
    LinkedFamily, LinkedTrackAddition, NativeAdditions, ResourceKind,
};
use crate::animation_clone::{ResourceClone, TrackClone};
use roxmltree::Node;
use serde_json::{json, Value};

#[derive(Clone, Copy)]
pub(super) enum ChannelKind {
    Point,
    Scalar(i32),
    FrameStep,
    FixedVolume,
}

#[derive(Clone, Copy)]
pub(super) struct Channel {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ChannelKind,
}

use ChannelKind::{FixedVolume, FrameStep, Point, Scalar};

pub(super) const VISUAL: [Channel; 9] = [
    Channel { id: "xy", name: "attrXY", kind: Point },
    Channel { id: "scalex", name: "attrScaleX", kind: Scalar(1) },
    Channel { id: "scaley", name: "attrScaleY", kind: Scalar(1) },
    Channel { id: "rotate", name: "attrRotate", kind: Scalar(0) },
    Channel { id: "shear", name: "attrShear", kind: Scalar(0) },
    Channel { id: "anchor", name: "attrAnchorXY", kind: Point },
    Channel { id: "opacity", name: "attrOpacity", kind: Scalar(1) },
    Channel { id: "artPathWidth", name: "attrArtPathWidth", kind: Scalar(1) },
    Channel { id: "frameStep", name: "attrFrameStep", kind: FrameStep },
];

const VOLUME: Channel = Channel { id: "volume", name: "attrVolume", kind: FixedVolume };
const GUIDE_FRAME: Channel = Channel { id: "guideimageno", name: "attrImageNo", kind: Scalar(0) };

impl Channel {
    pub fn field(self) -> &'static str {
        match self.kind {
            Point => "pointChannels",
            _ => "visualCurves",
        }
    }

    pub fn tag(self) -> &'static str {
        match self.kind {
            Point => "CMvAttrPt",
            Scalar(_) | FixedVolume => "CMvAttrF",
            FrameStep => "CMvAttrI",
        }
    }

    pub fn empty(self) -> Value {
        match self.kind {
            Point => json!({"id":self.id,"points":[]}),
            _ => json!({"id":self.id,"points":[],"curveTypes":[]}),
        }
    }

    pub(super) fn definition(self, family: LinkedFamily, track: &str, storage: &str, serial: &str) -> String {
        let track_tag = family.native_tag();
        let tag = self.tag();
        let id = self.id;
        let attr = format!(r#"<{tag} xs.n="attr" xs.ref="{storage}"/>"#);
        let data = match self.kind {
            Point => format!(
                "<CXY_TNSSequence xs.n=\"valueDataXY\">{attr}<array xs.n=\"points\" count=\"0\" type=\"CPtTNS\"/>\
                    <GVector2 xs.n=\"basePt\"><f xs.n=\"x\">0</f><f xs.n=\"y\">0</f></GVector2></CXY_TNSSequence>"
            ),
            FrameStep => format!(
                "<CIntSequence xs.n=\"valueData\">{attr}<array xs.n=\"points\" count=\"0\"/><d xs.n=\"baseValue\">1\
                    </d></CIntSequence>"
            ),
            Scalar(base) => format!(
                "<CMutableSequence xs.n=\"valueData\"><ACValueSequence xs.n=\"super\">{attr}\
                    <d xs.n=\"curMin\">{base}</d><d xs.n=\"curMax\">{base}</d><null xs.n=\"keyPts2\"/>\
                    <i xs.n=\"keyMin\">0</i><i xs.n=\"keyMax\">0</i><d xs.n=\"lastValue\">NaN</d><i xs.n=\"lastPos\">-1\
                    </i><d xs.n=\"baseValue\">{base}</d></ACValueSequence>\
                    <array xs.n=\"points\" count=\"0\" type=\"CBezierPt\"/>\
                    <carray_list xs.n=\"curveTypes\" count=\"0\"/></CMutableSequence>"
            ),
            FixedVolume => format!(
                "<CFixedSequence xs.n=\"valueData\">{attr}<d xs.n=\"baseValue\">0</d><d xs.n=\"curMin\">0</d>\
                    <d xs.n=\"curMax\">0</d></CFixedSequence><d xs.n=\"rangeMin\">-48</d><d xs.n=\"rangeMax\">6</d>\
                    <b xs.n=\"isRepeat\">false</b><d xs.n=\"repeatMin\">-1.7976931348623157E308</d>\
                    <d xs.n=\"repeatMax\">1.7976931348623157E308</d><null xs.n=\"linked_keyFormsForObject\"/>"
            ),
        };
        format!(
            "<{tag} xs.id=\"{storage}\"{serial}><ICMvAttr xs.n=\"super\"><CAttrId xs.n=\"id\" idstr=\"{id}\"/>\
            <{track_tag} xs.n=\"track\" xs.ref=\"{track}\"/></ICMvAttr>{data}</{tag}>"
        )
    }
}

pub(super) fn visual_channel(id: &str) -> Result<Channel, String> {
    VISUAL
        .into_iter()
        .find(|channel| channel.id == id && matches!(channel.kind, Scalar(_) | Point))
        .ok_or_else(|| "unsupported visual channel".into())
}

pub(super) fn scalar_channels() -> impl Iterator<Item = Channel> {
    VISUAL.into_iter().filter(|channel| matches!(channel.kind, Scalar(_)))
}

pub(super) fn point_channels() -> impl Iterator<Item = Channel> {
    VISUAL.into_iter().filter(|channel| matches!(channel.kind, Point))
}

impl LinkedFamily {
    pub(super) const ALL: [Self; 3] = [Self::Image, Self::Guide, Self::Sound];

    pub(super) fn resource_kind(self) -> ResourceKind {
        match self {
            Self::Image => ResourceKind::Image,
            Self::Guide => ResourceKind::Guide,
            Self::Sound => ResourceKind::Sound,
        }
    }

    pub(super) fn initialize(self, track: &mut Value) {
        match self {
            Self::Sound => track["fixedVolumeDb"] = json!(0.0),
            Self::Image | Self::Guide => {
                track["visualCurves"] = scalar_channels().map(Channel::empty).collect();
                track["pointChannels"] = point_channels().map(Channel::empty).collect();
            }
        }
    }
}

impl NativeAdditions {
    pub(super) fn linked(document: &roxmltree::Document<'_>) -> Result<Self, String> {
        let mut next_idx = None;
        let mut reserved = std::collections::HashSet::new();
        for node in document.descendants() {
            for id in [node.attribute("xs.id"), node.attribute("xs.ref")].into_iter().flatten() {
                reserved.insert(id.to_owned());
            }
            if let Some(value) = node.attribute("xs.idx") {
                let value = value.parse::<u64>().map_err(|_| "invalid animation serial number")?;
                next_idx = Some(next_idx.map_or(value, |old: u64| old.max(value)));
            }
        }
        Ok(Self { next_idx, reserved, definitions: String::new(), track_guid_tag: String::new() })
    }

    pub(super) fn serial(&mut self) -> Result<String, String> {
        let Some(last) = self.next_idx.as_mut() else { return Ok(String::new()) };
        *last = last.checked_add(1).ok_or("animation serial numbers overflow")?;
        Ok(format!(r#" xs.idx="{last}""#))
    }
}

pub(super) fn blank_resource(
    kind: ResourceKind,
    resource: &Value,
    storage: &str,
    additions: &mut NativeAdditions,
) -> Result<ResourceClone, String> {
    let guid = escape(resource["guid"].as_str().ok_or("linked resource lacks a GUID")?);
    let name = escape(resource["name"].as_str().ok_or("linked resource lacks a name")?);
    let path = escape(resource["sourceFile"].as_str().ok_or("linked resource lacks its path")?);
    let guid_id = free_storage_id(&mut additions.reserved, &format!("{storage}-guid"));
    let identity = escape(&guid_id);
    let storage = escape(storage);
    let tag = kind.native_tag();
    let guid_serial = additions.serial()?;
    let serial = additions.serial()?;
    let definitions = format!(
        r#"<CResourceGuid xs.id="{identity}" uuid="{guid}"{guid_serial}/>
        <CResourceData xs.id="{storage}"{serial}>
            <{tag} xs.n="resourceRef">
                <CResourceGuid xs.n="guid" xs.ref="{identity}"/>
                <s xs.n="name">{name}</s>
                <s xs.n="srcFile">{path}</s>
            </{tag}>
        </CResourceData>"#
    );
    Ok(ResourceClone { definitions, guid_id })
}

fn resource_link(
    graph: &Graph<'_, '_>,
    animation: Node<'_, '_>,
    family: LinkedFamily,
    uuid: &str,
    budget: &mut Budget,
) -> Result<String, String> {
    let manager = required(graph, animation, "resourceManager")?;
    for entry in list(graph, manager, "_resourceRefList", budget)? {
        let resource = required(graph, entry, "resourceRef")?;
        if !resource.has_tag_name(family.resource_kind().native_tag()) || graph.guid(resource)? != Some(uuid) {
            continue;
        }
        let field = raw_inherited_field(resource, "guid")?;
        let guid = graph.resolve(field)?;
        if !guid.has_tag_name("CResourceGuid") || guid.has_children() || guid.attribute("uuid") != Some(uuid) {
            return Err("linked track requires a CResourceGuid".into());
        }
        if field == guid && field.attribute("xs.id").is_none() {
            return Ok(format!(r#"<CResourceGuid xs.n="_resourceGuid" uuid="{}"/>"#, escape(uuid)));
        }
        direct_reference(graph, field, guid)?;
        if guid.parent() != animation.parent() {
            return Err("linked track resource GUID is not in shared storage".into());
        }
        let id = guid.attribute("xs.id").ok_or("linked resource lacks shared GUID storage")?;
        return Ok(format!(r#"<CResourceGuid xs.n="_resourceGuid" xs.ref="{}"/>"#, escape(id)));
    }
    Err("linked track resource does not match its family".into())
}

fn root_group<'d, 'i>(
    graph: &Graph<'d, 'i>,
    scene: Node<'d, 'i>,
    sources: Node<'d, 'i>,
    shared: Node<'d, 'i>,
    budget: &mut Budget,
) -> Result<Option<(&'d str, Node<'d, 'i>)>, String> {
    let root = graph.field(scene, "rootTrack")?.filter(|node| !node.has_tag_name("null"));
    let Some(root) = root else {
        for member in sources.children().filter(Node::is_element) {
            if graph.resolve(member)?.has_tag_name("CMvTrack_Group_Source") {
                return Err("animation scene contains groups without an explicit root track".into());
            }
        }
        return Ok(None);
    };
    let source = sources
        .children()
        .filter(Node::is_element)
        .find(|member| member.attribute("xs.ref") == root.attribute("xs.id"))
        .ok_or("animation root group is missing from the track sources")?;
    let list = group_children(graph, root, source, scene, shared, budget)?;
    let id = required(graph, root, "guid")?.attribute("xs.id").ok_or("root group GUID has no shared identity")?;
    Ok(Some((id, list)))
}

pub(super) fn prerequisites(
    container: &super::CaffDocument,
    initial: &Value,
    model: &Value,
    active: &[&LinkedTrackAddition],
) -> Result<Option<(super::CaffDocument, Value)>, String> {
    let scenes = initial["scenes"].as_array().ok_or("animation scenes missing")?;
    let is_new = |guid: &Value| !scenes.iter().any(|scene| scene["guid"] == *guid);
    let needs_scene = active.iter().any(|addition| is_new(&json!(addition.scene_guid)));
    let needs_resources = ResourceKind::ALL.into_iter().any(|kind| model[kind.field()] != initial[kind.field()]);
    if !needs_scene && !needs_resources {
        return Ok(None);
    }
    let mut base = initial.clone();
    for kind in ResourceKind::ALL {
        base[kind.field()] = model[kind.field()].clone();
    }
    let additions = base["scenes"].as_array_mut().ok_or("animation scenes missing")?;
    for scene in model["scenes"].as_array().ok_or("animation scenes missing")? {
        if is_new(&scene["guid"]) {
            let mut empty = scene.clone();
            for field in super::TRACK_FIELDS {
                empty[field] = json!([]);
            }
            additions.push(empty);
        }
    }
    let expanded = super::CaffDocument::parse(&super::rewrite(container, initial, &base)?)?;
    Ok(Some((expanded, base)))
}

pub(super) fn blank_track<'d, 'i>(
    graph: &Graph<'d, 'i>,
    animation: Node<'d, 'i>,
    scene: Node<'d, 'i>,
    sources: Node<'d, 'i>,
    shared: Node<'d, 'i>,
    addition: &LinkedTrackAddition,
    additions: &mut NativeAdditions,
    budget: &mut Budget,
) -> Result<(TrackClone, String, Option<Node<'d, 'i>>), String> {
    if scene.parent() != Some(shared)
        || animation.parent() != Some(shared)
        || sources.attribute("xs.id").is_some()
        || sources.attribute("xs.ref").is_some()
        || sources.parent().is_none_or(|set| set.attribute("xs.id").is_some() || set.parent() != Some(scene))
    {
        return Err("linked track requires a shared scene with an inline source list".into());
    }
    let family = addition.family;
    let track = &addition.track;
    let scene_id = escape(scene.attribute("xs.id").ok_or("linked track scene lacks a shared identity")?);
    let resource = track["resourceGuid"].as_str().ok_or("linked track lacks its resource GUID")?;
    let resource = resource_link(graph, animation, family, resource, budget)?;
    let group = root_group(graph, scene, sources, shared, budget)?;
    let parent = match group {
        Some((id, _)) => format!(r#"<CTrackGuid xs.n="parentGuid" xs.ref="{}"/>"#, escape(id)),
        None => r#"<null xs.n="parentGuid"/>"#.to_owned(),
    };
    let name = escape(track["name"].as_str().ok_or("linked track lacks a name")?);
    let duration = track["duration"]
        .as_i64()
        .and_then(|value| i32::try_from(value).ok())
        .filter(|value| *value >= 0)
        .ok_or("invalid linked track duration")?;
    let guid = track["guid"].as_str().ok_or("linked track lacks a GUID")?;
    let storage = free_storage_id(&mut additions.reserved, &format!("soul2d-linked-{guid}"));
    let guid_id = free_storage_id(&mut additions.reserved, &format!("{storage}-guid"));
    let tag = family.native_tag();
    let track_id = escape(&storage);
    let mut definitions =
        format!(r#"<CTrackGuid xs.id="{}" uuid="{}"{}/>"#, escape(&guid_id), escape(guid), additions.serial()?);
    let mut named_effects = String::new();
    let mut effect_list = String::new();
    let effects: &[(&str, &str, &[Channel])] = match family {
        LinkedFamily::Sound => &[("SoundDefault", "soundEffect", &[VOLUME])],
        LinkedFamily::Image => &[("VisualDefault", "visualEffect", &VISUAL)],
        LinkedFamily::Guide => {
            &[("GuideImageDefault", "guideImageEffect", &[GUIDE_FRAME]), ("VisualDefault", "visualEffect", &VISUAL)]
        }
    };
    for &(effect, field, channels) in effects {
        let effect_id = escape(&free_storage_id(&mut additions.reserved, &format!("{storage}-{effect}")));
        let effect_tag = format!("CMvEffect_{effect}");
        named_effects.push_str(&format!(r#"<{effect_tag} xs.n="{field}" xs.ref="{effect_id}"/>"#));
        effect_list.push_str(&format!(r#"<{effect_tag} xs.ref="{effect_id}"/>"#));
        let mut members = String::new();
        let mut map = String::new();
        let mut named = String::new();
        for &channel in channels {
            let (id, name, kind) = (channel.id, channel.name, channel.tag());
            let mut attr = escape(&free_storage_id(&mut additions.reserved, &format!("{storage}-{id}")));
            definitions.push_str(&channel.definition(family, &track_id, &attr, &additions.serial()?));
            members.push_str(&format!(r#"<{kind} xs.ref="{attr}"/>"#));
            if family != LinkedFamily::Guide {
                map.push_str(&format!(
                    r#"<entry><CAttrId xs.n="key" idstr="{id}"/><{kind} xs.n="value" xs.ref="{attr}"/></entry>"#
                ));
            } else if effect == "GuideImageDefault" {
                attr = escape(&free_storage_id(&mut additions.reserved, &format!("{storage}-{id}-named")));
                definitions.push_str(&channel.definition(family, &track_id, &attr, &additions.serial()?));
            }
            named.push_str(&format!(r#"<{kind} xs.n="{name}" xs.ref="{attr}"/>"#));
        }
        let count = channels.len();
        let mapping = if family == LinkedFamily::Guide {
            r#"<hash_map xs.n="attrMap" count="0" keyType="string"/>"#.to_owned()
        } else {
            format!(r#"<hash_map xs.n="attrMap" count="{count}">{map}</hash_map>"#)
        };
        let serial = additions.serial()?;
        definitions.push_str(&format!(
            "<{effect_tag} xs.id=\"{effect_id}\"{serial}><ICMvEffect xs.n=\"super\">\
             <CEffectId xs.n=\"id\" idstr=\"{effect}\"/><{tag} xs.n=\"track\" xs.ref=\"{track_id}\"/>\
             <array xs.n=\"attrList\" count=\"{count}\" type=\"ICMvAttr\">{members}</array>{mapping}\
             </ICMvEffect>{named}</{effect_tag}>"
        ));
    }
    let extra = if family == LinkedFamily::Sound {
        r#"<i xs.n="speed">100</i><i xs.n="startFrame">0</i><d xs.n="defaultVolume">1</d>"#
    } else {
        named_effects.push_str(r#"<null xs.n="soundEffect"/>"#);
        ""
    };
    let serial = additions.serial()?;
    let count = effects.len();
    let guid_ref = escape(&guid_id);
    definitions.push_str(&format!(
        "<{tag} xs.id=\"{track_id}\"{serial}><ICMvTrack_Linked xs.n=\"super\">\
         <ICMvTrack_Source xs.n=\"super\"><CTrackGuid xs.n=\"guid\" xs.ref=\"{guid_ref}\"/>\
         <s xs.n=\"name\">{name}</s><i xs.n=\"start\">0</i><i xs.n=\"internalOffset\">0</i>\
         <i xs.n=\"duration\">{duration}</i>\
         <CSceneSource xs.n=\"_sceneSource\" xs.ref=\"{scene_id}\"/>{parent}\
         <CVisualHandler xs.n=\"visualHandler\"><{tag} xs.n=\"track\" xs.ref=\"{track_id}\"/>\
         </CVisualHandler><CSoundHandler xs.n=\"soundHandler\">\
         <{tag} xs.n=\"track\" xs.ref=\"{track_id}\"/></CSoundHandler>{named_effects}\
         <CMvEffectManager xs.n=\"effectManager\">\
         <array xs.n=\"effectList\" count=\"{count}\" type=\"ICMvEffect\">{effect_list}</array>\
         </CMvEffectManager></ICMvTrack_Source>{resource}</ICMvTrack_Linked>{extra}</{tag}>"
    ));
    Ok((TrackClone { definitions, guid_id }, storage, group.map(|(_, list)| list)))
}
