#!/usr/bin/env python3
"""Generate packet remap tables, Via mapping binaries, ID constants, and identifier diffs.

Reads:
  .scratch/gen/enums.json
  .ref/ViaVersion/.../data/mappings-<old>to<new>.nbt
  .ref/ViaVersion/.../data/identifier-table.nbt
  .ref/ViaVersion/.../data/identifiers-<v>.nbt
  .ref/ViaVersion/.../EntityTypes{26_4,1_21_11}.java
  .ref/ViaBackwards/.../data/mappings-<new>to<old>.nbt
  .ref/Pumpkin/crates/pumpkin-data/src/generated/{block,entity_type,data_component,command_registry}.rs
Writes:
  crates/pumpkinvia-core/src/generated/{mod,packets,hops,tags,ids,names}.rs
  crates/pumpkinvia-core/data/hop{i}_{key}.bin (+ _fwd.bin)
"""
import json
import os
import re
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
from nbt_dump import read_nbt  # noqa: E402

VIA = os.path.join(ROOT, ".ref/ViaVersion/common/src/main/resources/assets/viaversion/data")
VB = os.path.join(ROOT, ".ref/ViaBackwards/common/src/main/resources/assets/viabackwards/data")
PUMPKIN_DATA = os.path.join(ROOT, ".ref/Pumpkin/crates/pumpkin-data/src/generated")
VIA_ENTITIES = os.path.join(
    ROOT,
    ".ref/ViaVersion/api/src/main/java/com/viaversion/viaversion/api/minecraft/entities",
)

OUT_RS = os.path.join(ROOT, "crates/pumpkinvia-core/src/generated")
OUT_DATA = os.path.join(ROOT, "crates/pumpkinvia-core/data")

VERSIONS = ["1.21.4", "1.21.5", "1.21.6", "1.21.7", "1.21.9", "1.21.11", "26.1", "26.2", "26.3", "26.4"]
# 26.4 -> 26.4.1 (protocol 779) keeps identical packet IDs and registries; only SB SET_GAME_RULE changed payload.
PROTOCOLS = [769, 770, 771, 772, 773, 774, 775, 776, 777, 778, 779]
HOST_PROTOCOL = 779

# Per client version index (0..8): (cb_play, sb_play, cb_config, sb_config)
ENUMS = [
    ("cb_1_21_2", "sb_1_21_4", "cc_1_21", "sc_1_20_5"),    # 1.21.4
    ("cb_1_21_5", "sb_1_21_5", "cc_1_21", "sc_1_20_5"),    # 1.21.5
    ("cb_1_21_6", "sb_1_21_6", "cc_1_21_6", "sc_1_21_6"),  # 1.21.6
    ("cb_1_21_6", "sb_1_21_6", "cc_1_21_6", "sc_1_21_6"),  # 1.21.7
    ("cb_1_21_9", "sb_1_21_6", "cc_1_21_9", "sc_1_21_9"),  # 1.21.9
    ("cb_1_21_11", "sb_1_21_6", "cc_1_21_9", "sc_1_21_9"), # 1.21.11
    ("cb_26_1", "sb_26_1", "cc_1_21_9", "sc_1_21_9"),      # 26.1
    ("cb_26_1", "sb_26_1", "cc_1_21_9", "sc_1_21_9"),      # 26.2
    ("cb_26_3", "sb_26_3", "cc_26_3", "sc_1_21_9"),        # 26.3
]
HOST = ("cb_26_4", "sb_26_3", "cc_26_4", "sc_1_21_9")

CB_ALIASES = {"MOUNT_SCREEN_OPEN": "HORSE_SCREEN_OPEN"}
SB_ALIASES = {"SPECTATE_ENTITY": "SPECTATOR_ACTION", "SWING": "PUNCH"}

# Registry removals per hop (index 0 = 1.21.5->1.21.4 ... 8 = 26.4->26.3)
HOP_REMOVED = {
    0: [
        "pig_variant",
        "cow_variant",
        "frog_variant",
        "cat_variant",
        "chicken_variant",
        "test_environment",
        "test_instance",
        "wolf_sound_variant",
    ],
    1: ["dialog"],
    4: ["zombie_nautilus_variant", "timeline"],
    5: [
        "world_clock",
        "cat_sound_variant",
        "cow_sound_variant",
        "pig_sound_variant",
        "chicken_sound_variant",
    ],
    6: ["sulfur_cube_archetype"],
    7: ["decorated_pot_pattern", "block_transformer", "worldgen/block_state_provider"],
    8: ["block_sound_set", "dispense_behavior"],
}

HOP_TAG_RENAMES = {
    0: [("block", "dry_vegetation_may_place_on", "dead_bush_may_place_on")],
    1: [
        (
            "block",
            "triggers_ambient_desert_dry_vegetation_block_sounds",
            "plays_ambient_desert_block_sounds",
        )
    ],
    5: [
        ("block", "supports_dry_vegetation", "dry_vegetation_may_place_on"),
        ("block", "supports_bamboo", "bamboo_plantable_on"),
        ("block", "supports_small_dripleaf", "small_dripleaf_placeable"),
        ("block", "supports_big_dripleaf", "big_dripleaf_placeable"),
        ("block", "overrides_mushroom_light_requirement", "mushroom_grow_block"),
        ("block", "support_override_snow_layer", "snow_layer_can_survive_on"),
        ("block", "cannot_support_snow_layer", "snow_layer_cannot_survive_on"),
    ],
    7: [("block", "convertible_to_mud", "convertable_to_mud")],
}
HOP_TAG_REMOVED_REGISTRIES = {4: ["timeline"]}

MAPPING_KEYS = [
    "blockstates",
    "blocks",
    "items",
    "sounds",
    "entities",
    "particles",
    "argumenttypes",
    "menus",
    "data_component_type",
    "fluids",
    "mob_effects",
    "potions",
    "statistics",
    "enchantments",
    "paintings",
    "attributes",
    "recipe_serializers",
    "slot_displays",
    "blockentities",
]

FWD_KEYS = {"items", "data_component_type", "blocks", "entities"}
NAME_DIFF_KEYS = ["sounds", "items", "entities", "blocks", "attributes", "particles"]


def read_varint(buf, pos):
    val = 0
    shift = 0
    while True:
        b = buf[pos]
        pos += 1
        val |= (b & 0x7F) << shift
        if not (b & 0x80):
            return val, pos
        shift += 7


def zigzag(v):
    return (v >> 1) ^ -(v & 1)


def decode_mapping(tag):
    """Returns mapping array (len = tag['size']) values mapped id or -1."""
    size = tag["size"]
    strategy = tag["id"]
    val = tag.get("val", b"")
    if strategy == 3:
        return list(range(size))
    if strategy == 0:
        out = []
        prev = 0
        pos = 0
        for _ in range(size):
            v, pos = read_varint(val, pos)
            prev += zigzag(v)
            out.append(prev)
        return out
    at = []
    values = []
    prev_at = -1
    prev_val = 0
    pos = 0
    while pos < len(val):
        v, pos = read_varint(val, pos)
        prev_at += 1 + v
        v, pos = read_varint(val, pos)
        prev_val += zigzag(v)
        at.append(prev_at)
        values.append(prev_val)
    if strategy == 1:  # SHIFTS
        out = [None] * size
        if at and at[0] != 0:
            for i in range(at[0]):
                out[i] = i
        for i in range(len(at)):
            frm = at[i]
            to = size if i == len(at) - 1 else at[i + 1]
            mid = values[i]
            for j in range(frm, to):
                out[j] = mid
                mid += 1
        return [-1 if x is None else x for x in out]
    if strategy == 2:  # CHANGES
        fill = "nofill" not in tag
        out = [-1] * size if not fill else list(range(size))
        for i in range(len(at)):
            if at[i] < size:
                out[at[i]] = values[i]
        return out
    raise ValueError(f"unsupported strategy {strategy}")


def inverse(n2o, old_size):
    o2n = [-1] * old_size
    for new_id, old_id in enumerate(n2o):
        if 0 <= old_id < old_size and o2n[old_id] == -1:
            o2n[old_id] = new_id
    return o2n


def decode_id_ranges(buf):
    ids = []
    pos = 0
    prev_end = 0
    while pos < len(buf):
        v, pos = read_varint(buf, pos)
        start = prev_end + v
        v, pos = read_varint(buf, pos)
        end = start + v
        ids.extend(range(start, end + 1))
        prev_end = end + 1
    return ids


def parse_via_entity_hierarchy(java_path):
    java = open(java_path).read()
    parents = {}
    for m in re.finditer(r"^\s*([A-Z0-9_]+)\(([^)]+)\)", java, re.M):
        name = m.group(1)
        args = [a.strip() for a in m.group(2).split(",")]
        parent = None if args[0] == "null" else args[0]
        parents[name] = parent
    return parents


def has_ancestor(parents, name, anc):
    cur = name
    while cur is not None:
        if cur == anc:
            return True
        cur = parents.get(cur)
    return False


def rust_str_lit(s):
    return json.dumps(s)


def main():
    enums = json.load(open(os.path.join(ROOT, ".scratch/gen/enums.json")))
    host_cb, host_sb, host_cc, host_sc = (enums[n] for n in HOST)
    os.makedirs(OUT_RS, exist_ok=True)
    os.makedirs(OUT_DATA, exist_ok=True)

    # Remove stale binaries from previous runs
    for f in os.listdir(OUT_DATA):
        if f.endswith(".bin"):
            os.remove(os.path.join(OUT_DATA, f))

    # ---- packet remaps ----
    cb_play = []
    sb_play = []
    cb_config = []
    sb_config = []
    for vi, (cben, sben, ccen, scen) in enumerate(ENUMS):
        cl_cb = enums[cben]
        cl_sb = enums[sben]
        cl_cc = enums[ccen]
        cl_sc = enums[scen]

        row = []
        for name in host_cb:
            target = name
            if target not in cl_cb and name in CB_ALIASES and CB_ALIASES[name] in cl_cb:
                target = CB_ALIASES[name]
            row.append(cl_cb.index(target) if target in cl_cb else -1)
        cb_play.append(row)

        cb_config.append([cl_cc.index(name) if name in cl_cc else -1 for name in host_cc])

        row = []
        for name in cl_sb:
            target = name
            if target not in host_sb and name in SB_ALIASES and SB_ALIASES[name] in host_sb:
                target = SB_ALIASES[name]
            row.append(host_sb.index(target) if target in host_sb else -1)
        sb_play.append(row)

        sb_config.append([host_sc.index(name) if name in host_sc else -1 for name in cl_sc])

    # ---- mapping tables ----
    hops_rs_entries = []
    hop_maps = []
    block_state_counts = [0] * 10
    for hop in range(9):
        old_v, new_v = VERSIONS[hop], VERSIONS[hop + 1]
        fwd_path = os.path.join(VIA, f"mappings-{old_v}to{new_v}.nbt")
        rev_path = os.path.join(VB, f"mappings-{new_v}to{old_v}.nbt")
        fwd = read_nbt(open(fwd_path, "rb").read())
        rev = read_nbt(open(rev_path, "rb").read()) if os.path.exists(rev_path) else {}

        if "blockstates" in fwd:
            block_state_counts[hop] = fwd["blockstates"]["size"]
            block_state_counts[hop + 1] = fwd["blockstates"]["mappedSize"]

        maps = {}
        entries = []
        for key in MAPPING_KEYS:
            if key not in fwd and key not in rev:
                continue

            if key in rev:
                n2o = decode_mapping(rev[key])
                new_size = rev[key]["size"]
                old_size = rev[key]["mappedSize"]
                assert len(n2o) == new_size, (hop, key, len(n2o), new_size)
                if key in fwd:
                    assert fwd[key]["size"] == old_size, (hop, key)
                    assert fwd[key]["mappedSize"] == new_size, (hop, key)
            else:
                old_size = fwd[key]["size"]
                new_size = fwd[key]["mappedSize"]
                n2o = inverse(decode_mapping(fwd[key]), old_size)

            maps[key] = (old_size, new_size, n2o)
            blob = b"".join(struct.pack("<H", 0xFFFF if x < 0 else x) for x in n2o)
            fname = f"hop{hop}_{key}.bin"
            with open(os.path.join(OUT_DATA, fname), "wb") as f:
                f.write(blob)

            fwd_fname = None
            if key in FWD_KEYS and key in fwd:
                o2n = decode_mapping(fwd[key])
                assert len(o2n) == old_size, (hop, key, len(o2n), old_size)
                fwd_blob = b"".join(struct.pack("<H", 0xFFFF if x < 0 else x) for x in o2n)
                fwd_fname = f"hop{hop}_{key}_fwd.bin"
                with open(os.path.join(OUT_DATA, fwd_fname), "wb") as f:
                    f.write(fwd_blob)

            entries.append((key, old_size, new_size, fname, fwd_fname))
        hop_maps.append(maps)
        hops_rs_entries.append(entries)

    assert all(c > 0 for c in block_state_counts), block_state_counts

    # ---- tags added from reverse mapping files ----
    hop_added = {}
    for hop in range(9):
        old_v, new_v = VERSIONS[hop], VERSIONS[hop + 1]
        rev_path = os.path.join(VB, f"mappings-{new_v}to{old_v}.nbt")
        if not os.path.exists(rev_path):
            continue
        rev = read_nbt(open(rev_path, "rb").read())
        tags = rev.get("tags")
        if not tags:
            continue
        for reg, tagmap in tags.items():
            for tname, raw in tagmap.items():
                ids = decode_id_ranges(raw)
                hop_added.setdefault(hop, []).append((reg, tname, ids))

    def remap_ids_down(ids, key, target_vi, source_vi):
        cur = ids
        for h in range(source_vi - 1, target_vi - 1, -1):
            m = hop_maps[h].get(key)
            if not m:
                continue
            n2o = m[2]
            out = []
            for i in cur:
                v = n2o[i] if 0 <= i < len(n2o) else -1
                if v >= 0:
                    out.append(v)
            cur = out
        return cur

    removed_cum = []
    tag_renames_cum = []
    tag_removed_reg_cum = []
    tag_added_cum = []
    for vi in range(9):
        rem = []
        ren = []
        remreg = []
        add = []
        for hop in range(vi, 9):
            for r in HOP_REMOVED.get(hop, []):
                if r not in rem:
                    rem.append(r)
            for reg, a, b in HOP_TAG_RENAMES.get(hop, []):
                if (reg, a, b) not in ren:
                    ren.append((reg, a, b))
            for r in HOP_TAG_REMOVED_REGISTRIES.get(hop, []):
                if r not in remreg:
                    remreg.append(r)
            for reg, tname, ids in hop_added.get(hop, []):
                key = {
                    "block": "blocks",
                    "item": "items",
                    "fluid": "fluids",
                    "entity_type": "entities",
                    "enchantment": "enchantments",
                }.get(reg)
                ids2 = remap_ids_down(ids, key, vi, hop) if key else ids
                add.append((reg, tname, ids2))
        removed_cum.append(rem)
        tag_renames_cum.append(ren)
        tag_removed_reg_cum.append(remreg)
        tag_added_cum.append(add)

    # ---- identifier string renames / removals per hop ----
    id_table = read_nbt(open(os.path.join(VIA, "identifier-table.nbt"), "rb").read())
    id_lists = {}
    for v in VERSIONS:
        d = read_nbt(open(os.path.join(VIA, f"identifiers-{v}.nbt"), "rb").read())
        id_lists[v] = {k: [id_table[k][i] for i in decode_mapping(d[k])] for k in NAME_DIFF_KEYS}

    name_diffs = {k: [] for k in NAME_DIFF_KEYS}
    for hop in range(9):
        old_v, new_v = VERSIONS[hop], VERSIONS[hop + 1]
        rev_path = os.path.join(VB, f"mappings-{new_v}to{old_v}.nbt")
        rev = read_nbt(open(rev_path, "rb").read()) if os.path.exists(rev_path) else {}
        for k in NAME_DIFF_KEYS:
            pairs = []
            if k in rev:
                n2o = decode_mapping(rev[k])
                for nid, oid in enumerate(n2o):
                    nname = id_lists[new_v][k][nid]
                    oname = "" if oid < 0 else id_lists[old_v][k][oid]
                    if nname != oname:
                        pairs.append((nname, oname))
            pairs.sort(key=lambda p: p[0])
            name_diffs[k].append(pairs)

    # ---- parse 26.4 Pumpkin constants & Via entity hierarchies ----
    block_rs = open(os.path.join(PUMPKIN_DATA, "block.rs")).read()
    m_wc = re.search(
        r"pub const WHITE_CARPET: Self = Block \{.*?default_state: &mappings::BLOCK_STATES\[(\d+)\]",
        block_rs,
        re.S,
    )
    white_carpet_state = int(m_wc.group(1))
    bed_states = []
    for m_bed in re.finditer(
        r"pub const \w*_BED: Self = Block \{.*?states: block_states\((\d+), (\d+)\)",
        block_rs,
        re.S,
    ):
        start, count = int(m_bed.group(1)), int(m_bed.group(2))
        bed_states.extend(range(start, start + count))
    bed_min = min(bed_states)
    bed_max = max(bed_states)
    assert bed_max - bed_min + 1 == len(bed_states), "non-contiguous beds"

    et_rs = open(os.path.join(PUMPKIN_DATA, "entity_type.rs")).read()
    entities_26_4 = [
        (name, int(eid))
        for name, eid in re.findall(
            r"pub const ([A-Z0-9_]+): EntityType = EntityType \{\s*id:\s*(\d+),", et_rs
        )
    ]
    entities_26_4_map = dict(entities_26_4)

    dc_rs = open(os.path.join(PUMPKIN_DATA, "data_component.rs")).read()
    m_dc = re.search(r"pub enum DataComponent \{(.*?)\}", dc_rs, re.S)
    comp_26_4 = []
    for line in m_dc.group(1).splitlines():
        line = line.strip().rstrip(",")
        if "=" in line:
            cname, cval = [p.strip() for p in line.split("=")]
            comp_26_4.append((cname, int(cval.removesuffix("u8"))))

    cmd_rs = open(os.path.join(PUMPKIN_DATA, "command_registry.rs")).read()
    m_arg = re.search(r"pub mod argument_type \{(.*?)\}", cmd_rs, re.S)
    arg_26_4 = [
        (aname, int(aval))
        for aname, aval in re.findall(r"pub const ([A-Z0-9_]+): i32 = (\d+)i32;", m_arg.group(1))
    ]

    p_26_4 = parse_via_entity_hierarchy(os.path.join(VIA_ENTITIES, "EntityTypes26_4.java"))
    p_1_21_11 = parse_via_entity_hierarchy(os.path.join(VIA_ENTITIES, "EntityTypes1_21_11.java"))

    ageable_26_1 = sorted(
        eid for name, eid in entities_26_4 if name in p_1_21_11 and has_ancestor(p_1_21_11, name, "ABSTRACT_AGEABLE")
    )
    cube_mobs = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "ABSTRACT_CUBE_MOB"))
    nautilus_mobs = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "ABSTRACT_NAUTILUS"))
    hanging_entities = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "HANGING_ENTITY"))
    minecarts = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "ABSTRACT_MINECART"))
    horses = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "ABSTRACT_HORSE"))
    avatars = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "AVATAR"))
    zombies = sorted(eid for name, eid in entities_26_4 if has_ancestor(p_26_4, name, "ZOMBIE"))

    # ---- write generated/mod.rs ----
    with open(os.path.join(OUT_RS, "mod.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write(
            "pub mod hops;\npub mod ids;\npub mod names;\npub mod newer_items;\npub mod packets;\npub mod tags;\n"
        )

    # ---- write generated/packets.rs ----
    def fmt_i16_row(row):
        return "[" + ", ".join(str(x) for x in row) + "]"

    with open(os.path.join(OUT_RS, "packets.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write("// Packet ID remaps derived from ViaVersion/ViaBackwards packet enums (GPL-3.0).\n\n")
        f.write("pub const NUM_CLIENT_VERSIONS: usize = 10;\n")
        f.write(
            f"pub const PROTOCOLS: [i32; {len(PROTOCOLS)}] = ["
            + ", ".join(str(p) for p in PROTOCOLS)
            + "];\n"
        )
        f.write(f"pub const HOST_PROTOCOL: i32 = {HOST_PROTOCOL};\n")
        f.write(f"pub const HOST_CB_PLAY_COUNT: usize = {len(host_cb)};\n")
        f.write(f"pub const HOST_CB_CONFIG_COUNT: usize = {len(host_cc)};\n")
        f.write(f"pub const HOST_SB_PLAY_COUNT: usize = {len(host_sb)};\n")
        f.write(f"pub const HOST_SB_CONFIG_COUNT: usize = {len(host_sc)};\n\n")
        f.write("pub const CB_PLAY_REMAP: [[i16; %d]; 9] = [\n" % len(host_cb))
        for row in cb_play:
            f.write("    " + fmt_i16_row(row) + ",\n")
        f.write("];\n\n")
        f.write("pub const CB_CONFIG_REMAP: [[i16; %d]; 9] = [\n" % len(host_cc))
        for row in cb_config:
            f.write("    " + fmt_i16_row(row) + ",\n")
        f.write("];\n\n")
        f.write("pub const SB_PLAY_REMAP: [&[i16]; 9] = [\n")
        for row in sb_play:
            f.write("    &" + fmt_i16_row(row) + ",\n")
        f.write("];\n\n")
        f.write("pub const SB_CONFIG_REMAP: [&[i16]; 9] = [\n")
        for row in sb_config:
            f.write("    &" + fmt_i16_row(row) + ",\n")
        f.write("];\n\n")
        for modname, names in (
            ("cb_play", host_cb),
            ("sb_play", host_sb),
            ("cb_config", host_cc),
            ("sb_config", host_sc),
        ):
            f.write(f"pub mod {modname} {{\n")
            for i, n in enumerate(names):
                f.write(f"    pub const {n}: i32 = {i};\n")
            f.write("}\n\n")

    # ---- write generated/hops.rs ----
    with open(os.path.join(OUT_RS, "hops.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write("// Registry mapping tables derived from ViaVersion/ViaBackwards mapping data (GPL-3.0).\n\n")
        f.write("pub struct HopMap {\n")
        f.write("    pub key: &'static str,\n")
        f.write("    pub old_size: u16,\n")
        f.write("    pub new_size: u16,\n")
        f.write("    /// new->old id table, u16 little-endian, 0xFFFF = invalid\n")
        f.write("    pub n2o: &'static [u8],\n")
        f.write("    /// old->new id table, u16 little-endian, 0xFFFF = invalid\n")
        f.write("    pub o2n: Option<&'static [u8]>,\n")
        f.write("}\n\n")
        f.write("pub static HOPS: [&[HopMap]; 9] = [\n")
        for entries in hops_rs_entries:
            f.write("    &[\n")
            for key, old_size, new_size, fname, fwd_fname in entries:
                o2n_expr = (
                    f'Some(include_bytes!("../../data/{fwd_fname}"))' if fwd_fname else "None"
                )
                f.write(
                    f'        HopMap {{ key: "{key}", old_size: {old_size}, new_size: {new_size}, '
                    f'n2o: include_bytes!("../../data/{fname}"), o2n: {o2n_expr} }},\n'
                )
            f.write("    ],\n")
        f.write("];\n")

    # ---- write generated/tags.rs ----
    with open(os.path.join(OUT_RS, "tags.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write("// Registry removals + tag rewrites derived from ViaBackwards (GPL-3.0).\n\n")
        f.write("pub const REMOVED_REGISTRIES: [&[&str]; 9] = [\n")
        for rem in removed_cum:
            f.write("    &[" + ", ".join(rust_str_lit(r) for r in rem) + "],\n")
        f.write("];\n\n")
        f.write("pub const TAG_RENAMES: [&[(&str, &str, &str)]; 9] = [\n")
        for ren in tag_renames_cum:
            f.write(
                "    &["
                + ", ".join(f"({rust_str_lit(a)}, {rust_str_lit(b)}, {rust_str_lit(c)})" for a, b, c in ren)
                + "],\n"
            )
        f.write("];\n\n")
        f.write("pub const TAG_REMOVED_REGISTRIES: [&[&str]; 9] = [\n")
        for rr in tag_removed_reg_cum:
            f.write("    &[" + ", ".join(rust_str_lit(r) for r in rr) + "],\n")
        f.write("];\n\n")
        f.write("pub struct AddedTag {\n    pub registry: &'static str,\n    pub name: &'static str,\n    pub ids: &'static [i32],\n}\n\n")
        f.write("pub const TAG_ADDED: [&[AddedTag]; 9] = [\n")
        for add in tag_added_cum:
            f.write("    &[\n")
            for reg, tname, ids in add:
                f.write(
                    f"        AddedTag {{ registry: {rust_str_lit(reg)}, name: {rust_str_lit(tname)}, "
                    f"ids: &[{', '.join(str(i) for i in ids)}] }},\n"
                )
            f.write("    ],\n")
        f.write("];\n")

    # ---- write generated/ids.rs ----
    def fmt_i32_slice(vals):
        return "&[" + ", ".join(str(v) for v in vals) + "]"

    def to_screaming_snake(camel):
        return re.sub(r"(?<!^)(?=[A-Z])", "_", camel).upper()

    with open(os.path.join(OUT_RS, "ids.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write("// 26.4 IDs & entity hierarchies from Pumpkin + ViaVersion (GPL-3.0).\n\n")
        f.write(
            "pub const BLOCK_STATE_COUNTS: [u16; 10] = ["
            + ", ".join(str(c) for c in block_state_counts)
            + "];\n"
        )
        f.write(f"pub const BED_STATE_MIN_26_4: i32 = {bed_min};\n")
        f.write(f"pub const BED_STATE_MAX_26_4: i32 = {bed_max};\n")
        f.write(f"pub const WHITE_CARPET_STATE_26_4: i32 = {white_carpet_state};\n\n")

        f.write("pub mod entity_26_4 {\n")
        for name, eid in sorted(entities_26_4, key=lambda x: x[1]):
            f.write(f"    pub const {name}: i32 = {eid};\n")
        f.write(f"    pub const AGEABLE_26_1: &[i32] = {fmt_i32_slice(ageable_26_1)};\n")
        f.write(f"    pub const ABSTRACT_CUBE_MOB: &[i32] = {fmt_i32_slice(cube_mobs)};\n")
        f.write(f"    pub const ABSTRACT_NAUTILUS: &[i32] = {fmt_i32_slice(nautilus_mobs)};\n")
        f.write(f"    pub const HANGING_ENTITY: &[i32] = {fmt_i32_slice(hanging_entities)};\n")
        f.write(f"    pub const ABSTRACT_MINECART: &[i32] = {fmt_i32_slice(minecarts)};\n")
        f.write(f"    pub const ABSTRACT_HORSE: &[i32] = {fmt_i32_slice(horses)};\n")
        f.write(f"    pub const AVATAR: &[i32] = {fmt_i32_slice(avatars)};\n")
        f.write(f"    pub const ZOMBIE_SUBCLASS: &[i32] = {fmt_i32_slice(zombies)};\n")
        f.write("}\n\n")

        f.write("pub mod comp_26_4 {\n")
        for cname, cid in comp_26_4:
            f.write(f"    pub const {to_screaming_snake(cname)}: i32 = {cid};\n")
        f.write("}\n\n")

        f.write("pub mod arg_26_4 {\n")
        for aname, aid in arg_26_4:
            f.write(f"    pub const {aname}: i32 = {aid};\n")
        f.write("}\n")

    # ---- write generated/names.rs ----
    with open(os.path.join(OUT_RS, "names.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write("// Per-hop identifier renames/removals derived from ViaVersion/ViaBackwards (GPL-3.0).\n\n")
        for k in NAME_DIFF_KEYS:
            const_name = f"{k.upper()}_NAME_DIFFS"
            f.write(f"pub const {const_name}: [&[(&str, &str)]; 9] = [\n")
            for pairs in name_diffs[k]:
                f.write("    &[\n")
                for nname, oname in pairs:
                    f.write(f"        ({rust_str_lit(nname)}, {rust_str_lit(oname)}),\n")
                f.write("    ],\n")
            f.write("];\n\n")

    # ---- write generated/newer_items.rs ----
    # Items added in 1.21.5..=26.4 (excluding pure renames like `chain` -> `iron_chain`).
    # Used when opt-in resource pack delivery is enabled to inject `minecraft:item_model`,
    # `minecraft:item_name`, and worn `minecraft:equippable` for older clients (1.21.4..=26.3).
    item_sets_by_vi = [set(id_lists[v]["items"]) for v in VERSIONS]
    latest_items = id_lists["26.4"]["items"]
    worn_suffixes = [
        ("_boots", 1),
        ("_leggings", 2),
        ("_chestplate", 3),
        ("_helmet", 4),
        ("_horse_armor", 6),
    ]
    newer_items_entries = []
    for item_id, name in enumerate(latest_items):
        if name in item_sets_by_vi[0] or name == "iron_chain":
            continue
        first_vi = next(vi for vi in range(1, len(VERSIONS)) if name in item_sets_by_vi[vi])
        worn = None
        for suffix, slot_id in worn_suffixes:
            if name.endswith(suffix):
                asset = name[: -len(suffix)]
                worn = (slot_id, asset)
                break
        newer_items_entries.append((item_id, first_vi, name, worn))

    with open(os.path.join(OUT_RS, "newer_items.rs"), "w") as f:
        f.write("// @generated by tools/gen_tables.py - do not edit by hand.\n")
        f.write("// Newer items (1.21.5 - 26.4) derived from ViaVersion identifier tables (GPL-3.0).\n\n")
        f.write("pub struct NewerItemInfo {\n")
        f.write("    pub id_26_4: u16,\n")
        f.write("    pub first_version_idx: u8,\n")
        f.write("    pub name: &'static str,\n")
        f.write("    pub worn: Option<(u8, &'static str)>,\n")
        f.write("}\n\n")
        f.write("pub const NEWER_ITEMS: &[NewerItemInfo] = &[\n")
        for item_id, first_vi, name, worn in newer_items_entries:
            worn_expr = (
                f"Some(({worn[0]}, {rust_str_lit(worn[1])}))" if worn is not None else "None"
            )
            f.write(
                f"    NewerItemInfo {{ id_26_4: {item_id}, first_version_idx: {first_vi}, "
                f"name: {rust_str_lit(name)}, worn: {worn_expr} }},\n"
            )
        f.write("];\n")

    print(
        f"generated ok: {len(hops_rs_entries)} hops, bed={bed_min}..={bed_max}, "
        f"white_carpet={white_carpet_state}, entities={len(entities_26_4)}, "
        f"comps={len(comp_26_4)}, args={len(arg_26_4)}, newer_items={len(newer_items_entries)}"
    )


if __name__ == "__main__":
    main()
