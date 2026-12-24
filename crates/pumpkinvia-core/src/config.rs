use crate::codec::{BufReader, BufWriter, CodecError};
use crate::generated::packets::{cb_config, sb_config};
use crate::generated::tags::{REMOVED_REGISTRIES, TAG_ADDED, TAG_REMOVED_REGISTRIES, TAG_RENAMES};
use crate::mappings;
use crate::nbt::{NbtTag, read_nameless, write_nameless};
use crate::pack;
use crate::play_sb::mod_list_exceeds_26_4_1_caps;
use crate::state::{ConnState, DimensionInfo, PacketAction, Version};
use crate::text;

pub fn translate_clientbound(
    packet_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    if target >= Version::V26_4 {
        return Ok(PacketAction::Pass);
    }
    let Some(mapped_id) = mappings::remap_cb_config(packet_id, target) else {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    };

    match packet_id {
        cb_config::REGISTRY_DATA => translate_registry_data(mapped_id, payload, conn),
        cb_config::UPDATE_TAGS => translate_update_tags(mapped_id, payload, target),
        cb_config::SELECT_KNOWN_PACKS => {
            // Force client to use server-sent (and rewritten) registry NBT instead of built-in packs.
            let mut w = BufWriter::new();
            w.write_varint(0);
            Ok(PacketAction::Rewrite {
                packet_id: mapped_id,
                payload: w.into_vec(),
                extras: Vec::new(),
            })
        }
        cb_config::TRANSFER => translate_transfer(mapped_id, payload),
        cb_config::CODE_OF_CONDUCT if target <= Version::V1_21_7 => {
            Ok(PacketAction::Cancel { extras: Vec::new() })
        }
        _ => {
            if mapped_id == packet_id {
                Ok(PacketAction::Pass)
            } else {
                Ok(PacketAction::Rewrite {
                    packet_id: mapped_id,
                    payload: payload.to_vec(),
                    extras: Vec::new(),
                })
            }
        }
    }
}

pub fn translate_serverbound(
    packet_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let from = conn.version;
    if from >= Version::V26_4 {
        if packet_id == sb_config::CUSTOM_PAYLOAD && mod_list_exceeds_26_4_1_caps(payload) {
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        }
        return Ok(PacketAction::Pass);
    }
    let Some(mapped_id) = mappings::remap_sb_config(packet_id, from) else {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    };
    if mapped_id == sb_config::CUSTOM_PAYLOAD && mod_list_exceeds_26_4_1_caps(payload) {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    if mapped_id == sb_config::RESOURCE_PACK
        && let Some(pack_info) = &conn.item_pack
    {
        let mut r = BufReader::new(payload);
        if let Ok(uuid) = r.read_uuid()
            && uuid == pack_info.uuid
        {
            if let Ok(status) = r.read_varint() {
                conn.item_pack_declined = pack::is_pack_declined_status(status);
            }
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        }
    }
    if mapped_id == packet_id {
        Ok(PacketAction::Pass)
    } else {
        Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        })
    }
}

pub fn translate_transfer(mapped_id: i32, payload: &[u8]) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let host = r.read_string()?;
    let port = r.read_varint()?;
    let mut w = BufWriter::new();
    w.write_string(&host);
    w.write_varint(port);
    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

type TagEntry = (String, Vec<i32>);
type TagRegistryEntry = (String, Vec<TagEntry>);

pub fn translate_update_tags(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let reg_count = r.read_varint_len("tag_registries")?;
    let vi = target.index();
    let removed_regs = REMOVED_REGISTRIES[vi];
    let removed_tag_regs = TAG_REMOVED_REGISTRIES[vi];

    let mut out_regs: Vec<TagRegistryEntry> = Vec::with_capacity(reg_count);

    for _ in 0..reg_count {
        let reg_name = r.read_string()?;
        let bare_reg = reg_name.strip_prefix("minecraft:").unwrap_or(&reg_name);
        let tag_count = r.read_varint_len("tag_entries")?;

        let drop_reg = removed_regs.contains(&bare_reg) || removed_tag_regs.contains(&bare_reg);

        let mut tags = Vec::with_capacity(if drop_reg { 0 } else { tag_count });
        for _ in 0..tag_count {
            let tag_name = r.read_string()?;
            let id_count = r.read_varint_len("tag_ids")?;
            let mut ids = Vec::with_capacity(if drop_reg { 0 } else { id_count });
            for _ in 0..id_count {
                let id = r.read_varint()?;
                if !drop_reg {
                    ids.push(id);
                }
            }
            if drop_reg {
                continue;
            }

            let mapped_tag_name = apply_tag_renames(bare_reg, &tag_name, vi);
            let mapped_ids = remap_tag_ids(bare_reg, &ids, target);
            tags.push((mapped_tag_name, mapped_ids));
        }

        if !drop_reg {
            for added in TAG_ADDED[vi] {
                if added.registry == bare_reg {
                    let full_name = if added.name.contains(':') {
                        added.name.to_owned()
                    } else {
                        format!("minecraft:{}", added.name)
                    };
                    if !tags.iter().any(|(n, _)| {
                        n.strip_prefix("minecraft:").unwrap_or(n)
                            == added.name.strip_prefix("minecraft:").unwrap_or(added.name)
                    }) {
                        tags.push((full_name, added.ids.to_vec()));
                    }
                }
            }
            out_regs.push((reg_name, tags));
        }
    }

    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(out_regs.len() as i32);
    for (reg_name, tags) in out_regs {
        w.write_string(&reg_name);
        w.write_varint(tags.len() as i32);
        for (tname, ids) in tags {
            w.write_string(&tname);
            w.write_varint(ids.len() as i32);
            for id in ids {
                w.write_varint(id);
            }
        }
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn apply_tag_renames(bare_reg: &str, tag_name: &str, vi: usize) -> String {
    let (had_prefix, bare_tag) = if let Some(rest) = tag_name.strip_prefix("minecraft:") {
        (true, rest)
    } else {
        (false, tag_name)
    };
    let mut cur = bare_tag;
    // Walk TAG_RENAMES in reverse (from newest hop down to target hop) so chained renames
    // (supports_dry_vegetation -> dry_vegetation_may_place_on -> dead_bush_may_place_on) resolve!
    for &(reg, from, to) in TAG_RENAMES[vi].iter().rev() {
        if reg == bare_reg && cur == from {
            cur = to;
        }
    }
    if had_prefix || cur != bare_tag {
        format!("minecraft:{cur}")
    } else {
        cur.to_owned()
    }
}

fn remap_tag_ids(bare_reg: &str, ids: &[i32], target: Version) -> Vec<i32> {
    if bare_reg == "fluid" {
        let mut out = Vec::with_capacity(ids.len() * 2);
        for &id in ids {
            mappings::expand_fluid_id_n2o(id, target, &mut out);
        }
        return out;
    }
    let key = match bare_reg {
        "block" => Some("blocks"),
        "item" => Some("items"),
        "entity_type" => Some("entities"),
        "enchantment" => Some("enchantments"),
        "potion" => Some("potions"),
        _ => None,
    };
    let Some(map_key) = key else {
        return ids.to_vec();
    };
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        let mapped = mappings::remap_n2o(map_key, id, target);
        if mapped >= 0 {
            out.push(mapped);
        }
    }
    out
}

fn registry_needs_mutation(bare_reg: &str, target: Version) -> bool {
    if bare_reg.ends_with("_sound_variant") {
        return true;
    }
    match bare_reg {
        "dimension_type" | "worldgen/biome" | "enchantment" | "timeline" | "jukebox_song"
        | "instrument" => true,
        "trim_material" => target <= Version::V26_2,
        "wolf_variant" | "frog_variant" | "chicken_variant" | "cow_variant" | "pig_variant"
        | "cat_variant" | "test_environment" | "test_instance" => target <= Version::V1_21_11,
        "trim_pattern" | "painting_variant" | "dialog" => target <= Version::V1_21_9,
        _ => false,
    }
}

fn translate_registry_data(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let registry_id = r.read_string()?;
    let bare_reg = registry_id
        .strip_prefix("minecraft:")
        .unwrap_or(&registry_id);
    if REMOVED_REGISTRIES[target.index()].contains(&bare_reg) {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    if !registry_needs_mutation(bare_reg, target) {
        if mapped_id == cb_config::REGISTRY_DATA {
            return Ok(PacketAction::Pass);
        }
        return Ok(PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        });
    }

    let count = r.read_varint_len("registry_entries")?;
    if bare_reg == "dimension_type" {
        conn.dimensions.clear();
    } else if bare_reg == "worldgen/biome" {
        conn.biomes_sent = count.max(1);
    }

    let mut w = BufWriter::with_capacity(payload.len());
    w.write_string(&registry_id);
    w.write_varint(count as i32);

    for _ in 0..count {
        let entry_id = r.read_string()?;
        let has_data = r.read_bool()?;
        w.write_string(&entry_id);
        w.write_bool(has_data);
        if has_data {
            let mut nbt = read_nameless(&mut r)?;
            if let Some(ref mut tag) = nbt {
                if bare_reg == "dimension_type" {
                    let min_y = tag.get_i32("min_y").unwrap_or(-64);
                    let height = tag.get_i32("height").unwrap_or(384);
                    let coord_scale = tag.get_f64("coordinate_scale").unwrap_or(1.0);
                    conn.dimensions.push(DimensionInfo {
                        name: entry_id.clone(),
                        min_y,
                        height,
                        coord_scale,
                    });
                }
                mutate_registry_nbt(bare_reg, &entry_id, tag, target);
            }
            write_nameless(&mut w, nbt.as_ref());
        } else if bare_reg == "dimension_type" {
            let (min_y, height, coord_scale) = if entry_id.contains("the_nether") {
                (0, 256, 8.0)
            } else if entry_id.contains("the_end") {
                (0, 256, 1.0)
            } else {
                (-64, 384, 1.0)
            };
            conn.dimensions.push(DimensionInfo {
                name: entry_id,
                min_y,
                height,
                coord_scale,
            });
        }
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn strip_env_attributes(map: &mut NbtTag, target: Version, drop_append: bool) {
    if target <= Version::V26_3 {
        map.remove("visual/has_sky_occluder");
        map.remove("minecraft:visual/has_sky_occluder");
    }
    if target <= Version::V26_2 {
        for key in [
            "gameplay/straw_bed_rule",
            "minecraft:gameplay/straw_bed_rule",
            "gameplay/natural_mob_spawns",
            "minecraft:gameplay/natural_mob_spawns",
            "gameplay/creature_world_gen_spawn_probability",
            "minecraft:gameplay/creature_world_gen_spawn_probability",
        ] {
            map.remove(key);
        }
        if let Some(entries) = map.as_compound_mut() {
            if drop_append {
                entries.retain(|(_, v)| v.get_str("modifier") != Some("append"));
            }
            for (_, val) in entries.iter_mut() {
                if let Some(m) = val.get_str("modifier")
                    && (m == "append" || m == "overlay")
                {
                    val.insert("modifier", NbtTag::String("override".to_owned()));
                }
            }
        }
    }
    if target <= Version::V1_21_11 {
        for key in [
            "visual/block_light_tint",
            "minecraft:visual/block_light_tint",
            "visual/night_vision_color",
            "minecraft:visual/night_vision_color",
            "visual/ambient_light_color",
            "minecraft:visual/ambient_light_color",
        ] {
            map.remove(key);
        }
    }
}

fn mutate_particle_nbt(particle: &mut NbtTag, target: Version) {
    let Some(ptype) = particle.get_str("type").map(str::to_owned) else {
        return;
    };
    let bare = ptype.strip_prefix("minecraft:").unwrap_or(&ptype);
    if target <= Version::V26_2 {
        if bare == "orange_poplar_leaves" {
            particle.insert("type", NbtTag::String("minecraft:tinted_leaves".to_owned()));
            if target >= Version::V1_21_5 {
                particle.insert("color", NbtTag::Int(0xFFDB_7A2Au32 as i32));
            }
            return;
        }
        if bare == "yellow_poplar_leaves" {
            particle.insert("type", NbtTag::String("minecraft:tinted_leaves".to_owned()));
            if target >= Version::V1_21_5 {
                particle.insert("color", NbtTag::Int(0xFFE5_C13Au32 as i32));
            }
            return;
        }
        if let Some(NbtTag::Compound(bs)) = particle.get_mut("block_state") {
            for (k, _) in bs.iter_mut() {
                if k == "id" {
                    *k = "Name".to_owned();
                } else if k == "properties" {
                    *k = "Properties".to_owned();
                }
            }
        }
    }
    let mapped = mappings::remap_name("particles", &ptype, target)
        .unwrap_or_else(|| "minecraft:cloud".to_owned());
    particle.insert("type", NbtTag::String(mapped));
    if target <= Version::V1_21_4
        && (bare == "tinted_leaves"
            || bare == "orange_poplar_leaves"
            || bare == "yellow_poplar_leaves")
    {
        particle.remove("color");
    }
}

fn mutate_sound_holder_nbt(tag: &mut NbtTag, target: Version) {
    match tag {
        NbtTag::String(s) => match mappings::remap_name("sounds", s, target) {
            Some(mapped) => *s = mapped,
            None => {
                let mut compound = NbtTag::empty_compound();
                compound.insert(
                    "sound_id",
                    NbtTag::String("minecraft:intentionally_empty".to_owned()),
                );
                *tag = compound;
            }
        },
        NbtTag::Compound(_) => {
            if let Some(sid) = tag.get_str("sound_id").map(str::to_owned) {
                tag.insert(
                    "sound_id",
                    NbtTag::String(mappings::remap_sound_name(&sid, target)),
                );
            }
        }
        _ => {}
    }
}

fn parse_color_nbt(tag: &NbtTag) -> Option<i32> {
    match tag {
        NbtTag::Int(v) => Some(*v),
        NbtTag::String(s) => {
            let hex = s.strip_prefix('#').unwrap_or(s);
            u32::from_str_radix(hex, 16).ok().map(|v| v as i32)
        }
        NbtTag::List(_, items) if items.len() >= 3 => {
            let chan = |idx: usize| -> i32 {
                let f = match items.get(idx) {
                    Some(NbtTag::Float(v)) => f64::from(*v),
                    Some(NbtTag::Double(v)) => *v,
                    _ => 0.0,
                };
                (f.clamp(0.0, 1.0) * 255.0).round() as i32
            };
            Some((chan(0) << 16) | (chan(1) << 8) | chan(2))
        }
        NbtTag::Compound(_) => tag.get("argument").and_then(parse_color_nbt),
        _ => None,
    }
}

fn unwrap_attr_value(attr: &NbtTag) -> Option<&NbtTag> {
    if attr.get("modifier").is_some()
        && let Some(arg) = attr.get("argument")
    {
        return Some(arg);
    }
    Some(attr)
}

fn get_attr<'a>(attrs: &'a NbtTag, bare_name: &str) -> Option<&'a NbtTag> {
    attrs
        .get(bare_name)
        .or_else(|| attrs.get(&format!("minecraft:{bare_name}")))
        .and_then(unwrap_attr_value)
}

fn get_attr_mut<'a>(attrs: &'a mut NbtTag, bare_name: &str) -> Option<&'a mut NbtTag> {
    let entries = attrs.as_compound_mut()?;
    if let Some(pos) = entries.iter().position(|(k, _)| k == bare_name) {
        return entries.get_mut(pos).map(|(_, v)| v);
    }
    entries
        .iter_mut()
        .find(|(k, _)| k.strip_prefix("minecraft:") == Some(bare_name))
        .map(|(_, v)| v)
}

fn mutate_env_particles(attrs: &mut NbtTag, target: Version) {
    for key in [
        "visual/ambient_particles",
        "minecraft:visual/ambient_particles",
        "visual/default_dripstone_particle",
        "minecraft:visual/default_dripstone_particle",
    ] {
        if let Some(entry) = attrs.get_mut(key) {
            if let Some(arg) = entry.get_mut("argument") {
                mutate_particle_list_or_single(arg, target);
            } else {
                mutate_particle_list_or_single(entry, target);
            }
        }
    }
}

fn mutate_particle_list_or_single(node: &mut NbtTag, target: Version) {
    match node {
        NbtTag::List(_, items) => {
            for item in items {
                if let Some(p) = item.get_mut("particle") {
                    mutate_particle_nbt(p, target);
                } else {
                    mutate_particle_nbt(item, target);
                }
            }
        }
        NbtTag::Compound(_) => {
            if let Some(p) = node.get_mut("particle") {
                mutate_particle_nbt(p, target);
            } else {
                mutate_particle_nbt(node, target);
            }
        }
        _ => {}
    }
}

fn mutate_registry_nbt(bare_reg: &str, entry_id: &str, root: &mut NbtTag, target: Version) {
    match bare_reg {
        "dimension_type" => mutate_dimension_type(entry_id, root, target),
        "worldgen/biome" => mutate_biome(entry_id, root, target),
        "enchantment" => mutate_enchantment(root, target),
        "timeline" => {
            if let Some(tracks) = root.get_mut("tracks") {
                strip_env_attributes(tracks, target, target <= Version::V26_2);
                if let Some(ap) = get_attr_mut(tracks, "visual/ambient_particles")
                    && let Some(NbtTag::List(_, kfs)) = ap.get_mut("keyframes")
                {
                    for kf in kfs {
                        if let Some(val) = kf.get_mut("value") {
                            mutate_particle_list_or_single(val, target);
                        }
                    }
                }
            }
        }
        "trim_material" => {
            if target <= Version::V26_2
                && let Some(NbtTag::String(pal)) = root.remove("palette_id")
            {
                let bare = pal.strip_prefix("minecraft:").unwrap_or(&pal);
                let asset = bare.strip_prefix("trim/").unwrap_or(bare);
                root.insert("asset_name", NbtTag::String(asset.to_owned()));
            }
            if target <= Version::V1_21_4 {
                root.insert("ingredient", NbtTag::String("minecraft:stone".to_owned()));
            }
            if let Some(desc) = root.get_mut("description")
                && target <= Version::V1_21_9
            {
                text::downgrade_text_nbt(desc, target);
            }
        }
        "trim_pattern" => {
            if target <= Version::V1_21_4 {
                root.insert(
                    "template_item",
                    NbtTag::String("minecraft:stone".to_owned()),
                );
            }
            if let Some(desc) = root.get_mut("description")
                && target <= Version::V1_21_9
            {
                text::downgrade_text_nbt(desc, target);
            }
        }
        "wolf_variant" => {
            if target <= Version::V1_21_11 {
                root.remove("baby_assets");
            }
            if target <= Version::V1_21_4 {
                if let Some(assets) = root.remove("assets") {
                    if let Some(w) = assets.get("wild").cloned() {
                        root.insert("wild_texture", w);
                    }
                    if let Some(t) = assets.get("tame").cloned() {
                        root.insert("tame_texture", t);
                    }
                    if let Some(a) = assets.get("angry").cloned() {
                        root.insert("angry_texture", a);
                    }
                }
                root.insert("biomes", NbtTag::List(8, Vec::new()));
            }
        }
        _ if bare_reg.ends_with("_sound_variant") => {
            if let Some(entries) = root.as_compound_mut() {
                for (_, val) in entries.iter_mut() {
                    if let Some(sub) = val.as_compound_mut() {
                        for (_, sound_val) in sub.iter_mut() {
                            mutate_sound_holder_nbt(sound_val, target);
                        }
                    } else {
                        mutate_sound_holder_nbt(val, target);
                    }
                }
            }
            if bare_reg == "wolf_sound_variant" && target <= Version::V1_21_11 {
                root.remove("baby_sounds");
                if let Some(NbtTag::Compound(adult)) = root.remove("adult_sounds") {
                    for (k, v) in adult {
                        root.insert(k, v);
                    }
                }
            }
        }
        "frog_variant" | "chicken_variant" | "cow_variant" | "pig_variant" => {
            if target <= Version::V1_21_11 {
                root.remove("baby_asset_id");
                if let Some(asset) = root.get_str("asset_id").map(str::to_owned) {
                    let mob = bare_reg.strip_suffix("_variant").unwrap_or("");
                    let needle = format!("{mob}_");
                    if asset.contains(&needle) {
                        let rewritten = format!("{}_{mob}", asset.replacen(&needle, "", 1));
                        root.insert("asset_id", NbtTag::String(rewritten));
                    }
                }
            }
        }
        "cat_variant" => {
            if target <= Version::V1_21_11 {
                root.remove("baby_asset_id");
                if let Some(asset) = root.get_str("asset_id").map(str::to_owned)
                    && asset.contains("cat_")
                {
                    root.insert("asset_id", NbtTag::String(asset.replacen("cat_", "", 1)));
                }
            }
        }
        "jukebox_song" => {
            if let Some(desc) = root.get_mut("description")
                && target <= Version::V1_21_9
            {
                text::downgrade_text_nbt(desc, target);
            }
            if let Some(se) = root.get_mut("sound_event") {
                mutate_sound_holder_nbt(se, target);
            }
        }
        "painting_variant" => {
            for k in ["title", "author"] {
                if let Some(t) = root.get_mut(k)
                    && target <= Version::V1_21_9
                {
                    text::downgrade_text_nbt(t, target);
                }
            }
        }
        "instrument" => {
            if let Some(desc) = root.get_mut("description")
                && target <= Version::V1_21_9
            {
                text::downgrade_text_nbt(desc, target);
            }
            if let Some(se) = root.get_mut("sound_event") {
                mutate_sound_holder_nbt(se, target);
            }
        }
        "test_environment" => mutate_test_environment(root, target),
        "test_instance" => {
            if let Some(env) = root.get_mut("environment") {
                mutate_test_environment(env, target);
            }
        }
        "dialog" => mutate_dialog_nbt(root, target),
        _ => {}
    }
}

fn mutate_dimension_type(entry_id: &str, root: &mut NbtTag, target: Version) {
    if let Some(attrs) = root.get_mut("attributes") {
        strip_env_attributes(attrs, target, false);
        mutate_env_particles(attrs, target);
    }
    if target <= Version::V1_21_9 {
        let is_nether = entry_id.ends_with("the_nether") || entry_id == "the_nether";
        let is_end = entry_id.ends_with("the_end") || entry_id == "the_end";
        let effects = if is_nether {
            "minecraft:the_nether"
        } else if is_end {
            "minecraft:the_end"
        } else {
            "minecraft:overworld"
        };
        root.insert("effects", NbtTag::String(effects.to_owned()));
        root.insert("natural", NbtTag::Byte(i8::from(!is_nether && !is_end)));

        let mut cloud_height: Option<i32> = None;
        let mut has_raids = 1i8;
        let mut piglin_safe = 0i8;
        let mut respawn_anchor_works = 0i8;
        let mut bed_works = 1i8;
        let mut ultrawarm = 0i8;

        if let Some(attrs) = root.remove("attributes") {
            if let Some(ch) = get_attr(&attrs, "visual/cloud_height") {
                cloud_height = match ch {
                    NbtTag::Int(v) => Some(*v),
                    NbtTag::Float(v) => Some(*v as i32),
                    NbtTag::Double(v) => Some(*v as i32),
                    _ => None,
                };
            }
            if let Some(NbtTag::Byte(b)) = get_attr(&attrs, "gameplay/can_start_raid") {
                has_raids = *b;
            }
            if let Some(NbtTag::Byte(b)) = get_attr(&attrs, "gameplay/piglins_zombify") {
                piglin_safe = i8::from(*b == 0);
            }
            if let Some(NbtTag::Byte(b)) = get_attr(&attrs, "gameplay/respawn_anchor_works") {
                respawn_anchor_works = *b;
            }
            if let Some(br) = get_attr(&attrs, "gameplay/bed_rule") {
                bed_works = match br {
                    NbtTag::Byte(b) => *b,
                    NbtTag::Compound(_) => {
                        let can_sleep = br.get_str("can_sleep").unwrap_or("when_dark") != "never";
                        let can_spawn = br.get_str("can_set_spawn").unwrap_or("always") != "never";
                        i8::from(can_sleep || can_spawn)
                    }
                    _ => 1,
                };
            }
            if let Some(NbtTag::Byte(b)) = get_attr(&attrs, "gameplay/fast_lava") {
                ultrawarm = *b;
            }
        }
        if let Some(ch) = cloud_height {
            root.insert("cloud_height", NbtTag::Int(ch));
        }
        root.insert("has_raids", NbtTag::Byte(has_raids));
        root.insert("piglin_safe", NbtTag::Byte(piglin_safe));
        root.insert("respawn_anchor_works", NbtTag::Byte(respawn_anchor_works));
        root.insert("bed_works", NbtTag::Byte(bed_works));
        root.insert("ultrawarm", NbtTag::Byte(ultrawarm));
    }
}

fn mutate_biome(entry_id: &str, root: &mut NbtTag, target: Version) {
    if let Some(attrs) = root.get_mut("attributes") {
        strip_env_attributes(attrs, target, false);
        mutate_env_particles(attrs, target);
        if let Some(NbtTag::Compound(bg)) = get_attr_mut(attrs, "audio/background_music")
            && let Some(def) = bg.iter_mut().find(|(k, _)| k == "default").map(|(_, v)| v)
            && let Some(sound) = def.get_mut("sound")
        {
            mutate_sound_holder_nbt(sound, target);
        }
        if let Some(amb) = get_attr_mut(attrs, "audio/ambient_sounds") {
            for k in ["loop", "mood", "additions"] {
                if let Some(sub) = amb.get_mut(k) {
                    if let Some(s) = sub.get_mut("sound") {
                        mutate_sound_holder_nbt(s, target);
                    } else {
                        mutate_sound_holder_nbt(sub, target);
                    }
                }
            }
        }
    }

    if let Some(effects) = root.get_mut("effects") {
        for sk in ["mood_sound", "additions_sound"] {
            if let Some(sub) = effects.get_mut(sk)
                && let Some(s) = sub.get_mut("sound")
            {
                mutate_sound_holder_nbt(s, target);
            }
        }
        if let Some(s) = effects.get_mut("ambient_sound") {
            mutate_sound_holder_nbt(s, target);
        }
        if let Some(p) = effects
            .get_mut("particle")
            .and_then(|pt| pt.get_mut("options"))
        {
            mutate_particle_nbt(p, target);
        }
    }

    if target <= Version::V1_21_9 {
        let attrs = root.remove("attributes");
        let is_end = entry_id.ends_with("the_end")
            || entry_id.ends_with("end_highlands")
            || entry_id.ends_with("end_midlands")
            || entry_id.ends_with("small_end_islands")
            || entry_id.ends_with("end_barrens");

        if root.get("effects").is_none() {
            root.insert("effects", NbtTag::empty_compound());
        }
        if let Some(effects) = root.get_mut("effects") {
            let water_col = effects
                .get("water_color")
                .and_then(parse_color_nbt)
                .unwrap_or(4_159_204);
            effects.insert("water_color", NbtTag::Int(water_col));
            for ck in ["foliage_color", "dry_foliage_color", "grass_color"] {
                if let Some(v) = effects.get(ck).and_then(parse_color_nbt) {
                    effects.insert(ck, NbtTag::Int(v));
                }
            }

            if let Some(ref attrs) = attrs {
                let sky_color = get_attr(attrs, "visual/sky_color")
                    .and_then(parse_color_nbt)
                    .unwrap_or(0);
                let water_fog = get_attr(attrs, "visual/water_fog_color")
                    .and_then(parse_color_nbt)
                    .unwrap_or(-16_448_205);
                let fog_color = get_attr(attrs, "visual/fog_color")
                    .and_then(parse_color_nbt)
                    .unwrap_or(if is_end { 10_518_688 } else { -4_138_753 });
                effects.insert("sky_color", NbtTag::Int(sky_color));
                effects.insert("water_fog_color", NbtTag::Int(water_fog));
                effects.insert("fog_color", NbtTag::Int(fog_color));

                if let Some(bg) = get_attr(attrs, "audio/background_music")
                    && let Some(mut def) = bg.get("default").cloned()
                {
                    if def.get("replace_current_music").is_none() {
                        def.insert("replace_current_music", NbtTag::Byte(0));
                    }
                    let mut entry = NbtTag::empty_compound();
                    entry.insert("weight", NbtTag::Int(1));
                    entry.insert("data", def);
                    effects.insert("music", NbtTag::List(10, vec![entry]));
                }
                if let Some(amb) = get_attr(attrs, "audio/ambient_sounds") {
                    if let Some(v) = amb.get("loop").cloned() {
                        effects.insert("ambient_sound", v);
                    }
                    if let Some(v) = amb.get("mood").cloned() {
                        effects.insert("mood_sound", v);
                    }
                    if let Some(v) = amb.get("additions").cloned() {
                        effects.insert("additions_sound", v);
                    }
                }
                if let Some(NbtTag::List(_, list)) = get_attr(attrs, "visual/ambient_particles")
                    && let Some(first) = list.first()
                {
                    let mut out_p = NbtTag::empty_compound();
                    if let Some(prob) = first.get("probability").cloned() {
                        out_p.insert("probability", prob);
                    }
                    if let Some(opts) = first.get("particle").cloned() {
                        out_p.insert("options", opts);
                    }
                    effects.insert("particle", out_p);
                }
            }
        }
    }
}

fn mutate_enchantment(root: &mut NbtTag, target: Version) {
    if let Some(desc) = root.get_mut("description")
        && target <= Version::V1_21_9
    {
        text::downgrade_text_nbt(desc, target);
    }
    for ikey in ["supported_items", "primary_items"] {
        if let Some(items_tag) = root.get_mut(ikey) {
            remap_item_ref_nbt(items_tag, target);
        }
    }
    if target <= Version::V1_21_4
        && let Some(NbtTag::List(_, slots)) = root.get_mut("slots")
    {
        slots.retain(|s| !matches!(s, NbtTag::String(v) if v == "saddle"));
    }
    if let Some(effects) = root.get_mut("effects") {
        if target <= Version::V1_21_9 {
            effects.remove("post_piercing_attack");
            effects.remove("minecraft:post_piercing_attack");
        }
        mutate_enchantment_effects_nbt(effects, target);
    }
}

fn remap_item_ref_nbt(tag: &mut NbtTag, target: Version) {
    match tag {
        NbtTag::String(s) => {
            if !s.starts_with('#') {
                *s = mappings::remap_name("items", s, target)
                    .unwrap_or_else(|| "minecraft:stone".to_owned());
            }
        }
        NbtTag::List(_, items) => {
            for item in items {
                remap_item_ref_nbt(item, target);
            }
        }
        _ => {}
    }
}

fn mutate_enchantment_effects_nbt(tag: &mut NbtTag, target: Version) {
    match tag {
        NbtTag::List(_, items) => {
            for item in items {
                mutate_enchantment_effects_nbt(item, target);
            }
        }
        NbtTag::Compound(_) => {
            if target <= Version::V1_21_9
                && let Some(etype) = tag.get_str("type").map(str::to_owned)
            {
                let bare = etype.strip_prefix("minecraft:").unwrap_or(&etype);
                if bare == "apply_exhaustion" || bare == "apply_impulse" {
                    *tag = NbtTag::empty_compound();
                    tag.insert("type", NbtTag::String("minecraft:all_of".to_owned()));
                    tag.insert("effects", NbtTag::List(10, Vec::new()));
                    return;
                }
                if bare == "play_sound"
                    && let Some(NbtTag::List(_, list)) = tag.get("sound").cloned()
                {
                    let first = list.into_iter().next().unwrap_or_else(|| {
                        NbtTag::String("minecraft:intentionally_empty".to_owned())
                    });
                    tag.insert("sound", first);
                }
            }
            if let Some(attr) = tag.get_str("attribute").map(str::to_owned)
                && let Some(mapped) = mappings::remap_name("attributes", &attr, target)
            {
                tag.insert("attribute", NbtTag::String(mapped));
            }
            if let Some(sound) = tag.get_mut("sound") {
                mutate_sound_holder_nbt(sound, target);
            }
            if let Some(p) = tag.get_mut("particle") {
                mutate_particle_nbt(p, target);
            }
            if target <= Version::V26_2
                && let Some(bs) = tag.remove("block_state")
            {
                let mut state = NbtTag::empty_compound();
                let name = bs
                    .get_str("id")
                    .or_else(|| bs.get_str("Name"))
                    .unwrap_or("minecraft:frosted_ice")
                    .to_owned();
                state.insert("Name", NbtTag::String(name));
                if let Some(props) = bs
                    .get("properties")
                    .or_else(|| bs.get("Properties"))
                    .cloned()
                {
                    state.insert("Properties", props);
                }
                let mut prov = NbtTag::empty_compound();
                prov.insert(
                    "type",
                    NbtTag::String("minecraft:simple_state_provider".to_owned()),
                );
                prov.insert("state", state);
                tag.insert("block_state", prov);
            }
            if let Some(req) = tag.get_mut("requirements") {
                mutate_loot_condition(req, target);
            }
            if let Some(entries) = tag.as_compound_mut() {
                for (k, v) in entries.iter_mut() {
                    if k != "requirements" {
                        mutate_enchantment_effects_nbt(v, target);
                    }
                }
            }
        }
        _ => {}
    }
}

fn replace_with_always_true(cond: &mut NbtTag) {
    *cond = NbtTag::empty_compound();
    cond.insert("condition", NbtTag::String("minecraft:all_of".to_owned()));
    cond.insert("terms", NbtTag::List(10, Vec::new()));
}

fn is_number_tag(tag: &NbtTag) -> bool {
    matches!(
        tag,
        NbtTag::Byte(_)
            | NbtTag::Short(_)
            | NbtTag::Int(_)
            | NbtTag::Long(_)
            | NbtTag::Float(_)
            | NbtTag::Double(_)
    )
}

fn number_tag_as_i32(tag: &NbtTag) -> Option<i32> {
    match tag {
        NbtTag::Byte(v) => Some(i32::from(*v)),
        NbtTag::Short(v) => Some(i32::from(*v)),
        NbtTag::Int(v) => Some(*v),
        NbtTag::Long(v) => Some(*v as i32),
        NbtTag::Float(v) => Some(v.round() as i32),
        NbtTag::Double(v) => Some(v.round() as i32),
        _ => None,
    }
}

fn convert_field(
    tag: &mut NbtTag,
    key: &str,
    new_key: &str,
    converter: fn(NbtTag) -> Option<NbtTag>,
) -> bool {
    let Some(val) = tag.remove(key) else {
        return true;
    };
    let Some(converted) = converter(val) else {
        return false;
    };
    tag.insert(new_key, converted);
    true
}

fn to_number_provider(mut tag: NbtTag) -> Option<NbtTag> {
    if is_number_tag(&tag) {
        return Some(tag);
    }
    tag.as_compound()?;
    let ptype = tag.get_str("type").unwrap_or("").to_owned();
    let bare = ptype.strip_prefix("minecraft:").unwrap_or(&ptype);
    match bare {
        "constant" | "enchantment_level" | "environment_attribute" => Some(tag),
        "storage" | "score" => {
            tag.remove("fallback");
            Some(tag)
        }
        "uniform" => {
            if convert_field(&mut tag, "min", "min", to_number_provider)
                && convert_field(&mut tag, "max", "max", to_number_provider)
            {
                Some(tag)
            } else {
                None
            }
        }
        "binomial" => {
            if convert_field(&mut tag, "n", "n", to_number_provider)
                && convert_field(&mut tag, "p", "p", to_number_provider)
            {
                Some(tag)
            } else {
                None
            }
        }
        "add" => {
            tag.insert("type", NbtTag::String("minecraft:sum".to_owned()));
            if convert_field(&mut tag, "inputs", "summands", to_number_provider_list) {
                Some(tag)
            } else {
                None
            }
        }
        "from_int" | "from_float" | "round" => {
            let input = tag.remove("input")?;
            to_number_provider(input)
        }
        _ => None,
    }
}

fn to_number_provider_list(tag: NbtTag) -> Option<NbtTag> {
    let elems = match tag {
        NbtTag::List(_, items) => items,
        single => vec![single],
    };
    let mut out = Vec::with_capacity(elems.len());
    for elem in elems {
        let prov = to_number_provider(elem)?;
        if matches!(prov, NbtTag::Compound(_)) {
            out.push(prov);
        } else {
            let mut constant = NbtTag::empty_compound();
            constant.insert("type", NbtTag::String("minecraft:constant".to_owned()));
            constant.insert("value", prov);
            out.push(constant);
        }
    }
    Some(NbtTag::List(10, out))
}

fn to_int_range(mut tag: NbtTag) -> Option<NbtTag> {
    if is_number_tag(&tag) {
        return match tag {
            NbtTag::Int(_) => Some(tag),
            other => number_tag_as_i32(&other).map(NbtTag::Int),
        };
    }
    tag.as_compound()?;
    if tag.get("type").is_some() {
        let val = to_number_provider(tag)?;
        let mut exact = NbtTag::empty_compound();
        exact.insert("min", val.clone());
        exact.insert("max", val);
        return Some(exact);
    }
    if convert_field(&mut tag, "min", "min", to_number_provider)
        && convert_field(&mut tag, "max", "max", to_number_provider)
    {
        Some(tag)
    } else {
        None
    }
}

fn mutate_loot_condition(cond: &mut NbtTag, target: Version) {
    match cond {
        NbtTag::List(_, items) => {
            for item in items {
                mutate_loot_condition(item, target);
            }
        }
        NbtTag::Compound(_) => {
            if target <= Version::V26_2 {
                cond.rename_key("type", "condition");
                if let Some(NbtTag::Compound(single)) = cond.get("terms").cloned() {
                    cond.insert("terms", NbtTag::List(10, vec![NbtTag::Compound(single)]));
                }
                let cname = cond.get_str("condition").unwrap_or("").to_owned();
                let bare = cname.strip_prefix("minecraft:").unwrap_or(&cname);
                match bare {
                    "damage_source_properties" => {
                        if let Some(pred) = cond.get_mut("predicate")
                            && let Some(NbtTag::List(_, tags)) = pred.get_mut("tags")
                        {
                            for t in tags {
                                if let Some(id) = t.get_str("id").map(str::to_owned) {
                                    t.insert(
                                        "id",
                                        NbtTag::String(
                                            id.strip_prefix('#').unwrap_or(&id).to_owned(),
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    "match_block" => {
                        let single_block = cond
                            .get_str("blocks")
                            .filter(|b| !b.starts_with('#'))
                            .map(str::to_owned);
                        if let Some(bname) = single_block {
                            cond.insert(
                                "condition",
                                NbtTag::String("minecraft:block_state_property".to_owned()),
                            );
                            cond.remove("blocks");
                            cond.insert("block", NbtTag::String(bname));
                            cond.rename_key("state", "properties");
                        } else {
                            replace_with_always_true(cond);
                            return;
                        }
                    }
                    "int_value_check" | "float_value_check" => {
                        cond.insert(
                            "condition",
                            NbtTag::String("minecraft:value_check".to_owned()),
                        );
                        if !convert_field(cond, "value", "value", to_number_provider)
                            || !convert_field(cond, "test", "range", to_int_range)
                        {
                            replace_with_always_true(cond);
                            return;
                        }
                    }
                    "time_check" if !convert_field(cond, "value", "value", to_int_range) => {
                        replace_with_always_true(cond);
                        return;
                    }
                    "random_chance"
                        if !convert_field(cond, "chance", "chance", to_number_provider) =>
                    {
                        replace_with_always_true(cond);
                        return;
                    }
                    _ => {}
                }
            }
            let cname = cond
                .get_str("condition")
                .or_else(|| cond.get_str("type"))
                .unwrap_or("")
                .to_owned();
            let bare = cname.strip_prefix("minecraft:").unwrap_or(&cname);
            if bare == "entity_properties"
                && let Some(pred) = cond.get_mut("predicate")
            {
                if target <= Version::V26_1 {
                    if !pred.rename_key("minecraft:entity_type", "type") {
                        pred.rename_key("entity_type", "type");
                    }
                    if let Some(entries) = pred.as_compound_mut() {
                        for (k, _) in entries.iter_mut() {
                            if let Some(stripped) = k.strip_prefix("minecraft:") {
                                *k = stripped.to_owned();
                            }
                        }
                    }
                }
                for key in ["type", "entity_type", "minecraft:entity_type"] {
                    if let Some(NbtTag::String(et)) = pred.get(key).cloned()
                        && let Some(mapped) = mappings::remap_name("entities", &et, target)
                    {
                        pred.insert(key, NbtTag::String(mapped));
                    }
                }
            } else if bare == "block_state_property"
                && let Some(NbtTag::String(bn)) = cond.get("block").cloned()
                && let Some(mapped) = mappings::remap_name("blocks", &bn, target)
            {
                cond.insert("block", NbtTag::String(mapped));
            }
            if let Some(t) = cond.get_mut("term") {
                mutate_loot_condition(t, target);
            }
            if let Some(ts) = cond.get_mut("terms") {
                mutate_loot_condition(ts, target);
            }
        }
        _ => {}
    }
}

fn mutate_dialog_nbt(tag: &mut NbtTag, target: Version) {
    if target > Version::V1_21_9 {
        return;
    }
    for key in [
        "title",
        "external_title",
        "label",
        "tooltip",
        "display",
        "contents",
        "description",
    ] {
        if let Some(sub) = tag.get_mut(key) {
            text::downgrade_text_nbt(sub, target);
        }
    }
    if let Some(entries) = tag.as_compound_mut() {
        for (k, v) in entries.iter_mut() {
            if !matches!(
                k.as_str(),
                "title"
                    | "external_title"
                    | "label"
                    | "tooltip"
                    | "display"
                    | "contents"
                    | "description"
            ) {
                mutate_dialog_nbt(v, target);
            }
        }
    } else if let NbtTag::List(_, items) = tag {
        for item in items {
            mutate_dialog_nbt(item, target);
        }
    }
}

fn replace_with_empty_test_env(tag: &mut NbtTag) {
    *tag = NbtTag::empty_compound();
    tag.insert("type", NbtTag::String("minecraft:all_of".to_owned()));
    tag.insert("definitions", NbtTag::List(10, Vec::new()));
}

fn mutate_test_environment(tag: &mut NbtTag, target: Version) {
    if target > Version::V1_21_11 || tag.as_compound().is_none() {
        return;
    }
    let Some(kind) = tag.get_str("type").map(str::to_owned) else {
        return;
    };
    let bare = kind.strip_prefix("minecraft:").unwrap_or(&kind);
    match bare {
        "all_of" => {
            if let Some(NbtTag::List(_, defs)) = tag.get_mut("definitions") {
                for def in defs {
                    mutate_test_environment(def, target);
                }
            }
        }
        "clock_time" => {
            tag.remove("clock");
            tag.insert("type", NbtTag::String("minecraft:time_of_day".to_owned()));
            let time = tag.get_i32("time").unwrap_or(0).max(0);
            tag.insert("time", NbtTag::Int(time));
        }
        "game_rules" => {
            if target <= Version::V1_21_9
                && tag.get("rules").is_some()
                && tag.get("bool_rules").is_none()
            {
                replace_with_empty_test_env(tag);
            }
        }
        "time_of_day" | "weather" | "function" => {}
        _ => replace_with_empty_test_env(tag),
    }
}
