use std::sync::OnceLock;

use crate::generated::hops::{HOPS, HopMap};
use crate::generated::ids::{BLOCK_STATE_COUNTS, entity_26_4};
use crate::generated::names::{
    ATTRIBUTES_NAME_DIFFS, BLOCKS_NAME_DIFFS, ENTITIES_NAME_DIFFS, ITEMS_NAME_DIFFS,
    PARTICLES_NAME_DIFFS, SOUNDS_NAME_DIFFS,
};
use crate::generated::packets::{
    CB_CONFIG_REMAP, CB_PLAY_REMAP, HOST_CB_CONFIG_COUNT, HOST_CB_PLAY_COUNT, HOST_SB_CONFIG_COUNT,
    HOST_SB_PLAY_COUNT, SB_CONFIG_REMAP, SB_PLAY_REMAP,
};
use crate::state::Version;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum HopKey {
    BlockStates = 0,
    Blocks = 1,
    Items = 2,
    Sounds = 3,
    Entities = 4,
    Particles = 5,
    ArgumentTypes = 6,
    Attributes = 7,
    Menus = 8,
    DataComponentType = 9,
    MobEffects = 10,
    Potions = 11,
    Statistics = 12,
    BlockEntities = 13,
    RecipeSerializers = 14,
    SlotDisplays = 15,
    Fluids = 16,
}

const HOP_KEY_COUNT: usize = 17;

impl HopKey {
    #[inline]
    fn from_str(key: &str) -> Option<Self> {
        match key {
            "blockstates" => Some(Self::BlockStates),
            "blocks" => Some(Self::Blocks),
            "items" => Some(Self::Items),
            "sounds" => Some(Self::Sounds),
            "entities" => Some(Self::Entities),
            "particles" => Some(Self::Particles),
            "argumenttypes" => Some(Self::ArgumentTypes),
            "attributes" => Some(Self::Attributes),
            "menus" => Some(Self::Menus),
            "data_component_type" => Some(Self::DataComponentType),
            "mob_effects" => Some(Self::MobEffects),
            "potions" => Some(Self::Potions),
            "statistics" => Some(Self::Statistics),
            "blockentities" => Some(Self::BlockEntities),
            "recipe_serializers" => Some(Self::RecipeSerializers),
            "slot_displays" => Some(Self::SlotDisplays),
            "fluids" => Some(Self::Fluids),
            _ => None,
        }
    }
}

static HOP_INDEX: OnceLock<[[Option<&'static HopMap>; HOP_KEY_COUNT]; 9]> = OnceLock::new();
static BLOCKSTATE_TABLES: [OnceLock<Box<[u16]>>; 10] = [const { OnceLock::new() }; 10];

#[inline]
fn hop_index() -> &'static [[Option<&'static HopMap>; HOP_KEY_COUNT]; 9] {
    HOP_INDEX.get_or_init(|| {
        let mut table = [[None; HOP_KEY_COUNT]; 9];
        for (hop, maps) in HOPS.iter().enumerate() {
            for m in *maps {
                if let Some(k) = HopKey::from_str(m.key) {
                    table[hop][k as usize] = Some(m);
                }
            }
        }
        table
    })
}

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
fn remap_n2o_key(key: HopKey, id: i32, target: Version) -> i32 {
    if id < 0 {
        return -1;
    }
    let index = hop_index();
    let mut cur = id;
    let stop = target.index();
    for hop in (stop..9).rev() {
        // Particle special-case: geyser_base(8), geyser_poof(9), geyser_plume(10) -> geyser(7)
        // before hop 6 (26.2 -> 26.1) so they resolve cleanly to cloud(4).
        if key == HopKey::Particles && hop == 6 && matches!(cur, 8..=10) {
            cur = 7;
        }
        // Entity override: CUSHION(33) maps to FALLING_BLOCK(52) in hop 7 (26.3 -> 26.2)
        // instead of the raw NBT table's text_display.
        if key == HopKey::Entities && hop == 7 && cur == entity_26_4::CUSHION {
            cur = entity_26_4::FALLING_BLOCK;
        }

        if let Some(m) = index[hop][key as usize] {
            match lookup_u16_le(m.n2o, cur) {
                Some(mapped) => cur = mapped,
                None => return -1,
            }
        }
    }
    cur
}

#[inline]
fn remap_o2n_key(key: HopKey, id: i32, from: Version) -> i32 {
    if id < 0 {
        return -1;
    }
    let index = hop_index();
    let mut cur = id;
    for row in &index[from.index()..9] {
        if let Some(m) = row[key as usize]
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

/// Remaps a 26.4 registry ID down to `target` using `HopMap::n2o` tables across hops `8..=target`.
#[must_use]
pub fn remap_n2o(key: &str, id: i32, target: Version) -> i32 {
    let Some(k) = HopKey::from_str(key) else {
        return if id < 0 { -1 } else { id };
    };
    remap_n2o_key(k, id, target)
}

/// Remaps an old client registry ID up to 26.4 using `HopMap::o2n` forward tables across `from..=8`.
#[must_use]
pub fn remap_o2n(key: &str, id: i32, from: Version) -> i32 {
    let Some(k) = HopKey::from_str(key) else {
        return if id < 0 { -1 } else { id };
    };
    remap_o2n_key(k, id, from)
}

/// Returns the cached 26.4 -> `target` flat block-state mapping table (`0` = air fallback).
#[must_use]
pub fn block_state_table(target: Version) -> &'static [u16] {
    BLOCKSTATE_TABLES[target.index()].get_or_init(|| {
        let count = usize::from(BLOCK_STATE_COUNTS[9]);
        let table: Vec<u16> = (0..count)
            .map(|id| {
                let mapped = remap_n2o_key(HopKey::BlockStates, id as i32, target);
                if mapped < 0 { 0 } else { mapped as u16 }
            })
            .collect();
        table.into_boxed_slice()
    })
}

#[inline]
#[must_use]
pub fn remap_block_state(id: i32, target: Version) -> i32 {
    if id < 0 {
        return 0;
    }
    if target >= Version::V26_4 {
        return id;
    }
    block_state_table(target)
        .get(id as usize)
        .copied()
        .map_or(0, i32::from)
}

#[must_use]
pub fn remap_block(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Blocks, id, target)
}

#[must_use]
pub fn remap_item_n2o(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Items, id, target)
}

#[must_use]
pub fn remap_item_o2n(id: i32, from: Version) -> i32 {
    remap_o2n_key(HopKey::Items, id, from)
}

#[must_use]
pub fn remap_entity(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Entities, id, target)
}

#[must_use]
pub fn remap_sound(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Sounds, id, target)
}

#[must_use]
pub fn remap_particle(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Particles, id, target)
}

#[must_use]
pub fn remap_attribute(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Attributes, id, target)
}

#[must_use]
pub fn remap_argument_type(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::ArgumentTypes, id, target)
}

#[must_use]
pub fn remap_menu(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Menus, id, target)
}

#[must_use]
pub fn remap_data_component_n2o(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::DataComponentType, id, target)
}

#[must_use]
pub fn remap_data_component_o2n(id: i32, from: Version) -> i32 {
    remap_o2n_key(HopKey::DataComponentType, id, from)
}

#[must_use]
pub fn remap_mob_effect(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::MobEffects, id, target)
}

#[must_use]
pub fn remap_potion(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Potions, id, target)
}

#[must_use]
pub fn remap_statistic(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::Statistics, id, target)
}

#[must_use]
pub fn remap_block_entity(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::BlockEntities, id, target)
}

#[must_use]
pub fn remap_recipe_serializer(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::RecipeSerializers, id, target)
}

#[must_use]
pub fn remap_slot_display(id: i32, target: Version) -> i32 {
    remap_n2o_key(HopKey::SlotDisplays, id, target)
}

/// Expands a 26.4 merged fluid tag ID (0=empty, 1=water, 2=lava) for <= 26.3 clients.
pub fn expand_fluid_id_n2o(id: i32, target: Version, out: &mut Vec<i32>) {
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
            let mapped = remap_n2o_key(HopKey::Fluids, other, target);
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
    if target >= Version::V26_4 {
        return (0..HOST_CB_PLAY_COUNT as i32)
            .contains(&host_id)
            .then_some(host_id);
    }
    let row = CB_PLAY_REMAP[target.index()];
    let id = *row.get(usize::try_from(host_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}

#[must_use]
pub fn remap_sb_play(client_id: i32, from: Version) -> Option<i32> {
    if from >= Version::V26_4 {
        return (0..HOST_SB_PLAY_COUNT as i32)
            .contains(&client_id)
            .then_some(client_id);
    }
    let row = SB_PLAY_REMAP[from.index()];
    let id = *row.get(usize::try_from(client_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}

#[must_use]
pub fn remap_cb_config(host_id: i32, target: Version) -> Option<i32> {
    if target >= Version::V26_4 {
        return (0..HOST_CB_CONFIG_COUNT as i32)
            .contains(&host_id)
            .then_some(host_id);
    }
    let row = CB_CONFIG_REMAP[target.index()];
    let id = *row.get(usize::try_from(host_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}

#[must_use]
pub fn remap_sb_config(client_id: i32, from: Version) -> Option<i32> {
    if from >= Version::V26_4 {
        return (0..HOST_SB_CONFIG_COUNT as i32)
            .contains(&client_id)
            .then_some(client_id);
    }
    let row = SB_CONFIG_REMAP[from.index()];
    let id = *row.get(usize::try_from(client_id).ok()?)?;
    (id >= 0).then_some(i32::from(id))
}
