use crate::codec::{BufReader, BufWriter, CodecError};
use crate::generated::packets::sb_play;
use crate::items;
use crate::mappings;
use crate::pack;
use crate::state::{ConnState, PacketAction, Version};

/// Vanilla 26.4.1 `game_rule` registry order (`id` = slice index).
/// Derived from ViaVersion `GameRules26_4_1` / Pumpkin 26.4.1 `GameRule::all()`.
const GAME_RULES_26_4_1: [&str; 59] = [
    "advance_time",
    "advance_weather",
    "allow_entering_nether_using_portals",
    "block_drops",
    "block_explosion_drop_decay",
    "command_blocks_work",
    "command_block_output",
    "drowning_damage",
    "elytra_movement_check",
    "ender_pearls_vanish_on_death",
    "entity_drops",
    "fall_damage",
    "fire_damage",
    "fire_spread_radius_around_player",
    "forgive_dead_players",
    "freeze_damage",
    "global_sound_events",
    "immediate_respawn",
    "keep_inventory",
    "lava_source_conversion",
    "limited_crafting",
    "locator_bar",
    "log_admin_commands",
    "max_block_modifications",
    "max_command_forks",
    "max_command_sequence_length",
    "max_entity_cramming",
    "max_minecart_speed",
    "max_snow_accumulation_height",
    "mob_drops",
    "mob_explosion_drop_decay",
    "mob_griefing",
    "natural_health_regeneration",
    "player_movement_check",
    "players_nether_portal_creative_delay",
    "players_nether_portal_default_delay",
    "players_sleeping_percentage",
    "projectiles_can_break_blocks",
    "pvp",
    "raids",
    "random_tick_speed",
    "reduced_debug_info",
    "respawn_radius",
    "send_command_feedback",
    "show_advancement_messages",
    "show_death_messages",
    "spawner_blocks_work",
    "spawn_mobs",
    "spawn_monsters",
    "spawn_patrols",
    "spawn_phantoms",
    "spawn_wandering_traders",
    "spawn_wardens",
    "spectators_generate_chunks",
    "spread_vines",
    "tnt_explodes",
    "tnt_explosion_drop_decay",
    "universal_anger",
    "water_source_conversion",
];

/// Vanilla 26.4.1 `ServerboundSetGameRulePacket` entry cap (`ByteBufCodecs.list(256)`).
const MAX_GAME_RULE_ENTRIES: usize = 256;
/// Vanilla 26.4.1 `ServerboundSetGameRulePacket` value length cap in UTF-16 code units.
const MAX_GAME_RULE_VALUE_UTF16: usize = 64;
/// Vanilla `minecraft:mod_list` caps (26.4.1 tightened mod/property identifiers from 32767).
const MAX_MOD_LIST_MODS: usize = 8192;
const MAX_MOD_LIST_PROPS: usize = 32;
const MAX_MOD_ID_UTF16: usize = 256;
const MAX_MOD_PROP_ID_UTF16: usize = 64;
const MAX_MOD_PROP_VAL_UTF16: usize = 128;

pub fn translate_serverbound(
    packet_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let from = conn.version;
    if from >= Version::V26_4 {
        return match packet_id {
            sb_play::SET_GAME_RULE => {
                // Pumpkin's frozen WIT 0.2.1 maps both Java 26.4 (778) and 26.4.1 (779) to V264.
                // Pass native 26.4.1 (VarInt rule_id, String value) payloads straight through.
                if is_valid_set_game_rule_26_4_1(payload)
                    && !looks_like_set_game_rule_26_4(payload)
                {
                    Ok(PacketAction::Pass)
                } else {
                    translate_set_game_rule(packet_id, payload)
                }
            }
            sb_play::CUSTOM_PAYLOAD if mod_list_exceeds_26_4_1_caps(payload) => {
                Ok(PacketAction::Cancel { extras: Vec::new() })
            }
            _ => Ok(PacketAction::Pass),
        };
    }
    let Some(target_id) = mappings::remap_sb_play(packet_id, from) else {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    };

    match target_id {
        sb_play::ACCEPT_TELEPORTATION => {
            translate_accept_teleportation(packet_id, target_id, payload, conn)
        }
        sb_play::MOVE_PLAYER_POS_ROT => {
            translate_move_player_pos_rot(packet_id, target_id, payload, conn)
        }
        sb_play::MOVE_PLAYER_ROT => translate_move_player_rot(packet_id, target_id, payload, conn),
        sb_play::CLIENT_TICK_END => {
            conn.game_time = conn.game_time.saturating_add(1);
            Ok(pass_or_id_only(packet_id, target_id, payload))
        }
        sb_play::CONTAINER_CLOSE => {
            let mut r = BufReader::new(payload);
            if let Ok(cid) = r.read_varint() {
                conn.open_window_types.remove(&cid);
            }
            Ok(pass_or_id_only(packet_id, target_id, payload))
        }
        sb_play::INTERACT => translate_interact(packet_id, target_id, payload, conn),
        sb_play::PUNCH => translate_punch(packet_id, target_id, payload, from),
        sb_play::SPECTATOR_ACTION => {
            translate_spectator_action(packet_id, target_id, payload, from)
        }
        sb_play::PLAYER_ACTION => translate_player_action(target_id, payload, from),
        sb_play::PLAYER_COMMAND => translate_player_command(packet_id, target_id, payload, from),
        sb_play::CHANGE_DIFFICULTY => {
            translate_change_difficulty(packet_id, target_id, payload, from)
        }
        sb_play::SIGN_UPDATE => translate_sign_update(packet_id, target_id, payload, from),
        sb_play::CHAT | sb_play::CHAT_COMMAND_SIGNED => {
            if from >= Version::V1_21_5 {
                return Ok(pass_or_id_only(packet_id, target_id, payload));
            }
            let mut out = Vec::with_capacity(payload.len() + 1);
            out.extend_from_slice(payload);
            out.push(0); // 1.21.5+ fingerprint checksum
            Ok(PacketAction::Rewrite {
                packet_id: target_id,
                payload: out,
                extras: Vec::new(),
            })
        }
        sb_play::CONTAINER_CLICK => translate_container_click(target_id, payload, conn),
        sb_play::CUSTOM_PAYLOAD if mod_list_exceeds_26_4_1_caps(payload) => {
            Ok(PacketAction::Cancel { extras: Vec::new() })
        }
        sb_play::RESOURCE_PACK => {
            translate_resource_pack_response(packet_id, target_id, payload, conn)
        }
        sb_play::SET_CREATIVE_MODE_SLOT => {
            translate_creative_slot(target_id, payload, from, conn.item_pack.is_some())
        }
        sb_play::SET_GAME_RULE => translate_set_game_rule(target_id, payload),
        sb_play::DEBUG_SUBSCRIPTION_REQUEST => {
            translate_debug_subscription(packet_id, target_id, payload, from)
        }
        _ => Ok(pass_or_id_only(packet_id, target_id, payload)),
    }
}

fn pass_or_id_only(orig_id: i32, target_id: i32, payload: &[u8]) -> PacketAction {
    if orig_id == target_id {
        PacketAction::Pass
    } else {
        PacketAction::Rewrite {
            packet_id: target_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        }
    }
}

fn translate_accept_teleportation(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    if conn.version >= Version::V26_3 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let tp_id = r.read_varint()?;
    conn.pending_teleport_id = Some(tp_id);
    // <= 26.2 clients send MOVE_PLAYER_POS_ROT right after ACCEPT_TELEPORTATION
    Ok(PacketAction::Cancel { extras: Vec::new() })
}

fn translate_move_player_pos_rot(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let x = r.read_f64()?;
    let y = r.read_f64()?;
    let z = r.read_f64()?;
    let yaw = r.read_f32()?;
    let pitch = r.read_f32()?;
    let _flags = r.read_u8()?;

    conn.last_yaw = yaw;
    conn.last_pitch = pitch;

    if conn.version <= Version::V26_2
        && let Some(tp_id) = conn.pending_teleport_id.take()
    {
        let mut w = BufWriter::with_capacity(37);
        w.write_varint(tp_id);
        w.write_f64(x);
        w.write_f64(y);
        w.write_f64(z);
        w.write_f32(yaw);
        w.write_f32(pitch);
        return Ok(PacketAction::Rewrite {
            packet_id: sb_play::ACCEPT_TELEPORTATION,
            payload: w.into_vec(),
            extras: Vec::new(),
        });
    }

    Ok(pass_or_id_only(orig_id, target_id, payload))
}

fn translate_move_player_rot(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    conn.last_yaw = r.read_f32()?;
    conn.last_pitch = r.read_f32()?;
    Ok(pass_or_id_only(orig_id, target_id, payload))
}

fn translate_interact(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    if conn.version >= Version::V26_1 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let action = r.read_varint()?;
    match action {
        // Interact (0) is dropped because vanilla <=1.21.11 clients always also send InteractAt (2)
        0 => Ok(PacketAction::Cancel { extras: Vec::new() }),
        1 => {
            let _sneaking = r.read_bool()?;
            let mut w = BufWriter::with_capacity(6);
            if conn.gamemode == 3 {
                // Spectator attack spectates entity in >= 26.3 (`OPTIONAL_VAR_INT(entity_id + 1)`)
                w.write_varint(entity_id.saturating_add(1));
                Ok(PacketAction::Rewrite {
                    packet_id: sb_play::SPECTATOR_ACTION,
                    payload: w.into_vec(),
                    extras: Vec::new(),
                })
            } else {
                w.write_varint(entity_id);
                Ok(PacketAction::Rewrite {
                    packet_id: sb_play::ATTACK,
                    payload: w.into_vec(),
                    extras: Vec::new(),
                })
            }
        }
        2 => {
            let x = f64::from(r.read_f32()?);
            let y = f64::from(r.read_f32()?);
            let z = f64::from(r.read_f32()?);
            let hand = r.read_varint()?;
            let sneaking = r.read_bool()?;
            let mut w = BufWriter::with_capacity(16);
            w.write_varint(entity_id);
            w.write_varint(hand);
            w.write_lp_vec3([x, y, z]);
            w.write_bool(sneaking);
            Ok(PacketAction::Rewrite {
                packet_id: sb_play::INTERACT,
                payload: w.into_vec(),
                extras: Vec::new(),
            })
        }
        _ => Ok(PacketAction::Cancel { extras: Vec::new() }),
    }
}

fn translate_punch(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    if from >= Version::V26_3 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let hand = r.read_varint()?;
    if hand == 1 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    Ok(PacketAction::Rewrite {
        packet_id: sb_play::PUNCH,
        payload: Vec::new(),
        extras: Vec::new(),
    })
}

fn translate_spectator_action(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    if from >= Version::V26_2 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let mut w = BufWriter::with_capacity(5);
    w.write_varint(entity_id.saturating_add(1));
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_player_action(
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut status = r.read_varint()?;
    if from <= Version::V26_2 && status >= 1 {
        status += 1; // ChangeDestroyDirection inserted at 1 in 26.3
    }
    if from <= Version::V26_3 && status >= 7 {
        status += 1; // CancelUseItem inserted at 7 in 26.4
    }
    let mut w = BufWriter::with_capacity(payload.len() + 1);
    w.write_varint(status);
    w.write_bytes(r.read_remaining());
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_player_command(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    if from >= Version::V1_21_6 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let entity_id = r.read_varint()?;
    let action = r.read_varint()?;
    if action < 2 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let jump_boost = r.read_varint()?;
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(entity_id);
    w.write_varint(action - 2);
    w.write_varint(jump_boost);
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_change_difficulty(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    if from >= Version::V1_21_6 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let diff = r.read_u8()?;
    let mut w = BufWriter::with_capacity(2);
    w.write_varint(i32::from(diff));
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_sign_update(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    if from >= Version::V26_3 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let pos = r.read_i64()?;
    let is_front = r.read_bool()?;
    let mut w = BufWriter::with_capacity(payload.len() + 1);
    w.write_i64(pos);
    for _ in 0..4 {
        w.write_string(&r.read_string()?);
    }
    w.write_varint(i32::from(is_front));
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_container_click(
    target_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let from = conn.version;
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?); // sync_id
    w.write_varint(r.read_varint()?); // state_id
    w.write_i16(r.read_i16()?); // slot
    w.write_i8(r.read_i8()?); // button
    w.write_varint(r.read_varint()?); // mode

    let count = r.read_varint_len("click_changed_slots")?;
    w.write_varint(count as i32);
    for _ in 0..count {
        w.write_i16(r.read_i16()?);
        if from <= Version::V1_21_4 {
            items::translate_slot_to_hashed_26_4(&mut r, &mut w)?;
        } else {
            items::translate_hashed_slot_o2n_with_cache(&mut r, &mut w, from, &conn.hashed_items)?;
        }
    }
    if from <= Version::V1_21_4 {
        items::translate_slot_to_hashed_26_4(&mut r, &mut w)?;
    } else {
        items::translate_hashed_slot_o2n_with_cache(&mut r, &mut w, from, &conn.hashed_items)?;
    }
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_resource_pack_response(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    if let Some(pack_info) = &conn.item_pack {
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
    Ok(pass_or_id_only(orig_id, target_id, payload))
}

fn translate_creative_slot(
    target_id: i32,
    payload: &[u8],
    from: Version,
    restore_pack_items: bool,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_i16(r.read_i16()?);
    items::translate_creative_slot_o2n_with_pack(&mut r, &mut w, from, restore_pack_items)?;
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

/// Resolves a game rule identifier as vanilla's `Identifier.parse` reads it
/// (`minecraft:` and empty namespace `:` both resolve to `minecraft`), returning its
/// 26.4.1 `minecraft:game_rule` registry ID.
fn game_rule_id_26_4_1(key: &str) -> Option<i32> {
    let bare = match key.split_once(':') {
        Some(("", path)) | Some(("minecraft", path)) => path,
        Some(_) => return None,
        None => key,
    };
    GAME_RULES_26_4_1
        .iter()
        .position(|&rule| rule == bare)
        .map(|id| id as i32)
}

/// Checks whether a serverbound `CUSTOM_PAYLOAD` packet carries a `minecraft:mod_list`
/// payload whose mod or property identifier exceeds 26.4.1's tighter UTF-16 length caps
/// (256 for mod identifiers, 64 for property identifiers).
///
/// Returns `true` only when the payload is a well-formed `mod_list` with an overlong
/// identifier that would cause a 26.4.1 server to reject the packet and close the
/// connection. Other channels and malformed payloads return `false` so they pass untouched.
pub(crate) fn mod_list_exceeds_26_4_1_caps(payload: &[u8]) -> bool {
    let mut r = BufReader::new(payload);
    let Ok(channel) = r.read_string() else {
        return false;
    };
    if !matches!(
        channel.as_str(),
        "minecraft:mod_list" | "mod_list" | ":mod_list"
    ) {
        return false;
    }
    let Ok(mods) = r.read_varint_len("mod_list_mods") else {
        return false;
    };
    if mods > MAX_MOD_LIST_MODS {
        return false;
    }
    for _ in 0..mods {
        let Ok(mod_id) = r.read_string() else {
            return false;
        };
        if mod_id.encode_utf16().count() > MAX_MOD_ID_UTF16 {
            return true;
        }
        let Ok(props) = r.read_varint_len("mod_list_props") else {
            return false;
        };
        if props > MAX_MOD_LIST_PROPS {
            return false;
        }
        for _ in 0..props {
            let Ok(prop_id) = r.read_string() else {
                return false;
            };
            if prop_id.encode_utf16().count() > MAX_MOD_PROP_ID_UTF16 {
                return true;
            }
            let Ok(prop_val) = r.read_string() else {
                return false;
            };
            if prop_val.encode_utf16().count() > MAX_MOD_PROP_VAL_UTF16 {
                return false;
            }
        }
    }
    false
}

fn is_valid_set_game_rule_26_4_1(payload: &[u8]) -> bool {
    let mut r = BufReader::new(payload);
    let Ok(count) = r.read_varint_len("set_game_rule_26_4_1") else {
        return false;
    };
    if count == 0 || count > MAX_GAME_RULE_ENTRIES || count > r.remaining() / 2 {
        return false;
    }
    for _ in 0..count {
        let Ok(id) = r.read_varint() else {
            return false;
        };
        if !(0..GAME_RULES_26_4_1.len() as i32).contains(&id) {
            return false;
        }
        let Ok(val) = r.read_string() else {
            return false;
        };
        if val.encode_utf16().count() > MAX_GAME_RULE_VALUE_UTF16 {
            return false;
        }
    }
    r.remaining() == 0
}

fn looks_like_set_game_rule_26_4(payload: &[u8]) -> bool {
    let mut r = BufReader::new(payload);
    let Ok(count) = r.read_varint_len("set_game_rule_26_4") else {
        return false;
    };
    if count == 0 || count > r.remaining() / 2 {
        return false;
    }
    for _ in 0..count {
        let Ok(key) = r.read_string() else {
            return false;
        };
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'/' | b'-'))
        {
            return false;
        }
        if r.read_string().is_err() {
            return false;
        }
    }
    r.remaining() == 0
}

fn translate_set_game_rule(target_id: i32, payload: &[u8]) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let count = r.read_varint_len("set_game_rule")?;
    // Each entry is two length-prefixed strings (at least 2 bytes per entry).
    if count > r.remaining() / 2 {
        return Err(CodecError::UnexpectedEof);
    }
    let mut kept: Vec<(i32, String)> = Vec::with_capacity(count.min(MAX_GAME_RULE_ENTRIES));
    for _ in 0..count {
        let key = r.read_string()?;
        let value = r.read_string()?;
        let Some(id) = game_rule_id_26_4_1(&key) else {
            continue;
        };
        if value.encode_utf16().count() > MAX_GAME_RULE_VALUE_UTF16 {
            continue;
        }
        kept.push((id, value));
    }
    if kept.is_empty() {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    if kept.len() > MAX_GAME_RULE_ENTRIES {
        // Only 59 vanilla game rules exist; deduplicate last-write-wins so the packet fits
        // within 26.4.1's 256-entry limit without requiring multi-packet inbound emission.
        let mut latest: [Option<String>; GAME_RULES_26_4_1.len()] = std::array::from_fn(|_| None);
        for (id, value) in kept.drain(..) {
            if let Some(slot) = usize::try_from(id).ok().and_then(|idx| latest.get_mut(idx)) {
                *slot = Some(value);
            }
        }
        for (idx, value) in latest.into_iter().enumerate() {
            if let Some(val) = value {
                kept.push((idx as i32, val));
            }
        }
    }
    let mut w = BufWriter::with_capacity(payload.len().min(4096) + 5);
    w.write_varint(kept.len() as i32);
    for (id, value) in &kept {
        w.write_varint(*id);
        w.write_string(value);
    }
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}

fn translate_debug_subscription(
    orig_id: i32,
    target_id: i32,
    payload: &[u8],
    from: Version,
) -> Result<PacketAction, CodecError> {
    if from >= Version::V1_21_9 {
        return Ok(pass_or_id_only(orig_id, target_id, payload));
    }
    let mut r = BufReader::new(payload);
    let sample_type = r.read_varint()?;
    if sample_type != 0 {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    }
    let mut w = BufWriter::with_capacity(2);
    w.write_varint(1); // subscription count
    w.write_varint(0); // DEDICATED_SERVER_TICK_TIME
    Ok(PacketAction::Rewrite {
        packet_id: target_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    })
}
