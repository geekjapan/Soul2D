#!/usr/bin/env python3
"""Check that every argument an operation reads from its request is declared by its tool.

Tool schemas are closed, so an argument that an operation reads and its tool does not declare can no longer be given
over MCP or /api. The scan follows the request value from the dispatch arm of each operation, in `handle_inner`
(rust/src/lib.rs) or in the module that serves it, through every function the value is passed to, and collects the
keys that are read. It compares them with `inputSchema.properties` in doc/commands.manifest.json; export the manifest
first. The D names have arguments of their own, which `mcp::tool_request` reads. Reads whose key the scan cannot tell are printed by --explain and do not fail the check.

The scan takes a function as a whole, so one that serves several operations shows the keys of all of them. Those,
arguments the operation reads only to refuse them, second spellings of a declared argument, fields of a declared
object and what the session puts into the request itself stand in EXCEPTIONS.
--check fails for a read that is neither declared nor excepted, and for an exception that no longer applies.

usage: tools/gen-op-arguments.py --check | --explain OP | --explain D_NAME
"""
import json
import re
import sys
from fnmatch import fnmatchcase

from op_graph import MANIFEST, Sources, alias_reads, dispatch_arms, module_ops, request_reads

SHARED = "read by a function that this operation shares with one that takes it"
REFUSED = "read to refuse it"
SPELLING = "a second spelling of a declared argument"
INTERNAL = "put into the request by the session"
NESTED = "a field of an object the tool declares"
# Read outside the tool's own arguments: the transport takes `reply`, and JSONL names the operation with `op`.
ALWAYS = {"op", "reply"}
# (tools, keys, reason)
EXCEPTIONS = [
    ("DepthBoneCommand_*Source DepthBoneCommand_PreviewDepthBoneInfluence", "settings", SHARED),
    ("DepthBoneCommand_*InfluenceRule DepthBoneCommand_ListDepthBoneSources", "bone", SHARED),
    ("animation_audio_*", "deleteVolumeKey frame group index mute path volumeDb volumeKey", SHARED),
    ("animation_blink_key_delete", "effect value", SHARED),
    ("animation_group_* animation_image_add animation_image_set animation_image_delete",
     "deleteMotionChannel front group guide hidden index locked model motionKey opacity path scale to x y", SHARED),
    ("animation_image_sequence", "sequence", INTERNAL),
    ("animation_template_save", "lanes length", INTERNAL),
    ("animation_key_delete animation_lane_delete", "frozen interpolation merge_mode shy tension value", SHARED),
    ("animation_marker_delete", "locked text to", SHARED),
    ("animation_motionsync_start", "args output program timeout", REFUSED),
    ("binding_multi_edit binding_set_trs deformer_apply_to_children deformer_bezier_* deformer_extend_grid "
     "deformer_generate_*", "id ids", SPELLING),
    ("deformer_bezier_controls", "controls", SHARED),
    ("deform_edit mesh_edit", "autoConnect current key lasso mode parameter rect reset", SHARED),
    ("depth_edit_apply depth_ops_add depth_ops_set depth_ops_update",
     "depths directEdits dryRun operation operations", SHARED),
    ("depth_import_psd*", "colorSource repairContourBand smoothWavySurface useGpuComposition", REFUSED),
    ("export_frames export_gif export_image export_video_*", "ffmpeg_options postprocessing", REFUSED),
    ("live2d_animation_curve_*", "curveId expectedAttachmentId modelPath parameterId partId partOpacityMapKey", SHARED),
    ("live2d_animation_key_delete", "type value", SHARED),
    ("live2d_animation_point_*", "corner x y", SHARED),
    ("live2d_animation_*resource_add", "audioPath imagePath modelPath", SHARED),
    ("live2d_animation_scene_*", "durationFrames fps loop name sceneGuid tag", SHARED),
    ("live2d_animation_track_*", "name resourceGuid trackGuid", SHARED),
    ("live2d_animation_read live2d_authoring_*", "clampToKeys parameterValues sourceGuid", SHARED),
    ("live2d_artpath_point_* live2d_form_* live2d_keyform_* live2d_reparent_deformer", "guid", SHARED),
    ("live2d_brush_set", "center currentTextureInputData density down downFixedWidth downInter inStart m00 m01 m02 m10 "
     "m11 m12 optionalTransformOnCanvas outEnd repeatEnd repeatStart up upFixedWidth upInter useTextureMagnification v",
     NESTED),
    ("merge_kra_apply", "link removed", REFUSED),
    ("node_create node_insert", "class_name", SPELLING),
    ("node_create rig_add_skeleton", "bindings displayOptions templateOptions", REFUSED),
    ("node_enabled_toggle", "enabled", SHARED),
    ("physics_preset_save", "nodes output_scale_x output_scale_y preset", REFUSED),
    ("stroke_*", "name node parent", SHARED),
]


def undeclared():
    """(tool, key, where) of every read that the tool's schema does not declare."""
    tools = {tool["id"]: tool["inputSchema"]["properties"] for tool in json.loads(MANIFEST.read_text())["commands"]}
    modules = module_ops()
    sources = Sources()
    reads = [(modules[op][0] if op in modules else op.replace(".", "_"), request_reads(sources, op))
             for op in sorted(set(dispatch_arms()) | set(modules))]
    reads += [(tool, alias_reads(sources, tool)) for tool in sorted(tools) if tool[0].isupper()]
    return [(tool, key, where) for tool, read in reads if tool in tools for key, where in sorted(read.keys.items())
            if re.fullmatch(r"\w+", key) and key not in ALWAYS and key not in tools[tool]]


def check():
    used = set()
    problems = []
    for tool, key, where in undeclared():
        entry = next((entry for entry in EXCEPTIONS if key in entry[1].split() and
                      any(fnmatchcase(tool, pattern) for pattern in entry[0].split())), None)
        if entry:
            used.update((entry, pattern) for pattern in entry[0].split() if fnmatchcase(tool, pattern))
            used.add((entry, key))
        else:
            problems.append(f"{tool} reads {key} in {where} and does not declare it")
    for entry in EXCEPTIONS:
        idle = [word for word in entry[0].split() + entry[1].split() if (entry, word) not in used]
        if idle:
            problems.append(f"the exception for {entry[0]} is not needed for: {' '.join(idle)}")
    return problems


def main(argv):
    if argv == ["--check"]:
        problems = check()
        if problems:
            sys.exit("\n".join(problems))
        print("operation arguments: every argument that is read is declared")
    elif len(argv) == 2 and argv[0] == "--explain":
        reads = (alias_reads if argv[1][0].isupper() else request_reads)(Sources(), argv[1])
        for key, where in sorted(reads.keys.items()):
            print(f"{key}: {where}")
        for where in sorted(reads.unresolved):
            print(f"key not known: {where}")
    else:
        sys.exit(__doc__.strip().splitlines()[-1])


if __name__ == "__main__":
    main(sys.argv[1:])
