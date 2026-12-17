use crate::generated::hops::{HOPS, HopMap};
use crate::generated::ids::entity_26_4;
use crate::generated::names::{
    ATTRIBUTES_NAME_DIFFS, BLOCKS_NAME_DIFFS, ENTITIES_NAME_DIFFS, ITEMS_NAME_DIFFS,
    PARTICLES_NAME_DIFFS, SOUNDS_NAME_DIFFS,
};
use crate::generated::packets::{CB_CONFIG_REMAP, CB_PLAY_REMAP, SB_CONFIG_REMAP, SB_PLAY_REMAP};
use crate::state::Version;

#[inline]
fn lookup_u16_le(table: &[u8], idx: i32) -> Option<i32> {
    if idx < 0 {
        return None;
    }
    let off = (idx as usize).checked_mul(2)?;
    let b0 = *table.get(off)?;
    let b1 = *table.get(off + 1)?;
    let v = u16::from_le_bytes([b0, b1]);
    if v == 0xFFFF {
        None
    } else {
        Some(i32::from(v))
    }
}

#[inline]
fn find_hop_map(hop: usize, key: &str) -> Option<&'static HopMap> {
    HOPS.get(hop)?.iter().find(|m| m.key == key)
}

/// Remaps a 26.4 registry ID down to `target` using `HopMap::n2o` tables across hops `8..=target`.
#[must_use]
pub fn remap_n2o(key: &str, id: i32, target: Version) -> i32 {
    if id < 0 {
        return -1;
    }
    let mut cur = id;
    let stop = target.index();
    for hop in (stop..9).rev() {
        // Particle special-case: geyser_base(8), geyser_poof(9), geyser_plume(10) -> geyser(7)
        // before hop 6 (26.2 -> 26.1) so they resolve cleanly to cloud(4).
        if key == "particles" && hop == 6 && matches!(cur, 8..=10) {
            cur = 7;
        }
        // Entity override: CUSHION(33) maps to FALLING_BLOCK(52) in hop 7 (26.3 -> 26.2)
        // instead of the raw NBT table's text_display.
        if key == "entities" && hop == 7 && cur == entity_26_4::CUSHION {
            cur = entity_26_4::FALLING_BLOCK;
        }

        if let Some(m) = find_hop_map(hop, key) {
            match lookup_u16_le(m.n2o, cur) {
                Some(mapped) => cur = mapped,
                None => return -1,
            }
        }
    }
    cur
}

/// Remaps an old client registry ID up to 26.4 using `HopMap::o2n` forward tables across `from..=8`.
#[must_use]
pub fn remap_o2n(key: &str, id: i32, from: Version) -> i32 {
    if id < 0 {
        return -1;
    }
    let mut cur = id;
    for hop in from.index()..9 {
        if let Some(m) = find_hop_map(hop, key)
            && let Some(o2n) = m.o2n
        {
            match lookup_u16_le(o2n, cur) {
                Some(mapped) => cur = mapped,
                None => return -1,
            }
        }
    }
    cur
}

#[must_use]
pub fn remap_block_state(id: i32, target: Version) -> i32 {
    let mapped = remap_n2o("blockstates", id, target);
    if mapped < 0 { 0 } else { mapped }
}

#[must_use]
pub fn remap_block(id: i32, target: Version) -> i32 {
    remap_n2o("blocks", id, target)
}

#[must_use]
pub fn remap_item_n2o(id: i32, target: Version) -> i32 {
    remap_n2o("items", id, target)
}

#[must_use]
pub fn remap_item_o2n(id: i32, from: Version) -> i32 {
    remap_o2n("items", id, from)
}

#[must_use]
pub fn remap_entity(id: i32, target: Version) -> i32 {
    remap_n2o("entities", id, target)
}

#[must_use]
pub fn remap_sound(id: i32, target: Version) -> i32 {
    remap_n2o("sounds", id, target)
}

#[must_use]
pub fn remap_particle(id: i32, target: Version) -> i32 {
    remap_n2o("particles", id, target)
}

#[must_use]
pub fn remap_attribute(id: i32, target: Version) -> i32 {
    remap_n2o("attributes", id, target)
}

#[must_use]
pub fn remap_argument_type(id: i32, target: Version) -> i32 {
    remap_n2o("argumenttypes", id, target)
}

#[must_use]
pub fn remap_menu(id: i32, target: Version) -> i32 {
    remap_n2o("menus", id, target)
}

#[must_use]
pub fn remap_data_component_n2o(id: i32, target: Version) -> i32 {
    remap_n2o("data_component_type", id, target)
}

#[must_use]
pub fn remap_data_component_o2n(id: i32, from: Version) -> i32 {
    remap_o2n("data_component_type", id, from)
}

#[must_use]
pub fn remap_mob_effect(id: i32, target: Version) -> i32 {
    remap_n2o("mob_effects", id, target)
}

#[must_use]
pub fn remap_potion(id: i32, target: Version) -> i32 {
    remap_n2o("potions", id, target)
}

#[must_use]
pub fn remap_statistic(id: i32, target: Version) -> i32 {
    remap_n2o("statistics", id, target)
}

#[must_use]
pub fn remap_block_entity(id: i32, target: Version) -> i32 {
    remap_n2o("blockentities", id, target)
}

#[must_use]
pub fn remap_recipe_serializer(id: i32, target: Version) -> i32 {
    remap_n2o("recipe_serializers", id, target)
}

#[must_use]
pub fn remap_slot_display(id: i32, target: Version) -> i32 {
    remap_n2o("slot_displays", id, target)
}

/// Expands a 26.4 merged fluid tag ID (0=empty, 1=water, 2=lava) for <= 26.3 clients.
pub fn expand_fluid_id_n2o(id: i32, target: Version, out: &mut Vec<i32>) {
    let _ = target;
    match id {
        0 => out.push(0),
        1 => {
            out.push(1);
            out.push(2);
        }
        2 => {
            out.push(3);
            out.push(4);
        }
        other if other >= 0 => {
            let mapped = remap_n2o("fluids", other, target);
            if mapped >= 0 {
                out.push(mapped);
            }
        }
        _ => {}
    }
}

/// Remaps a 26.4 vanilla identifier string (`sounds`, `items`, `entities`, `blocks`,
/// `attributes`, `particles`) downwards to `target`.
///
/// Returns `None` if the entry was removed without a fallback in `target`.
/// Non-`minecraft:` custom identifiers are preserved unchanged.
#[must_use]
pub fn remap_name(kind: &str, name: &str, target: Version) -> Option<String> {
    let (had_prefix, bare) = if let Some(rest) = name.strip_prefix("minecraft:") {
        (true, rest)
    } else if name.contains(':') {
        return Some(name.to_owned());
    } else {
        (false, name)
    };

    let diffs: &[&[(&str, &str)]] = match kind {
        "sounds" => &SOUNDS_NAME_DIFFS,
        "items" => &ITEMS_NAME_DIFFS,
        "entities" => &ENTITIES_NAME_DIFFS,
        "blocks" => &BLOCKS_NAME_DIFFS,
        "attributes" => &ATTRIBUTES_NAME_DIFFS,
        "particles" => &PARTICLES_NAME_DIFFS,
        _ => return Some(name.to_owned()),
    };

    let mut cur: &str = bare;
    let stop = target.index();
    for (hop, table) in diffs.iter().enumerate().skip(stop).rev() {
        if kind == "particles"
            && hop == 6
            && matches!(cur, "geyser_base" | "geyser_poof" | "geyser_plume")
        {
            cur = "geyser";
        }
        if kind == "entities" && hop == 7 && cur == "cushion" {
            cur = "falling_block";
        }
        if let Ok(idx) = table.binary_search_by_key(&cur, |(k, _)| k) {
            let mapped = table[idx].1;
            if mapped.is_empty() {
                return None;
            }
            cur = mapped;
        }
    }

    if had_prefix || bare != cur {
        Some(format!("minecraft:{cur}"))
    } else {
        Some(cur.to_owned())
    }
}

#[must_use]
pub fn remap_sound_name(name: &str, target: Version) -> String {
    remap_name("sounds", name, target).unwrap_or_else(|| "minecraft:intentionally_empty".to_owned())
}

#[must_use]
pub fn remap_cb_play(host_id: i32, target: Version) -> Option<i32> {
    let row = CB_PLAY_REMAP[target.index()];
    let id = *row.get(usize::try_from(host_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}

#[must_use]
pub fn remap_sb_play(client_id: i32, from: Version) -> Option<i32> {
    let row = SB_PLAY_REMAP[from.index()];
    let id = *row.get(usize::try_from(client_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}

#[must_use]
pub fn remap_cb_config(host_id: i32, target: Version) -> Option<i32> {
    let row = CB_CONFIG_REMAP[target.index()];
    let id = *row.get(usize::try_from(host_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}

#[must_use]
pub fn remap_sb_config(client_id: i32, from: Version) -> Option<i32> {
    let row = SB_CONFIG_REMAP[from.index()];
    let id = *row.get(usize::try_from(client_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}
