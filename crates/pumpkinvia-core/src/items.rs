use std::collections::HashMap;

use crate::codec::{BufReader, BufWriter, CodecError};
use crate::generated::ids::comp_26_4;
use crate::generated::newer_items::NewerItemInfo;
use crate::mappings;
use crate::nbt::{self, NbtTag, read_nameless, write_nameless};
use crate::pack::{self, ITEM_PACK_NAMESPACE, ItemPackOptions};
use crate::state::{ConnState, HashedItemEntry, Version};
use crate::text;

/// Key inside `minecraft:custom_data` used by PumpkinVia to preserve downgraded newer item
/// identities and incompatible 26.4 components across client roundtrips (always enabled).
pub const PV_CUSTOM_DATA_KEY: &str = "PumpkinVia";
const PV_ITEM_ID_KEY: &str = "id";
const PV_FLAGS_KEY: &str = "s";
const PV_BACKUP_KEY: &str = "b";

const PV_FLAG_CREATED_CUSTOM_DATA: u8 = 1 << 0;
const PV_FLAG_ADDED_ITEM_NAME: u8 = 1 << 1;
const PV_FLAG_ADDED_ITEM_MODEL: u8 = 1 << 2;
const PV_FLAG_ADDED_EQUIPPABLE: u8 = 1 << 3;

const SYNTH_MASK_ITEM_NAME: u8 = 1 << 0;
const SYNTH_MASK_ITEM_MODEL: u8 = 1 << 1;
const SYNTH_MASK_EQUIPPABLE: u8 = 1 << 2;

const PV_BACKUP_VERSION: u8 = 1;
const MAX_BACKUP_BYTES: usize = 32 * 1024;

#[derive(Clone)]
struct RawComponent {
    id_26_4: i32,
    bytes: Vec<u8>,
}

struct ComponentBackup {
    dropped_added: Vec<(i32, Vec<u8>)>,
    dropped_removed: Vec<i32>,
    rewritten: Vec<(i32, u32, Vec<u8>)>,
}

struct CreativeComp {
    cid_26_4: i32,
    raw_crc: u32,
    client_bytes: Vec<u8>,
    bytes_26_4: Option<Vec<u8>>,
}

#[inline]
fn is_lossy_item(item_id_26_4: i32, mapped_item: i32, target: Version) -> bool {
    if target >= Version::V26_4 || item_id_26_4 <= 0 {
        return false;
    }
    if pack::lookup_missing_item(item_id_26_4, target).is_some() {
        return true;
    }
    mapped_item >= 0 && mappings::remap_item_o2n(mapped_item, target) != item_id_26_4
}

fn encode_component_backup(
    dropped_added: &[(i32, Vec<u8>)],
    dropped_removed: &[i32],
    rewritten: &[(i32, u32, Vec<u8>)],
) -> Option<Vec<i8>> {
    let mut w = BufWriter::with_capacity(64);
    w.write_u8(PV_BACKUP_VERSION);
    w.write_varint(dropped_added.len() as i32);
    for (cid, bytes) in dropped_added {
        w.write_varint(*cid);
        w.write_byte_array(bytes);
    }
    w.write_varint(dropped_removed.len() as i32);
    for cid in dropped_removed {
        w.write_varint(*cid);
    }
    w.write_varint(rewritten.len() as i32);
    for (cid, client_crc, bytes) in rewritten {
        w.write_varint(*cid);
        w.write_u32(*client_crc);
        w.write_byte_array(bytes);
    }
    let raw = w.into_vec();
    if raw.len() > MAX_BACKUP_BYTES {
        return None;
    }
    Some(raw.into_iter().map(|b| b as i8).collect())
}

fn decode_component_backup(raw_i8: &[i8]) -> Option<ComponentBackup> {
    if raw_i8.len() > MAX_BACKUP_BYTES {
        return None;
    }
    let raw: Vec<u8> = raw_i8.iter().map(|&b| b as u8).collect();
    let mut r = BufReader::new(&raw);
    if r.read_u8().ok()? != PV_BACKUP_VERSION {
        return None;
    }
    let da_len = r.read_varint_len("pv_da").ok()?;
    if da_len > 256 {
        return None;
    }
    let mut dropped_added = Vec::with_capacity(da_len);
    for _ in 0..da_len {
        let cid = r.read_varint().ok()?;
        let bytes = r.read_byte_array().ok()?;
        dropped_added.push((cid, bytes));
    }
    let dr_len = r.read_varint_len("pv_dr").ok()?;
    if dr_len > 256 {
        return None;
    }
    let mut dropped_removed = Vec::with_capacity(dr_len);
    for _ in 0..dr_len {
        dropped_removed.push(r.read_varint().ok()?);
    }
    let rw_len = r.read_varint_len("pv_rw").ok()?;
    if rw_len > 256 {
        return None;
    }
    let mut rewritten = Vec::with_capacity(rw_len);
    for _ in 0..rw_len {
        let cid = r.read_varint().ok()?;
        let crc = r.read_u32().ok()?;
        let bytes = r.read_byte_array().ok()?;
        rewritten.push((cid, crc, bytes));
    }
    if r.remaining() != 0 {
        return None;
    }
    Some(ComponentBackup {
        dropped_added,
        dropped_removed,
        rewritten,
    })
}

type DirectSoundEvent = (String, Option<f32>);
type SoundEvent26_4 = (i32, Option<DirectSoundEvent>);

fn read_sound_event_26_4(r: &mut BufReader<'_>) -> Result<SoundEvent26_4, CodecError> {
    let raw = r.read_varint()?;
    if raw == 0 {
        let name = r.read_string()?;
        let has_range = r.read_bool()?;
        let range = if has_range { Some(r.read_f32()?) } else { None };
        Ok((0, Some((name, range))))
    } else {
        Ok((raw, None))
    }
}

fn write_sound_event_mapped(
    w: &mut BufWriter,
    raw: i32,
    direct: &Option<DirectSoundEvent>,
    target: Version,
) {
    if raw == 0 {
        if let Some((name, range)) = direct {
            let mapped = mappings::remap_sound_name(name, target);
            w.write_varint(0);
            w.write_string(&mapped);
            w.write_bool(range.is_some());
            if let Some(val) = range {
                w.write_f32(*val);
            }
        } else {
            w.write_varint(0);
            w.write_string("minecraft:intentionally_empty");
            w.write_bool(false);
        }
    } else {
        let mapped = mappings::remap_sound(raw - 1, target);
        if mapped >= 0 {
            w.write_varint(mapped + 1);
        } else {
            w.write_varint(0);
            w.write_string("minecraft:intentionally_empty");
            w.write_bool(false);
        }
    }
}

fn skip_sound_event(r: &mut BufReader<'_>) -> Result<(), CodecError> {
    let _ = read_sound_event_26_4(r)?;
    Ok(())
}

fn read_idset_26_4(r: &mut BufReader<'_>) -> Result<(Option<String>, Vec<i32>), CodecError> {
    let ty = r.read_varint()?;
    if ty == 0 {
        Ok((Some(r.read_string()?), Vec::new()))
    } else if ty > 0 {
        let len = (ty - 1) as usize;
        let mut ids = Vec::with_capacity(len.min(1024));
        for _ in 0..len {
            ids.push(r.read_varint()?);
        }
        Ok((None, ids))
    } else {
        Err(CodecError::NegativeLength("idset"))
    }
}

fn write_idset_mapped(
    w: &mut BufWriter,
    tag: Option<&str>,
    ids: &[i32],
    remap_fn: impl Fn(i32) -> i32,
) {
    if let Some(t) = tag {
        w.write_varint(0);
        w.write_string(t);
    } else {
        let mut mapped_ids = Vec::with_capacity(ids.len());
        for &id in ids {
            let m = remap_fn(id);
            if m >= 0 {
                mapped_ids.push(m);
            }
        }
        w.write_varint((mapped_ids.len() + 1) as i32);
        for m in mapped_ids {
            w.write_varint(m);
        }
    }
}

fn copy_idset_mapped(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    remap_fn: impl Fn(i32) -> i32,
) -> Result<(), CodecError> {
    let (tag, ids) = read_idset_26_4(r)?;
    write_idset_mapped(w, tag.as_deref(), &ids, remap_fn);
    Ok(())
}

fn copy_status_effects(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    let len = r.read_varint_len("status_effects")?;
    w.write_varint(len as i32);
    for _ in 0..len {
        let id = r.read_varint()?;
        let mapped = mappings::remap_mob_effect(id, target);
        w.write_varint(if mapped >= 0 { mapped } else { 0 });
        w.write_varint(r.read_varint()?); // amplifier
        w.write_varint(r.read_varint()?); // duration
        w.write_bool(r.read_bool()?); // ambient
        w.write_bool(r.read_bool()?); // show_particles
        w.write_bool(r.read_bool()?); // show_icon
        let mut has_hidden = r.read_bool()?;
        w.write_bool(has_hidden);
        let mut depth = 0usize;
        while has_hidden {
            if depth > 32 {
                return Err(CodecError::InvalidFormat("hidden effect depth".into()));
            }
            depth += 1;
            w.write_varint(r.read_varint()?);
            w.write_varint(r.read_varint()?);
            w.write_bool(r.read_bool()?);
            w.write_bool(r.read_bool()?);
            w.write_bool(r.read_bool()?);
            has_hidden = r.read_bool()?;
            w.write_bool(has_hidden);
        }
    }
    Ok(())
}

fn copy_consume_effects(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    let len = r.read_varint_len("consume_effects")?;
    w.write_varint(len as i32);
    for _ in 0..len {
        let ty = r.read_varint()?;
        w.write_varint(ty);
        match ty {
            0 => {
                copy_status_effects(r, w, target)?;
                w.write_f32(r.read_f32()?);
            }
            1 => {
                copy_idset_mapped(r, w, |id| mappings::remap_mob_effect(id, target))?;
            }
            2 => {}
            3 => {
                // Pumpkin 26.4 TeleportRandomly writes only diameter: f32 (no directional_particles).
                let diameter = r.read_f32()?;
                w.write_f32(diameter);
                if target == Version::V26_3 {
                    w.write_bool(false);
                }
            }
            4 => {
                let (raw, direct) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, raw, &direct, target);
            }
            other => {
                return Err(CodecError::InvalidFormat(format!(
                    "unknown consume effect {other}"
                )));
            }
        }
    }
    Ok(())
}

fn skip_nbt_and_return(r: &mut BufReader<'_>) -> Result<Option<NbtTag>, CodecError> {
    read_nameless(r)
}

/// Captures the exact raw 26.4 wire bytes of a single component starting at the current reader offset.
pub fn skip_component_26_4(r: &mut BufReader<'_>, comp_id: i32) -> Result<(), CodecError> {
    let mut scratch = BufWriter::new();
    read_write_component_default(r, &mut scratch, comp_id)
}

/// Reads a single 26.4 component from `r` and writes it unchanged (for structural skipping/capture).
fn read_write_component_default(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    comp_id: i32,
) -> Result<(), CodecError> {
    match comp_id {
        // 0-byte components (incl. Pumpkin 26.4 stubs MapDecorations/DebugStickState/Recipes/Lock/ContainerLoot)
        comp_26_4::UNBREAKABLE
        | comp_26_4::CREATIVE_SLOT_LOCK
        | comp_26_4::GLIDER
        | comp_26_4::WAXED
        | comp_26_4::MAP_DECORATIONS
        | comp_26_4::DEBUG_STICK_STATE
        | comp_26_4::RECIPES
        | comp_26_4::LOCK
        | comp_26_4::CONTAINER_LOOT => {}

        // Single nameless NBT
        comp_26_4::CUSTOM_DATA
        | comp_26_4::CUSTOM_NAME
        | comp_26_4::ITEM_NAME
        | comp_26_4::INTANGIBLE_PROJECTILE
        | comp_26_4::BUCKET_ENTITY_DATA
        | comp_26_4::DISPENSE_BEHAVIOR => {
            let tag = read_nameless(r)?;
            write_nameless(w, tag.as_ref());
        }

        // Single VarInt
        comp_26_4::MAX_STACK_SIZE
        | comp_26_4::MAX_DAMAGE
        | comp_26_4::DAMAGE
        | comp_26_4::REPAIR_COST
        | comp_26_4::RARITY
        | comp_26_4::ENCHANTABLE
        | comp_26_4::ADDITIONAL_TRADE_COST
        | comp_26_4::DYE
        | comp_26_4::MAP_ID
        | comp_26_4::MAP_POST_PROCESSING
        | comp_26_4::OMINOUS_BOTTLE_AMPLIFIER
        | comp_26_4::BASE_COLOR
        | comp_26_4::BLOCK_TRANSFORMER
        | comp_26_4::VILLAGER_FOOD
        | comp_26_4::PROVIDES_POTTERY_PATTERN
        | comp_26_4::CUSHION_COLOR
        | comp_26_4::DAMAGE_TYPE
        | comp_26_4::VILLAGER_VARIANT
        | comp_26_4::WOLF_VARIANT
        | comp_26_4::WOLF_SOUND_VARIANT
        | comp_26_4::WOLF_COLLAR
        | comp_26_4::FOX_VARIANT
        | comp_26_4::SALMON_SIZE
        | comp_26_4::PARROT_VARIANT
        | comp_26_4::TROPICAL_FISH_PATTERN
        | comp_26_4::TROPICAL_FISH_BASE_COLOR
        | comp_26_4::TROPICAL_FISH_PATTERN_COLOR
        | comp_26_4::MOOSHROOM_VARIANT
        | comp_26_4::RABBIT_VARIANT
        | comp_26_4::PIG_VARIANT
        | comp_26_4::PIG_SOUND_VARIANT
        | comp_26_4::COW_VARIANT
        | comp_26_4::COW_SOUND_VARIANT
        | comp_26_4::CHICKEN_VARIANT
        | comp_26_4::CHICKEN_SOUND_VARIANT
        | comp_26_4::ZOMBIE_NAUTILUS_VARIANT
        | comp_26_4::FROG_VARIANT
        | comp_26_4::HORSE_VARIANT
        | comp_26_4::PAINTING_VARIANT
        | comp_26_4::LLAMA_VARIANT
        | comp_26_4::AXOLOTL_VARIANT
        | comp_26_4::CAT_VARIANT
        | comp_26_4::CAT_SOUND_VARIANT
        | comp_26_4::CAT_COLLAR
        | comp_26_4::SHEEP_COLOR
        | comp_26_4::SHULKER_COLOR
        | comp_26_4::JUKEBOX_PLAYABLE => {
            let v = r.read_varint()?;
            w.write_varint(v);
            if comp_id == comp_26_4::JUKEBOX_PLAYABLE && v == 0 {
                let (sr, sd) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, sr, &sd, Version::V26_3);
                let desc = read_nameless(r)?;
                write_nameless(w, desc.as_ref());
                w.write_f32(r.read_f32()?);
                w.write_varint(r.read_varint()?);
            }
        }

        // Single f32
        comp_26_4::MINIMUM_ATTACK_CHARGE | comp_26_4::POTION_DURATION_SCALE => {
            w.write_f32(r.read_f32()?);
        }

        // Single i32
        comp_26_4::DYED_COLOR => {
            w.write_i32(r.read_i32()?);
        }

        // Single bool
        comp_26_4::ENCHANTMENT_GLINT_OVERRIDE => {
            w.write_bool(r.read_bool()?);
        }

        // Single string (note: Pumpkin writes ProvidesBannerPatterns as raw String)
        comp_26_4::ITEM_MODEL
        | comp_26_4::TOOLTIP_STYLE
        | comp_26_4::NOTE_BLOCK_SOUND
        | comp_26_4::PROVIDES_BANNER_PATTERNS => {
            w.write_string(&r.read_string()?);
        }

        // Single IDSet
        comp_26_4::DAMAGE_RESISTANT | comp_26_4::REPAIRABLE => {
            copy_idset_mapped(r, w, |id| id)?;
        }

        comp_26_4::USE_EFFECTS => {
            w.write_bool(r.read_bool()?);
            w.write_bool(r.read_bool()?);
            w.write_f32(r.read_f32()?);
        }

        comp_26_4::LORE => {
            let len = r.read_varint_len("lore")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let tag = read_nameless(r)?;
                write_nameless(w, tag.as_ref());
            }
        }

        comp_26_4::ENCHANTMENTS | comp_26_4::STORED_ENCHANTMENTS => {
            let len = r.read_varint_len("enchantments")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
                w.write_varint(r.read_varint()?);
            }
        }

        comp_26_4::CAN_PLACE_ON | comp_26_4::CAN_BREAK => {
            let len = r.read_varint_len("block_predicates")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let has_blocks = r.read_bool()?;
                w.write_bool(has_blocks);
                if has_blocks {
                    copy_idset_mapped(r, w, |id| id)?;
                }
                let has_props = r.read_bool()?;
                w.write_bool(has_props);
                if has_props {
                    let plen = r.read_varint_len("state_props")?;
                    w.write_varint(plen as i32);
                    for _ in 0..plen {
                        w.write_string(&r.read_string()?);
                        let exact = r.read_bool()?;
                        w.write_bool(exact);
                        if exact {
                            w.write_string(&r.read_string()?);
                        } else {
                            for _ in 0..2 {
                                let has = r.read_bool()?;
                                w.write_bool(has);
                                if has {
                                    w.write_string(&r.read_string()?);
                                }
                            }
                        }
                    }
                }
                let has_nbt = r.read_bool()?;
                w.write_bool(has_nbt);
                if has_nbt {
                    let tag = read_nameless(r)?;
                    write_nameless(w, tag.as_ref());
                }
                let exact_len = r.read_varint_len("exact_matchers")?;
                w.write_varint(exact_len as i32);
                for _ in 0..exact_len {
                    let cid = r.read_varint()?;
                    w.write_varint(cid);
                    read_write_component_default(r, w, cid)?;
                }
                let partial_len = r.read_varint_len("partial_matchers")?;
                w.write_varint(partial_len as i32);
                for _ in 0..partial_len {
                    w.write_varint(r.read_varint()?);
                }
            }
        }

        comp_26_4::ATTRIBUTE_MODIFIERS => {
            let len = r.read_varint_len("attr_mods")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
                w.write_string(&r.read_string()?);
                w.write_f64(r.read_f64()?);
                w.write_varint(r.read_varint()?);
                w.write_varint(r.read_varint()?);
                let disp = r.read_varint()?;
                w.write_varint(disp);
                if disp == 2 {
                    let tag = read_nameless(r)?;
                    write_nameless(w, tag.as_ref());
                }
            }
        }

        comp_26_4::CUSTOM_MODEL_DATA => {
            let fl = r.read_varint_len("cmd_floats")?;
            w.write_varint(fl as i32);
            for _ in 0..fl {
                w.write_f32(r.read_f32()?);
            }
            let bl = r.read_varint_len("cmd_flags")?;
            w.write_varint(bl as i32);
            for _ in 0..bl {
                w.write_bool(r.read_bool()?);
            }
            let sl = r.read_varint_len("cmd_strings")?;
            w.write_varint(sl as i32);
            for _ in 0..sl {
                w.write_string(&r.read_string()?);
            }
            let cl = r.read_varint_len("cmd_colors")?;
            w.write_varint(cl as i32);
            for _ in 0..cl {
                w.write_i32(r.read_i32()?);
            }
        }

        comp_26_4::TOOLTIP_DISPLAY => {
            w.write_bool(r.read_bool()?); // split_lines
            w.write_bool(r.read_bool()?); // hide_tooltip
            let len = r.read_varint_len("hidden_comps")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
            }
        }

        comp_26_4::FOOD => {
            w.write_varint(r.read_varint()?);
            w.write_f32(r.read_f32()?);
            w.write_bool(r.read_bool()?);
        }

        comp_26_4::CONSUMABLE => {
            w.write_f32(r.read_f32()?);
            w.write_varint(r.read_varint()?);
            let has_sound = r.read_bool()?;
            w.write_bool(has_sound);
            if has_sound {
                let (raw, direct) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, raw, &direct, Version::V26_3);
            }
            w.write_bool(r.read_bool()?);
            copy_consume_effects(r, w, Version::V26_3)?;
        }

        comp_26_4::USE_REMAINDER | comp_26_4::SULFUR_CUBE_CONTENT => {
            copy_item_template_raw(r, w)?;
        }

        comp_26_4::USE_COOLDOWN => {
            w.write_f32(r.read_f32()?);
            let has = r.read_bool()?;
            w.write_bool(has);
            if has {
                w.write_string(&r.read_string()?);
            }
        }

        comp_26_4::TOOL => {
            let len = r.read_varint_len("tool_rules")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                copy_idset_mapped(r, w, |id| id)?;
                let has_speed = r.read_bool()?;
                w.write_bool(has_speed);
                if has_speed {
                    w.write_f32(r.read_f32()?);
                }
                let has_correct = r.read_bool()?;
                w.write_bool(has_correct);
                if has_correct {
                    w.write_bool(r.read_bool()?);
                }
            }
            w.write_f32(r.read_f32()?);
            w.write_varint(r.read_varint()?);
            w.write_bool(r.read_bool()?);
        }

        comp_26_4::WEAPON => {
            w.write_varint(r.read_varint()?);
            w.write_f32(r.read_f32()?);
        }

        comp_26_4::ATTACK_RANGE => {
            for _ in 0..6 {
                w.write_f32(r.read_f32()?);
            }
        }

        comp_26_4::EQUIPPABLE => {
            w.write_varint(r.read_varint()?);
            let has_eq = r.read_bool()?;
            w.write_bool(has_eq);
            if has_eq {
                let (sr, sd) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, sr, &sd, Version::V26_3);
            }
            let has_asset = r.read_bool()?;
            w.write_bool(has_asset);
            if has_asset {
                w.write_string(&r.read_string()?);
            }
            let has_cam = r.read_bool()?;
            w.write_bool(has_cam);
            if has_cam {
                w.write_string(&r.read_string()?);
            }
            let has_allowed = r.read_bool()?;
            w.write_bool(has_allowed);
            if has_allowed {
                copy_idset_mapped(r, w, |id| id)?;
            }
            for _ in 0..5 {
                w.write_bool(r.read_bool()?);
            }
            let has_shear = r.read_bool()?;
            w.write_bool(has_shear);
            if has_shear {
                let (sr, sd) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, sr, &sd, Version::V26_3);
            }
        }

        comp_26_4::DEATH_PROTECTION => {
            copy_consume_effects(r, w, Version::V26_3)?;
        }

        comp_26_4::BLOCKS_ATTACKS => {
            w.write_f32(r.read_f32()?);
            w.write_f32(r.read_f32()?);
            let len = r.read_varint_len("blocks_attacks_red")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_f32(r.read_f32()?);
                let has_dt = r.read_bool()?;
                w.write_bool(has_dt);
                if has_dt {
                    copy_idset_mapped(r, w, |id| id)?;
                }
                w.write_f32(r.read_f32()?);
                w.write_f32(r.read_f32()?);
            }
            for _ in 0..3 {
                w.write_f32(r.read_f32()?);
            }
            let has_bypass = r.read_bool()?;
            w.write_bool(has_bypass);
            if has_bypass {
                copy_idset_mapped(r, w, |id| id)?;
            }
            for _ in 0..2 {
                let has_s = r.read_bool()?;
                w.write_bool(has_s);
                if has_s {
                    let (sr, sd) = read_sound_event_26_4(r)?;
                    write_sound_event_mapped(w, sr, &sd, Version::V26_3);
                }
            }
        }

        comp_26_4::PIERCING_WEAPON => {
            w.write_bool(r.read_bool()?);
            w.write_bool(r.read_bool()?);
            for _ in 0..2 {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    let (sr, sd) = read_sound_event_26_4(r)?;
                    write_sound_event_mapped(w, sr, &sd, Version::V26_3);
                }
            }
        }

        comp_26_4::KINETIC_WEAPON => {
            w.write_varint(r.read_varint()?);
            w.write_varint(r.read_varint()?);
            for _ in 0..3 {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    w.write_varint(r.read_varint()?);
                    w.write_f32(r.read_f32()?);
                    w.write_f32(r.read_f32()?);
                }
            }
            w.write_f32(r.read_f32()?);
            w.write_f32(r.read_f32()?);
            for _ in 0..2 {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    let (sr, sd) = read_sound_event_26_4(r)?;
                    write_sound_event_mapped(w, sr, &sd, Version::V26_3);
                }
            }
        }

        comp_26_4::ATTACK_ANIMATION | comp_26_4::INTERACT_ANIMATION => {
            w.write_varint(r.read_varint()?);
            w.write_varint(r.read_varint()?);
        }

        comp_26_4::CHARGED_PROJECTILES | comp_26_4::BUNDLE_CONTENTS => {
            let len = r.read_varint_len("item_template_list")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                copy_item_template_raw(r, w)?;
            }
        }

        comp_26_4::POTION_CONTENTS => {
            let has_pot = r.read_bool()?;
            w.write_bool(has_pot);
            if has_pot {
                w.write_varint(r.read_varint()?);
            }
            let has_col = r.read_bool()?;
            w.write_bool(has_col);
            if has_col {
                w.write_i32(r.read_i32()?);
            }
            copy_status_effects(r, w, Version::V26_3)?;
            let has_name = r.read_bool()?;
            w.write_bool(has_name);
            if has_name {
                w.write_string(&r.read_string()?);
            }
        }

        comp_26_4::SUSPICIOUS_STEW_EFFECTS => {
            let len = r.read_varint_len("stew")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
                w.write_varint(r.read_varint()?);
            }
        }

        comp_26_4::WRITABLE_BOOK_CONTENT => {
            let len = r.read_varint_len("writable_book")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_string(&r.read_string()?);
                let has_f = r.read_bool()?;
                w.write_bool(has_f);
                if has_f {
                    w.write_string(&r.read_string()?);
                }
            }
        }

        comp_26_4::WRITTEN_BOOK_CONTENT => {
            w.write_string(&r.read_string()?);
            let has_ft = r.read_bool()?;
            w.write_bool(has_ft);
            if has_ft {
                w.write_string(&r.read_string()?);
            }
            w.write_string(&r.read_string()?);
            w.write_varint(r.read_varint()?);
            let plen = r.read_varint_len("written_pages")?;
            w.write_varint(plen as i32);
            for _ in 0..plen {
                let tag = read_nameless(r)?;
                write_nameless(w, tag.as_ref());
                let has_fp = r.read_bool()?;
                w.write_bool(has_fp);
                if has_fp {
                    let fp = read_nameless(r)?;
                    write_nameless(w, fp.as_ref());
                }
            }
            w.write_bool(r.read_bool()?);
        }

        comp_26_4::TRIM => {
            let mat = r.read_varint()?;
            w.write_varint(mat);
            if mat == 0 {
                w.write_string(&r.read_string()?);
                let desc = read_nameless(r)?;
                write_nameless(w, desc.as_ref());
            }
            let pat = r.read_varint()?;
            w.write_varint(pat);
            if pat == 0 {
                w.write_string(&r.read_string()?);
                w.write_bool(r.read_bool()?);
                let desc = read_nameless(r)?;
                write_nameless(w, desc.as_ref());
                w.write_bool(r.read_bool()?);
            }
        }

        comp_26_4::ENTITY_DATA | comp_26_4::BLOCK_ENTITY_DATA => {
            w.write_varint(r.read_varint()?);
            let tag = read_nameless(r)?;
            write_nameless(w, tag.as_ref());
        }

        comp_26_4::INSTRUMENT => {
            let raw = r.read_varint()?;
            w.write_varint(raw);
            if raw == 0 {
                let (sr, sd) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, sr, &sd, Version::V26_3);
                w.write_f32(r.read_f32()?);
                w.write_f32(r.read_f32()?);
                w.write_varint(r.read_varint()?);
                let desc = read_nameless(r)?;
                write_nameless(w, desc.as_ref());
            }
        }

        comp_26_4::PROVIDES_TRIM_MATERIAL => {
            let raw = r.read_varint()?;
            w.write_varint(raw);
            if raw == 0 {
                w.write_string(&r.read_string()?);
                let ov_len = r.read_varint_len("trim_overrides")?;
                w.write_varint(ov_len as i32);
                for _ in 0..ov_len {
                    w.write_string(&r.read_string()?);
                    w.write_string(&r.read_string()?);
                }
                let desc = read_nameless(r)?;
                write_nameless(w, desc.as_ref());
            }
        }

        comp_26_4::LODESTONE_TRACKER => {
            let has = r.read_bool()?;
            w.write_bool(has);
            if has {
                w.write_string(&r.read_string()?);
                w.write_i64(r.read_i64()?);
            }
            w.write_bool(r.read_bool()?);
        }

        comp_26_4::FIREWORK_EXPLOSION => {
            w.write_varint(r.read_varint()?);
            let cl = r.read_varint_len("fw_colors")?;
            w.write_varint(cl as i32);
            for _ in 0..cl {
                w.write_i32(r.read_i32()?);
            }
            let fl = r.read_varint_len("fw_fade")?;
            w.write_varint(fl as i32);
            for _ in 0..fl {
                w.write_i32(r.read_i32()?);
            }
            w.write_bool(r.read_bool()?);
            w.write_bool(r.read_bool()?);
        }

        comp_26_4::FIREWORKS => {
            w.write_varint(r.read_varint()?);
            let len = r.read_varint_len("fw_explosions")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                read_write_component_default(r, w, comp_26_4::FIREWORK_EXPLOSION)?;
            }
        }

        comp_26_4::PROFILE => {
            let is_static = r.read_bool()?;
            w.write_bool(is_static);
            if is_static {
                w.write_bytes(&r.read_uuid()?);
                w.write_string(&r.read_string()?);
            } else {
                let has_name = r.read_bool()?;
                w.write_bool(has_name);
                if has_name {
                    w.write_string(&r.read_string()?);
                }
                let has_uuid = r.read_bool()?;
                w.write_bool(has_uuid);
                if has_uuid {
                    w.write_bytes(&r.read_uuid()?);
                }
            }
            let plen = r.read_varint_len("profile_props")?;
            w.write_varint(plen as i32);
            for _ in 0..plen {
                w.write_string(&r.read_string()?);
                w.write_string(&r.read_string()?);
                let has_sig = r.read_bool()?;
                w.write_bool(has_sig);
                if has_sig {
                    w.write_string(&r.read_string()?);
                }
            }
            for _ in 0..3 {
                let has_tex = r.read_bool()?;
                w.write_bool(has_tex);
                if has_tex {
                    w.write_string(&r.read_string()?);
                }
            }
            let has_model = r.read_bool()?;
            w.write_bool(has_model);
            if has_model {
                w.write_varint(r.read_varint()?);
            }
        }

        comp_26_4::BANNER_PATTERNS => {
            let len = r.read_varint_len("banner_patterns")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let holder = r.read_varint()?;
                w.write_varint(holder);
                if holder == 0 {
                    w.write_string(&r.read_string()?);
                    w.write_string(&r.read_string()?);
                }
                w.write_varint(r.read_varint()?);
            }
        }

        comp_26_4::POT_DECORATIONS => {
            for _ in 0..4 {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    copy_item_template_raw(r, w)?;
                }
            }
        }

        comp_26_4::CONTAINER => {
            let len = r.read_varint_len("container")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    copy_item_template_raw(r, w)?;
                }
            }
        }

        comp_26_4::BLOCK_STATE => {
            let len = r.read_varint_len("block_state_props")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_string(&r.read_string()?);
                w.write_string(&r.read_string()?);
            }
        }

        comp_26_4::BEES => {
            let len = r.read_varint_len("bees")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
                let tag = read_nameless(r)?;
                write_nameless(w, tag.as_ref());
                w.write_varint(r.read_varint()?);
                w.write_varint(r.read_varint()?);
            }
        }

        comp_26_4::BREAK_SOUND => {
            let (sr, sd) = read_sound_event_26_4(r)?;
            write_sound_event_mapped(w, sr, &sd, Version::V26_3);
        }

        comp_26_4::MOB_VISIBILITY => {
            copy_idset_mapped(r, w, |id| id)?;
            w.write_f32(r.read_f32()?);
        }

        comp_26_4::SIGN_TEXT_FRONT | comp_26_4::SIGN_TEXT_BACK => {
            for _ in 0..4 {
                let tag = read_nameless(r)?;
                write_nameless(w, tag.as_ref());
            }
            let has_filt = r.read_bool()?;
            w.write_bool(has_filt);
            if has_filt {
                for _ in 0..4 {
                    let tag = read_nameless(r)?;
                    write_nameless(w, tag.as_ref());
                }
            }
            w.write_varint(r.read_varint()?);
            w.write_bool(r.read_bool()?);
        }

        comp_26_4::COMPOSTABLE => {
            let is_direct = r.read_bool()?;
            w.write_bool(is_direct);
            if is_direct {
                w.write_i32(r.read_i32()?);
            } else {
                w.write_string(&r.read_string()?);
            }
        }

        comp_26_4::COOKING_FUEL | comp_26_4::BREWING_FUEL => {
            let is_direct_i = r.read_bool()?;
            w.write_bool(is_direct_i);
            if is_direct_i {
                w.write_i32(r.read_i32()?);
            } else {
                w.write_string(&r.read_string()?);
            }
            let is_direct_f = r.read_bool()?;
            w.write_bool(is_direct_f);
            if is_direct_f {
                w.write_f32(r.read_f32()?);
            } else {
                w.write_string(&r.read_string()?);
            }
        }

        other => {
            return Err(CodecError::InvalidFormat(format!(
                "unsupported 26.4 component id {other}"
            )));
        }
    }
    Ok(())
}

fn copy_item_template_raw(r: &mut BufReader<'_>, w: &mut BufWriter) -> Result<(), CodecError> {
    w.write_varint(r.read_varint()?); // item_id
    w.write_varint(r.read_varint()?); // count
    let add = r.read_varint_len("tpl_add")?;
    let rem = r.read_varint_len("tpl_rem")?;
    w.write_varint(add as i32);
    w.write_varint(rem as i32);
    for _ in 0..add {
        let cid = r.read_varint()?;
        w.write_varint(cid);
        read_write_component_default(r, w, cid)?;
    }
    for _ in 0..rem {
        w.write_varint(r.read_varint()?);
    }
    Ok(())
}

fn is_show_in_tooltip_target(id_26_4: i32) -> bool {
    matches!(
        id_26_4,
        comp_26_4::UNBREAKABLE
            | comp_26_4::ENCHANTMENTS
            | comp_26_4::CAN_PLACE_ON
            | comp_26_4::CAN_BREAK
            | comp_26_4::ATTRIBUTE_MODIFIERS
            | comp_26_4::STORED_ENCHANTMENTS
            | comp_26_4::DYED_COLOR
            | comp_26_4::TRIM
            | comp_26_4::JUKEBOX_PLAYABLE
    )
}

fn write_component_for_target(
    comp_id: i32,
    raw: &[u8],
    target: Version,
    hidden_flags_1_21_4: &[i32],
    pack_opts: ItemPackOptions,
    w: &mut BufWriter,
) -> Result<bool, CodecError> {
    let mut r = BufReader::new(raw);
    let show_in_tooltip = !hidden_flags_1_21_4.contains(&comp_id);
    let mut lossy = false;
    match comp_id {
        comp_26_4::UNBREAKABLE => {
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::DYED_COLOR => {
            w.write_i32(r.read_i32()?);
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::ENCHANTMENTS | comp_26_4::STORED_ENCHANTMENTS => {
            let len = r.read_varint_len("ench")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
                w.write_varint(r.read_varint()?);
            }
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::CUSTOM_NAME | comp_26_4::ITEM_NAME => {
            text::rewrite_text_component_wire(&mut r, w, target)?;
        }
        comp_26_4::LORE => {
            let len = r.read_varint_len("lore")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                text::rewrite_text_component_wire(&mut r, w, target)?;
            }
        }
        comp_26_4::WRITTEN_BOOK_CONTENT => {
            w.write_string(&r.read_string()?);
            let has_ft = r.read_bool()?;
            w.write_bool(has_ft);
            if has_ft {
                w.write_string(&r.read_string()?);
            }
            w.write_string(&r.read_string()?);
            w.write_varint(r.read_varint()?);
            let plen = r.read_varint_len("pages")?;
            w.write_varint(plen as i32);
            for _ in 0..plen {
                text::rewrite_text_component_wire(&mut r, w, target)?;
                let has_fp = r.read_bool()?;
                w.write_bool(has_fp);
                if has_fp {
                    text::rewrite_text_component_wire(&mut r, w, target)?;
                }
            }
            w.write_bool(r.read_bool()?);
        }
        comp_26_4::TOOLTIP_DISPLAY => {
            let _split_lines = r.read_bool()?;
            if target >= Version::V1_21_5 {
                let hide_tooltip = r.read_bool()?;
                let len = r.read_varint_len("hidden")?;
                let mut out_hidden = Vec::with_capacity(len);
                for _ in 0..len {
                    let cid = r.read_varint()?;
                    let mapped = mappings::remap_data_component_n2o(cid, target);
                    if mapped >= 0 {
                        out_hidden.push(mapped);
                    }
                }
                w.write_bool(hide_tooltip);
                w.write_varint(out_hidden.len() as i32);
                for m in out_hidden {
                    w.write_varint(m);
                }
            }
        }
        comp_26_4::CAN_PLACE_ON | comp_26_4::CAN_BREAK => {
            let len = r.read_varint_len("bp")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let has_b = r.read_bool()?;
                w.write_bool(has_b);
                if has_b {
                    copy_idset_mapped(&mut r, w, |id| mappings::remap_block(id, target))?;
                }
                let has_p = r.read_bool()?;
                w.write_bool(has_p);
                if has_p {
                    let plen = r.read_varint_len("sp")?;
                    w.write_varint(plen as i32);
                    for _ in 0..plen {
                        w.write_string(&r.read_string()?);
                        let exact = r.read_bool()?;
                        w.write_bool(exact);
                        if exact {
                            w.write_string(&r.read_string()?);
                        } else {
                            for _ in 0..2 {
                                let has = r.read_bool()?;
                                w.write_bool(has);
                                if has {
                                    w.write_string(&r.read_string()?);
                                }
                            }
                        }
                    }
                }
                let has_n = r.read_bool()?;
                w.write_bool(has_n);
                if has_n {
                    let tag = read_nameless(&mut r)?;
                    write_nameless(w, tag.as_ref());
                }
                let exact_len = r.read_varint_len("exact")?;
                let mut exact_buf = Vec::with_capacity(exact_len);
                for _ in 0..exact_len {
                    let cid = r.read_varint()?;
                    let mut tmp = BufWriter::new();
                    read_write_component_default(&mut r, &mut tmp, cid)?;
                    exact_buf.push((cid, tmp.into_vec()));
                }
                let partial_len = r.read_varint_len("partial")?;
                let mut partial_ids = Vec::with_capacity(partial_len);
                for _ in 0..partial_len {
                    partial_ids.push(r.read_varint()?);
                }
                if target >= Version::V1_21_5 {
                    let filtered_exact: Vec<(i32, i32, Vec<u8>)> = exact_buf
                        .into_iter()
                        .filter_map(|(cid, bytes)| {
                            let mapped = mappings::remap_data_component_n2o(cid, target);
                            (mapped >= 0).then_some((cid, mapped, bytes))
                        })
                        .collect();
                    w.write_varint(filtered_exact.len() as i32);
                    for (cid, mapped, bytes) in filtered_exact {
                        w.write_varint(mapped);
                        let _ = write_component_for_target(cid, &bytes, target, &[], pack_opts, w)?;
                    }
                    w.write_varint(partial_ids.len() as i32);
                    for pid in partial_ids {
                        w.write_varint(pid);
                    }
                }
            }
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::ATTRIBUTE_MODIFIERS => {
            let len = r.read_varint_len("attr")?;
            let mut mods = Vec::with_capacity(len);
            for _ in 0..len {
                let attr_id = r.read_varint()?;
                let name = r.read_string()?;
                let amount = r.read_f64()?;
                let op = r.read_varint()?;
                let slot = r.read_varint()?;
                let disp = r.read_varint()?;
                let disp_tag = if disp == 2 {
                    read_nameless(&mut r)?
                } else {
                    None
                };
                let mapped_attr = mappings::remap_attribute(attr_id, target);
                if mapped_attr >= 0 {
                    mods.push((mapped_attr, name, amount, op, slot, disp, disp_tag));
                } else {
                    lossy = true;
                }
            }
            w.write_varint(mods.len() as i32);
            for (attr_id, name, amount, op, slot, disp, mut disp_tag) in mods {
                w.write_varint(attr_id);
                w.write_string(&name);
                w.write_f64(amount);
                w.write_varint(op);
                w.write_varint(slot);
                if target >= Version::V1_21_6 {
                    w.write_varint(disp);
                    if disp == 2 {
                        if let Some(ref mut t) = disp_tag
                            && target <= Version::V1_21_9
                        {
                            text::downgrade_text_nbt(t, target);
                        }
                        write_nameless(w, disp_tag.as_ref());
                    }
                }
            }
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::CONSUMABLE => {
            w.write_f32(r.read_f32()?);
            w.write_varint(r.read_varint()?);
            let has_sound = r.read_bool()?;
            let (raw, direct) = if has_sound {
                read_sound_event_26_4(&mut r)?
            } else {
                (0, Some(("minecraft:intentionally_empty".to_owned(), None)))
            };
            write_sound_event_mapped(w, raw, &direct, target);
            w.write_bool(r.read_bool()?);
            copy_consume_effects(&mut r, w, target)?;
        }
        comp_26_4::EQUIPPABLE => {
            w.write_varint(r.read_varint()?);
            let has_eq = r.read_bool()?;
            let (eq_raw, eq_dir) = if has_eq {
                read_sound_event_26_4(&mut r)?
            } else {
                (0, Some(("minecraft:intentionally_empty".to_owned(), None)))
            };
            write_sound_event_mapped(w, eq_raw, &eq_dir, target);
            for _ in 0..2 {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    w.write_string(&r.read_string()?);
                }
            }
            let has_allowed = r.read_bool()?;
            w.write_bool(has_allowed);
            if has_allowed {
                copy_idset_mapped(&mut r, w, |id| mappings::remap_entity(id, target))?;
            }
            w.write_bool(r.read_bool()?); // dispensable
            w.write_bool(r.read_bool()?); // swappable
            w.write_bool(r.read_bool()?); // damage_on_hurt
            let equip_on_interact = r.read_bool()?;
            let can_be_sheared = r.read_bool()?;
            let has_shear = r.read_bool()?;
            let (sh_raw, sh_dir) = if has_shear {
                read_sound_event_26_4(&mut r)?
            } else {
                (0, Some(("minecraft:intentionally_empty".to_owned(), None)))
            };
            if target >= Version::V1_21_5 {
                w.write_bool(equip_on_interact);
            }
            if target >= Version::V1_21_6 {
                w.write_bool(can_be_sheared);
                write_sound_event_mapped(w, sh_raw, &sh_dir, target);
            }
        }
        comp_26_4::TOOL => {
            let len = r.read_varint_len("tool_rules")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                copy_idset_mapped(&mut r, w, |id| mappings::remap_block(id, target))?;
                let hs = r.read_bool()?;
                w.write_bool(hs);
                if hs {
                    w.write_f32(r.read_f32()?);
                }
                let hc = r.read_bool()?;
                w.write_bool(hc);
                if hc {
                    w.write_bool(r.read_bool()?);
                }
            }
            w.write_f32(r.read_f32()?);
            w.write_varint(r.read_varint()?);
            let can_destroy = r.read_bool()?;
            if target >= Version::V1_21_5 {
                w.write_bool(can_destroy);
            }
        }
        comp_26_4::DEATH_PROTECTION => {
            copy_consume_effects(&mut r, w, target)?;
        }
        comp_26_4::BLOCKS_ATTACKS => {
            w.write_f32(r.read_f32()?);
            w.write_f32(r.read_f32()?);
            let len = r.read_varint_len("red")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_f32(r.read_f32()?);
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    copy_idset_mapped(&mut r, w, |id| id)?;
                }
                w.write_f32(r.read_f32()?);
                w.write_f32(r.read_f32()?);
            }
            for _ in 0..3 {
                w.write_f32(r.read_f32()?);
            }
            let has_b = r.read_bool()?;
            w.write_bool(has_b);
            if has_b {
                let (tag, ids) = read_idset_26_4(&mut r)?;
                if target >= Version::V26_1 {
                    write_idset_mapped(w, tag.as_deref(), &ids, |id| id);
                } else {
                    w.write_string(tag.as_deref().unwrap_or("minecraft:bypasses_shield"));
                }
            }
            for _ in 0..2 {
                let hs = r.read_bool()?;
                w.write_bool(hs);
                if hs {
                    let (sr, sd) = read_sound_event_26_4(&mut r)?;
                    write_sound_event_mapped(w, sr, &sd, target);
                }
            }
        }
        comp_26_4::DAMAGE_RESISTANT => {
            let (tag, ids) = read_idset_26_4(&mut r)?;
            if target >= Version::V26_1 {
                write_idset_mapped(w, tag.as_deref(), &ids, |id| id);
            } else {
                w.write_string(tag.as_deref().unwrap_or("minecraft:is_fire"));
            }
        }
        comp_26_4::USE_REMAINDER => {
            if translate_item_template_n2o_inner(&mut r, w, target, pack_opts)? {
                lossy = true;
            }
        }
        comp_26_4::CHARGED_PROJECTILES | comp_26_4::BUNDLE_CONTENTS => {
            let len = r.read_varint_len("tpls")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                if translate_item_template_n2o_inner(&mut r, w, target, pack_opts)? {
                    lossy = true;
                }
            }
        }
        comp_26_4::CONTAINER => {
            let len = r.read_varint_len("cont")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let has = r.read_bool()?;
                if target >= Version::V26_1 {
                    w.write_bool(has);
                    if has && translate_item_template_n2o_inner(&mut r, w, target, pack_opts)? {
                        lossy = true;
                    }
                } else if has {
                    if translate_item_template_n2o_inner(&mut r, w, target, pack_opts)? {
                        lossy = true;
                    }
                } else {
                    w.write_varint(0);
                }
            }
        }
        comp_26_4::POT_DECORATIONS => {
            let mut sides = [None, None, None, None];
            for slot in &mut sides {
                if r.read_bool()? {
                    let mut tmp = BufWriter::new();
                    copy_item_template_raw(&mut r, &mut tmp)?;
                    *slot = Some(tmp.into_vec());
                }
            }
            if target >= Version::V26_3 {
                for s in &sides {
                    w.write_bool(s.is_some());
                    if let Some(bytes) = s {
                        let mut sr = BufReader::new(bytes);
                        if translate_item_template_n2o_inner(&mut sr, w, target, pack_opts)? {
                            lossy = true;
                        }
                    }
                }
            } else {
                // <= 26.2: VarInt list of 4 item IDs (default brick = 1166 in 26.4)
                let brick_26_4 = 1166;
                w.write_varint(4);
                for s in &sides {
                    let raw_item = if let Some(bytes) = s {
                        let mut sr = BufReader::new(bytes);
                        sr.read_varint()?
                    } else {
                        brick_26_4
                    };
                    let mapped = mappings::remap_item_n2o(raw_item, target);
                    if s.is_some() && is_lossy_item(raw_item, mapped, target) {
                        lossy = true;
                    }
                    w.write_varint(if mapped >= 0 { mapped } else { 1 });
                }
            }
        }
        comp_26_4::ENTITY_DATA => {
            let entity_id = r.read_varint()?;
            let mut tag = read_nameless(&mut r)?;
            if target >= Version::V1_21_9 {
                let mapped = mappings::remap_entity(entity_id, target);
                w.write_varint(if mapped >= 0 { mapped } else { 0 });
                write_nameless(w, tag.as_ref());
            } else {
                if let Some(ref mut t) = tag {
                    let name = mappings::remap_name("entities", "minecraft:pig", target)
                        .unwrap_or_else(|| "minecraft:pig".to_owned());
                    let _ = entity_id;
                    if t.get("id").is_none() {
                        t.insert("id", NbtTag::String(name));
                    }
                }
                write_nameless(w, tag.as_ref());
            }
        }
        comp_26_4::BLOCK_ENTITY_DATA => {
            let be_id = r.read_varint()?;
            let mut tag = read_nameless(&mut r)?;
            if target >= Version::V1_21_9 {
                let mapped = mappings::remap_block_entity(be_id, target);
                w.write_varint(if mapped >= 0 { mapped } else { 0 });
                write_nameless(w, tag.as_ref());
            } else {
                if let Some(ref mut t) = tag
                    && t.get("id").is_none()
                {
                    let _ = be_id;
                    t.insert("id", NbtTag::String("minecraft:chest".to_owned()));
                }
                write_nameless(w, tag.as_ref());
            }
        }
        comp_26_4::BEES => {
            let len = r.read_varint_len("bees")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let et = r.read_varint()?;
                let mut tag = read_nameless(&mut r)?;
                let ticks = r.read_varint()?;
                let min_ticks = r.read_varint()?;
                if target >= Version::V1_21_9 {
                    let mapped = mappings::remap_entity(et, target);
                    w.write_varint(if mapped >= 0 { mapped } else { 11 });
                } else if let Some(ref mut t) = tag
                    && t.get("id").is_none()
                {
                    t.insert("id", NbtTag::String("minecraft:bee".to_owned()));
                }
                write_nameless(w, tag.as_ref());
                w.write_varint(ticks);
                w.write_varint(min_ticks);
            }
        }
        comp_26_4::PROFILE => {
            let is_static = r.read_bool()?;
            let (name, uuid) = if is_static {
                let u = r.read_uuid()?;
                let n = r.read_string()?;
                (Some(n), Some(u))
            } else {
                let n = if r.read_bool()? {
                    Some(r.read_string()?)
                } else {
                    None
                };
                let u = if r.read_bool()? {
                    Some(r.read_uuid()?)
                } else {
                    None
                };
                (n, u)
            };
            let plen = r.read_varint_len("props")?;
            let mut props = Vec::with_capacity(plen);
            for _ in 0..plen {
                let pn = r.read_string()?;
                let pv = r.read_string()?;
                let ps = if r.read_bool()? {
                    Some(r.read_string()?)
                } else {
                    None
                };
                props.push((pn, pv, ps));
            }
            let body = if r.read_bool()? {
                Some(r.read_string()?)
            } else {
                None
            };
            let cape = if r.read_bool()? {
                Some(r.read_string()?)
            } else {
                None
            };
            let elytra = if r.read_bool()? {
                Some(r.read_string()?)
            } else {
                None
            };
            let model = if r.read_bool()? {
                Some(r.read_varint()?)
            } else {
                None
            };

            if target >= Version::V1_21_9 {
                w.write_bool(is_static);
                if is_static {
                    if let Some(u) = uuid {
                        w.write_bytes(&u);
                    }
                    w.write_string(name.as_deref().unwrap_or(""));
                } else {
                    w.write_bool(name.is_some());
                    if let Some(n) = name {
                        w.write_string(&n);
                    }
                    w.write_bool(uuid.is_some());
                    if let Some(u) = uuid {
                        w.write_bytes(&u);
                    }
                }
                w.write_varint(props.len() as i32);
                for (pn, pv, ps) in props {
                    w.write_string(&pn);
                    w.write_string(&pv);
                    w.write_bool(ps.is_some());
                    if let Some(s) = ps {
                        w.write_string(&s);
                    }
                }
                for tex in [body, cape, elytra] {
                    w.write_bool(tex.is_some());
                    if let Some(t) = tex {
                        w.write_string(&t);
                    }
                }
                w.write_bool(model.is_some());
                if let Some(m) = model {
                    w.write_varint(m);
                }
            } else {
                w.write_bool(name.is_some());
                if let Some(n) = name {
                    w.write_string(&n);
                }
                w.write_bool(uuid.is_some());
                if let Some(u) = uuid {
                    w.write_bytes(&u);
                }
                w.write_varint(props.len() as i32);
                for (pn, pv, ps) in props {
                    w.write_string(&pn);
                    w.write_string(&pv);
                    w.write_bool(ps.is_some());
                    if let Some(s) = ps {
                        w.write_string(&s);
                    }
                }
            }
        }
        comp_26_4::TRIM => {
            let mat = r.read_varint()?;
            w.write_varint(mat);
            if mat == 0 {
                let asset = r.read_string()?;
                let mut desc = read_nameless(&mut r)?;
                if target <= Version::V26_2 {
                    let bare = asset.strip_prefix("minecraft:").unwrap_or(&asset);
                    let short = bare.strip_prefix("trim/").unwrap_or(bare);
                    w.write_string(short);
                    if target <= Version::V1_21_4 {
                        w.write_varint(1); // dummy ingredient item
                    }
                    w.write_varint(0); // overrides
                } else {
                    w.write_string(&asset);
                }
                if let Some(ref mut d) = desc
                    && target <= Version::V1_21_9
                {
                    text::downgrade_text_nbt(d, target);
                }
                write_nameless(w, desc.as_ref());
            }
            let pat = r.read_varint()?;
            w.write_varint(pat);
            if pat == 0 {
                w.write_string(&r.read_string()?);
                if target <= Version::V1_21_4 {
                    w.write_varint(1); // dummy template item
                }
                let decal = r.read_bool()?;
                let mut desc = read_nameless(&mut r)?;
                if let Some(ref mut d) = desc
                    && target <= Version::V1_21_9
                {
                    text::downgrade_text_nbt(d, target);
                }
                write_nameless(w, desc.as_ref());
                w.write_bool(decal);
            }
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::PROVIDES_TRIM_MATERIAL => {
            let raw = r.read_varint()?;
            if (Version::V1_21_5..=Version::V1_21_11).contains(&target) {
                w.write_bool(true); // EitherHolder right=false, holder=true
            }
            w.write_varint(raw);
            if raw == 0 {
                let asset = r.read_string()?;
                let ov_len = r.read_varint_len("ov")?;
                let mut ovs = Vec::with_capacity(ov_len);
                for _ in 0..ov_len {
                    ovs.push((r.read_string()?, r.read_string()?));
                }
                let mut desc = read_nameless(&mut r)?;
                if target <= Version::V26_2 {
                    let bare = asset.strip_prefix("minecraft:").unwrap_or(&asset);
                    w.write_string(bare.strip_prefix("trim/").unwrap_or(bare));
                    w.write_varint(ovs.len() as i32);
                    for (k, v) in ovs {
                        w.write_string(&k);
                        w.write_string(&v);
                    }
                } else {
                    w.write_string(&asset);
                }
                if let Some(ref mut d) = desc
                    && target <= Version::V1_21_9
                {
                    text::downgrade_text_nbt(d, target);
                }
                write_nameless(w, desc.as_ref());
            }
        }
        comp_26_4::INSTRUMENT => {
            let raw = r.read_varint()?;
            if (Version::V1_21_5..=Version::V1_21_11).contains(&target) {
                w.write_bool(true); // EitherHolder: holder present
            }
            w.write_varint(raw);
            if raw == 0 {
                let (sr, sd) = read_sound_event_26_4(&mut r)?;
                write_sound_event_mapped(w, sr, &sd, target);
                w.write_f32(r.read_f32()?);
                w.write_f32(r.read_f32()?);
                let dur = r.read_varint()?;
                if target >= Version::V26_3 {
                    w.write_varint(dur);
                }
                let mut desc = read_nameless(&mut r)?;
                if let Some(ref mut d) = desc
                    && target <= Version::V1_21_9
                {
                    text::downgrade_text_nbt(d, target);
                }
                write_nameless(w, desc.as_ref());
            }
        }
        comp_26_4::JUKEBOX_PLAYABLE => {
            let raw = r.read_varint()?;
            if target <= Version::V1_21_11 {
                w.write_bool(true); // EitherHolder: holder present
            }
            w.write_varint(raw);
            if raw == 0 {
                let (sr, sd) = read_sound_event_26_4(&mut r)?;
                write_sound_event_mapped(w, sr, &sd, target);
                let mut desc = read_nameless(&mut r)?;
                if let Some(ref mut d) = desc
                    && target <= Version::V1_21_9
                {
                    text::downgrade_text_nbt(d, target);
                }
                write_nameless(w, desc.as_ref());
                w.write_f32(r.read_f32()?);
                w.write_varint(r.read_varint()?);
            }
            if target <= Version::V1_21_4 {
                w.write_bool(show_in_tooltip);
            }
        }
        comp_26_4::DAMAGE_TYPE
        | comp_26_4::CHICKEN_VARIANT
        | comp_26_4::ZOMBIE_NAUTILUS_VARIANT => {
            let id = r.read_varint()?;
            if target <= Version::V1_21_11 {
                w.write_bool(true); // Either<Integer, String>
            }
            w.write_varint(id);
        }
        comp_26_4::POTION_CONTENTS => {
            let has_p = r.read_bool()?;
            w.write_bool(has_p);
            if has_p {
                let pid = r.read_varint()?;
                let mapped = mappings::remap_potion(pid, target);
                if mapped < 0 {
                    lossy = true;
                }
                w.write_varint(if mapped >= 0 { mapped } else { 0 });
            }
            let has_c = r.read_bool()?;
            w.write_bool(has_c);
            if has_c {
                w.write_i32(r.read_i32()?);
            }
            copy_status_effects(&mut r, w, target)?;
            let has_n = r.read_bool()?;
            w.write_bool(has_n);
            if has_n {
                w.write_string(&r.read_string()?);
            }
        }
        comp_26_4::SUSPICIOUS_STEW_EFFECTS => {
            let len = r.read_varint_len("stew")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                let eid = r.read_varint()?;
                let mapped = mappings::remap_mob_effect(eid, target);
                if mapped < 0 {
                    lossy = true;
                }
                w.write_varint(if mapped >= 0 { mapped } else { 0 });
                w.write_varint(r.read_varint()?);
            }
        }
        comp_26_4::BREAK_SOUND => {
            let (sr, sd) = read_sound_event_26_4(&mut r)?;
            write_sound_event_mapped(w, sr, &sd, target);
        }
        _ => {
            w.write_bytes(raw);
        }
    }
    Ok(lossy)
}

fn write_synthetic_equippable(slot_id: u8, asset: &str, target: Version) -> Vec<u8> {
    let mut w = BufWriter::with_capacity(64);
    w.write_varint(i32::from(slot_id));
    w.write_varint(0);
    w.write_string("minecraft:item.armor.equip_iron");
    w.write_bool(false);
    w.write_bool(true);
    w.write_string(&format!("{ITEM_PACK_NAMESPACE}:{asset}"));
    w.write_bool(false); // camera_overlay
    w.write_bool(false); // allowed_entities
    w.write_bool(true); // dispensable
    w.write_bool(true); // swappable
    w.write_bool(true); // damage_on_hurt
    if target >= Version::V1_21_5 {
        w.write_bool(slot_id == 6); // equip_on_interact
    }
    if target >= Version::V1_21_6 {
        w.write_bool(false); // can_be_sheared
        w.write_varint(0);
        w.write_string("minecraft:intentionally_empty");
        w.write_bool(false);
    }
    w.into_vec()
}

fn write_synthetic_item_name(item_name: &str) -> Vec<u8> {
    let mut tag = NbtTag::empty_compound();
    tag.insert(
        "translate",
        NbtTag::String(format!("{ITEM_PACK_NAMESPACE}.item.{item_name}")),
    );
    tag.insert(
        "fallback",
        NbtTag::String(pack::display_name_for_item(item_name)),
    );
    let mut nw = BufWriter::with_capacity(64);
    write_nameless(&mut nw, Some(&tag));
    nw.into_vec()
}

fn attach_pumpkinvia_marker(
    out_added: &mut Vec<(i32, Vec<u8>)>,
    orig_item_id: Option<i32>,
    mut pv_flags: u8,
    backup_bytes: Option<Vec<i8>>,
) -> (bool, i32, i32) {
    let mut pv_tag = NbtTag::empty_compound();
    if let Some(id) = orig_item_id {
        pv_tag.insert(PV_ITEM_ID_KEY, NbtTag::Int(id));
    }
    if let Some(backup) = backup_bytes {
        pv_tag.insert(PV_BACKUP_KEY, NbtTag::ByteArray(backup));
    }

    if let Some(cd_pos) = out_added
        .iter()
        .rposition(|(cid, _)| *cid == comp_26_4::CUSTOM_DATA)
    {
        let mut cd_tag = read_nameless(&mut BufReader::new(&out_added[cd_pos].1))
            .ok()
            .flatten()
            .filter(|t| t.as_compound().is_some())
            .unwrap_or_else(NbtTag::empty_compound);
        let orig_hash = nbt::hash_ops_nbt(&cd_tag) as i32;
        pv_tag.insert(PV_FLAGS_KEY, NbtTag::Byte(pv_flags as i8));
        cd_tag.insert(PV_CUSTOM_DATA_KEY, pv_tag);
        let client_hash = nbt::hash_ops_nbt(&cd_tag) as i32;
        let mut cw = BufWriter::with_capacity(out_added[cd_pos].1.len() + 36);
        write_nameless(&mut cw, Some(&cd_tag));
        out_added[cd_pos].1 = cw.into_vec();
        (true, orig_hash, client_hash)
    } else {
        pv_flags |= PV_FLAG_CREATED_CUSTOM_DATA;
        pv_tag.insert(PV_FLAGS_KEY, NbtTag::Byte(pv_flags as i8));
        let mut cd_tag = NbtTag::empty_compound();
        cd_tag.insert(PV_CUSTOM_DATA_KEY, pv_tag);
        let client_hash = nbt::hash_ops_nbt(&cd_tag) as i32;
        let mut cw = BufWriter::with_capacity(48);
        write_nameless(&mut cw, Some(&cd_tag));
        out_added.push((comp_26_4::CUSTOM_DATA, cw.into_vec()));
        (false, 0, client_hash)
    }
}

struct PatchItemMeta {
    item_id_26_4: i32,
    mapped_item: i32,
}

fn translate_component_patch_n2o(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    meta: PatchItemMeta,
    pack_opts: ItemPackOptions,
    hashed_out: Option<&mut Option<(i32, HashedItemEntry)>>,
) -> Result<bool, CodecError> {
    let add_count = r.read_varint_len("comp_add")?;
    let rem_count = r.read_varint_len("comp_rem")?;

    let mut added = Vec::with_capacity(add_count);
    let mut hide_tooltip_1_21_4 = false;
    let mut hide_additional_1_21_4 = false;
    let mut hidden_tooltip_flags: Vec<i32> = Vec::new();
    let mut has_item_model = false;
    let mut has_item_name = false;
    let mut has_equippable = false;

    for _ in 0..add_count {
        let cid = r.read_varint()?;
        let mut tmp = BufWriter::new();
        read_write_component_default(r, &mut tmp, cid)?;
        let bytes = tmp.into_vec();
        match cid {
            comp_26_4::ITEM_MODEL => has_item_model = true,
            comp_26_4::ITEM_NAME | comp_26_4::CUSTOM_NAME => has_item_name = true,
            comp_26_4::EQUIPPABLE => has_equippable = true,
            _ => {}
        }
        if target <= Version::V1_21_4 && cid == comp_26_4::TOOLTIP_DISPLAY {
            let mut tr = BufReader::new(&bytes);
            let _split = tr.read_bool()?;
            hide_tooltip_1_21_4 = tr.read_bool()?;
            let hlen = tr.read_varint_len("td_hidden")?;
            for _ in 0..hlen {
                let hc = tr.read_varint()?;
                if is_show_in_tooltip_target(hc) {
                    hidden_tooltip_flags.push(hc);
                } else {
                    hide_additional_1_21_4 = true;
                }
            }
            continue;
        }
        added.push(RawComponent {
            id_26_4: cid,
            bytes,
        });
    }

    let mut removed = Vec::with_capacity(rem_count);
    let mut dropped_removed: Vec<i32> = Vec::new();
    for _ in 0..rem_count {
        let cid = r.read_varint()?;
        match cid {
            comp_26_4::ITEM_MODEL => has_item_model = true,
            comp_26_4::ITEM_NAME => has_item_name = true,
            comp_26_4::EQUIPPABLE => has_equippable = true,
            _ => {}
        }
        let mapped = mappings::remap_data_component_n2o(cid, target);
        if mapped >= 0 {
            removed.push(mapped);
        } else {
            dropped_removed.push(cid);
        }
    }

    // Build output added list after filtering unmapped components
    let mut out_added: Vec<(i32, Vec<u8>)> = Vec::with_capacity(added.len() + 6);
    let mut dropped_added: Vec<(i32, Vec<u8>)> = Vec::new();
    let mut rewritten_backup: Vec<(i32, u32, Vec<u8>)> = Vec::new();
    for entry in added {
        let mapped = mappings::remap_data_component_n2o(entry.id_26_4, target);
        if mapped >= 0 {
            let mut cbuf = BufWriter::new();
            let lossy = write_component_for_target(
                entry.id_26_4,
                &entry.bytes,
                target,
                &hidden_tooltip_flags,
                pack_opts,
                &mut cbuf,
            )?;
            let out_bytes = cbuf.into_vec();
            if lossy {
                let client_crc = nbt::crc32c(&out_bytes);
                rewritten_backup.push((entry.id_26_4, client_crc, entry.bytes));
            }
            out_added.push((mapped, out_bytes));
        } else {
            dropped_added.push((entry.id_26_4, entry.bytes));
        }
    }

    let missing_info = pack::lookup_missing_item(meta.item_id_26_4, target);
    let lossy_item = is_lossy_item(meta.item_id_26_4, meta.mapped_item, target);
    let has_backup =
        !dropped_added.is_empty() || !dropped_removed.is_empty() || !rewritten_backup.is_empty();
    let needs_marker = lossy_item || has_backup;

    let mut pv_flags: u8 = 0;
    let mut synthetic_mask: u8 = 0;

    if let Some(info) = missing_info {
        if pack_opts.inject_models && !has_item_model {
            let mapped_model_cid =
                mappings::remap_data_component_n2o(comp_26_4::ITEM_MODEL, target);
            if mapped_model_cid >= 0 {
                let mut mw =
                    BufWriter::with_capacity(ITEM_PACK_NAMESPACE.len() + 2 + info.name.len());
                mw.write_string(&format!("{ITEM_PACK_NAMESPACE}:{}", info.name));
                out_added.push((mapped_model_cid, mw.into_vec()));
                pv_flags |= PV_FLAG_ADDED_ITEM_MODEL;
                synthetic_mask |= SYNTH_MASK_ITEM_MODEL;
            }
        }
        if pack_opts.inject_names && !has_item_name {
            let mapped_name_cid = mappings::remap_data_component_n2o(comp_26_4::ITEM_NAME, target);
            if mapped_name_cid >= 0 {
                out_added.push((mapped_name_cid, write_synthetic_item_name(info.name)));
                pv_flags |= PV_FLAG_ADDED_ITEM_NAME;
                synthetic_mask |= SYNTH_MASK_ITEM_NAME;
            }
        }
        if pack_opts.inject_models
            && let Some((slot_id, asset)) = info.worn
            && !has_equippable
        {
            let mapped_eq_cid = mappings::remap_data_component_n2o(comp_26_4::EQUIPPABLE, target);
            if mapped_eq_cid >= 0 {
                out_added.push((
                    mapped_eq_cid,
                    write_synthetic_equippable(slot_id, asset, target),
                ));
                pv_flags |= PV_FLAG_ADDED_EQUIPPABLE;
                synthetic_mask |= SYNTH_MASK_EQUIPPABLE;
            }
        }
    }

    if needs_marker {
        let backup_bytes = if has_backup {
            encode_component_backup(&dropped_added, &dropped_removed, &rewritten_backup)
        } else {
            None
        };
        let (had_orig_cd, orig_cd_hash, client_cd_hash) = attach_pumpkinvia_marker(
            &mut out_added,
            lossy_item.then_some(meta.item_id_26_4),
            pv_flags,
            backup_bytes,
        );
        if let Some(slot_record) = hashed_out
            && meta.mapped_item >= 0
            && target >= Version::V1_21_5
        {
            *slot_record = Some((
                client_cd_hash,
                HashedItemEntry {
                    real_item_id_26_4: meta.item_id_26_4,
                    client_item_id: meta.mapped_item,
                    had_orig_custom_data: had_orig_cd,
                    orig_custom_data_hash: orig_cd_hash,
                    synthetic_mask,
                },
            ));
        }
    }

    if target <= Version::V1_21_4 {
        if hide_additional_1_21_4 {
            out_added.push((15, Vec::new())); // hide_additional_tooltip
        }
        if hide_tooltip_1_21_4 {
            out_added.push((16, Vec::new())); // hide_tooltip
        }
    }

    w.write_varint(out_added.len() as i32);
    w.write_varint(removed.len() as i32);
    for (cid, bytes) in out_added {
        w.write_varint(cid);
        w.write_bytes(&bytes);
    }
    for cid in removed {
        w.write_varint(cid);
    }
    Ok(needs_marker)
}

/// Translates a 26.4 `Slot` (`count`, then if `> 0`: `item_id, add, rem, ...`) to `target`.
pub fn translate_slot_n2o(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    translate_slot_n2o_with_pack(r, w, target, ItemPackOptions::DISABLED)
}

/// Translates a 26.4 `Slot` to `target` with optional opt-in newer-item resource pack injection.
pub fn translate_slot_n2o_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let count = r.read_varint()?;
    if count <= 0 {
        w.write_varint(0);
        return Ok(());
    }
    let item_id = r.read_varint()?;
    let mapped_item = mappings::remap_item_n2o(item_id, target);
    let mut patch_buf = BufWriter::new();
    let _ = translate_component_patch_n2o(
        r,
        &mut patch_buf,
        target,
        PatchItemMeta {
            item_id_26_4: item_id,
            mapped_item,
        },
        pack_opts,
        None,
    )?;

    if mapped_item < 0 {
        w.write_varint(0);
        return Ok(());
    }
    w.write_varint(count);
    w.write_varint(mapped_item);
    w.write_bytes(patch_buf.as_slice());
    Ok(())
}

/// Translates a 26.4 `Slot` for an inventory/container packet and records any PumpkinVia
/// `custom_data` CRC-32C hash into `conn.hashed_items` for 1.21.5+ `CONTAINER_CLICK` restoration.
pub fn translate_slot_n2o_tracked(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    conn: &mut ConnState,
) -> Result<(), CodecError> {
    let count = r.read_varint()?;
    if count <= 0 {
        w.write_varint(0);
        return Ok(());
    }
    let target = conn.version;
    let pack_opts = conn.item_pack_options();
    let item_id = r.read_varint()?;
    let mapped_item = mappings::remap_item_n2o(item_id, target);
    let mut patch_buf = BufWriter::new();
    let mut hashed_rec = None;
    let _ = translate_component_patch_n2o(
        r,
        &mut patch_buf,
        target,
        PatchItemMeta {
            item_id_26_4: item_id,
            mapped_item,
        },
        pack_opts,
        Some(&mut hashed_rec),
    )?;

    if mapped_item < 0 {
        w.write_varint(0);
        return Ok(());
    }
    if let Some((hash, entry)) = hashed_rec {
        conn.record_hashed_item(hash, entry);
    }
    w.write_varint(count);
    w.write_varint(mapped_item);
    w.write_bytes(patch_buf.as_slice());
    Ok(())
}

/// Translates a 26.4 `ItemTemplate` (`item_id, count, add, rem, ...`) to `target`:
/// - `>= 26.1`: keeps `ItemTemplate` (`item_id, count`)
/// - `<= 1.21.11`: converts to `Slot` (`count, item_id`)
pub fn translate_item_template_n2o(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    translate_item_template_n2o_with_pack(r, w, target, ItemPackOptions::DISABLED)
}

/// Translates a 26.4 `ItemTemplate` to `target` with optional opt-in newer-item pack injection.
pub fn translate_item_template_n2o_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let _ = translate_item_template_n2o_inner(r, w, target, pack_opts)?;
    Ok(())
}

fn translate_item_template_n2o_inner(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<bool, CodecError> {
    let item_id = r.read_varint()?;
    let count = r.read_varint()?;
    let mapped_item = mappings::remap_item_n2o(item_id, target);
    let mut patch_buf = BufWriter::new();
    let preserved = translate_component_patch_n2o(
        r,
        &mut patch_buf,
        target,
        PatchItemMeta {
            item_id_26_4: item_id,
            mapped_item,
        },
        pack_opts,
        None,
    )?;

    let safe_item = if mapped_item >= 0 { mapped_item } else { 1 }; // stone fallback
    if target >= Version::V26_1 {
        w.write_varint(safe_item);
        w.write_varint(count);
    } else {
        w.write_varint(count);
        w.write_varint(safe_item);
    }
    w.write_bytes(patch_buf.as_slice());
    Ok(preserved)
}

pub fn translate_opt_item_template_n2o(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    translate_opt_item_template_n2o_with_pack(r, w, target, ItemPackOptions::DISABLED)
}

pub fn translate_opt_item_template_n2o_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let present = r.read_bool()?;
    if target >= Version::V26_1 {
        w.write_bool(present);
        if present {
            translate_item_template_n2o_with_pack(r, w, target, pack_opts)?;
        }
    } else if present {
        translate_item_template_n2o_with_pack(r, w, target, pack_opts)?;
    } else {
        w.write_varint(0);
    }
    Ok(())
}

/// Translates a 26.4 `ItemCost` (`item_id, count, exact_comp_count, (cid, val)...`) to `target`.
pub fn translate_item_cost_n2o(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    translate_item_cost_n2o_with_pack(r, w, target, ItemPackOptions::DISABLED)
}

/// Translates a 26.4 `ItemCost` to `target` with optional opt-in newer-item pack injection
/// and matching PumpkinVia preservation components so villager trade matching stays exact.
pub fn translate_item_cost_n2o_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let item_id = r.read_varint()?;
    let count = r.read_varint()?;
    let comp_count = r.read_varint_len("item_cost_comps")?;
    let mut comps = Vec::with_capacity(comp_count);
    let mut has_item_model = false;
    let mut has_item_name = false;
    let mut has_equippable = false;
    for _ in 0..comp_count {
        let cid = r.read_varint()?;
        let mut tmp = BufWriter::new();
        read_write_component_default(r, &mut tmp, cid)?;
        match cid {
            comp_26_4::ITEM_MODEL => has_item_model = true,
            comp_26_4::ITEM_NAME | comp_26_4::CUSTOM_NAME => has_item_name = true,
            comp_26_4::EQUIPPABLE => has_equippable = true,
            _ => {}
        }
        comps.push((cid, tmp.into_vec()));
    }

    let mapped_item = mappings::remap_item_n2o(item_id, target);
    w.write_varint(if mapped_item >= 0 { mapped_item } else { 1 });
    w.write_varint(count);

    let mut out_comps = Vec::with_capacity(comps.len() + 4);
    let mut dropped_added: Vec<(i32, Vec<u8>)> = Vec::new();
    let mut rewritten_backup: Vec<(i32, u32, Vec<u8>)> = Vec::new();
    for (cid, bytes) in comps {
        let mapped = mappings::remap_data_component_n2o(cid, target);
        if mapped >= 0 {
            let mut cbuf = BufWriter::new();
            let lossy = write_component_for_target(cid, &bytes, target, &[], pack_opts, &mut cbuf)?;
            let out_bytes = cbuf.into_vec();
            if lossy {
                rewritten_backup.push((cid, nbt::crc32c(&out_bytes), bytes));
            }
            out_comps.push((mapped, out_bytes));
        } else {
            dropped_added.push((cid, bytes));
        }
    }

    let missing_info = pack::lookup_missing_item(item_id, target);
    let lossy_item = is_lossy_item(item_id, mapped_item, target);
    let has_backup = !dropped_added.is_empty() || !rewritten_backup.is_empty();
    let mut pv_flags: u8 = 0;

    if let Some(info) = missing_info {
        if pack_opts.inject_models && !has_item_model {
            let mapped_model_cid =
                mappings::remap_data_component_n2o(comp_26_4::ITEM_MODEL, target);
            if mapped_model_cid >= 0 {
                let mut mw =
                    BufWriter::with_capacity(ITEM_PACK_NAMESPACE.len() + 2 + info.name.len());
                mw.write_string(&format!("{ITEM_PACK_NAMESPACE}:{}", info.name));
                out_comps.push((mapped_model_cid, mw.into_vec()));
                pv_flags |= PV_FLAG_ADDED_ITEM_MODEL;
            }
        }
        if pack_opts.inject_names && !has_item_name {
            let mapped_name_cid = mappings::remap_data_component_n2o(comp_26_4::ITEM_NAME, target);
            if mapped_name_cid >= 0 {
                out_comps.push((mapped_name_cid, write_synthetic_item_name(info.name)));
                pv_flags |= PV_FLAG_ADDED_ITEM_NAME;
            }
        }
        if pack_opts.inject_models
            && let Some((slot_id, asset)) = info.worn
            && !has_equippable
        {
            let mapped_eq_cid = mappings::remap_data_component_n2o(comp_26_4::EQUIPPABLE, target);
            if mapped_eq_cid >= 0 {
                out_comps.push((
                    mapped_eq_cid,
                    write_synthetic_equippable(slot_id, asset, target),
                ));
                pv_flags |= PV_FLAG_ADDED_EQUIPPABLE;
            }
        }
    }

    if lossy_item || has_backup {
        let backup_bytes = if has_backup {
            encode_component_backup(&dropped_added, &[], &rewritten_backup)
        } else {
            None
        };
        let _ = attach_pumpkinvia_marker(
            &mut out_comps,
            lossy_item.then_some(item_id),
            pv_flags,
            backup_bytes,
        );
    }

    w.write_varint(out_comps.len() as i32);
    for (cid, bytes) in out_comps {
        w.write_varint(cid);
        w.write_bytes(&bytes);
    }
    Ok(())
}

/// Converts a 1.21.5..26.3 Serverbound `HashedSlot` (in `CONTAINER_CLICK`) to 26.4 `HashedSlot`.
pub fn translate_hashed_slot_o2n(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
) -> Result<(), CodecError> {
    let empty = HashMap::new();
    translate_hashed_slot_o2n_with_cache(r, w, from, &empty)
}

/// Converts a 1.21.5..26.3 Serverbound `HashedSlot` to 26.4 `HashedSlot`, restoring real
/// 26.4 item IDs and stripping synthetic PumpkinVia component hashes using `hashed_items`.
pub fn translate_hashed_slot_o2n_with_cache(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
    hashed_items: &HashMap<i32, HashedItemEntry>,
) -> Result<(), CodecError> {
    let present = r.read_bool()?;
    w.write_bool(present);
    if !present {
        return Ok(());
    }
    let item_id = r.read_varint()?;
    let count = r.read_varint()?;
    let mut mapped_item = mappings::remap_item_o2n(item_id, from);

    let add_len = r.read_varint_len("hashed_add")?;
    let mut added = Vec::with_capacity(add_len);
    for _ in 0..add_len {
        let cid = r.read_varint()?;
        let hash = r.read_i32()?;
        let mapped = mappings::remap_data_component_o2n(cid, from);
        if mapped >= 0 {
            added.push((mapped, hash));
        }
    }

    let rem_len = r.read_varint_len("hashed_rem")?;
    let mut removed = Vec::with_capacity(rem_len);
    for _ in 0..rem_len {
        let cid = r.read_varint()?;
        let mapped = mappings::remap_data_component_o2n(cid, from);
        if mapped >= 0 {
            removed.push(mapped);
        }
    }

    if let Some(cd_pos) = added
        .iter()
        .rposition(|(cid, _)| *cid == comp_26_4::CUSTOM_DATA)
    {
        let cd_hash = added[cd_pos].1;
        if let Some(&entry) = hashed_items.get(&cd_hash)
            && entry.client_item_id == item_id
        {
            mapped_item = entry.real_item_id_26_4;
            if entry.had_orig_custom_data {
                added[cd_pos].1 = entry.orig_custom_data_hash;
            } else {
                added.remove(cd_pos);
            }
            if entry.synthetic_mask != 0 {
                let mut drop_name = (entry.synthetic_mask & SYNTH_MASK_ITEM_NAME) != 0;
                let mut drop_model = (entry.synthetic_mask & SYNTH_MASK_ITEM_MODEL) != 0;
                let mut drop_eq = (entry.synthetic_mask & SYNTH_MASK_EQUIPPABLE) != 0;
                added.retain(|(cid, _)| {
                    if drop_name && *cid == comp_26_4::ITEM_NAME {
                        drop_name = false;
                        return false;
                    }
                    if drop_model && *cid == comp_26_4::ITEM_MODEL {
                        drop_model = false;
                        return false;
                    }
                    if drop_eq && *cid == comp_26_4::EQUIPPABLE {
                        drop_eq = false;
                        return false;
                    }
                    true
                });
            }
        }
    }

    w.write_varint(if mapped_item >= 0 { mapped_item } else { 0 });
    w.write_varint(count);
    w.write_varint(added.len() as i32);
    for (cid, hash) in added {
        w.write_varint(cid);
        w.write_i32(hash);
    }
    w.write_varint(removed.len() as i32);
    for cid in removed {
        w.write_varint(cid);
    }
    Ok(())
}

/// Converts a 1.21.4 Serverbound `Slot` (in `CONTAINER_CLICK`) to 26.4 `HashedSlot`.
pub fn translate_slot_to_hashed_26_4(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
) -> Result<(), CodecError> {
    let count = r.read_varint()?;
    if count <= 0 {
        w.write_bool(false);
        return Ok(());
    }
    let item_id = r.read_varint()?;
    let add_len = r.read_varint_len("slot1214_add")?;
    let rem_len = r.read_varint_len("slot1214_rem")?;

    let mut mapped_item = mappings::remap_item_o2n(item_id, Version::V1_21_4);
    let mut rem_ids = Vec::with_capacity(rem_len);
    for _ in 0..add_len {
        let cid = r.read_varint()?;
        let mapped = mappings::remap_data_component_o2n(cid, Version::V1_21_4);
        let mut tmp = BufWriter::new();
        if mapped >= 0 {
            read_old_component_to_26_4(r, &mut tmp, mapped, Version::V1_21_4, 0)?;
            if mapped == comp_26_4::CUSTOM_DATA
                && let Ok(Some(cd_tag)) = read_nameless(&mut BufReader::new(tmp.as_slice()))
                && let Some(pv) = cd_tag.get(PV_CUSTOM_DATA_KEY)
                && let Some(orig_id) = pv.get_i32(PV_ITEM_ID_KEY)
                && is_valid_restored_id(orig_id, item_id, Version::V1_21_4)
            {
                mapped_item = orig_id;
            }
        }
    }
    for _ in 0..rem_len {
        let cid = r.read_varint()?;
        let mapped = mappings::remap_data_component_o2n(cid, Version::V1_21_4);
        if mapped >= 0 {
            rem_ids.push(mapped);
        }
    }

    if mapped_item < 0 {
        w.write_bool(false);
        return Ok(());
    }
    w.write_bool(true);
    w.write_varint(mapped_item);
    w.write_varint(count);
    w.write_varint(0); // added hashes
    w.write_varint(rem_ids.len() as i32);
    for cid in rem_ids {
        w.write_varint(cid);
    }
    Ok(())
}

#[inline]
fn is_valid_restored_id(orig_id: i32, client_item_id: i32, from: Version) -> bool {
    orig_id > 0
        && mappings::remap_item_n2o(orig_id, from) == client_item_id
        && mappings::remap_item_o2n(client_item_id, from) != orig_id
}

fn parse_synthetic_item_model(bytes: &[u8]) -> Option<&'static NewerItemInfo> {
    let mut r = BufReader::new(bytes);
    let model = r.read_string().ok()?;
    let bare = model
        .strip_prefix(ITEM_PACK_NAMESPACE)
        .and_then(|rest| rest.strip_prefix(':'))?;
    pack::lookup_newer_item_by_name(bare)
}

fn is_synthetic_item_name(bytes: &[u8], expected_item_name: Option<&str>) -> bool {
    let mut r = BufReader::new(bytes);
    let Ok(Some(tag)) = read_nameless(&mut r) else {
        return false;
    };
    let Some(rest) = tag
        .get_str("translate")
        .and_then(|s| s.strip_prefix(ITEM_PACK_NAMESPACE))
        .and_then(|s| s.strip_prefix(".item."))
    else {
        return false;
    };
    match expected_item_name {
        Some(expected) => rest == expected,
        None => !rest.is_empty(),
    }
}

fn is_synthetic_equippable(bytes: &[u8], asset: &str) -> bool {
    let mut r = BufReader::new(bytes);
    let Ok(_slot) = r.read_varint() else {
        return false;
    };
    if skip_sound_event(&mut r).is_err() {
        return false;
    }
    let Ok(has_asset) = r.read_bool() else {
        return false;
    };
    if !has_asset {
        return false;
    }
    let Ok(found) = r.read_string() else {
        return false;
    };
    found
        .strip_prefix(ITEM_PACK_NAMESPACE)
        .and_then(|s| s.strip_prefix(':'))
        == Some(asset)
}

fn copy_consume_effects_o2n(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
) -> Result<(), CodecError> {
    let len = r.read_varint_len("o2n_consume_effects")?;
    w.write_varint(len as i32);
    for _ in 0..len {
        let ty = r.read_varint()?;
        w.write_varint(ty);
        match ty {
            0 => {
                copy_status_effects(r, w, Version::V26_3)?;
                w.write_f32(r.read_f32()?);
            }
            1 => {
                copy_idset_mapped(r, w, |id| id)?;
            }
            2 => {}
            3 => {
                w.write_f32(r.read_f32()?);
                if from == Version::V26_3 {
                    let _ = r.read_bool()?;
                }
            }
            4 => {
                let (raw, direct) = read_sound_event_26_4(r)?;
                write_sound_event_mapped(w, raw, &direct, Version::V26_3);
            }
            other => {
                return Err(CodecError::InvalidFormat(format!(
                    "unknown o2n consume effect {other}"
                )));
            }
        }
    }
    Ok(())
}

fn read_old_component_to_26_4(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    comp_26_4: i32,
    from: Version,
    depth: usize,
) -> Result<(), CodecError> {
    if depth > 8 {
        return Err(CodecError::InvalidFormat("nested item depth".into()));
    }
    match comp_26_4 {
        comp_26_4::UNBREAKABLE if from <= Version::V1_21_4 => {
            let _show = r.read_bool()?;
        }
        comp_26_4::DYED_COLOR if from <= Version::V1_21_4 => {
            w.write_i32(r.read_i32()?);
            let _show = r.read_bool()?;
        }
        comp_26_4::ENCHANTMENTS | comp_26_4::STORED_ENCHANTMENTS if from <= Version::V1_21_4 => {
            let len = r.read_varint_len("o2n_ench")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                w.write_varint(r.read_varint()?);
                w.write_varint(r.read_varint()?);
            }
            let _show = r.read_bool()?;
        }
        comp_26_4::TOOLTIP_DISPLAY if from <= Version::V26_3 => {
            w.write_bool(false); // 26.4 split_lines
            w.write_bool(r.read_bool()?); // hide_tooltip
            let len = r.read_varint_len("o2n_td_hidden")?;
            let mut remapped = Vec::with_capacity(len);
            for _ in 0..len {
                let cid = r.read_varint()?;
                let mapped = mappings::remap_data_component_o2n(cid, from);
                if mapped >= 0 {
                    remapped.push(mapped);
                }
            }
            w.write_varint(remapped.len() as i32);
            for cid in remapped {
                w.write_varint(cid);
            }
        }
        comp_26_4::EQUIPPABLE if from <= Version::V26_3 => {
            w.write_varint(r.read_varint()?); // slot
            let (sr, sd) = read_sound_event_26_4(r)?;
            w.write_bool(true); // 26.4 has_equip_sound
            write_sound_event_mapped(w, sr, &sd, Version::V26_3);
            for _ in 0..2 {
                let has = r.read_bool()?;
                w.write_bool(has);
                if has {
                    w.write_string(&r.read_string()?);
                }
            }
            let has_allowed = r.read_bool()?;
            w.write_bool(has_allowed);
            if has_allowed {
                copy_idset_mapped(r, w, |id| id)?;
            }
            for _ in 0..3 {
                w.write_bool(r.read_bool()?);
            }
            let equip_on_interact = if from >= Version::V1_21_5 {
                r.read_bool()?
            } else {
                false
            };
            let can_be_sheared = if from >= Version::V1_21_6 {
                r.read_bool()?
            } else {
                false
            };
            w.write_bool(equip_on_interact);
            w.write_bool(can_be_sheared);
            if from >= Version::V1_21_6 {
                let (sh_raw, sh_dir) = read_sound_event_26_4(r)?;
                w.write_bool(true);
                write_sound_event_mapped(w, sh_raw, &sh_dir, Version::V26_3);
            } else {
                w.write_bool(false);
            }
        }
        comp_26_4::CONSUMABLE if from <= Version::V26_3 => {
            w.write_f32(r.read_f32()?);
            w.write_varint(r.read_varint()?);
            let (raw, direct) = read_sound_event_26_4(r)?;
            w.write_bool(true); // 26.4 has_sound
            write_sound_event_mapped(w, raw, &direct, Version::V26_3);
            w.write_bool(r.read_bool()?);
            copy_consume_effects_o2n(r, w, from)?;
        }
        comp_26_4::TOOL if from <= Version::V1_21_4 => {
            let len = r.read_varint_len("o2n_tool")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                copy_idset_mapped(r, w, |id| id)?;
                let hs = r.read_bool()?;
                w.write_bool(hs);
                if hs {
                    w.write_f32(r.read_f32()?);
                }
                let hc = r.read_bool()?;
                w.write_bool(hc);
                if hc {
                    w.write_bool(r.read_bool()?);
                }
            }
            w.write_f32(r.read_f32()?);
            w.write_varint(r.read_varint()?);
            w.write_bool(true); // 1.21.5+ can_destroy_blocks_in_creative
        }
        comp_26_4::USE_REMAINDER if from <= Version::V26_3 => {
            upgrade_nested_item_o2n(r, w, from, depth + 1)?;
        }
        comp_26_4::CHARGED_PROJECTILES | comp_26_4::BUNDLE_CONTENTS if from <= Version::V26_3 => {
            let len = r.read_varint_len("o2n_tpl_list")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                upgrade_nested_item_o2n(r, w, from, depth + 1)?;
            }
        }
        comp_26_4::CONTAINER if from <= Version::V26_3 => {
            let len = r.read_varint_len("o2n_cont")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                if from >= Version::V26_1 {
                    let has = r.read_bool()?;
                    w.write_bool(has);
                    if has {
                        upgrade_nested_item_o2n(r, w, from, depth + 1)?;
                    }
                } else {
                    let count = r.read_varint()?;
                    if count <= 0 {
                        w.write_bool(false);
                    } else {
                        w.write_bool(true);
                        upgrade_nested_slot_body_o2n(r, w, from, count, depth + 1)?;
                    }
                }
            }
        }
        _ => {
            read_write_component_default(r, w, comp_26_4)?;
        }
    }
    Ok(())
}

fn upgrade_nested_item_o2n(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
    depth: usize,
) -> Result<(), CodecError> {
    let (item_id, count) = if from >= Version::V26_1 {
        let item_id = r.read_varint()?;
        let count = r.read_varint()?;
        (item_id, count)
    } else {
        let count = r.read_varint()?;
        if count <= 0 {
            w.write_varint(1);
            w.write_varint(1);
            w.write_varint(0);
            w.write_varint(0);
            return Ok(());
        }
        let item_id = r.read_varint()?;
        (item_id, count)
    };
    upgrade_nested_item_body_o2n(r, w, from, item_id, count, depth)
}

fn upgrade_nested_slot_body_o2n(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
    count: i32,
    depth: usize,
) -> Result<(), CodecError> {
    let item_id = r.read_varint()?;
    upgrade_nested_item_body_o2n(r, w, from, item_id, count, depth)
}

fn upgrade_nested_item_body_o2n(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
    item_id: i32,
    count: i32,
    depth: usize,
) -> Result<(), CodecError> {
    let add_len = r.read_varint_len("nested_add")?;
    let rem_len = r.read_varint_len("nested_rem")?;
    let mut added = Vec::with_capacity(add_len);
    for _ in 0..add_len {
        let cid = r.read_varint()?;
        let mapped_cid = mappings::remap_data_component_o2n(cid, from);
        let before = r.remaining_slice();
        let start = r.position();
        let mut tmp = BufWriter::new();
        if mapped_cid >= 0 {
            read_old_component_to_26_4(r, &mut tmp, mapped_cid, from, depth)?;
            let consumed = r.position() - start;
            let raw_client = &before[..consumed];
            added.push(CreativeComp {
                cid_26_4: mapped_cid,
                raw_crc: nbt::crc32c(raw_client),
                client_bytes: raw_client.to_vec(),
                bytes_26_4: Some(tmp.into_vec()),
            });
        }
    }
    let mut removed = Vec::with_capacity(rem_len);
    for _ in 0..rem_len {
        let cid = r.read_varint()?;
        let mapped = mappings::remap_data_component_o2n(cid, from);
        if mapped >= 0 {
            removed.push(mapped);
        }
    }
    let mut mapped_item = mappings::remap_item_o2n(item_id, from);
    restore_and_clean_components(
        from,
        item_id,
        &mut mapped_item,
        &mut added,
        &mut removed,
        true,
    );

    let safe_item = if mapped_item >= 0 { mapped_item } else { 1 };
    w.write_varint(safe_item);
    w.write_varint(count);
    w.write_varint(added.len() as i32);
    w.write_varint(removed.len() as i32);
    for comp in added {
        w.write_varint(comp.cid_26_4);
        let bytes = comp.bytes_26_4.unwrap_or_else(|| {
            upgrade_creative_component_bytes(comp.cid_26_4, comp.client_bytes, from)
        });
        w.write_bytes(&bytes);
    }
    for cid in removed {
        w.write_varint(cid);
    }
    Ok(())
}

fn restore_and_clean_components(
    from: Version,
    client_item_id: i32,
    mapped_item: &mut i32,
    added: &mut Vec<CreativeComp>,
    removed: &mut Vec<i32>,
    allow_legacy_model_fallback: bool,
) {
    // 1) Primary always-on restoration via `custom_data["PumpkinVia"]`.
    let mut restored_via_custom_data = false;
    if let Some(cd_pos) = added
        .iter()
        .rposition(|c| c.cid_26_4 == comp_26_4::CUSTOM_DATA)
        && let Ok(Some(mut cd_tag)) =
            read_nameless(&mut BufReader::new(&added[cd_pos].client_bytes))
        && let Some(pv_tag) = cd_tag.remove(PV_CUSTOM_DATA_KEY)
        && pv_tag.as_compound().is_some()
    {
        restored_via_custom_data = true;
        let pv_flags = pv_tag.get_i32(PV_FLAGS_KEY).unwrap_or(0) as u8;

        if let Some(orig_id) = pv_tag.get_i32(PV_ITEM_ID_KEY)
            && is_valid_restored_id(orig_id, client_item_id, from)
        {
            *mapped_item = orig_id;
        }

        let restored_info = pack::lookup_missing_item(*mapped_item, from);

        let is_empty_cd = cd_tag.as_compound().is_some_and(<[_]>::is_empty);
        if (pv_flags & PV_FLAG_CREATED_CUSTOM_DATA) != 0 && is_empty_cd {
            added.remove(cd_pos);
        } else {
            let mut cw = BufWriter::new();
            write_nameless(&mut cw, Some(&cd_tag));
            let cleaned = cw.into_vec();
            added[cd_pos].raw_crc = nbt::crc32c(&cleaned);
            added[cd_pos].client_bytes = cleaned.clone();
            added[cd_pos].bytes_26_4 = Some(cleaned);
        }

        if (pv_flags & PV_FLAG_ADDED_ITEM_MODEL) != 0 {
            added.retain(|c| {
                !(c.cid_26_4 == comp_26_4::ITEM_MODEL
                    && parse_synthetic_item_model(&c.client_bytes).is_some())
            });
        }
        if (pv_flags & PV_FLAG_ADDED_ITEM_NAME) != 0 {
            let expected = restored_info.map(|i| i.name);
            added.retain(|c| {
                !(c.cid_26_4 == comp_26_4::ITEM_NAME
                    && is_synthetic_item_name(&c.client_bytes, expected))
            });
        }
        if (pv_flags & PV_FLAG_ADDED_EQUIPPABLE) != 0
            && let Some((_, asset)) = restored_info.and_then(|i| i.worn)
        {
            added.retain(|c| {
                !(c.cid_26_4 == comp_26_4::EQUIPPABLE
                    && is_synthetic_equippable(&c.client_bytes, asset))
            });
        }

        if let Some(NbtTag::ByteArray(raw_backup)) = pv_tag.get(PV_BACKUP_KEY)
            && let Some(backup) = decode_component_backup(raw_backup)
        {
            for (cid, expected_crc, raw_26_4) in backup.rewritten {
                if let Some(entry) = added
                    .iter_mut()
                    .find(|c| c.cid_26_4 == cid && c.raw_crc == expected_crc)
                {
                    entry.bytes_26_4 = Some(raw_26_4);
                }
            }
            for (cid, raw_26_4) in backup.dropped_added {
                if !added.iter().any(|c| c.cid_26_4 == cid) {
                    added.push(CreativeComp {
                        cid_26_4: cid,
                        raw_crc: 0,
                        client_bytes: Vec::new(),
                        bytes_26_4: Some(raw_26_4),
                    });
                }
            }
            for cid in backup.dropped_removed {
                if !removed.contains(&cid) {
                    removed.push(cid);
                }
            }
        }
    }

    // 2) Legacy fallback for items carrying `item_model = "pumpkinvia:<name>"` without custom_data.
    if !restored_via_custom_data && allow_legacy_model_fallback {
        let restored = added.iter().find_map(|c| {
            (c.cid_26_4 == comp_26_4::ITEM_MODEL)
                .then(|| parse_synthetic_item_model(&c.client_bytes))
                .flatten()
        });
        if let Some(info) = restored {
            *mapped_item = i32::from(info.id_26_4);
            added.retain(|c| {
                if c.cid_26_4 == comp_26_4::ITEM_MODEL
                    && parse_synthetic_item_model(&c.client_bytes).is_some()
                {
                    return false;
                }
                if c.cid_26_4 == comp_26_4::ITEM_NAME
                    && is_synthetic_item_name(&c.client_bytes, Some(info.name))
                {
                    return false;
                }
                if let Some((_, asset)) = info.worn
                    && c.cid_26_4 == comp_26_4::EQUIPPABLE
                    && is_synthetic_equippable(&c.client_bytes, asset)
                {
                    return false;
                }
                true
            });
        }
    }
}

/// Translates Serverbound `SET_CREATIVE_MODE_SLOT` item (`1.21.4` `Slot` or `1.21.5+` `LengthPrefixedSlot`)
/// to 26.4 `LengthPrefixedSlot`, always restoring downgraded newer items preserved via
/// `custom_data["PumpkinVia"]`.
pub fn translate_creative_slot_o2n(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
) -> Result<(), CodecError> {
    translate_creative_slot_o2n_with_pack(r, w, from, false)
}

/// Translates Serverbound `SET_CREATIVE_MODE_SLOT` to 26.4 `LengthPrefixedSlot`, restoring
/// preserved newer item IDs & components (and also honoring `item_model`-only pack items when
/// `restore_pack_items` is set).
pub fn translate_creative_slot_o2n_with_pack(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    from: Version,
    restore_pack_items: bool,
) -> Result<(), CodecError> {
    let count = r.read_varint()?;
    if count <= 0 {
        w.write_varint(0);
        return Ok(());
    }
    let item_id = r.read_varint()?;
    let mut mapped_item = mappings::remap_item_o2n(item_id, from);
    let add_len = r.read_varint_len("creative_add")?;
    let rem_len = r.read_varint_len("creative_rem")?;

    let mut added: Vec<CreativeComp> = Vec::with_capacity(add_len);
    for _ in 0..add_len {
        let cid = r.read_varint()?;
        let mapped_cid = mappings::remap_data_component_o2n(cid, from);
        if from >= Version::V1_21_5 {
            let blen = r.read_varint_len("creative_comp_bytes")?;
            let bytes = r.read_bytes(blen)?.to_vec();
            if mapped_cid >= 0 {
                added.push(CreativeComp {
                    cid_26_4: mapped_cid,
                    raw_crc: nbt::crc32c(&bytes),
                    client_bytes: bytes,
                    bytes_26_4: None,
                });
            }
        } else {
            let before = r.remaining_slice();
            let start = r.position();
            let mut tmp = BufWriter::new();
            if mapped_cid >= 0 {
                read_old_component_to_26_4(r, &mut tmp, mapped_cid, from, 0)?;
                let consumed = r.position() - start;
                let raw_client = &before[..consumed];
                added.push(CreativeComp {
                    cid_26_4: mapped_cid,
                    raw_crc: nbt::crc32c(raw_client),
                    client_bytes: raw_client.to_vec(),
                    bytes_26_4: Some(tmp.into_vec()),
                });
            }
        }
    }

    let mut removed = Vec::with_capacity(rem_len);
    for _ in 0..rem_len {
        let cid = r.read_varint()?;
        let mapped = mappings::remap_data_component_o2n(cid, from);
        if mapped >= 0 {
            removed.push(mapped);
        }
    }

    restore_and_clean_components(
        from,
        item_id,
        &mut mapped_item,
        &mut added,
        &mut removed,
        restore_pack_items,
    );

    if mapped_item < 0 {
        w.write_varint(0);
        return Ok(());
    }

    w.write_varint(count);
    w.write_varint(mapped_item);
    w.write_varint(added.len() as i32);
    w.write_varint(removed.len() as i32);
    for comp in added {
        let bytes = comp.bytes_26_4.unwrap_or_else(|| {
            upgrade_creative_component_bytes(comp.cid_26_4, comp.client_bytes, from)
        });
        w.write_varint(comp.cid_26_4);
        w.write_varint(bytes.len() as i32);
        w.write_bytes(&bytes);
    }
    for cid in removed {
        w.write_varint(cid);
    }
    Ok(())
}

fn upgrade_creative_component_bytes(comp_26_4: i32, bytes: Vec<u8>, from: Version) -> Vec<u8> {
    let needs_upgrade = from <= Version::V26_3
        && matches!(
            comp_26_4,
            comp_26_4::TOOLTIP_DISPLAY
                | comp_26_4::EQUIPPABLE
                | comp_26_4::CONSUMABLE
                | comp_26_4::USE_REMAINDER
                | comp_26_4::CHARGED_PROJECTILES
                | comp_26_4::BUNDLE_CONTENTS
                | comp_26_4::CONTAINER
        );
    if needs_upgrade {
        let mut r = BufReader::new(&bytes);
        let mut out = BufWriter::with_capacity(bytes.len() + 8);
        if read_old_component_to_26_4(&mut r, &mut out, comp_26_4, from, 0).is_ok()
            && r.remaining() == 0
        {
            return out.into_vec();
        }
    }
    let _ = skip_nbt_and_return;
    let _ = skip_sound_event;
    bytes
}
