use crate::chunks;
use crate::codec::{BufReader, BufWriter, CodecError, convert_bitset_26_3_to_legacy};
use crate::config;
use crate::diag::PacketState;
use crate::entities;
use crate::generated::ids::{arg_26_4, entity_26_4};
use crate::generated::packets::cb_play;
use crate::generated::tags::REMOVED_REGISTRIES;
use crate::items;
use crate::mappings;
use crate::nbt::{read_nameless, write_nameless};
use crate::pack::{self, ItemPackOptions};
use crate::particles;
use crate::state::{ConnState, PacketAction, Version};
use crate::text;

pub fn translate_clientbound(
    packet_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    // 26.4 and 26.4.1 share identical clientbound play packets and registries.
    if target >= Version::V26_4 {
        return Ok(PacketAction::Pass);
    }

    // Special packet whose target packet ID is `EXPLODE` rather than mapped `ADD_ENTITY_MOTION`
    if packet_id == cb_play::ADD_ENTITY_MOTION {
        return chunks::translate_add_entity_motion(payload, conn);
    }

    // `SWING_ANIMATION` remaps to `ANIMATE` for <= 26.2 (where raw `SWING_ANIMATION` slot is -1)
    if packet_id == cb_play::SWING_ANIMATION {
        let mapped = mappings::remap_cb_play(packet_id, target).unwrap_or(0);
        return entities::translate_swing_animation(mapped, payload, target);
    }

    // `ADD_ENTITY` for 1.21.4 experience orb still enters with ADD_ENTITY id
    let Some(mapped_id) = mappings::remap_cb_play(packet_id, target) else {
        return Ok(PacketAction::Cancel { extras: Vec::new() });
    };

    match packet_id {
        cb_play::ADD_ENTITY => entities::translate_add_entity(mapped_id, payload, conn),
        cb_play::REMOVE_ENTITIES => entities::translate_remove_entities(mapped_id, payload, conn),
        cb_play::SET_ENTITY_MOTION => {
            entities::translate_set_entity_motion(mapped_id, payload, conn)
        }
        cb_play::MOVE_ENTITY_POS => entities::translate_move_entity_pos(mapped_id, payload, target),
        cb_play::MOVE_ENTITY_POS_ROT => {
            entities::translate_move_entity_pos_rot(mapped_id, payload, target)
        }
        cb_play::MOVE_ENTITY_ROT => entities::translate_move_entity_rot(mapped_id, payload, target),
        cb_play::ENTITY_POSITION_SYNC => {
            entities::translate_entity_position_sync(mapped_id, payload, target)
        }
        cb_play::ANIMATE => entities::translate_animate(mapped_id, payload, target),
        cb_play::SET_EQUIPMENT => entities::translate_set_equipment(mapped_id, payload, conn),
        cb_play::SET_ENTITY_DATA => entities::translate_set_entity_data(mapped_id, payload, conn),
        cb_play::UPDATE_ATTRIBUTES => {
            entities::translate_update_attributes(mapped_id, payload, target)
        }
        cb_play::UPDATE_MOB_EFFECT => {
            entities::translate_update_mob_effect(mapped_id, payload, target)
        }
        cb_play::REMOVE_MOB_EFFECT => {
            entities::translate_remove_mob_effect(mapped_id, payload, target)
        }
        cb_play::LEVEL_CHUNK_WITH_LIGHT => {
            chunks::translate_level_chunk_with_light(mapped_id, payload, conn)
        }
        cb_play::CHUNKS_BIOMES => chunks::translate_chunks_biomes(mapped_id, payload, conn),
        cb_play::LIGHT_UPDATE => chunks::translate_light_update(mapped_id, payload, target),
        cb_play::BLOCK_UPDATE => chunks::translate_block_update(mapped_id, payload, target),
        cb_play::SECTION_BLOCKS_UPDATE => {
            chunks::translate_section_blocks_update(mapped_id, payload, target)
        }
        cb_play::BLOCK_EVENT => chunks::translate_block_event(mapped_id, payload, target),
        cb_play::BLOCK_ENTITY_DATA => {
            chunks::translate_block_entity_data(mapped_id, payload, target)
        }
        cb_play::LEVEL_EVENT => chunks::translate_level_event(mapped_id, payload, target),
        cb_play::EXPLODE => chunks::translate_explode(mapped_id, payload, target),
        cb_play::SOUND => chunks::translate_sound(mapped_id, payload, target, false),
        cb_play::SOUND_ENTITY => chunks::translate_sound(mapped_id, payload, target, true),
        cb_play::STOP_SOUND => chunks::translate_stop_sound(mapped_id, payload, target),
        cb_play::MAP_ITEM_DATA => chunks::translate_map_item_data(mapped_id, payload, target),
        cb_play::LEVEL_PARTICLES => {
            let mut r = BufReader::new(payload);
            let mut w = BufWriter::with_capacity(payload.len());
            particles::translate_level_particles_with_pack(
                &mut r,
                &mut w,
                target,
                conn.item_pack_options(),
            )?;
            Ok(PacketAction::Rewrite {
                packet_id: mapped_id,
                payload: w.into_vec(),
                extras: Vec::new(),
            })
        }
        cb_play::UPDATE_TAGS => config::translate_update_tags(mapped_id, payload, target),
        cb_play::TRANSFER => config::translate_transfer(mapped_id, payload),
        cb_play::LOGIN => translate_login(mapped_id, payload, conn),
        cb_play::RESPAWN => translate_respawn(mapped_id, payload, conn),
        cb_play::GAME_EVENT => translate_game_event(mapped_id, payload, conn),
        cb_play::PLAYER_ROTATION => translate_player_rotation(mapped_id, payload, conn),
        cb_play::SET_DEFAULT_SPAWN_POSITION => {
            translate_set_default_spawn_position(mapped_id, payload, target)
        }
        cb_play::SET_TIME => translate_set_time(mapped_id, payload, conn),
        cb_play::CHANGE_DIFFICULTY => translate_change_difficulty(mapped_id, payload, target),
        cb_play::INITIALIZE_BORDER => translate_initialize_border(mapped_id, payload, conn),
        cb_play::SET_BORDER_CENTER => translate_set_border_center(mapped_id, payload, conn),
        cb_play::SET_BORDER_LERP_SIZE => translate_set_border_lerp_size(mapped_id, payload, target),
        cb_play::COMMANDS => translate_commands(mapped_id, payload, target),
        cb_play::OPEN_SCREEN => translate_open_screen(mapped_id, payload, conn),
        cb_play::CONTAINER_CLOSE => translate_container_close(mapped_id, payload, conn),
        cb_play::CONTAINER_SET_DATA => translate_container_set_data(mapped_id, payload, conn),
        cb_play::CONTAINER_SET_CONTENT => {
            translate_container_set_content(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::CONTAINER_SET_SLOT => {
            translate_container_set_slot(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::SET_CURSOR_ITEM => {
            translate_single_slot(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::SET_PLAYER_INVENTORY => {
            translate_set_player_inventory(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::MERCHANT_OFFERS => {
            translate_merchant_offers(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::UPDATE_RECIPES => {
            translate_update_recipes(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::RECIPE_BOOK_ADD => {
            translate_recipe_book_add(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::PLACE_GHOST_RECIPE => {
            translate_place_ghost_recipe(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::UPDATE_ADVANCEMENTS => {
            translate_update_advancements(mapped_id, payload, target, conn.item_pack_options())
        }
        cb_play::AWARD_STATS => translate_award_stats(mapped_id, payload, target),
        cb_play::COOLDOWN => translate_cooldown(mapped_id, payload, target),
        cb_play::PLAYER_CHAT => translate_player_chat(mapped_id, payload, target),
        cb_play::SET_PLAYER_TEAM => translate_set_player_team(mapped_id, payload, target),
        cb_play::PLAYER_INFO_UPDATE => translate_player_info_update(mapped_id, payload, target),
        cb_play::BOSS_EVENT => translate_boss_event(mapped_id, payload, target),
        cb_play::SET_OBJECTIVE => translate_set_objective(mapped_id, payload, target),
        cb_play::SET_SCORE => translate_set_score(mapped_id, payload, target),
        cb_play::COMMAND_SUGGESTIONS => translate_command_suggestions(mapped_id, payload, target),
        cb_play::DISCONNECT => rewrite_single_text(packet_id, mapped_id, payload, target),
        cb_play::SET_ACTION_BAR_TEXT => rewrite_single_text(packet_id, mapped_id, payload, target),
        cb_play::SET_TITLE_TEXT => rewrite_single_text(packet_id, mapped_id, payload, target),
        cb_play::SET_SUBTITLE_TEXT => rewrite_single_text(packet_id, mapped_id, payload, target),
        cb_play::SYSTEM_CHAT => translate_system_chat(mapped_id, payload, target),
        cb_play::DISGUISED_CHAT => translate_disguised_chat(mapped_id, payload, target),
        cb_play::PLAYER_COMBAT_KILL => translate_combat_kill(mapped_id, payload, target),
        cb_play::TAB_LIST => translate_tab_list(mapped_id, payload, target),
        cb_play::SERVER_DATA => translate_server_data(mapped_id, payload, target),
        _ => Ok(pass_or_id_only(packet_id, mapped_id, payload)),
    }
}

fn pass_or_id_only(host_id: i32, mapped_id: i32, payload: &[u8]) -> PacketAction {
    if mapped_id == host_id {
        PacketAction::Pass
    } else {
        PacketAction::Rewrite {
            packet_id: mapped_id,
            payload: payload.to_vec(),
            extras: Vec::new(),
        }
    }
}

fn rewrite_bytes(mapped_id: i32, w: BufWriter) -> PacketAction {
    PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras: Vec::new(),
    }
}

fn translate_spawn_data(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    conn: &mut ConnState,
) -> Result<u8, CodecError> {
    let target = conn.version;
    let dim_type = r.read_varint()?;
    let dim_name = r.read_string()?;
    let game_mode_var = r.read_varint()?;
    let prev_opt_var = r.read_varint()?;
    let is_flat = r.read_bool()?;

    conn.set_dimension_by_id(dim_type);
    let gm = game_mode_var.max(0) as u8;
    let prev_i8 = if prev_opt_var <= 0 {
        -1i8
    } else {
        (prev_opt_var - 1) as i8
    };

    w.write_varint(dim_type);
    w.write_string(&dim_name);
    if target <= Version::V26_3 {
        w.write_i64(0); // hashed_seed
    }
    if target >= Version::V26_3 {
        w.write_varint(game_mode_var);
        w.write_varint(prev_opt_var);
    } else {
        w.write_u8(gm);
        w.write_i8(prev_i8);
    }
    if target <= Version::V26_3 {
        w.write_bool(false); // is_debug
    }
    w.write_bool(is_flat);

    // death_location: Option<(String, BlockPos)>
    let has_death = r.read_bool()?;
    w.write_bool(has_death);
    if has_death {
        w.write_string(&r.read_string()?);
        w.write_i64(r.read_i64()?);
    }

    w.write_varint(r.read_varint()?); // portal_cooldown
    w.write_varint(r.read_varint()?); // sealevel
    Ok(gm)
}

fn translate_login(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len() + 16);

    let entity_id = r.read_i32()?;
    conn.client_entity_id = entity_id;
    conn.entity_types.clear();
    conn.saddled_entities.clear();
    conn.entity_types.insert(entity_id, entity_26_4::PLAYER);
    w.write_i32(entity_id);
    w.write_bool(r.read_bool()?); // is_hardcore

    let dim_count = r.read_varint_len("login_dims")?;
    w.write_varint(dim_count as i32);
    for _ in 0..dim_count {
        w.write_string(&r.read_string()?);
    }

    w.write_varint(r.read_varint()?); // max_players
    w.write_varint(r.read_varint()?); // view_distance
    w.write_varint(r.read_varint()?); // simulation_distance
    w.write_bool(r.read_bool()?); // reduced_debug_info
    w.write_bool(r.read_bool()?); // enable_respawn_screen
    w.write_bool(r.read_bool()?); // limited_crafting

    let gm = translate_spawn_data(&mut r, &mut w, conn)?;
    conn.gamemode = gm;

    let online_mode = r.read_bool()?;
    if target >= Version::V26_2 {
        w.write_bool(online_mode);
    }
    w.write_bool(r.read_bool()?); // enforce_secure_chat

    let mut extras = Vec::new();
    if let Some(pack_info) = &conn.item_pack
        && let Some(push_pkt) =
            pack::build_resource_pack_push_extra(target, PacketState::Play, pack_info)
    {
        extras.push(push_pkt);
    }

    Ok(PacketAction::Rewrite {
        packet_id: mapped_id,
        payload: w.into_vec(),
        extras,
    })
}

fn translate_respawn(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len() + 16);
    let gm = translate_spawn_data(&mut r, &mut w, conn)?;
    conn.gamemode = gm;
    conn.entity_types.clear();
    conn.saddled_entities.clear();
    if conn.client_entity_id >= 0 {
        conn.entity_types
            .insert(conn.client_entity_id, entity_26_4::PLAYER);
    }
    w.write_u8(r.read_u8()?); // data_kept
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_game_event(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let event = r.read_u8()?;
    let value = r.read_f32()?;
    if event == 3 {
        conn.gamemode = (value + 0.5).floor().clamp(0.0, 255.0) as u8;
    }
    Ok(pass_or_id_only(cb_play::GAME_EVENT, mapped_id, payload))
}

fn translate_player_rotation(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let yaw = r.read_f32()?;
    let rel_yaw = r.read_bool()?;
    let pitch = r.read_f32()?;
    let rel_pitch = r.read_bool()?;

    let final_yaw = if rel_yaw { conn.last_yaw + yaw } else { yaw };
    let final_pitch = if rel_pitch {
        conn.last_pitch + pitch
    } else {
        pitch
    };
    conn.last_yaw = final_yaw;
    conn.last_pitch = final_pitch;

    if conn.version >= Version::V1_21_9 {
        return Ok(pass_or_id_only(
            cb_play::PLAYER_ROTATION,
            mapped_id,
            payload,
        ));
    }

    let mut w = BufWriter::with_capacity(8);
    w.write_f32(final_yaw);
    w.write_f32(final_pitch);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_default_spawn_position(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V1_21_9 {
        return Ok(pass_or_id_only(
            cb_play::SET_DEFAULT_SPAWN_POSITION,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let _dim = r.read_string()?;
    let pos = r.read_i64()?;
    let yaw = r.read_f32()?;
    let _pitch = r.read_f32()?;

    let mut w = BufWriter::with_capacity(12);
    w.write_i64(pos);
    w.write_f32(yaw);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_time(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let game_time = r.read_i64()?;
    let count = r.read_varint_len("clock_updates")?;
    let mut found_overworld: Option<(i64, bool)> = None;
    for _ in 0..count {
        let clock_id = r.read_varint()?;
        let total_ticks = r.read_varlong()?;
        let _partial_tick = r.read_f32()?;
        let rate = r.read_f32()?;
        if clock_id == 0 {
            found_overworld = Some((total_ticks, rate != 0.0));
        }
    }

    if let Some((day, adv)) = found_overworld {
        conn.day_time = day;
        conn.advance_time = adv;
    } else if conn.advance_time {
        let elapsed = game_time.saturating_sub(conn.game_time);
        conn.day_time = conn.day_time.saturating_add(elapsed);
    }
    conn.game_time = game_time;

    if target >= Version::V26_1 {
        return Ok(pass_or_id_only(cb_play::SET_TIME, mapped_id, payload));
    }

    let mut w = BufWriter::with_capacity(17);
    w.write_i64(conn.game_time);
    w.write_i64(conn.day_time);
    w.write_bool(conn.advance_time);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_change_difficulty(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V1_21_6 {
        return Ok(pass_or_id_only(
            cb_play::CHANGE_DIFFICULTY,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let diff = r.read_varint()?;
    let locked = r.read_bool()?;
    let mut w = BufWriter::with_capacity(2);
    w.write_u8(diff.clamp(0, 255) as u8);
    w.write_bool(locked);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_initialize_border(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    if target >= Version::V1_21_11 {
        return Ok(pass_or_id_only(
            cb_play::INITIALIZE_BORDER,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let scale = if target <= Version::V1_21_7 {
        conn.current_dim_coord_scale
    } else {
        1.0
    };
    let x = r.read_f64()? * scale;
    let z = r.read_f64()? * scale;
    let old_size = r.read_f64()?;
    let new_size = r.read_f64()?;
    let speed = r.read_varlong()?;
    let out_speed = if target <= Version::V1_21_9 {
        speed.saturating_mul(50)
    } else {
        speed
    };

    let mut w = BufWriter::with_capacity(payload.len() + 8);
    w.write_f64(x);
    w.write_f64(z);
    w.write_f64(old_size);
    w.write_f64(new_size);
    w.write_varlong(out_speed);
    w.write_bytes(r.read_remaining());
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_border_center(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    if conn.version >= Version::V1_21_9 {
        return Ok(pass_or_id_only(
            cb_play::SET_BORDER_CENTER,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let x = r.read_f64()? * conn.current_dim_coord_scale;
    let z = r.read_f64()? * conn.current_dim_coord_scale;
    let mut w = BufWriter::with_capacity(16);
    w.write_f64(x);
    w.write_f64(z);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_border_lerp_size(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target >= Version::V1_21_11 {
        return Ok(pass_or_id_only(
            cb_play::SET_BORDER_LERP_SIZE,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let old_size = r.read_f64()?;
    let new_size = r.read_f64()?;
    let speed = r.read_varlong()?.saturating_mul(50);
    let mut w = BufWriter::with_capacity(24);
    w.write_f64(old_size);
    w.write_f64(new_size);
    w.write_varlong(speed);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_commands(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let node_count = r.read_varint_len("commands_nodes")?;
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(node_count as i32);

    let removed_regs = REMOVED_REGISTRIES[target.index()];

    for _ in 0..node_count {
        let mut flags = r.read_u8()?;
        if target <= Version::V1_21_5 {
            flags &= !0x20;
        }
        w.write_u8(flags);

        let child_count = r.read_varint_len("command_children")?;
        w.write_varint(child_count as i32);
        for _ in 0..child_count {
            w.write_varint(r.read_varint()?);
        }

        if (flags & 0x08) != 0 {
            w.write_varint(r.read_varint()?); // redirect_node
        }

        let node_type = flags & 0x03;
        if node_type == 1 || node_type == 2 {
            w.write_string(&r.read_string()?);
        }

        if node_type == 2 {
            let parser_id = r.read_varint()?;
            translate_command_parser(&mut r, &mut w, parser_id, target, removed_regs)?;
        }

        if (flags & 0x10) != 0 {
            let sugg_id = r.read_varint()?;
            if sugg_id == 4 {
                let lit_len = r.read_varint_len("command_literal_suggestions")?;
                for _ in 0..lit_len {
                    let _ = r.read_string()?;
                }
            }
            let sugg_key = match sugg_id {
                1 => "minecraft:available_sounds",
                2 => "minecraft:summonable_entities",
                3 if target >= Version::V26_3 => "minecraft:post_effects",
                _ => "minecraft:ask_server",
            };
            w.write_string(sugg_key);
        }
    }

    w.write_varint(r.read_varint()?); // root_node_index
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_command_parser(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    parser_id: i32,
    target: Version,
    removed_regs: &[&str],
) -> Result<(), CodecError> {
    let mut mapped_id = mappings::remap_argument_type(parser_id, target);
    if mapped_id < 0 {
        mapped_id = 5; // brigadier:string fallback
    }

    match parser_id {
        arg_26_4::FLOAT => {
            w.write_varint(mapped_id);
            let pflags = r.read_u8()?;
            w.write_u8(pflags);
            if (pflags & 0x01) != 0 {
                w.write_f32(r.read_f32()?);
            }
            if (pflags & 0x02) != 0 {
                w.write_f32(r.read_f32()?);
            }
        }
        arg_26_4::DOUBLE => {
            w.write_varint(mapped_id);
            let pflags = r.read_u8()?;
            w.write_u8(pflags);
            if (pflags & 0x01) != 0 {
                w.write_f64(r.read_f64()?);
            }
            if (pflags & 0x02) != 0 {
                w.write_f64(r.read_f64()?);
            }
        }
        arg_26_4::INTEGER => {
            w.write_varint(mapped_id);
            let pflags = r.read_u8()?;
            w.write_u8(pflags);
            if (pflags & 0x01) != 0 {
                w.write_i32(r.read_i32()?);
            }
            if (pflags & 0x02) != 0 {
                w.write_i32(r.read_i32()?);
            }
        }
        arg_26_4::LONG => {
            w.write_varint(mapped_id);
            let pflags = r.read_u8()?;
            w.write_u8(pflags);
            if (pflags & 0x01) != 0 {
                w.write_i64(r.read_i64()?);
            }
            if (pflags & 0x02) != 0 {
                w.write_i64(r.read_i64()?);
            }
        }
        arg_26_4::TIME => {
            let pflags = r.read_u8()?;
            let min = if (pflags & 0x01) != 0 {
                r.read_i32()?
            } else {
                i32::MIN
            };
            if (pflags & 0x02) != 0 {
                let _max = r.read_i32()?;
            }
            w.write_varint(mapped_id);
            w.write_i32(min);
        }
        arg_26_4::ENTITY | arg_26_4::SCORE_HOLDER => {
            w.write_varint(mapped_id);
            w.write_u8(r.read_u8()?);
        }
        arg_26_4::VEC2 | arg_26_4::VEC3 => {
            let _center_correct = r.read_bool()?;
            w.write_varint(mapped_id);
        }
        arg_26_4::PATTERN => {
            let _pat = r.read_string()?;
            let _err_msg = read_nameless(r)?;
            w.write_varint(5); // brigadier:string
            w.write_varint(1); // QuotablePhrase
        }
        arg_26_4::WORD => {
            w.write_varint(5);
            w.write_varint(0);
        }
        arg_26_4::QUOTED_STRING => {
            w.write_varint(5);
            w.write_varint(1);
        }
        arg_26_4::GREEDY_STRING => {
            w.write_varint(5);
            w.write_varint(2);
        }
        arg_26_4::RESOURCE | arg_26_4::RESOURCE_OR_TAG | arg_26_4::RESOURCE_SELECTOR => {
            let reg = r.read_string()?;
            let bare = reg.strip_prefix("minecraft:").unwrap_or(&reg);
            if parser_id == arg_26_4::RESOURCE
                && target <= Version::V1_21_4
                && bare == "test_instance"
            {
                w.write_varint(mapped_id);
                w.write_string("minecraft:item");
            } else if removed_regs.contains(&bare) || mapped_id == 5 {
                w.write_varint(5);
                w.write_varint(1);
            } else {
                w.write_varint(mapped_id);
                w.write_string(&reg);
            }
        }
        arg_26_4::LOOT_TABLE | arg_26_4::LOOT_PREDICATE | arg_26_4::LOOT_MODIFIER => {
            let _context_key_set = r.read_varint()?;
            w.write_varint(mapped_id);
        }
        arg_26_4::CONTEXT_FLOAT_PROVIDER
        | arg_26_4::CONTEXT_INT_PROVIDER
        | arg_26_4::SLOT_SOURCE => {
            let _context_key_set = r.read_varint()?;
            w.write_varint(mapped_id);
            if mapped_id == 5 {
                w.write_varint(1);
            }
        }
        arg_26_4::FEATURE | arg_26_4::SWING_ANIMATION => {
            w.write_varint(mapped_id);
            if mapped_id == 5 {
                w.write_varint(1);
            }
        }
        arg_26_4::HEX_COLOR | arg_26_4::DIALOG => {
            w.write_varint(mapped_id);
            if mapped_id == 5 {
                w.write_varint(0);
            }
        }
        _ => {
            w.write_varint(mapped_id);
            if mapped_id == 5 {
                w.write_varint(1);
            }
        }
    }
    Ok(())
}

fn translate_open_screen(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let target = conn.version;
    let mut r = BufReader::new(payload);
    let container_id = r.read_varint()?;
    let menu_type = r.read_varint()?;
    conn.open_window_types.insert(container_id, menu_type);

    let mapped_menu = mappings::remap_menu(menu_type, target);
    let safe_menu = if mapped_menu >= 0 { mapped_menu } else { 2 };

    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(container_id);
    w.write_varint(safe_menu);
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_container_close(
    mapped_id: i32,
    payload: &[u8],
    conn: &mut ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let container_id = r.read_varint()?;
    conn.open_window_types.remove(&container_id);
    Ok(pass_or_id_only(
        cb_play::CONTAINER_CLOSE,
        mapped_id,
        payload,
    ))
}

fn translate_container_set_data(
    mapped_id: i32,
    payload: &[u8],
    conn: &ConnState,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let container_id = r.read_varint()?;
    let prop = r.read_i16()?;
    if let Some(&menu_type) = conn.open_window_types.get(&container_id) {
        // 26.4 jukebox menu type ID = 8 (remapped to chest; property updates invalid)
        if menu_type == 8 {
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        }
        // <= 26.2 brewing stand (26.3 ID = 11): drop properties >= 2 (total brew time / fuel)
        if conn.version <= Version::V26_2
            && mappings::remap_menu(menu_type, Version::V26_3) == 11
            && prop >= 2
        {
            return Ok(PacketAction::Cancel { extras: Vec::new() });
        }
    }
    Ok(pass_or_id_only(
        cb_play::CONTAINER_SET_DATA,
        mapped_id,
        payload,
    ))
}

fn translate_container_set_content(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?); // window_id
    w.write_varint(r.read_varint()?); // state_id
    let count = r.read_varint_len("container_slots")?;
    w.write_varint(count as i32);
    for _ in 0..count {
        items::translate_slot_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
    }
    items::translate_slot_n2o_with_pack(&mut r, &mut w, target, pack_opts)?; // carried_item
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_container_set_slot(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?); // window_id
    w.write_varint(r.read_varint()?); // state_id
    w.write_i16(r.read_i16()?); // slot
    items::translate_slot_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_single_slot(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    items::translate_slot_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_player_inventory(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?); // slot
    items::translate_slot_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_merchant_offers(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?); // window_id
    let count = r.read_varint_len("merchant_offers")?;
    w.write_varint(count as i32);
    for _ in 0..count {
        items::translate_item_cost_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
        items::translate_slot_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
        let has_b = r.read_bool()?;
        w.write_bool(has_b);
        if has_b {
            items::translate_item_cost_n2o_with_pack(&mut r, &mut w, target, pack_opts)?;
        }
        w.write_bool(r.read_bool()?); // out_of_stock
        w.write_i32(r.read_i32()?); // uses
        w.write_i32(r.read_i32()?); // max_uses
        w.write_i32(r.read_i32()?); // xp
        w.write_i32(r.read_i32()?); // special_price
        w.write_f32(r.read_f32()?); // price_multiplier
        w.write_i32(r.read_i32()?); // demand
    }
    w.write_bytes(r.read_remaining());
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_item_holderset(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    let raw = r.read_varint()?;
    if raw == 0 {
        w.write_varint(0);
        w.write_string(&r.read_string()?);
        return Ok(());
    }
    if raw < 0 {
        return Err(CodecError::NegativeLength("item_holderset"));
    }
    let count = (raw - 1) as usize;
    let mut ids = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let id = r.read_varint()?;
        let mapped = mappings::remap_item_n2o(id, target);
        if mapped >= 0 {
            ids.push(mapped);
        }
    }
    if ids.is_empty() && count > 0 {
        ids.push(1); // non-empty fallback (stone)
    }
    w.write_varint((ids.len() + 1) as i32);
    for id in ids {
        w.write_varint(id);
    }
    Ok(())
}

fn skip_slot_display(r: &mut BufReader<'_>, target: Version) -> Result<(), CodecError> {
    let mut sink = BufWriter::new();
    translate_slot_display(r, &mut sink, target, ItemPackOptions::DISABLED)
}

fn translate_slot_display(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    // 26.4 slot_display IDs:
    // 0: empty, 1: any_fuel, 2: with_any_potion, 3: only_with_component, 4: item,
    // 5: item_stack, 6: tag, 7: dyed, 8: smithing_trim, 9: with_remainder, 10: composite
    let sd_type = r.read_varint()?;
    let mapped = mappings::remap_slot_display(sd_type, target);
    if mapped < 0 {
        w.write_varint(0); // empty fallback
        match sd_type {
            2 => skip_slot_display(r, target)?,
            3 => {
                skip_slot_display(r, target)?;
                let _ = r.read_varint()?;
            }
            4 => {
                let _ = r.read_varint()?;
            }
            5 => {
                let mut sink = BufWriter::new();
                items::translate_item_template_n2o(r, &mut sink, target)?;
            }
            6 => {
                let raw = r.read_varint()?;
                if raw == 0 {
                    let _ = r.read_string()?;
                } else {
                    for _ in 0..(raw - 1).max(0) {
                        let _ = r.read_varint()?;
                    }
                }
            }
            7 => {
                skip_slot_display(r, target)?;
                skip_slot_display(r, target)?;
            }
            8 => {
                skip_slot_display(r, target)?;
                skip_slot_display(r, target)?;
                let _ = r.read_varint()?;
            }
            9 => {
                skip_slot_display(r, target)?;
                skip_slot_display(r, target)?;
            }
            10 => {
                let len = r.read_varint_len("sd_composite_skip")?;
                for _ in 0..len {
                    skip_slot_display(r, target)?;
                }
            }
            _ => {}
        }
        return Ok(());
    }

    match sd_type {
        0 | 1 => {
            w.write_varint(mapped);
        }
        2 => {
            w.write_varint(mapped);
            translate_slot_display(r, w, target, pack_opts)?;
        }
        3 => {
            w.write_varint(mapped);
            translate_slot_display(r, w, target, pack_opts)?;
            let cid = r.read_varint()?;
            let mapped_cid = mappings::remap_data_component_n2o(cid, target);
            w.write_varint(if mapped_cid >= 0 { mapped_cid } else { 0 });
        }
        4 => {
            w.write_varint(mapped);
            let item_id = r.read_varint()?;
            let mapped_item = mappings::remap_item_n2o(item_id, target);
            w.write_varint(if mapped_item >= 0 { mapped_item } else { 1 });
        }
        5 => {
            w.write_varint(mapped);
            items::translate_item_template_n2o_with_pack(r, w, target, pack_opts)?;
        }
        6 => {
            let raw = r.read_varint()?;
            if target >= Version::V26_3 {
                w.write_varint(mapped);
                if raw == 0 {
                    w.write_varint(0);
                    w.write_string(&r.read_string()?);
                } else {
                    let count = (raw - 1).max(0) as usize;
                    let mut ids = Vec::with_capacity(count);
                    for _ in 0..count {
                        let m = mappings::remap_item_n2o(r.read_varint()?, target);
                        if m >= 0 {
                            ids.push(m);
                        }
                    }
                    if ids.is_empty() && count > 0 {
                        ids.push(1);
                    }
                    w.write_varint((ids.len() + 1) as i32);
                    for id in ids {
                        w.write_varint(id);
                    }
                }
            } else if raw == 0 {
                w.write_varint(mapped);
                w.write_string(&r.read_string()?);
            } else {
                // <= 26.2 `tag` display only supports a tag string -> convert list to `composite` of `item`
                let composite_id = mappings::remap_slot_display(10, target).max(0);
                let item_sd_id = mappings::remap_slot_display(4, target).max(0);
                let count = (raw - 1).max(0) as usize;
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    let m = mappings::remap_item_n2o(r.read_varint()?, target);
                    if m >= 0 {
                        ids.push(m);
                    }
                }
                w.write_varint(composite_id);
                w.write_varint(ids.len() as i32);
                for id in ids {
                    w.write_varint(item_sd_id);
                    w.write_varint(id);
                }
            }
        }
        7 | 9 => {
            w.write_varint(mapped);
            translate_slot_display(r, w, target, pack_opts)?;
            translate_slot_display(r, w, target, pack_opts)?;
        }
        8 => {
            w.write_varint(mapped);
            translate_slot_display(r, w, target, pack_opts)?; // base
            translate_slot_display(r, w, target, pack_opts)?; // material
            // Pattern: 26.4 -> 1.21.5 expects Holder<TrimPattern>; 1.21.4 expects SlotDisplay(0)
            let raw_pat = r.read_varint()?;
            if target <= Version::V1_21_4 {
                if raw_pat == 0 {
                    let _ = r.read_string()?;
                    let mut dummy = BufWriter::new();
                    items::translate_slot_n2o(r, &mut dummy, target)?;
                    let _ = read_nameless(r)?;
                    let _ = r.read_bool()?;
                }
                w.write_varint(0); // empty SlotDisplay
            } else {
                w.write_varint(raw_pat);
                if raw_pat == 0 {
                    w.write_string(&r.read_string()?);
                    let item_id = r.read_varint()?;
                    let mapped_item = mappings::remap_item_n2o(item_id, target);
                    w.write_varint(if mapped_item >= 0 { mapped_item } else { 1 });
                    text::rewrite_text_component_wire(r, w, target)?;
                    w.write_bool(r.read_bool()?);
                }
            }
        }
        10 => {
            w.write_varint(mapped);
            let len = r.read_varint_len("sd_composite")?;
            w.write_varint(len as i32);
            for _ in 0..len {
                translate_slot_display(r, w, target, pack_opts)?;
            }
        }
        _ => {
            w.write_varint(mapped);
        }
    }
    Ok(())
}

fn translate_recipe_display(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<(), CodecError> {
    let ty = r.read_varint()?;
    w.write_varint(ty);
    match ty {
        0 => {
            let count = r.read_varint_len("recipe_shapeless_ings")?;
            w.write_varint(count as i32);
            for _ in 0..count {
                translate_slot_display(r, w, target, pack_opts)?;
            }
            translate_slot_display(r, w, target, pack_opts)?; // result
            translate_slot_display(r, w, target, pack_opts)?; // station
        }
        1 => {
            w.write_varint(r.read_varint()?); // width
            w.write_varint(r.read_varint()?); // height
            let count = r.read_varint_len("recipe_shaped_ings")?;
            w.write_varint(count as i32);
            for _ in 0..count {
                translate_slot_display(r, w, target, pack_opts)?;
            }
            translate_slot_display(r, w, target, pack_opts)?; // result
            translate_slot_display(r, w, target, pack_opts)?; // station
        }
        2 => {
            translate_slot_display(r, w, target, pack_opts)?; // ingredient
            translate_slot_display(r, w, target, pack_opts)?; // fuel
            translate_slot_display(r, w, target, pack_opts)?; // result
            translate_slot_display(r, w, target, pack_opts)?; // station
            w.write_varint(r.read_varint()?); // duration
            w.write_f32(r.read_f32()?); // experience
        }
        3 => {
            translate_slot_display(r, w, target, pack_opts)?; // input
            translate_slot_display(r, w, target, pack_opts)?; // result
            translate_slot_display(r, w, target, pack_opts)?; // station
        }
        4 => {
            for _ in 0..5 {
                translate_slot_display(r, w, target, pack_opts)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn translate_update_recipes(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());

    let prop_count = r.read_varint_len("recipe_props")?;
    w.write_varint(prop_count as i32);
    for _ in 0..prop_count {
        w.write_string(&r.read_string()?);
        let item_count = r.read_varint_len("recipe_prop_items")?;
        let mut items = Vec::with_capacity(item_count);
        for _ in 0..item_count {
            let m = mappings::remap_item_n2o(r.read_varint()?, target);
            if m >= 0 {
                items.push(m);
            }
        }
        w.write_varint(items.len() as i32);
        for id in items {
            w.write_varint(id);
        }
    }

    let sc_count = r.read_varint_len("stonecutter_recipes")?;
    w.write_varint(sc_count as i32);
    for _ in 0..sc_count {
        translate_item_holderset(&mut r, &mut w, target)?;
        translate_slot_display(&mut r, &mut w, target, pack_opts)?;
    }

    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_recipe_book_add(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());

    let count = r.read_varint_len("recipe_book_entries")?;
    w.write_varint(count as i32);
    for _ in 0..count {
        w.write_varint(r.read_varint()?); // display_id
        translate_recipe_display(&mut r, &mut w, target, pack_opts)?;
        w.write_varint(r.read_varint()?); // optional group_id
        w.write_varint(r.read_varint()?); // category
        let has_ings = r.read_bool()?;
        w.write_bool(has_ings);
        if has_ings {
            let ings_len = r.read_varint_len("recipe_book_ings")?;
            w.write_varint(ings_len as i32);
            for _ in 0..ings_len {
                translate_item_holderset(&mut r, &mut w, target)?;
            }
        }
        w.write_u8(r.read_u8()?); // flags
    }
    w.write_bytes(r.read_remaining()); // replace flag
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_place_ghost_recipe(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?); // container_id
    translate_recipe_display(&mut r, &mut w, target, pack_opts)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_update_advancements(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
    pack_opts: ItemPackOptions,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_bool(r.read_bool()?); // reset

    let adv_count = r.read_varint_len("adv_added")?;
    w.write_varint(adv_count as i32);
    for _ in 0..adv_count {
        w.write_string(&r.read_string()?); // id
        let has_parent = r.read_bool()?;
        w.write_bool(has_parent);
        if has_parent {
            w.write_string(&r.read_string()?);
        }

        let has_display = r.read_bool()?;
        let mut display_buf = BufWriter::new();
        let mut has_bg = false;
        if has_display {
            text::rewrite_text_component_wire(&mut r, &mut display_buf, target)?;
            text::rewrite_text_component_wire(&mut r, &mut display_buf, target)?;
            items::translate_item_template_n2o_with_pack(
                &mut r,
                &mut display_buf,
                target,
                pack_opts,
            )?;
            display_buf.write_varint(r.read_varint()?); // frame_type
            let flags = r.read_i32()?;
            display_buf.write_i32(flags);
            has_bg = (flags & 1) != 0;
            if has_bg {
                let bg = r.read_string()?;
                if target <= Version::V1_21_4 {
                    let (ns, path) = if let Some((n, p)) = bg.split_once(':') {
                        (n, p)
                    } else {
                        ("minecraft", bg.as_str())
                    };
                    display_buf.write_string(&format!("{ns}:textures/{path}.png"));
                } else {
                    display_buf.write_string(&bg);
                }
            }
        }
        let _ = has_bg;

        let mut body_buf = BufWriter::new();
        let req_count = r.read_varint_len("adv_reqs")?;
        body_buf.write_varint(req_count as i32);
        for _ in 0..req_count {
            let inner = r.read_varint_len("adv_req_inner")?;
            body_buf.write_varint(inner as i32);
            for _ in 0..inner {
                body_buf.write_string(&r.read_string()?);
            }
        }
        body_buf.write_bool(r.read_bool()?); // send_telemetry

        let x = r.read_f32()?;
        let y = r.read_f32()?;

        w.write_bool(has_display);
        if has_display {
            w.write_bytes(display_buf.as_slice());
            if target <= Version::V26_2 {
                w.write_f32(x);
                w.write_f32(y);
            }
        }
        w.write_bytes(body_buf.as_slice());
        if target >= Version::V26_3 {
            w.write_f32(x);
            w.write_f32(y);
        }
    }

    let rem_count = r.read_varint_len("adv_removed")?;
    w.write_varint(rem_count as i32);
    for _ in 0..rem_count {
        w.write_string(&r.read_string()?);
    }

    let prog_count = r.read_varint_len("adv_progress")?;
    w.write_varint(prog_count as i32);
    for _ in 0..prog_count {
        w.write_string(&r.read_string()?);
        let crit_count = r.read_varint_len("adv_criteria")?;
        w.write_varint(crit_count as i32);
        for _ in 0..crit_count {
            w.write_string(&r.read_string()?);
            let has_date = r.read_bool()?;
            w.write_bool(has_date);
            if has_date {
                w.write_i64(r.read_i64()?);
            }
        }
    }

    let show_advancements = if r.remaining() > 0 {
        r.read_bool()?
    } else {
        true
    };
    if target >= Version::V1_21_5 {
        w.write_bool(show_advancements);
    }

    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_award_stats(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let count = r.read_varint_len("award_stats")?;
    let mut out = Vec::with_capacity(count);

    for _ in 0..count {
        let cat = r.read_varint()?;
        let stat_id = r.read_varint()?;
        let val = r.read_varint()?;
        let mapped_stat = match cat {
            0 => mappings::remap_block(stat_id, target),
            1..=5 => mappings::remap_item_n2o(stat_id, target),
            6 | 7 => mappings::remap_entity(stat_id, target),
            8 => mappings::remap_statistic(stat_id, target),
            _ => stat_id,
        };
        if mapped_stat >= 0 {
            out.push((cat, mapped_stat, val));
        }
    }

    let mut w = BufWriter::with_capacity(out.len() * 6 + 4);
    w.write_varint(out.len() as i32);
    for (cat, stat_id, val) in out {
        w.write_varint(cat);
        w.write_varint(stat_id);
        w.write_varint(val);
    }
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_cooldown(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let group = r.read_string()?;
    let duration = r.read_varint()?;
    let mapped_group = mappings::remap_name("items", &group, target).unwrap_or(group);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_string(&mapped_group);
    w.write_varint(duration);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_player_chat(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());

    let global_idx = r.read_varint()?;
    if target >= Version::V1_21_5 {
        w.write_varint(global_idx);
    }

    w.write_bytes(&r.read_uuid()?);
    w.write_varint(r.read_varint()?); // sender index
    let has_sig = r.read_bool()?;
    w.write_bool(has_sig);
    if has_sig {
        w.write_bytes(r.read_bytes(256)?);
    }
    w.write_string(&r.read_string()?); // plain content
    w.write_i64(r.read_i64()?); // timestamp
    w.write_i64(r.read_i64()?); // salt

    let last_seen = r.read_varint_len("chat_last_seen")?;
    w.write_varint(last_seen as i32);
    for _ in 0..last_seen {
        let idx = r.read_varint()?;
        w.write_varint(idx);
        if idx == 0 {
            w.write_bytes(r.read_bytes(256)?);
        }
    }

    let has_unsigned = r.read_bool()?;
    w.write_bool(has_unsigned);
    if has_unsigned {
        text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    }

    let filter_type = r.read_varint()?;
    w.write_varint(filter_type);
    if filter_type == 2 {
        if target <= Version::V26_2 {
            convert_bitset_26_3_to_legacy(&mut r, &mut w)?;
        } else {
            w.write_byte_array(&r.read_byte_array()?);
        }
    }

    // ChatType Holder (VarInt raw: 0 = inline decoration, >0 = registry ID + 1)
    let chat_type_raw = r.read_varint()?;
    w.write_varint(chat_type_raw);
    if chat_type_raw == 0 {
        for _ in 0..2 {
            w.write_string(&r.read_string()?); // translation_key
            let param_len = r.read_varint_len("chat_params")?;
            w.write_varint(param_len as i32);
            for _ in 0..param_len {
                w.write_varint(r.read_varint()?);
            }
            let style = read_nameless(&mut r)?;
            write_nameless(&mut w, style.as_ref());
        }
    }

    text::rewrite_text_component_wire(&mut r, &mut w, target)?; // sender_name
    let has_target = r.read_bool()?;
    w.write_bool(has_target);
    if has_target {
        text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    }

    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_player_team(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());

    w.write_string(&r.read_string()?); // team_name
    let method = r.read_i8()?;
    w.write_i8(method);

    if method == 0 || method == 2 {
        let mut display_w = BufWriter::new();
        text::rewrite_text_component_wire(&mut r, &mut display_w, target)?;
        let mut prefix_w = BufWriter::new();
        text::rewrite_text_component_wire(&mut r, &mut prefix_w, target)?;
        let mut suffix_w = BufWriter::new();
        text::rewrite_text_component_wire(&mut r, &mut suffix_w, target)?;

        let vis = r.read_varint()?;
        let coll = r.read_varint()?;
        let has_color = r.read_bool()?;
        let color = if has_color {
            Some(r.read_varint()?)
        } else {
            None
        };
        let options = r.read_i8()?;

        if target >= Version::V26_2 {
            w.write_bytes(display_w.as_slice());
            w.write_bytes(prefix_w.as_slice());
            w.write_bytes(suffix_w.as_slice());
            w.write_varint(vis);
            w.write_varint(coll);
            w.write_bool(color.is_some());
            if let Some(c) = color {
                w.write_varint(c);
            }
            w.write_i8(options);
        } else {
            w.write_bytes(display_w.as_slice());
            w.write_i8(options);
            if target <= Version::V1_21_4 {
                let vis_str = match vis {
                    1 => "never",
                    2 => "hideForOtherTeams",
                    3 => "hideForOwnTeam",
                    _ => "always",
                };
                let coll_str = match coll {
                    1 => "never",
                    2 => "pushOtherTeams",
                    3 => "pushOwnTeam",
                    _ => "always",
                };
                w.write_string(vis_str);
                w.write_string(coll_str);
            } else {
                w.write_varint(vis);
                w.write_varint(coll);
            }
            w.write_varint(color.unwrap_or(15));
            w.write_bytes(prefix_w.as_slice());
            w.write_bytes(suffix_w.as_slice());
        }
    }

    w.write_bytes(r.read_remaining());
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_player_info_update(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 || payload.is_empty() {
        return Ok(pass_or_id_only(
            cb_play::PLAYER_INFO_UPDATE,
            mapped_id,
            payload,
        ));
    }
    let actions = payload[0];
    if (actions & 0x20) == 0 {
        return Ok(pass_or_id_only(
            cb_play::PLAYER_INFO_UPDATE,
            mapped_id,
            payload,
        ));
    }

    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_u8(r.read_u8()?); // actions
    let count = r.read_varint_len("player_info_count")?;
    w.write_varint(count as i32);

    for _ in 0..count {
        w.write_bytes(&r.read_uuid()?);
        if (actions & 0x01) != 0 {
            w.write_string(&r.read_string()?);
            let props = r.read_varint_len("pi_props")?;
            w.write_varint(props as i32);
            for _ in 0..props {
                w.write_string(&r.read_string()?);
                w.write_string(&r.read_string()?);
                let has_sig = r.read_bool()?;
                w.write_bool(has_sig);
                if has_sig {
                    w.write_string(&r.read_string()?);
                }
            }
        }
        if (actions & 0x02) != 0 {
            let has_chat = r.read_bool()?;
            w.write_bool(has_chat);
            if has_chat {
                w.write_bytes(&r.read_uuid()?);
                w.write_i64(r.read_i64()?);
                w.write_byte_array(&r.read_byte_array()?);
                w.write_byte_array(&r.read_byte_array()?);
            }
        }
        if (actions & 0x04) != 0 {
            w.write_varint(r.read_varint()?);
        }
        if (actions & 0x08) != 0 {
            w.write_bool(r.read_bool()?);
        }
        if (actions & 0x10) != 0 {
            w.write_varint(r.read_varint()?);
        }
        if (actions & 0x20) != 0 {
            let has_display = r.read_bool()?;
            w.write_bool(has_display);
            if has_display {
                text::rewrite_text_component_wire(&mut r, &mut w, target)?;
            }
        }
        if (actions & 0x40) != 0 {
            w.write_varint(r.read_varint()?);
        }
        if (actions & 0x80) != 0 {
            w.write_bool(r.read_bool()?);
        }
    }

    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_boss_event(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::BOSS_EVENT, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_bytes(&r.read_uuid()?);
    let action = r.read_varint()?;
    w.write_varint(action);
    if action == 0 || action == 3 {
        text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    }
    w.write_bytes(r.read_remaining());
    Ok(rewrite_bytes(mapped_id, w))
}

fn rewrite_number_format(
    r: &mut BufReader<'_>,
    w: &mut BufWriter,
    target: Version,
) -> Result<(), CodecError> {
    let has = r.read_bool()?;
    w.write_bool(has);
    if has {
        let fmt = r.read_varint()?;
        w.write_varint(fmt);
        if fmt == 1 {
            let style = read_nameless(r)?;
            write_nameless(w, style.as_ref());
        } else if fmt == 2 {
            text::rewrite_text_component_wire(r, w, target)?;
        }
    }
    Ok(())
}

fn translate_set_objective(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::SET_OBJECTIVE, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_string(&r.read_string()?);
    let mode = r.read_u8()?;
    w.write_u8(mode);
    if mode == 0 || mode == 2 {
        text::rewrite_text_component_wire(&mut r, &mut w, target)?;
        w.write_varint(r.read_varint()?);
        rewrite_number_format(&mut r, &mut w, target)?;
    }
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_set_score(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::SET_SCORE, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_string(&r.read_string()?);
    w.write_string(&r.read_string()?);
    w.write_varint(r.read_varint()?);
    let has_display = r.read_bool()?;
    w.write_bool(has_display);
    if has_display {
        text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    }
    rewrite_number_format(&mut r, &mut w, target)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_command_suggestions(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(
            cb_play::COMMAND_SUGGESTIONS,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?);
    w.write_varint(r.read_varint()?);
    w.write_varint(r.read_varint()?);
    let count = r.read_varint_len("cmd_sugg_matches")?;
    w.write_varint(count as i32);
    for _ in 0..count {
        w.write_string(&r.read_string()?);
        let has_tip = r.read_bool()?;
        w.write_bool(has_tip);
        if has_tip {
            text::rewrite_text_component_wire(&mut r, &mut w, target)?;
        }
    }
    Ok(rewrite_bytes(mapped_id, w))
}

fn rewrite_single_text(
    host_id: i32,
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(host_id, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    w.write_bytes(r.read_remaining());
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_system_chat(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::SYSTEM_CHAT, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    w.write_bool(r.read_bool()?);
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_disguised_chat(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::DISGUISED_CHAT, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    w.write_varint(r.read_varint()?);
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    let has_target = r.read_bool()?;
    w.write_bool(has_target);
    if has_target {
        text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    }
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_combat_kill(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(
            cb_play::PLAYER_COMBAT_KILL,
            mapped_id,
            payload,
        ));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    w.write_varint(r.read_varint()?);
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_tab_list(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::TAB_LIST, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    Ok(rewrite_bytes(mapped_id, w))
}

fn translate_server_data(
    mapped_id: i32,
    payload: &[u8],
    target: Version,
) -> Result<PacketAction, CodecError> {
    if target > Version::V1_21_9 {
        return Ok(pass_or_id_only(cb_play::SERVER_DATA, mapped_id, payload));
    }
    let mut r = BufReader::new(payload);
    let mut w = BufWriter::with_capacity(payload.len());
    text::rewrite_text_component_wire(&mut r, &mut w, target)?;
    w.write_bytes(r.read_remaining());
    Ok(rewrite_bytes(mapped_id, w))
}
