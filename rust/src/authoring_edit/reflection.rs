use super::{editable_form, finite_json_number, form_vertices, json_number, owner_index, EditKind};
use crate::authoring_hierarchy::ROOT_DEFORMER_GUID;
use serde_json::{json, Value};

fn field<'a>(request: &'a Value, name: &str) -> Result<&'a str, String> {
    request[name].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| format!("{name} must be a nonempty string"))
}

fn parent(owner: &Value) -> Option<&str> {
    owner["targetDeformerGuid"].as_str().filter(|&guid| guid != ROOT_DEFORMER_GUID)
}

fn form<'a>(owner: &'a Value, guid: &str, coordinate: &str) -> Result<&'a Value, String> {
    let mut matching = owner["forms"].as_array().into_iter().flatten()
        .filter(|f| f["guid"] == guid && f["coordinateType"] == coordinate);
    let found = matching.next().ok_or("the selected form is missing in this coordinate space")?;
    if matching.next().is_some() || found["data"]["type"] != owner["data"]["type"] {
        return Err("the selected form is ambiguous or has the wrong type".into());
    }
    Ok(found)
}

fn center(model: &Value, owner: &Value, request: &Value, axis: usize) -> Result<f64, String> {
    let sources = model["sources"].as_array().ok_or("missing sources")?;
    let center = field(request, "center")?;
    let coordinate = field(request, "coordinateType")?;
    if (request.get("guide").is_some() && center != "guide")
        || (["rotationGuid", "rotationFormGuid"].iter().any(|&k| request.get(k).is_some()) && center != "rotation")
    {
        return Err("provide only the chosen reflection center".into());
    }
    match center {
        "space" => match parent(owner) {
            None if coordinate == "Canvas" => Ok(finite_json_number(&model["canvas"][axis])? * 0.5),
            None => Err("a root reflection needs Canvas coordinates".into()),
            Some(guid) => match sources[owner_index(sources, guid)?]["data"]["type"].as_str() {
                Some("Warp") => Ok(0.5),
                Some("Rotation") => Ok(0.0),
                _ => Err("the parent has no supported reflection center".into()),
            },
        },
        "guide" => finite_json_number(&request["guide"]),
        "rotation" => {
            let pivot = &sources[owner_index(sources, field(request, "rotationGuid")?)?];
            if pivot["data"]["type"] != "Rotation" || parent(pivot) != parent(owner) {
                return Err("the pivot must be a Rotation in the same parent space".into());
            }
            let pivot = form(pivot, field(request, "rotationFormGuid")?, coordinate)?;
            finite_json_number(&pivot["data"]["origin"][axis])
        }
        _ => Err("center must be space, guide or rotation".into()),
    }
}

fn reflect_rotation(
    model: &Value, request: &Value, owner: &Value, from: &Value, axis: usize, center: f64,
) -> Result<Value, String> {
    let data = &from["data"];
    let mut origin = data["origin"].clone();
    let at = finite_json_number(&origin[axis])?;
    origin[axis] = json_number(2.0 * center - at)?;
    let angle = finite_json_number(&data["angle"])?;
    let base = finite_json_number(&owner["data"]["baseAngle"])?;
    let edit = json!({
        "op":"live2d.form.set",
        "sourceGuid":request["sourceGuid"], "formGuid":request["formGuid"], "coordinateType":request["coordinateType"],
        "angle":json_number(-angle - 2.0 * base)?, "origin":origin, "scale":data["scale"],
        "reflectX":data["reflectX"], "reflectY":data["reflectY"]
    });
    crate::authoring_fields::set_form(model, &edit)
}

fn reflect_displacements(source: &[f64], reference: &[f64], axis: usize, center: f64) -> Result<Vec<f64>, String> {
    // Bound the nearest-vertex search to 16 million distance tests.
    if reference.len() / 2 > 4096 {
        return Err("reflected displacement needs a mesh of at most 4096 vertices".into());
    }
    let mut result = reference.to_vec();
    for point in result.chunks_exact_mut(2) {
        let mut nearest = 0;
        let mut best = f64::INFINITY;
        let mirror = 2.0 * center - point[axis];
        for (i, sample) in reference.chunks_exact(2).enumerate() {
            let dx = mirror - sample[axis];
            let dy = point[1 - axis] - sample[1 - axis];
            let distance = dx * dx + dy * dy;
            if distance < best {
                nearest = i * 2;
                best = distance;
            }
        }
        point[axis] -= source[nearest + axis] - reference[nearest + axis];
        point[1 - axis] += source[nearest + 1 - axis] - reference[nearest + 1 - axis];
    }
    Ok(result)
}

pub(crate) fn reflect_motion(model: &Value, request: &Value) -> Result<Value, String> {
    crate::animation_source::strict_keys(request, "live2d.form.reflect_motion", &[
        "op", "sourceGuid", "formGuid", "fromFormGuid", "coordinateType", "axis", "center", "guide",
        "rotationGuid", "rotationFormGuid", "referenceFormGuid", "expectedRevision",
    ])?;
    let sources = model["sources"].as_array().ok_or("missing sources")?;
    let owner = &sources[owner_index(sources, field(request, "sourceGuid")?)?];
    let coordinate = field(request, "coordinateType")?;
    let expected = crate::authoring_hierarchy::target_coordinate(parent(owner).unwrap_or(ROOT_DEFORMER_GUID));
    if coordinate != expected {
        return Err(format!("the reflection must use {expected} coordinates for this parent"));
    }
    let target = field(request, "formGuid")?;
    let from = field(request, "fromFormGuid")?;
    let reference = request.get("referenceFormGuid").map(|_| field(request, "referenceFormGuid")).transpose()?;
    if target == from || reference == Some(target) || reference == Some(from) {
        return Err("select distinct stored keys for source, destination and optional reference".into());
    }
    let kind = owner["data"]["type"].as_str().ok_or("missing source kind")?;
    if reference.is_some() && kind != "ArtMesh" {
        return Err("a displacement reference applies only to ArtMesh".into());
    }
    let grid = &owner["grid"];
    if !grid["axes"].as_array().is_some_and(|axes| !axes.is_empty()) {
        return Err("motion reflection needs a keyed source".into());
    }
    let cells = grid["cells"].as_array().ok_or("motion reflection needs a grid")?;
    for guid in [from, target].into_iter().chain(reference) {
        if cells.iter().filter(|cell| cell["formGuid"] == guid).count() != 1 {
            return Err("each selected form must identify exactly one grid cell".into());
        }
        editable_form(owner, guid, EditKind::Geometry)?;
    }
    let axis = match field(request, "axis")? {
        "horizontal" => 0,
        "vertical" => 1,
        _ => return Err("axis must be horizontal or vertical".into()),
    };
    let center = center(model, owner, request, axis)?;
    if !(center as f32).is_finite() {
        return Err("reflection center exceeds native float range".into());
    }
    if kind == "Rotation" {
        return reflect_rotation(model, request, owner, form(owner, from, coordinate)?, axis, center);
    }

    let (index, destination, original) = form_vertices(model, request)?;
    let positions = |guid: &str| {
        let mut selection = request.clone();
        selection["formGuid"] = json!(guid);
        form_vertices(model, &selection).map(|(_, _, positions)| positions)
    };
    let source = positions(from)?;
    let reflected = if let Some(guid) = reference {
        reflect_displacements(&source, &positions(guid)?, axis, center)?
    } else {
        let mut result = source;
        for point in result.chunks_exact_mut(2) {
            point[axis] = 2.0 * center - point[axis];
        }
        if kind == "Warp" {
            let width = owner["data"]["columns"].as_u64().ok_or("invalid Warp columns")? as usize + 1;
            let height = result.len() / (2 * width);
            for i in 0..width * height {
                let (x, y) = (i % width, i / width);
                let j = if axis == 0 { y * width + width - 1 - x } else { (height - 1 - y) * width + x };
                if i < j {
                    result.swap(i * 2, j * 2);
                    result.swap(i * 2 + 1, j * 2 + 1);
                }
            }
        }
        result
    };
    let mut result = model.clone();
    let stored = &mut result["sources"][index]["forms"][destination]["data"]["positions"];
    for (i, value) in reflected.into_iter().enumerate() {
        if !(value as f32).is_finite() {
            return Err("reflected position exceeds native float range".into());
        }
        if value != original[i] {
            stored[i] = json_number(value)?;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(kind: &str) -> (Value, Value) {
        let data = match kind {
            "Warp" => json!({"type":kind,"columns":2,"rows":1}),
            "Rotation" => json!({"type":kind,"baseAngle":15.0}),
            _ => json!({"type":kind,"positions":[0,0,1,0,2,0]}),
        };
        let mut source = json!({"guid":"keyed","data":data,"targetDeformerGuid":"group",
            "grid":{"axes":[{"keys":[-1.0,0.0,0.7]}],"cells":[]},"forms":[]});
        for (i, guid) in ["a","b","c"].into_iter().enumerate() {
            source["grid"]["cells"].as_array_mut().unwrap().push(json!({"indices":[i],"formGuid":guid}));
            let form = match kind {
                "Warp" => json!({"type":kind,"positions":[0,0,2,0,5,0,0,2,3,4,6,3]}),
                "Rotation" => json!({"type":kind,"angle":30.0,"origin":[3.0,5.0],
                    "scale":1.5,"reflectX":true,"reflectY":false}),
                _ => json!({"type":kind,"positions":[0,0,0.5,0,1,0]}),
            };
            source["forms"].as_array_mut().unwrap().push(json!({"guid":guid,"coordinateType":"DeformerLocal","data":form}));
        }
        let model = json!({"format":"live2d.authoring.source.v1","canvas":[20,30],
            "sources":[source,{"guid":"group","data":{"type":"Warp"}}]});
        let request = json!({"sourceGuid":"keyed","formGuid":"a","fromFormGuid":"c",
            "coordinateType":"DeformerLocal","axis":"horizontal","center":"space"});
        (model, request)
    }

    #[test]
    fn reflect_motion_uses_the_active_parent_space_and_accepts_either_root_encoding() {
        let (mut model, mut request) = fixture("ArtMesh");
        for form in model["sources"][0]["forms"].as_array_mut().unwrap() {
            form["coordinateType"] = json!("Canvas");
        }
        request["coordinateType"] = json!("Canvas");
        assert!(reflect_motion(&model, &request).unwrap_err().contains("DeformerLocal"));
        model["sources"][0]["targetDeformerGuid"] = Value::Null;
        model["sources"][1] = json!({"guid":"pivot","targetDeformerGuid":ROOT_DEFORMER_GUID,
            "data":{"type":"Rotation"},"forms":[{"guid":"p","coordinateType":"Canvas",
            "data":{"type":"Rotation","origin":[10,20]}}]});
        request["center"] = json!("rotation");
        request["rotationGuid"] = json!("pivot");
        request["rotationFormGuid"] = json!("p");
        let edited = reflect_motion(&model, &request).unwrap();
        assert_eq!(edited["sources"][0]["forms"][0]["data"]["positions"][0], 20.0);
    }

    #[test]
    fn reflect_motion_reverses_the_corresponding_warp_dimension() {
        let (mut model, mut request) = fixture("Warp");
        let horizontal = reflect_motion(&model, &request).unwrap();
        let positions = "/sources/0/forms/0/data/positions";
        let expected = [-4.0,0.0,-1.0,0.0,1.0,0.0,-5.0,3.0,-2.0,4.0,1.0,2.0];
        assert_eq!(serde_json::from_value::<Vec<f64>>(horizontal.pointer(positions).unwrap().clone()).unwrap(), expected);
        model["sources"][1]["data"]["type"] = json!("Rotation");
        request["axis"] = json!("vertical");
        let vertical = reflect_motion(&model, &request).unwrap();
        let expected = [0.0,-2.0,3.0,-4.0,6.0,-3.0,0.0,0.0,2.0,0.0,5.0,0.0];
        assert_eq!(serde_json::from_value::<Vec<f64>>(vertical.pointer(positions).unwrap().clone()).unwrap(), expected);
        model["sources"][0]["extendedInterpolations"] = json!([{}]);
        assert!(reflect_motion(&model, &request).unwrap_err().contains("extended interpolation"));
    }

    #[test]
    fn reflect_motion_uses_the_selected_rotation_origin_and_copies_handedness() {
        let (mut model, mut request) = fixture("Rotation");
        let pivot = json!({"guid":"pivot","targetDeformerGuid":"group","data":{"type":"Rotation"},
            "forms":[{"guid":"p","coordinateType":"DeformerLocal","data":{"type":"Rotation","origin":[10,20]}}]});
        model["sources"].as_array_mut().unwrap().push(pivot);
        request["center"] = json!("rotation");
        request["rotationGuid"] = json!("pivot");
        request["rotationFormGuid"] = json!("p");
        let edited = reflect_motion(&model, &request).unwrap();
        let mut expected = model.clone();
        let form = &mut expected["sources"][0]["forms"][0]["data"];
        form["angle"] = json!(-60.0);
        form["origin"] = json!([17.0,5.0]);
        assert_eq!(edited, expected);
        model["sources"][2]["targetDeformerGuid"] = json!("different");
        assert!(reflect_motion(&model, &request).unwrap_err().contains("parent space"));
    }

    #[test]
    fn reflect_motion_moves_only_the_opposite_vertex_with_an_explicit_reference() {
        let (mut model, mut request) = fixture("ArtMesh");
        model["sources"][0]["forms"][2]["data"]["positions"] = json!([0.0,0.0,0.5,0.0,1.75,2.0]);
        request["referenceFormGuid"] = json!("b");
        let edited = reflect_motion(&model, &request).unwrap();
        let values: Vec<f64> = serde_json::from_value(edited["sources"][0]["forms"][0]["data"]["positions"].clone()).unwrap();
        assert_eq!(values, [-0.75,2.0,0.5,0.0,1.0,0.0]);
        model["sources"][0]["grid"]["cells"][2]["formGuid"] = json!("b");
        assert!(reflect_motion(&model, &request).is_err());
    }
}
