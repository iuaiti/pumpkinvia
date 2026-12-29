#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use pumpkinvia_core::codec::{
    BufReader, BufWriter, ceil_log2, convert_bitset_26_3_to_legacy, decode_block_pos,
    encode_block_pos, legacy_i16_to_vel, vel_to_legacy_i16,
};
use pumpkinvia_core::diag::{ANNOUNCE_FAULTS, MAX_DROPS, MAX_EVENTS, MAX_MESSAGE, clip_message};
use pumpkinvia_core::generated::ids::{
    BED_STATE_MIN_26_4, BLOCK_STATE_COUNTS, arg_26_4, comp_26_4, entity_26_4,
};
use pumpkinvia_core::generated::newer_items::NEWER_ITEMS;
use pumpkinvia_core::generated::packets::{cb_config, cb_play, sb_config, sb_play};
use pumpkinvia_core::items;
use pumpkinvia_core::mappings;
use pumpkinvia_core::nbt::{NbtTag, hash_ops_nbt, nbt_to_text_json, read_nameless, write_nameless};
use pumpkinvia_core::{
    ConnDiag, ConnRegistry, DEFAULT_CONFIG_TOML, FaultAnnouncement, PacketAction, PacketBound,
    PacketState, PrePlayState, ResourcePackConfig, Version, packet_name,
    translate_play_clientbound, translate_play_serverbound, translate_preplay_clientbound,
    translate_preplay_clientbound_tracked, translate_preplay_serverbound,
};

#[test]
fn version_protocols_and_packet_tables() {
    let expected = [
        (Version::V1_21_4, 769),
        (Version::V1_21_5, 770),
        (Version::V1_21_6, 771),
        (Version::V1_21_7, 772),
        (Version::V1_21_9, 773),
        (Version::V1_21_11, 774),
        (Version::V26_1, 775),
        (Version::V26_2, 776),
        (Version::V26_3, 777),
        (Version::V26_4, 778),
    ];
    for (v, proto) in expected {
        assert_eq!(v.protocol(), proto);
        assert_eq!(Version::from_protocol(proto), Some(v));
        assert!(mappings::remap_cb_play(cb_play::LOGIN, v).is_some());
        assert!(mappings::remap_sb_play(0, v).is_some());
        assert!(mappings::remap_cb_config(cb_config::REGISTRY_DATA, v).is_some());
        assert!(mappings::remap_sb_config(sb_config::FINISH_CONFIGURATION, v).is_some());
    }
    assert_eq!(Version::from_protocol(768), None);
    assert_eq!(Version::from_protocol(779), None);
}

#[test]
fn mappings_hop0_blockentities_geyser_and_fluid_expansion() {
    // Regression check: hop0_blockentities.bin must remap 26.4 test block entities (>= 45) out on 1.21.4
    assert!(mappings::remap_block_entity(0, Version::V1_21_4) >= 0);
    assert_eq!(mappings::remap_block_entity(45, Version::V1_21_4), -1);
    assert_eq!(mappings::remap_block_entity(46, Version::V1_21_4), -1);

    // Geyser particle collapse to cloud on <= 26.1
    assert_eq!(
        mappings::remap_name("particles", "minecraft:geyser_plume", Version::V26_1),
        Some("minecraft:cloud".to_owned())
    );
    assert_eq!(
        mappings::remap_name("particles", "minecraft:geyser_base", Version::V1_21_4),
        Some("minecraft:cloud".to_owned())
    );

    // Cushion entity collapse to falling_block on <= 26.2
    assert_eq!(
        mappings::remap_entity(entity_26_4::CUSHION, Version::V26_2),
        mappings::remap_entity(entity_26_4::FALLING_BLOCK, Version::V26_2)
    );

    // 26.4 merged fluid tag IDs expand on <= 26.3
    let mut fluids = Vec::new();
    mappings::expand_fluid_id_n2o(0, Version::V26_3, &mut fluids);
    mappings::expand_fluid_id_n2o(1, Version::V26_3, &mut fluids);
    mappings::expand_fluid_id_n2o(2, Version::V26_3, &mut fluids);
    assert_eq!(fluids, vec![0, 1, 2, 3, 4]);
}

#[test]
fn codec_lpvec3_bitset_and_blockpos() {
    let mut w = BufWriter::new();
    w.write_lp_vec3([1.25, -0.5, 2.75]);
    w.write_lp_vec3([0.0, 0.0, 0.0]);
    let bytes = w.into_vec();
    let mut r = BufReader::new(&bytes);
    let v1 = r.read_lp_vec3().unwrap();
    let v2 = r.read_lp_vec3().unwrap();
    assert!((v1[0] - 1.25).abs() < 0.01);
    assert!((v1[1] - (-0.5)).abs() < 0.01);
    assert!((v1[2] - 2.75).abs() < 0.01);
    assert_eq!(v2, [0.0, 0.0, 0.0]);

    assert_eq!(vel_to_legacy_i16(0.5), 4000);
    assert!((legacy_i16_to_vel(4000) - 0.5).abs() < 1e-6);
    assert_eq!(ceil_log2(64), 6);

    let packed = encode_block_pos(-123, 64, 456);
    assert_eq!(decode_block_pos(packed), (-123, 64, 456));

    // BitSet 26.3 byte-array -> legacy long array
    let mut bw = BufWriter::new();
    bw.write_byte_array(&[0xAA, 0x01]);
    let bbytes = bw.into_vec();
    let mut br = BufReader::new(&bbytes);
    let mut out = BufWriter::new();
    convert_bitset_26_3_to_legacy(&mut br, &mut out).unwrap();
    let mut or = BufReader::new(out.as_slice());
    assert_eq!(or.read_varint().unwrap(), 1);
    assert_eq!(or.read_i64().unwrap(), 0x01AA);
}

#[test]
fn nbt_roundtrip_and_text_json_conversion() {
    let mut root = NbtTag::empty_compound();
    root.insert("text", NbtTag::String("Hello".into()));
    root.insert("bold", NbtTag::Byte(1));
    root.insert("color", NbtTag::String("gold".into()));
    let json = nbt_to_text_json(&root);
    assert!(json.contains("\"text\":\"Hello\""));
    assert!(json.contains("\"bold\":true"));

    let mut w = BufWriter::new();
    write_nameless(&mut w, Some(&root));
    write_nameless(&mut w, None);
    let bytes = w.into_vec();
    let mut r = BufReader::new(&bytes);
    assert_eq!(read_nameless(&mut r).unwrap(), Some(root));
    assert_eq!(read_nameless(&mut r).unwrap(), None);
}

#[test]
fn login_finished_and_apply_options() {
    let reg = ConnRegistry::new();

    // LOGIN_FINISHED strips session_id for <=26.1 and strips options for all <=26.3
    let mut w = BufWriter::new();
    w.write_bytes(&[1u8; 16]); // uuid
    w.write_string("Steve");
    w.write_varint(0); // props
    w.write_bytes(&[2u8; 16]); // session_id
    w.write_u8(1); // options
    let payload = w.into_vec();

    match translate_preplay_clientbound(
        &reg,
        1,
        Version::V26_1,
        PrePlayState::Login,
        2, // LOGIN_FINISHED
        &payload,
    )
    .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_uuid().unwrap(), [1u8; 16]);
            assert_eq!(r.read_string().unwrap(), "Steve");
            assert_eq!(r.read_varint().unwrap(), 0);
            assert_eq!(r.remaining(), 0);
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }

    match translate_preplay_clientbound(&reg, 2, Version::V26_3, PrePlayState::Login, 2, &payload)
        .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            let _ = r.read_uuid().unwrap();
            let _ = r.read_string().unwrap();
            let _ = r.read_varint().unwrap();
            assert_eq!(r.read_uuid().unwrap(), [2u8; 16]);
            assert_eq!(r.remaining(), 0);
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }

    assert!(matches!(
        translate_preplay_clientbound(&reg, 1, Version::V26_3, PrePlayState::Login, 6, &[])
            .unwrap(),
        PacketAction::Cancel { .. }
    ));

    // Config serverbound remapping passthrough
    assert_eq!(
        translate_preplay_serverbound(
            &reg,
            1,
            Version::V1_21_4,
            PrePlayState::Config,
            sb_config::FINISH_CONFIGURATION,
            &[],
        )
        .unwrap(),
        PacketAction::Pass
    );
}

#[test]
fn config_registry_data_pumpkin_bed_rule_and_nether_biome() {
    let reg = ConnRegistry::new();

    // 1) dimension_type with Pumpkin string bed_rule and >= 26.1 environment attributes
    let mut bed_rule = NbtTag::empty_compound();
    bed_rule.insert("can_sleep", NbtTag::String("always".into()));
    bed_rule.insert("can_set_spawn", NbtTag::String("always".into()));

    let mut attrs = NbtTag::empty_compound();
    attrs.insert("minecraft:gameplay/bed_rule", bed_rule);

    let mut overworld = NbtTag::empty_compound();
    overworld.insert("min_y", NbtTag::Int(-64));
    overworld.insert("height", NbtTag::Int(384));
    overworld.insert("coordinate_scale", NbtTag::Double(1.0));
    overworld.insert("attributes", attrs);

    let mut w = BufWriter::new();
    w.write_string("minecraft:dimension_type");
    w.write_varint(1);
    w.write_string("minecraft:overworld");
    w.write_bool(true);
    write_nameless(&mut w, Some(&overworld));

    let act = translate_preplay_clientbound(
        &reg,
        10,
        Version::V1_21_4,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        w.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite");
    };
    let mut r = BufReader::new(&payload);
    assert_eq!(r.read_string().unwrap(), "minecraft:dimension_type");
    assert_eq!(r.read_varint().unwrap(), 1);
    assert_eq!(r.read_string().unwrap(), "minecraft:overworld");
    assert!(r.read_bool().unwrap());
    let dim_nbt = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(dim_nbt.get_bool("bed_works"), Some(true));
    assert_eq!(dim_nbt.get_str("effects"), Some("minecraft:overworld"));

    // 2) worldgen/biome with Pumpkin append ambient_particles
    let mut particle = NbtTag::empty_compound();
    particle.insert("type", NbtTag::String("minecraft:crimson_spore".into()));
    let mut part_entry = NbtTag::empty_compound();
    part_entry.insert("particle", particle);
    part_entry.insert("probability", NbtTag::Float(0.025));

    let mut ambient = NbtTag::empty_compound();
    ambient.insert("modifier", NbtTag::String("append".into()));
    ambient.insert("argument", NbtTag::List(10, vec![part_entry]));

    let mut b_attrs = NbtTag::empty_compound();
    b_attrs.insert("minecraft:visual/ambient_particles", ambient);

    let mut biome = NbtTag::empty_compound();
    biome.insert("temperature", NbtTag::Float(2.0));
    biome.insert("downfall", NbtTag::Float(0.0));
    biome.insert("has_precipitation", NbtTag::Byte(0));
    biome.insert("attributes", b_attrs);

    let mut bw = BufWriter::new();
    bw.write_string("minecraft:worldgen/biome");
    bw.write_varint(1);
    bw.write_string("minecraft:crimson_forest");
    bw.write_bool(true);
    write_nameless(&mut bw, Some(&biome));

    let bact = translate_preplay_clientbound(
        &reg,
        10,
        Version::V1_21_9,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        bw.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload: bp, .. } = bact else {
        panic!("expected Rewrite");
    };
    let mut br = BufReader::new(&bp);
    let _ = br.read_string().unwrap();
    let _ = br.read_varint().unwrap();
    let _ = br.read_string().unwrap();
    assert!(br.read_bool().unwrap());
    let biome_out = read_nameless(&mut br).unwrap().unwrap();
    assert!(biome_out.get("effects").is_some());

    // 3) Removed registry (block_sound_set) cancelled for <=26.3
    let mut rw = BufWriter::new();
    rw.write_string("minecraft:block_sound_set");
    rw.write_varint(0);
    assert!(matches!(
        translate_preplay_clientbound(
            &reg,
            10,
            Version::V26_3,
            PrePlayState::Config,
            cb_config::REGISTRY_DATA,
            rw.as_slice(),
        )
        .unwrap(),
        PacketAction::Cancel { .. }
    ));
}

#[test]
fn config_update_tags_chained_rename_and_fluid_expansion() {
    let reg = ConnRegistry::new();
    let mut w = BufWriter::new();
    w.write_varint(2); // 2 registries
    w.write_string("minecraft:block");
    w.write_varint(1);
    w.write_string("minecraft:supports_dry_vegetation");
    w.write_varint(1);
    w.write_varint(1); // stone block id
    w.write_string("minecraft:fluid");
    w.write_varint(1);
    w.write_string("minecraft:water");
    w.write_varint(1);
    w.write_varint(1); // 26.4 merged water id

    let act = translate_preplay_clientbound(
        &reg,
        11,
        Version::V1_21_4,
        PrePlayState::Config,
        cb_config::UPDATE_TAGS,
        w.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite");
    };
    let mut r = BufReader::new(&payload);
    assert_eq!(r.read_varint().unwrap(), 2);
    assert_eq!(r.read_string().unwrap(), "minecraft:block");
    let block_tag_count = r.read_varint().unwrap();
    assert!(block_tag_count >= 1);
    let first_tag = r.read_string().unwrap();
    // Chained rename: supports_dry_vegetation -> dry_vegetation_may_place_on -> dead_bush_may_place_on
    assert_eq!(first_tag, "minecraft:dead_bush_may_place_on");
}

#[test]
fn login_and_respawn_play_across_all_versions() {
    let reg = ConnRegistry::new();

    let mut w = BufWriter::new();
    w.write_i32(42); // entity_id
    w.write_bool(false); // hardcore
    w.write_varint(1);
    w.write_string("minecraft:overworld");
    w.write_varint(20); // max_players
    w.write_varint(10); // view_distance
    w.write_varint(10); // sim_distance
    w.write_bool(false); // reduced_debug
    w.write_bool(true); // respawn_screen
    w.write_bool(false); // limited_crafting
    w.write_varint(0); // dim_type
    w.write_string("minecraft:overworld");
    w.write_varint(1); // gamemode creative
    w.write_varint(0); // prev gamemode none
    w.write_bool(false); // is_flat
    w.write_bool(false); // has_death_location
    w.write_varint(0); // portal_cooldown
    w.write_varint(63); // sealevel
    w.write_bool(true); // online_mode
    w.write_bool(false); // enforce_secure_chat
    let login_payload = w.into_vec();

    for v in Version::ALL {
        let act = translate_play_clientbound(&reg, 100, v, cb_play::LOGIN, &login_payload).unwrap();
        if v == Version::V26_4 {
            assert_eq!(act, PacketAction::Pass);
        } else {
            assert!(matches!(act, PacketAction::Rewrite { .. }));
        }
    }

    // Also test RESPAWN -> 1.21.4
    let mut rw = BufWriter::new();
    rw.write_varint(0); // dim_type
    rw.write_string("minecraft:overworld");
    rw.write_varint(3); // spectator
    rw.write_varint(1); // prev = survival (0 + 1)
    rw.write_bool(false); // is_flat
    rw.write_bool(false); // has_death
    rw.write_varint(0); // portal_cooldown
    rw.write_varint(63); // sealevel
    rw.write_u8(3); // data_kept
    match translate_play_clientbound(&reg, 100, Version::V1_21_4, cb_play::RESPAWN, rw.as_slice())
        .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_varint().unwrap(), 0);
            assert_eq!(r.read_string().unwrap(), "minecraft:overworld");
            assert_eq!(r.read_i64().unwrap(), 0); // seeded 0
            assert_eq!(r.read_u8().unwrap(), 3); // spectator byte
            assert_eq!(r.read_i8().unwrap(), 0); // prev survival
            assert!(!r.read_bool().unwrap()); // is_debug = false
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }
}

#[test]
fn chunk_and_explosion_translation_1_21_4_to_26_3() {
    let reg = ConnRegistry::new();
    reg.with_conn(200, Version::V1_21_4, |c| {
        c.current_dim_min_y = 0;
        c.current_dim_sections = 1;
        c.biomes_sent = 4;
    });

    // Build a 1-section 26.4 chunk with a bed block (requires synthetic BE for <= 26.1)
    let mut sec = BufWriter::new();
    sec.write_i16(1); // non_air
    sec.write_i16(0); // fluid_count (stripped for <= 1.21.11)
    sec.write_u8(0); // blocks single-value bpe=0
    sec.write_varint(BED_STATE_MIN_26_4);
    sec.write_u8(0); // biomes single-value bpe=0
    sec.write_varint(0);

    let mut cw = BufWriter::new();
    cw.write_i32(2); // chunk_x
    cw.write_i32(-3); // chunk_z
    cw.write_varint(1); // 1 heightmap
    cw.write_varint(1); // WORLD_SURFACE
    cw.write_varint(1); // 1 long
    cw.write_i64(123);
    cw.write_byte_array(sec.as_slice());
    cw.write_varint(0); // 0 server BEs (bed is generated for <= 26.1!)
    // Light data (4 trimmed byte-array BitSets + 2 empty arrays)
    for _ in 0..4 {
        cw.write_byte_array(&[0x01]);
    }
    cw.write_varint(0);
    cw.write_varint(0);
    let chunk_payload = cw.into_vec();

    for v in Version::ALL {
        let act = translate_play_clientbound(
            &reg,
            200,
            v,
            cb_play::LEVEL_CHUNK_WITH_LIGHT,
            &chunk_payload,
        )
        .unwrap();
        if v == Version::V26_4 {
            assert_eq!(act, PacketAction::Pass);
            continue;
        }
        let PacketAction::Rewrite { payload, .. } = act else {
            panic!("expected chunk rewrite for {v:?}");
        };
        let mut r = BufReader::new(&payload);
        assert_eq!(r.read_i32().unwrap(), 2);
        assert_eq!(r.read_i32().unwrap(), -3);
        if v <= Version::V1_21_4 {
            let hm = read_nameless(&mut r).unwrap().unwrap();
            assert!(hm.get("WORLD_SURFACE").is_some());
        } else {
            assert_eq!(r.read_varint().unwrap(), 1);
            let _ = r.read_varint().unwrap();
            let _ = r.read_varint().unwrap();
            let _ = r.read_i64().unwrap();
        }
        let sec_out = r.read_byte_array().unwrap();
        let mut sr = BufReader::new(&sec_out);
        assert_eq!(sr.read_i16().unwrap(), 1);
        if v >= Version::V26_1 {
            assert_eq!(sr.read_i16().unwrap(), 0); // fluid_count preserved
        }
        // blocks bpe = 0 + state + (long_len=0 for 1.21.4)
        assert_eq!(sr.read_u8().unwrap(), 0);
        let _block_state = sr.read_varint().unwrap();
        if v <= Version::V1_21_4 {
            assert_eq!(sr.read_varint().unwrap(), 0);
        }
        assert_eq!(sr.read_u8().unwrap(), 0);
        assert_eq!(sr.read_varint().unwrap(), 0);
        if v <= Version::V1_21_4 {
            assert_eq!(sr.read_varint().unwrap(), 0);
        }
        let be_count = r.read_varint().unwrap();
        if v <= Version::V26_1 {
            assert_eq!(be_count, 4096); // single-value bed section synthetic BEs
        } else {
            assert_eq!(be_count, 0);
        }
    }

    // Test ADD_ENTITY_MOTION -> EXPLODE rewrite when targeting client_entity_id
    reg.with_conn(200, Version::V26_3, |c| c.client_entity_id = 77);
    let mut mw = BufWriter::new();
    mw.write_varint(77);
    mw.write_lp_vec3([0.5, 1.0, -0.25]);
    match translate_play_clientbound(
        &reg,
        200,
        Version::V26_3,
        cb_play::ADD_ENTITY_MOTION,
        mw.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { packet_id, .. } => {
            assert_eq!(
                packet_id,
                mappings::remap_cb_play(cb_play::EXPLODE, Version::V26_3).unwrap()
            );
        }
        other => panic!("expected EXPLODE rewrite, got {other:?}"),
    }
}

#[test]
fn entities_particles_and_items() {
    let reg = ConnRegistry::new();

    // CUSHION on <= 26.2 spawns as FALLING_BLOCK with white carpet + NoGravity metadata extra
    let mut ew = BufWriter::new();
    ew.write_varint(55);
    ew.write_bytes(&[9u8; 16]);
    ew.write_varint(entity_26_4::CUSHION);
    ew.write_f64(1.0);
    ew.write_f64(64.0);
    ew.write_f64(2.0);
    ew.write_lp_vec3([0.0, 0.2, 0.0]);
    ew.write_i8(0);
    ew.write_i8(0);
    ew.write_i8(0);
    ew.write_varint(0);
    match translate_play_clientbound(
        &reg,
        300,
        Version::V26_2,
        cb_play::ADD_ENTITY,
        ew.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { extras, .. } => {
            assert_eq!(extras.len(), 1);
            assert_eq!(
                extras[0].packet_id,
                mappings::remap_cb_play(cb_play::SET_ENTITY_DATA, Version::V26_2).unwrap()
            );
        }
        other => panic!("expected Rewrite with extra, got {other:?}"),
    }

    // FROG metadata variant remap on 1.21.4 (Cold=0 -> 2)
    let mut few = BufWriter::new();
    few.write_varint(56);
    few.write_bytes(&[8u8; 16]);
    few.write_varint(entity_26_4::FROG);
    few.write_f64(0.0);
    few.write_f64(0.0);
    few.write_f64(0.0);
    few.write_lp_vec3([0.0, 0.0, 0.0]);
    few.write_i8(0);
    few.write_i8(0);
    few.write_i8(0);
    few.write_varint(0);
    let _ = translate_play_clientbound(
        &reg,
        300,
        Version::V1_21_4,
        cb_play::ADD_ENTITY,
        few.as_slice(),
    )
    .unwrap();

    let mut md = BufWriter::new();
    md.write_varint(56);
    md.write_u8(18); // Frog variant metadata index in 26.4 (17 is age_locked)
    md.write_varint(27); // 26.4 FrogVariant type ID
    md.write_varint(0); // Cold in Pumpkin 26.4
    md.write_u8(0xFF);
    match translate_play_clientbound(
        &reg,
        300,
        Version::V1_21_4,
        cb_play::SET_ENTITY_DATA,
        md.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_varint().unwrap(), 56);
            assert_eq!(r.read_u8().unwrap(), 17);
            assert_eq!(r.read_varint().unwrap(), 24); // 1.21.4 FrogVariant type
            assert_eq!(r.read_varint().unwrap(), 2); // Cold in 1.21.4
            assert_eq!(r.read_u8().unwrap(), 0xFF);
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }

    // Item TOOLTIP_DISPLAY split_lines stripped on <=26.3 & converted to hide_tooltip on 1.21.4
    let mut iw = BufWriter::new();
    iw.write_varint(1); // count
    iw.write_varint(1); // stone
    iw.write_varint(1); // 1 added component
    iw.write_varint(0); // 0 removed
    iw.write_varint(comp_26_4::TOOLTIP_DISPLAY);
    iw.write_bool(true); // split_lines
    iw.write_bool(true); // hide_tooltip
    iw.write_varint(0); // hidden components count
    let ibytes = iw.into_vec();

    let mut out263 = BufWriter::new();
    items::translate_slot_n2o(&mut BufReader::new(&ibytes), &mut out263, Version::V26_3).unwrap();
    let mut r263 = BufReader::new(out263.as_slice());
    assert_eq!(r263.read_varint().unwrap(), 1);
    let _ = r263.read_varint().unwrap();
    assert_eq!(r263.read_varint().unwrap(), 1);
    assert_eq!(r263.read_varint().unwrap(), 0);
    assert_eq!(
        r263.read_varint().unwrap(),
        mappings::remap_data_component_n2o(comp_26_4::TOOLTIP_DISPLAY, Version::V26_3)
    );
    assert!(r263.read_bool().unwrap()); // hide_tooltip (split_lines stripped)
    assert_eq!(r263.read_varint().unwrap(), 0);

    let mut out1214 = BufWriter::new();
    items::translate_slot_n2o(&mut BufReader::new(&ibytes), &mut out1214, Version::V1_21_4)
        .unwrap();
    let mut r1214 = BufReader::new(out1214.as_slice());
    assert_eq!(r1214.read_varint().unwrap(), 1);
    let _ = r1214.read_varint().unwrap();
    assert_eq!(r1214.read_varint().unwrap(), 1); // synthetic hide_tooltip (16)
    assert_eq!(r1214.read_varint().unwrap(), 0);
    assert_eq!(r1214.read_varint().unwrap(), 16);
}

#[test]
fn commands_teams_chat_advancements_recipes_and_time() {
    let reg = ConnRegistry::new();

    // COMMANDS: test_instance resource on 1.21.4 + TIME parser + WORD parser + Literal Suggestion
    let mut cw = BufWriter::new();
    cw.write_varint(3); // 3 nodes: root, cmd, arg
    // node 0: root
    cw.write_u8(0);
    cw.write_varint(1);
    cw.write_varint(1);
    // node 1: literal (restricted 0x20 | literal 0x01)
    cw.write_u8(0x21);
    cw.write_varint(1);
    cw.write_varint(2);
    cw.write_string("demo");
    // node 2: argument TIME with min=10, max=200 + suggestion=4 literal
    cw.write_u8(0x12); // argument 0x02 | has_suggestion 0x10
    cw.write_varint(0);
    cw.write_string("duration");
    cw.write_varint(arg_26_4::TIME);
    cw.write_u8(0x03); // min & max present
    cw.write_i32(10);
    cw.write_i32(200);
    cw.write_varint(4); // literal suggestion
    cw.write_varint(1);
    cw.write_string("100");
    cw.write_varint(0); // root index

    match translate_play_clientbound(
        &reg,
        400,
        Version::V1_21_4,
        cb_play::COMMANDS,
        cw.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_varint().unwrap(), 3);
            assert_eq!(r.read_u8().unwrap(), 0);
            assert_eq!(r.read_varint().unwrap(), 1);
            assert_eq!(r.read_varint().unwrap(), 1);
            // literal had 0x20 stripped for <= 1.21.5
            assert_eq!(r.read_u8().unwrap(), 0x01);
            assert_eq!(r.read_varint().unwrap(), 1);
            assert_eq!(r.read_varint().unwrap(), 2);
            assert_eq!(r.read_string().unwrap(), "demo");
            assert_eq!(r.read_u8().unwrap(), 0x12);
            assert_eq!(r.read_varint().unwrap(), 0);
            assert_eq!(r.read_string().unwrap(), "duration");
            assert_eq!(
                r.read_varint().unwrap(),
                mappings::remap_argument_type(arg_26_4::TIME, Version::V1_21_4)
            );
            assert_eq!(r.read_i32().unwrap(), 10);
            assert_eq!(r.read_string().unwrap(), "minecraft:ask_server");
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }

    // SET_TIME -> 1.21.4 scalar
    let mut tw = BufWriter::new();
    tw.write_i64(1000);
    tw.write_varint(1);
    tw.write_varint(0);
    tw.write_varlong(6000);
    tw.write_f32(0.0);
    tw.write_f32(1.0);
    match translate_play_clientbound(
        &reg,
        400,
        Version::V1_21_4,
        cb_play::SET_TIME,
        tw.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_i64().unwrap(), 1000);
            assert_eq!(r.read_i64().unwrap(), 6000);
            assert!(r.read_bool().unwrap());
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }

    // OPEN_SCREEN Jukebox (8) -> CONTAINER_SET_DATA cancelled
    let mut osw = BufWriter::new();
    osw.write_varint(5);
    osw.write_varint(8); // jukebox
    write_nameless(&mut osw, Some(&NbtTag::String("Jukebox".into())));
    let _ = translate_play_clientbound(
        &reg,
        400,
        Version::V26_3,
        cb_play::OPEN_SCREEN,
        osw.as_slice(),
    )
    .unwrap();

    let mut dsw = BufWriter::new();
    dsw.write_varint(5);
    dsw.write_i16(0);
    dsw.write_i16(10);
    assert!(matches!(
        translate_play_clientbound(
            &reg,
            400,
            Version::V26_3,
            cb_play::CONTAINER_SET_DATA,
            dsw.as_slice(),
        )
        .unwrap(),
        PacketAction::Cancel { .. }
    ));

    // SET_PLAYER_TEAM -> 1.21.4 (options before string vis/coll, prefix/suffix after)
    let mut ptw = BufWriter::new();
    ptw.write_string("red");
    ptw.write_i8(0);
    write_nameless(&mut ptw, Some(&NbtTag::String("Red".into())));
    write_nameless(&mut ptw, Some(&NbtTag::String("[R]".into())));
    write_nameless(&mut ptw, Some(&NbtTag::String("!".into())));
    ptw.write_varint(1); // never
    ptw.write_varint(2); // pushOtherTeams
    ptw.write_bool(false); // no color
    ptw.write_i8(3); // options
    ptw.write_varint(0); // 0 players
    match translate_play_clientbound(
        &reg,
        400,
        Version::V1_21_4,
        cb_play::SET_PLAYER_TEAM,
        ptw.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_string().unwrap(), "red");
            assert_eq!(r.read_i8().unwrap(), 0);
            assert_eq!(
                read_nameless(&mut r).unwrap(),
                Some(NbtTag::String("Red".into()))
            );
            assert_eq!(r.read_i8().unwrap(), 3);
            assert_eq!(r.read_string().unwrap(), "never");
            assert_eq!(r.read_string().unwrap(), "pushOtherTeams");
            assert_eq!(r.read_varint().unwrap(), 15);
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }

    // RECIPE_BOOK_ADD (empty with replace=true)
    let mut rbw = BufWriter::new();
    rbw.write_varint(0);
    rbw.write_bool(true);
    assert!(matches!(
        translate_play_clientbound(
            &reg,
            400,
            Version::V1_21_11,
            cb_play::RECIPE_BOOK_ADD,
            rbw.as_slice(),
        )
        .unwrap(),
        PacketAction::Rewrite { .. }
    ));

    // UPDATE_ADVANCEMENTS -> moves x,y into display for <= 26.2 and converts bg on 1.21.4
    let mut aw = BufWriter::new();
    aw.write_bool(true); // reset
    aw.write_varint(1); // 1 adv
    aw.write_string("minecraft:story/root");
    aw.write_bool(false); // parent
    aw.write_bool(true); // has display
    write_nameless(&mut aw, Some(&NbtTag::String("Title".into())));
    write_nameless(&mut aw, Some(&NbtTag::String("Desc".into())));
    aw.write_varint(1); // item template stone
    aw.write_varint(1);
    aw.write_varint(0);
    aw.write_varint(0);
    aw.write_varint(0); // frame
    aw.write_i32(1); // flags: has_bg
    aw.write_string("minecraft:gui/advancements/backgrounds/stone");
    aw.write_varint(0); // reqs
    aw.write_bool(false); // telemetry
    aw.write_f32(1.5); // x (at tail in 26.3+)
    aw.write_f32(-2.5); // y
    aw.write_varint(0); // removed
    aw.write_varint(0); // progress
    aw.write_bool(true); // show_advancements
    match translate_play_clientbound(
        &reg,
        400,
        Version::V1_21_4,
        cb_play::UPDATE_ADVANCEMENTS,
        aw.as_slice(),
    )
    .unwrap()
    {
        PacketAction::Rewrite { payload, .. } => {
            let mut r = BufReader::new(&payload);
            assert!(r.read_bool().unwrap());
            assert_eq!(r.read_varint().unwrap(), 1);
            assert_eq!(r.read_string().unwrap(), "minecraft:story/root");
            assert!(!r.read_bool().unwrap());
            assert!(r.read_bool().unwrap());
            let _ = read_nameless(&mut r).unwrap();
            let _ = read_nameless(&mut r).unwrap();
            assert_eq!(r.read_varint().unwrap(), 1); // count (Slot on <= 1.21.11)
            assert_eq!(
                r.read_varint().unwrap(),
                mappings::remap_item_n2o(1, Version::V1_21_4)
            );
            assert_eq!(r.read_varint().unwrap(), 0);
            assert_eq!(r.read_varint().unwrap(), 0);
            assert_eq!(r.read_varint().unwrap(), 0); // frame
            assert_eq!(r.read_i32().unwrap(), 1); // flags
            assert_eq!(
                r.read_string().unwrap(),
                "minecraft:textures/gui/advancements/backgrounds/stone.png"
            );
            assert!((r.read_f32().unwrap() - 1.5).abs() < 1e-6);
            assert!((r.read_f32().unwrap() + 2.5).abs() < 1e-6);
            assert_eq!(r.read_varint().unwrap(), 0); // reqs
            assert!(!r.read_bool().unwrap()); // telemetry
            assert_eq!(r.read_varint().unwrap(), 0); // removed
            assert_eq!(r.read_varint().unwrap(), 0); // progress
            assert_eq!(r.remaining(), 0); // show_advancements stripped
        }
        other => panic!("expected Rewrite, got {other:?}"),
    }
}

#[test]
fn serverbound_play_translations() {
    let reg = ConnRegistry::new();

    // ACCEPT_TELEPORTATION + MOVE_PLAYER_POS_ROT merge on <= 26.2
    let mut tp = BufWriter::new();
    tp.write_varint(9);
    assert!(matches!(
        translate_play_serverbound(&reg, 500, Version::V26_2, 0, tp.as_slice()).unwrap(),
        PacketAction::Cancel { .. }
    ));

    let mut pr = BufWriter::new();
    pr.write_f64(10.0);
    pr.write_f64(64.0);
    pr.write_f64(-5.0);
    pr.write_f32(90.0);
    pr.write_f32(15.0);
    pr.write_u8(1);
    match translate_play_serverbound(&reg, 500, Version::V26_2, 31, pr.as_slice()).unwrap() {
        PacketAction::Rewrite {
            packet_id, payload, ..
        } => {
            assert_eq!(packet_id, sb_play::ACCEPT_TELEPORTATION);
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_varint().unwrap(), 9);
            assert!((r.read_f64().unwrap() - 10.0).abs() < 1e-6);
            assert!((r.read_f64().unwrap() - 64.0).abs() < 1e-6);
            assert!((r.read_f64().unwrap() + 5.0).abs() < 1e-6);
            assert!((r.read_f32().unwrap() - 90.0).abs() < 1e-6);
            assert!((r.read_f32().unwrap() - 15.0).abs() < 1e-6);
        }
        other => panic!("expected ACCEPT_TELEPORTATION rewrite, got {other:?}"),
    }

    // INTERACT attack on 1.21.4 -> ATTACK(entity_id)
    let mut ia = BufWriter::new();
    ia.write_varint(33);
    ia.write_varint(1); // attack
    ia.write_bool(false);
    match translate_play_serverbound(&reg, 500, Version::V1_21_4, 24, ia.as_slice()).unwrap() {
        PacketAction::Rewrite {
            packet_id, payload, ..
        } => {
            assert_eq!(packet_id, sb_play::ATTACK);
            assert_eq!(BufReader::new(&payload).read_varint().unwrap(), 33);
        }
        other => panic!("expected ATTACK, got {other:?}"),
    }

    // SWING offhand cancelled, mainhand -> empty PUNCH
    let mut sw1 = BufWriter::new();
    sw1.write_varint(1);
    assert!(matches!(
        translate_play_serverbound(&reg, 500, Version::V26_1, 63, sw1.as_slice()).unwrap(),
        PacketAction::Cancel { .. }
    ));

    let mut sw0 = BufWriter::new();
    sw0.write_varint(0);
    match translate_play_serverbound(&reg, 500, Version::V26_1, 63, sw0.as_slice()).unwrap() {
        PacketAction::Rewrite {
            packet_id, payload, ..
        } => {
            assert_eq!(packet_id, sb_play::PUNCH);
            assert!(payload.is_empty());
        }
        other => panic!("expected PUNCH, got {other:?}"),
    }

    // PLAYER_ACTION shift (1.21.4 SWAP_ITEM=6 -> 26.4 SWAP_ITEM=8)
    let mut pa = BufWriter::new();
    pa.write_varint(6);
    pa.write_i64(0);
    pa.write_u8(1);
    pa.write_varint(1);
    match translate_play_serverbound(&reg, 500, Version::V1_21_4, 39, pa.as_slice()).unwrap() {
        PacketAction::Rewrite {
            packet_id, payload, ..
        } => {
            assert_eq!(packet_id, sb_play::PLAYER_ACTION);
            assert_eq!(BufReader::new(&payload).read_varint().unwrap(), 8);
        }
        other => panic!("expected PLAYER_ACTION, got {other:?}"),
    }

    // SIGN_UPDATE moves bool after 4 lines as VarInt
    let mut su = BufWriter::new();
    su.write_i64(12345);
    su.write_bool(true);
    su.write_string("a");
    su.write_string("b");
    su.write_string("c");
    su.write_string("d");
    match translate_play_serverbound(&reg, 500, Version::V26_2, 61, su.as_slice()).unwrap() {
        PacketAction::Rewrite {
            packet_id, payload, ..
        } => {
            assert_eq!(packet_id, sb_play::SIGN_UPDATE);
            let mut r = BufReader::new(&payload);
            assert_eq!(r.read_i64().unwrap(), 12345);
            assert_eq!(r.read_string().unwrap(), "a");
            assert_eq!(r.read_string().unwrap(), "b");
            assert_eq!(r.read_string().unwrap(), "c");
            assert_eq!(r.read_string().unwrap(), "d");
            assert_eq!(r.read_varint().unwrap(), 1);
        }
        other => panic!("expected SIGN_UPDATE, got {other:?}"),
    }
}

fn build_login_26_4_payload(entity_id: i32) -> Vec<u8> {
    let mut w = BufWriter::new();
    w.write_i32(entity_id);
    w.write_bool(false);
    w.write_varint(1);
    w.write_string("minecraft:overworld");
    w.write_varint(20);
    w.write_varint(10);
    w.write_varint(10);
    w.write_bool(false);
    w.write_bool(true);
    w.write_bool(false);
    w.write_varint(0);
    w.write_string("minecraft:overworld");
    w.write_varint(0);
    w.write_varint(0);
    w.write_bool(false);
    w.write_bool(false);
    w.write_varint(0);
    w.write_varint(63);
    w.write_bool(false);
    w.write_bool(false);
    w.into_vec()
}

fn build_respawn_26_4_payload() -> Vec<u8> {
    let mut w = BufWriter::new();
    w.write_varint(0);
    w.write_string("minecraft:overworld");
    w.write_varint(0);
    w.write_varint(1);
    w.write_bool(false);
    w.write_bool(false);
    w.write_varint(0);
    w.write_varint(63);
    w.write_u8(3);
    w.into_vec()
}

#[derive(Debug, PartialEq)]
enum DecodedMetaVal {
    Byte(i8),
    VarInt(i32),
    Float(f32),
    String(String),
    Bool(bool),
}

fn decode_simple_entity_data(payload: &[u8]) -> (i32, Vec<(u8, i32, DecodedMetaVal)>) {
    let mut r = BufReader::new(payload);
    let eid = r.read_varint().unwrap();
    let mut entries = Vec::new();
    loop {
        let idx = r.read_u8().unwrap();
        if idx == 0xFF {
            break;
        }
        let tid = r.read_varint().unwrap();
        let val = match tid {
            0 => DecodedMetaVal::Byte(r.read_i8().unwrap()),
            1 | 38 | 42 => DecodedMetaVal::VarInt(r.read_varint().unwrap()),
            3 => DecodedMetaVal::Float(r.read_f32().unwrap()),
            4 => DecodedMetaVal::String(r.read_string().unwrap()),
            8 => DecodedMetaVal::Bool(r.read_bool().unwrap()),
            other => panic!("unexpected metadata type id {other} at idx {idx}"),
        };
        entries.push((idx, tid, val));
    }
    assert_eq!(r.remaining(), 0);
    (eid, entries)
}

#[test]
fn self_player_login_and_metadata_all_versions() {
    let login_payload = build_login_26_4_payload(42);

    let mut md = BufWriter::new();
    md.write_varint(42);
    md.write_u8(15); // main_hand (HumanoidArm=42)
    md.write_varint(42);
    md.write_varint(1);
    md.write_u8(16); // skin_parts (Byte=0)
    md.write_varint(0);
    md.write_i8(0x7F);
    md.write_u8(17); // absorption (Float=3)
    md.write_varint(3);
    md.write_f32(4.0);
    md.write_u8(18); // score (VarInt=1)
    md.write_varint(1);
    md.write_varint(100);
    md.write_u8(0xFF);
    let md_payload = md.into_vec();

    for v in Version::ALL {
        let reg = ConnRegistry::new();
        let cid = 700 + v.index() as u64;
        if v == Version::V26_4 {
            assert_eq!(
                translate_play_clientbound(&reg, cid, v, cb_play::LOGIN, &login_payload).unwrap(),
                PacketAction::Pass
            );
            assert_eq!(
                translate_play_clientbound(&reg, cid, v, cb_play::SET_ENTITY_DATA, &md_payload)
                    .unwrap(),
                PacketAction::Pass
            );
            continue;
        }
        assert!(matches!(
            translate_play_clientbound(&reg, cid, v, cb_play::LOGIN, &login_payload).unwrap(),
            PacketAction::Rewrite { .. }
        ));

        let act = translate_play_clientbound(&reg, cid, v, cb_play::SET_ENTITY_DATA, &md_payload)
            .unwrap();
        let PacketAction::Rewrite { payload, .. } = act else {
            panic!("expected Rewrite for {v:?}");
        };
        let (eid, entries) = decode_simple_entity_data(&payload);
        assert_eq!(eid, 42);

        if v <= Version::V1_21_7 {
            assert!(entries.contains(&(15, 3, DecodedMetaVal::Float(4.0))));
            assert!(entries.contains(&(16, 1, DecodedMetaVal::VarInt(100))));
            assert!(entries.contains(&(17, 0, DecodedMetaVal::Byte(0x7F))));
            assert!(entries.contains(&(18, 0, DecodedMetaVal::Byte(1))));
        } else if v == Version::V1_21_9 {
            assert!(entries.contains(&(15, 0, DecodedMetaVal::Byte(1))));
            assert!(entries.contains(&(16, 0, DecodedMetaVal::Byte(0x7F))));
        } else {
            let expected_arm_tid = if v == Version::V1_21_11 { 38 } else { 42 };
            assert!(entries.contains(&(15, expected_arm_tid, DecodedMetaVal::VarInt(1))));
            assert!(entries.contains(&(16, 0, DecodedMetaVal::Byte(0x7F))));
        }
    }

    // RESPAWN clears non-player entities while preserving client_entity_id -> PLAYER
    let reg = ConnRegistry::new();
    let _ = translate_play_clientbound(&reg, 750, Version::V1_21_4, cb_play::LOGIN, &login_payload)
        .unwrap();
    reg.with_conn(750, Version::V1_21_4, |c| {
        c.entity_types.insert(999, entity_26_4::BEE);
        c.saddled_entities.insert(999);
    });
    let _ = translate_play_clientbound(
        &reg,
        750,
        Version::V1_21_4,
        cb_play::RESPAWN,
        &build_respawn_26_4_payload(),
    )
    .unwrap();
    reg.with_conn(750, Version::V1_21_4, |c| {
        assert!(!c.entity_types.contains_key(&999));
        assert!(c.saddled_entities.is_empty());
        assert_eq!(c.entity_types.get(&42), Some(&entity_26_4::PLAYER));
    });
    let act = translate_play_clientbound(
        &reg,
        750,
        Version::V1_21_4,
        cb_play::SET_ENTITY_DATA,
        &md_payload,
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite");
    };
    let (_, post_respawn) = decode_simple_entity_data(&payload);
    assert!(post_respawn.contains(&(17, 0, DecodedMetaVal::Byte(0x7F))));
}

fn write_test_indirect_section(w: &mut BufWriter, bpe: u8, palette: &[i32], count: usize) {
    w.write_u8(bpe);
    w.write_varint(palette.len() as i32);
    for &p in palette {
        w.write_varint(p);
    }
    let per_long = 64 / usize::from(bpe);
    let mask = (1u64 << bpe) - 1;
    let long_count = count.div_ceil(per_long);
    for l in 0..long_count {
        let mut word = 0u64;
        for j in 0..per_long {
            let idx = l * per_long + j;
            if idx >= count {
                break;
            }
            let pidx = (idx % palette.len()) as u64;
            word |= (pidx & mask) << (j * usize::from(bpe));
        }
        w.write_i64(word as i64);
    }
}

fn build_realistic_26_4_chunk() -> Vec<u8> {
    let mut sec = BufWriter::new();
    let newest_state = i32::from(BLOCK_STATE_COUNTS[9]) - 1;

    for s in 0..24 {
        if s < 8 {
            // Single air section
            sec.write_i16(0);
            sec.write_i16(0);
            sec.write_u8(0);
            sec.write_varint(0);
            sec.write_u8(0);
            sec.write_varint(1);
        } else if s < 12 {
            // Indirect terrain section (no collisions) + 4-biome section
            sec.write_i16(2048);
            sec.write_i16(0);
            write_test_indirect_section(&mut sec, 4, &[0, 1, 9, 10, 14], 4096);
            write_test_indirect_section(&mut sec, 2, &[1, 2, 3, 5], 4096);
        } else if s == 12 {
            // Indirect section with a bed and high-version state that collides onto 0
            sec.write_i16(4096);
            sec.write_i16(0);
            write_test_indirect_section(&mut sec, 4, &[0, BED_STATE_MIN_26_4, newest_state], 4096);
            write_test_indirect_section(&mut sec, 1, &[0, 4], 4096);
        } else if s == 13 {
            // Direct 16-bit section with 300 distinct states (tests hash-table & direct path)
            sec.write_i16(4096);
            sec.write_i16(0);
            sec.write_u8(16);
            for l in 0..1024usize {
                let mut word = 0u64;
                for j in 0..4usize {
                    let st = ((l * 4 + j) % 300) as u64;
                    word |= st << (j * 16);
                }
                sec.write_i64(word as i64);
            }
            sec.write_u8(0);
            sec.write_varint(2);
        } else {
            // Single stone section
            sec.write_i16(4096);
            sec.write_i16(0);
            sec.write_u8(0);
            sec.write_varint(1);
            sec.write_u8(0);
            sec.write_varint(0);
        }
    }

    let mut cw = BufWriter::new();
    cw.write_i32(4);
    cw.write_i32(-7);
    cw.write_varint(2);
    for hm_ty in [1, 4] {
        cw.write_varint(hm_ty);
        cw.write_varint(37);
        for i in 0..37 {
            cw.write_i64(i);
        }
    }
    cw.write_byte_array(sec.as_slice());

    // 2 Block Entities: decorated_pot(41) and sign(7)
    cw.write_varint(2);
    cw.write_u8(0x23);
    cw.write_i16(64);
    cw.write_varint(41);
    let mut sherds = NbtTag::empty_compound();
    sherds.insert("back", NbtTag::String("minecraft:brick".to_owned()));
    let mut pot = NbtTag::empty_compound();
    pot.insert("sherds", sherds);
    write_nameless(&mut cw, Some(&pot));

    cw.write_u8(0x45);
    cw.write_i16(70);
    cw.write_varint(7);
    let mut sign_name = NbtTag::empty_compound();
    sign_name.insert("text", NbtTag::String("Spawn".to_owned()));
    let mut sign = NbtTag::empty_compound();
    sign.insert("CustomName", sign_name);
    write_nameless(&mut cw, Some(&sign));

    // Light data (4 trimmed LE bitsets + 2 sky arrays + 2 block arrays)
    for _ in 0..4 {
        cw.write_byte_array(&[0xFE, 0x01]);
    }
    for _ in 0..2 {
        cw.write_varint(2);
        for fill in [0xFFu8, 0x55u8] {
            cw.write_byte_array(&[fill; 2048]);
        }
    }

    cw.into_vec()
}

fn verify_target_paletted_container(
    sr: &mut BufReader<'_>,
    min_bpe: u8,
    max_local: u8,
    global_bits: u8,
    with_len: bool,
    count: usize,
) {
    let bpe = sr.read_u8().unwrap();
    if bpe == 0 {
        let _val = sr.read_varint().unwrap();
        if with_len {
            assert_eq!(sr.read_varint().unwrap(), 0);
        }
        return;
    }
    if bpe <= max_local {
        assert!(bpe >= min_bpe);
        let plen = sr.read_varint_len("verify_plen").unwrap();
        for _ in 0..plen {
            let _ = sr.read_varint().unwrap();
        }
        let per_long = 64 / usize::from(bpe);
        let expected_longs = count.div_ceil(per_long);
        if with_len {
            assert_eq!(sr.read_varint().unwrap(), expected_longs as i32);
        }
        for _ in 0..expected_longs {
            let _ = sr.read_i64().unwrap();
        }
    } else {
        assert_eq!(bpe, global_bits);
        let per_long = 64 / usize::from(bpe);
        let expected_longs = count.div_ceil(per_long);
        if with_len {
            assert_eq!(sr.read_varint().unwrap(), expected_longs as i32);
        }
        for _ in 0..expected_longs {
            let _ = sr.read_i64().unwrap();
        }
    }
}

#[test]
fn realistic_24_section_chunk_all_versions_and_throughput() {
    let payload = build_realistic_26_4_chunk();
    let reg = ConnRegistry::new();

    for v in Version::ALL {
        let cid = 800 + v.index() as u64;
        reg.with_conn(cid, v, |c| {
            c.current_dim_min_y = -64;
            c.current_dim_sections = 24;
            c.biomes_sent = 68;
        });
        let act =
            translate_play_clientbound(&reg, cid, v, cb_play::LEVEL_CHUNK_WITH_LIGHT, &payload)
                .unwrap();
        if v == Version::V26_4 {
            assert_eq!(act, PacketAction::Pass);
            continue;
        }
        let PacketAction::Rewrite {
            payload: out,
            extras,
            ..
        } = act
        else {
            panic!("expected Rewrite for {v:?}");
        };
        assert!(extras.is_empty());

        let mut r = BufReader::new(&out);
        assert_eq!(r.read_i32().unwrap(), 4);
        assert_eq!(r.read_i32().unwrap(), -7);

        if v <= Version::V1_21_4 {
            let hm = read_nameless(&mut r).unwrap().unwrap();
            assert!(hm.get("WORLD_SURFACE").is_some());
            assert!(hm.get("MOTION_BLOCKING").is_some());
        } else {
            assert_eq!(r.read_varint().unwrap(), 2);
            for _ in 0..2 {
                let _ = r.read_varint().unwrap();
                let llen = r.read_varint_len("hm_longs").unwrap();
                assert_eq!(llen, 37);
                for _ in 0..llen {
                    let _ = r.read_i64().unwrap();
                }
            }
        }

        let sec_bytes = r.read_byte_array().unwrap();
        let mut sr = BufReader::new(&sec_bytes);
        let target_block_gb = ceil_log2(usize::from(BLOCK_STATE_COUNTS[v.index()]));
        let with_len = v <= Version::V1_21_4;
        for _ in 0..24 {
            let _non_air = sr.read_i16().unwrap();
            if v >= Version::V26_1 {
                let _fluid = sr.read_i16().unwrap();
            }
            verify_target_paletted_container(&mut sr, 4, 8, target_block_gb, with_len, 4096);
            verify_target_paletted_container(&mut sr, 1, 3, 7, with_len, 64);
        }
        assert_eq!(sr.remaining(), 0);

        let be_count = r.read_varint_len("out_be_count").unwrap();
        let expected_beds = if v <= Version::V26_1 { 1365 } else { 0 };
        assert_eq!(be_count, 2 + expected_beds);
        for _ in 0..be_count {
            let _ = r.read_u8().unwrap();
            let _ = r.read_i16().unwrap();
            let _ = r.read_varint().unwrap();
            let _ = read_nameless(&mut r).unwrap();
        }

        for _ in 0..4 {
            if v <= Version::V26_2 {
                assert_eq!(r.read_varint().unwrap(), 1);
                assert_eq!(r.read_i64().unwrap(), 0x01FE);
            } else {
                assert_eq!(r.read_byte_array().unwrap(), vec![0xFE, 0x01]);
            }
        }
        for _ in 0..2 {
            assert_eq!(r.read_varint().unwrap(), 2);
            assert_eq!(r.read_byte_array().unwrap().len(), 2048);
            assert_eq!(r.read_byte_array().unwrap().len(), 2048);
        }
        assert_eq!(r.remaining(), 0);
    }

    // Stress-test 100 chunks for 1.21.4 (worst-case rewrite version)
    for _ in 0..100 {
        assert!(matches!(
            translate_play_clientbound(
                &reg,
                800,
                Version::V1_21_4,
                cb_play::LEVEL_CHUNK_WITH_LIGHT,
                &payload,
            )
            .unwrap(),
            PacketAction::Rewrite { .. }
        ));
    }
}

#[test]
fn registry_fast_path_and_downgrade_fixes() {
    let reg = ConnRegistry::new();

    // 1) Unmutated registries (banner_pattern, damage_type) pass zero-copy when IDs match
    for (version, reg_name) in [
        (Version::V1_21_5, "minecraft:banner_pattern"),
        (Version::V1_21_5, "minecraft:damage_type"),
        (Version::V26_1, "minecraft:test_instance"),
    ] {
        let mut rw = BufWriter::new();
        rw.write_string(reg_name);
        rw.write_varint(1);
        rw.write_string("minecraft:dummy");
        rw.write_bool(true);
        let mut body = NbtTag::empty_compound();
        body.insert("foo", NbtTag::Int(1));
        write_nameless(&mut rw, Some(&body));
        assert!(matches!(
            translate_preplay_clientbound(
                &reg,
                850,
                version,
                PrePlayState::Config,
                cb_config::REGISTRY_DATA,
                rw.as_slice(),
            )
            .unwrap(),
            PacketAction::Pass
        ));
    }
    // test_instance is still cancelled on 1.21.4
    let mut tiw = BufWriter::new();
    tiw.write_string("minecraft:test_instance");
    tiw.write_varint(0);
    assert!(matches!(
        translate_preplay_clientbound(
            &reg,
            850,
            Version::V1_21_4,
            PrePlayState::Config,
            cb_config::REGISTRY_DATA,
            tiw.as_slice(),
        )
        .unwrap(),
        PacketAction::Cancel { .. }
    ));

    // 2) wolf_variant & pig_variant strip baby_assets / baby_asset_id for <= 1.21.11
    let mut wv = NbtTag::empty_compound();
    let mut assets = NbtTag::empty_compound();
    assets.insert("wild", NbtTag::String("w".to_owned()));
    assets.insert("tame", NbtTag::String("t".to_owned()));
    assets.insert("angry", NbtTag::String("a".to_owned()));
    wv.insert("assets", assets);
    wv.insert("baby_assets", NbtTag::empty_compound());
    let mut wvw = BufWriter::new();
    wvw.write_string("minecraft:wolf_variant");
    wvw.write_varint(1);
    wvw.write_string("minecraft:pale");
    wvw.write_bool(true);
    write_nameless(&mut wvw, Some(&wv));
    let act = translate_preplay_clientbound(
        &reg,
        850,
        Version::V1_21_11,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        wvw.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload: wvp, .. } = act else {
        panic!("expected Rewrite");
    };
    let mut r = BufReader::new(&wvp);
    let _ = r.read_string().unwrap();
    let _ = r.read_varint().unwrap();
    let _ = r.read_string().unwrap();
    assert!(r.read_bool().unwrap());
    let wv_out = read_nameless(&mut r).unwrap().unwrap();
    assert!(wv_out.get("baby_assets").is_none());

    // 3) wolf_sound_variant inline fallback for removed vanilla sound
    let mut adult = NbtTag::empty_compound();
    adult.insert(
        "hurt_sound",
        NbtTag::String("minecraft:entity.nautilus.ambient".to_owned()),
    );
    let mut wsv = NbtTag::empty_compound();
    wsv.insert("adult_sounds", adult);
    wsv.insert("baby_sounds", NbtTag::empty_compound());
    let mut wsvw = BufWriter::new();
    wsvw.write_string("minecraft:wolf_sound_variant");
    wsvw.write_varint(1);
    wsvw.write_string("minecraft:classic");
    wsvw.write_bool(true);
    write_nameless(&mut wsvw, Some(&wsv));
    let act = translate_preplay_clientbound(
        &reg,
        850,
        Version::V1_21_9,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        wsvw.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload: wsvp, .. } = act else {
        panic!("expected Rewrite");
    };
    let mut r = BufReader::new(&wsvp);
    let _ = r.read_string().unwrap();
    let _ = r.read_varint().unwrap();
    let _ = r.read_string().unwrap();
    assert!(r.read_bool().unwrap());
    let wsv_out = read_nameless(&mut r).unwrap().unwrap();
    assert!(wsv_out.get("baby_sounds").is_none());
    let hs = wsv_out.get("hurt_sound").unwrap();
    assert_eq!(
        hs.get_str("sound_id"),
        Some("minecraft:intentionally_empty")
    );

    // 4) Enchantment random_chance + entity_properties downgrade
    let mut chance_prov = NbtTag::empty_compound();
    chance_prov.insert("type", NbtTag::String("minecraft:from_int".to_owned()));
    chance_prov.insert("input", NbtTag::Int(1));
    let mut rc = NbtTag::empty_compound();
    rc.insert("type", NbtTag::String("minecraft:random_chance".to_owned()));
    rc.insert("chance", chance_prov);

    let mut pred = NbtTag::empty_compound();
    pred.insert(
        "minecraft:entity_type",
        NbtTag::String("minecraft:zombie".to_owned()),
    );
    pred.insert("minecraft:flags", NbtTag::empty_compound());
    let mut ep = NbtTag::empty_compound();
    ep.insert(
        "type",
        NbtTag::String("minecraft:entity_properties".to_owned()),
    );
    ep.insert("predicate", pred);

    let mut all_of = NbtTag::empty_compound();
    all_of.insert("type", NbtTag::String("minecraft:all_of".to_owned()));
    all_of.insert("terms", NbtTag::List(10, vec![rc, ep]));

    let mut post_attack = NbtTag::empty_compound();
    post_attack.insert("requirements", all_of);
    let mut effects = NbtTag::empty_compound();
    effects.insert("minecraft:post_attack", post_attack);
    let mut ench = NbtTag::empty_compound();
    ench.insert("effects", effects);

    let mut ew = BufWriter::new();
    ew.write_string("minecraft:enchantment");
    ew.write_varint(1);
    ew.write_string("minecraft:thorns");
    ew.write_bool(true);
    write_nameless(&mut ew, Some(&ench));
    let act = translate_preplay_clientbound(
        &reg,
        850,
        Version::V26_1,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        ew.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite {
        payload: ep_out, ..
    } = act
    else {
        panic!("expected Rewrite");
    };
    let mut er = BufReader::new(&ep_out);
    let _ = er.read_string().unwrap();
    let _ = er.read_varint().unwrap();
    let _ = er.read_string().unwrap();
    assert!(er.read_bool().unwrap());
    let ench_out = read_nameless(&mut er).unwrap().unwrap();
    let req_out = ench_out
        .get("effects")
        .unwrap()
        .get("minecraft:post_attack")
        .unwrap()
        .get("requirements")
        .unwrap();
    assert_eq!(req_out.get_str("condition"), Some("minecraft:all_of"));
    let NbtTag::List(_, terms) = req_out.get("terms").unwrap() else {
        panic!("expected terms list");
    };
    assert_eq!(
        terms[0].get_str("condition"),
        Some("minecraft:random_chance")
    );
    assert_eq!(terms[0].get_i32("chance"), Some(1));
    let pred_out = terms[1].get("predicate").unwrap();
    assert_eq!(pred_out.get_str("type"), Some("minecraft:zombie"));
    assert!(pred_out.get("flags").is_some());
    assert!(pred_out.get("minecraft:entity_type").is_none());
}

#[test]
fn misc_protocol_bug_fixes() {
    let reg = ConnRegistry::new();

    // 1) POT_DECORATIONS empty slots fall back to brick (1166 in 26.4), not oak_fence_gate (955)
    let mut pot_item = BufWriter::new();
    pot_item.write_varint(1); // count
    pot_item.write_varint(1); // item_id
    pot_item.write_varint(1); // 1 added component
    pot_item.write_varint(0); // 0 removed
    pot_item.write_varint(comp_26_4::POT_DECORATIONS);
    for _ in 0..4 {
        pot_item.write_bool(false);
    }
    let mut r = BufReader::new(pot_item.as_slice());
    let mut out = BufWriter::new();
    items::translate_slot_n2o(&mut r, &mut out, Version::V26_1).unwrap();
    let mut or = BufReader::new(out.as_slice());
    let _count = or.read_varint().unwrap();
    let _item = or.read_varint().unwrap();
    assert_eq!(or.read_varint().unwrap(), 1); // add len
    let _rem = or.read_varint().unwrap();
    let _mapped_pot_cid = or.read_varint().unwrap();
    assert_eq!(or.read_varint().unwrap(), 4);
    let expected_brick = mappings::remap_item_n2o(1166, Version::V26_1);
    for _ in 0..4 {
        assert_eq!(or.read_varint().unwrap(), expected_brick);
    }
    assert_eq!(or.remaining(), 0);

    // 2) CAN_PLACE_ON pre-filters unmapped exact matchers for >= 1.21.5 (no fake custom_data)
    let mut cp_item = BufWriter::new();
    cp_item.write_varint(1);
    cp_item.write_varint(1);
    cp_item.write_varint(1);
    cp_item.write_varint(0);
    cp_item.write_varint(comp_26_4::CAN_PLACE_ON);
    cp_item.write_varint(1); // 1 predicate
    cp_item.write_bool(false); // no blocks
    cp_item.write_bool(false); // no props
    cp_item.write_bool(false); // no nbt
    cp_item.write_varint(2); // 2 exact matchers: 1 unmapped (USE_EFFECTS) + 1 valid (CUSTOM_NAME)
    cp_item.write_varint(comp_26_4::USE_EFFECTS);
    cp_item.write_bool(false);
    cp_item.write_bool(false);
    cp_item.write_f32(1.0);
    cp_item.write_varint(comp_26_4::CUSTOM_NAME);
    write_nameless(&mut cp_item, Some(&NbtTag::String("Test".to_owned())));
    cp_item.write_varint(0); // 0 partial
    let mut r = BufReader::new(cp_item.as_slice());
    let mut out = BufWriter::new();
    items::translate_slot_n2o(&mut r, &mut out, Version::V1_21_5).unwrap();
    let mut or = BufReader::new(out.as_slice());
    let _ = or.read_varint().unwrap();
    let _ = or.read_varint().unwrap();
    assert_eq!(or.read_varint().unwrap(), 1);
    assert_eq!(or.read_varint().unwrap(), 0);
    let _cid = or.read_varint().unwrap();
    assert_eq!(or.read_varint().unwrap(), 1); // 1 predicate
    assert!(!or.read_bool().unwrap());
    assert!(!or.read_bool().unwrap());
    assert!(!or.read_bool().unwrap());
    assert_eq!(or.read_varint().unwrap(), 1); // pre-filtered from 2 -> 1!
    assert_eq!(
        or.read_varint().unwrap(),
        mappings::remap_data_component_n2o(comp_26_4::CUSTOM_NAME, Version::V1_21_5)
    );
    let _ = read_nameless(&mut or).unwrap();
    assert_eq!(or.read_varint().unwrap(), 0);
    assert_eq!(or.remaining(), 0);

    // 3) COMMANDS suggestion type 3: post_effects on 26.3, ask_server on <= 26.2
    let mut cmd_w = BufWriter::new();
    cmd_w.write_varint(1); // 1 node
    cmd_w.write_u8(0x10 | 0x02); // argument node + has_suggestions
    cmd_w.write_varint(0); // children
    cmd_w.write_string("effect");
    cmd_w.write_varint(arg_26_4::BOOL);
    cmd_w.write_varint(3); // sugg_id = 3 (post_effects)
    cmd_w.write_varint(0); // root
    for (v, expected) in [
        (Version::V26_3, "minecraft:post_effects"),
        (Version::V26_2, "minecraft:ask_server"),
        (Version::V1_21_4, "minecraft:ask_server"),
    ] {
        let PacketAction::Rewrite { payload, .. } =
            translate_play_clientbound(&reg, 900, v, cb_play::COMMANDS, cmd_w.as_slice()).unwrap()
        else {
            panic!("expected Rewrite for {v:?}");
        };
        let mut r = BufReader::new(&payload);
        assert_eq!(r.read_varint().unwrap(), 1);
        let _ = r.read_u8().unwrap();
        assert_eq!(r.read_varint().unwrap(), 0);
        assert_eq!(r.read_string().unwrap(), "effect");
        let _ = r.read_varint().unwrap();
        assert_eq!(r.read_string().unwrap(), expected);
        assert_eq!(r.read_varint().unwrap(), 0);
        assert_eq!(r.remaining(), 0);
    }

    // 4) ABSTRACT_MINECART & TURTLE 1.21.4 metadata fixes
    reg.with_conn(901, Version::V1_21_4, |c| {
        c.entity_types
            .insert(60, entity_26_4::COMMAND_BLOCK_MINECART);
        c.entity_types.insert(61, entity_26_4::TURTLE);
    });
    // Minecart with empty block state (0) -> drop idx 11, shift idx 13 -> 14
    let mut mc0 = BufWriter::new();
    mc0.write_varint(60);
    mc0.write_u8(11);
    mc0.write_varint(15); // OptBlockState
    mc0.write_varint(0);
    mc0.write_u8(13);
    mc0.write_varint(4); // String
    mc0.write_string("say hi");
    mc0.write_u8(0xFF);
    let act = translate_play_clientbound(
        &reg,
        901,
        Version::V1_21_4,
        cb_play::SET_ENTITY_DATA,
        mc0.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite");
    };
    let (_, mc0_entries) = decode_simple_entity_data(&payload);
    assert_eq!(
        mc0_entries,
        vec![(14, 4, DecodedMetaVal::String("say hi".to_owned()))]
    );

    // Minecart with non-zero block state (1) -> idx 11 VarInt, idx 14 command, idx 13 Bool(true)
    let mut mc1 = BufWriter::new();
    mc1.write_varint(60);
    mc1.write_u8(11);
    mc1.write_varint(15);
    mc1.write_varint(1);
    mc1.write_u8(13);
    mc1.write_varint(4);
    mc1.write_string("say hi");
    mc1.write_u8(0xFF);
    let act = translate_play_clientbound(
        &reg,
        901,
        Version::V1_21_4,
        cb_play::SET_ENTITY_DATA,
        mc1.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite");
    };
    let (_, mc1_entries) = decode_simple_entity_data(&payload);
    assert!(mc1_entries.contains(&(
        11,
        1,
        DecodedMetaVal::VarInt(mappings::remap_block_state(1, Version::V1_21_4))
    )));
    assert!(mc1_entries.contains(&(14, 4, DecodedMetaVal::String("say hi".to_owned()))));
    assert!(mc1_entries.contains(&(13, 8, DecodedMetaVal::Bool(true))));

    // Turtle 1.21.4: 26.4 idx 17 (age_locked) dropped, idx 18 -> 18, idx 21 -> 21 (NOT 24!)
    let mut tw = BufWriter::new();
    tw.write_varint(61);
    tw.write_u8(17);
    tw.write_varint(8);
    tw.write_bool(false);
    tw.write_u8(18);
    tw.write_varint(8);
    tw.write_bool(true);
    tw.write_u8(21);
    tw.write_varint(8);
    tw.write_bool(false);
    tw.write_u8(0xFF);
    let act = translate_play_clientbound(
        &reg,
        901,
        Version::V1_21_4,
        cb_play::SET_ENTITY_DATA,
        tw.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite");
    };
    let (_, turtle_entries) = decode_simple_entity_data(&payload);
    assert_eq!(
        turtle_entries,
        vec![
            (18, 8, DecodedMetaVal::Bool(true)),
            (21, 8, DecodedMetaVal::Bool(false)),
        ]
    );
}

#[test]
fn config_test_environment_test_instance_and_potion_tags() {
    let reg = ConnRegistry::new();

    // 1) test_environment: clock_time -> time_of_day (<= 1.21.11), rules dropped (<= 1.21.9)
    let mut rules = NbtTag::empty_compound();
    rules.insert("minecraft:advance_time", NbtTag::Byte(0));
    rules.insert("minecraft:random_tick_speed", NbtTag::Int(7));
    let mut game_rules = NbtTag::empty_compound();
    game_rules.insert("type", NbtTag::String("minecraft:game_rules".to_owned()));
    game_rules.insert("rules", rules);

    let mut clock_time = NbtTag::empty_compound();
    clock_time.insert("type", NbtTag::String("minecraft:clock_time".to_owned()));
    clock_time.insert("clock", NbtTag::String("minecraft:overworld".to_owned()));
    clock_time.insert("time", NbtTag::Int(18000));

    let mut weather = NbtTag::empty_compound();
    weather.insert("type", NbtTag::String("minecraft:weather".to_owned()));
    weather.insert("weather", NbtTag::String("thunder".to_owned()));

    let mut func = NbtTag::empty_compound();
    func.insert("type", NbtTag::String("minecraft:function".to_owned()));
    func.insert(
        "setup",
        NbtTag::String("pumpkin:test_environment_setup".to_owned()),
    );

    let mut test_env = NbtTag::empty_compound();
    test_env.insert("type", NbtTag::String("minecraft:all_of".to_owned()));
    test_env.insert(
        "definitions",
        NbtTag::List(10, vec![game_rules, clock_time, weather, func]),
    );

    let mut tew = BufWriter::new();
    tew.write_string("minecraft:test_environment");
    tew.write_varint(1);
    tew.write_string("pumpkin:environment_with_function");
    tew.write_bool(true);
    write_nameless(&mut tew, Some(&test_env));

    // V1_21_11: keeps rules-based game_rules, rewrites clock_time -> time_of_day
    let act = translate_preplay_clientbound(
        &reg,
        910,
        Version::V1_21_11,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        tew.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite for V1_21_11");
    };
    let mut r = BufReader::new(&payload);
    assert_eq!(r.read_string().unwrap(), "minecraft:test_environment");
    assert_eq!(r.read_varint().unwrap(), 1);
    assert_eq!(
        r.read_string().unwrap(),
        "pumpkin:environment_with_function"
    );
    assert!(r.read_bool().unwrap());
    let env_12111 = read_nameless(&mut r).unwrap().unwrap();
    let NbtTag::List(_, defs_12111) = env_12111.get("definitions").unwrap() else {
        panic!("expected definitions list");
    };
    assert_eq!(defs_12111.len(), 4);
    assert_eq!(defs_12111[0].get_str("type"), Some("minecraft:game_rules"));
    assert!(defs_12111[0].get("rules").is_some());
    assert_eq!(defs_12111[1].get_str("type"), Some("minecraft:time_of_day"));
    assert!(defs_12111[1].get("clock").is_none());
    assert_eq!(defs_12111[1].get_i32("time"), Some(18000));
    assert_eq!(defs_12111[2].get_str("type"), Some("minecraft:weather"));
    assert_eq!(defs_12111[3].get_str("type"), Some("minecraft:function"));

    // V1_21_9: downgrades rules-based game_rules to empty all_of and clock_time -> time_of_day
    let act = translate_preplay_clientbound(
        &reg,
        911,
        Version::V1_21_9,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        tew.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite for V1_21_9");
    };
    let mut r = BufReader::new(&payload);
    let _ = r.read_string().unwrap();
    let _ = r.read_varint().unwrap();
    let _ = r.read_string().unwrap();
    assert!(r.read_bool().unwrap());
    let env_1219 = read_nameless(&mut r).unwrap().unwrap();
    let NbtTag::List(_, defs_1219) = env_1219.get("definitions").unwrap() else {
        panic!("expected definitions list");
    };
    assert_eq!(defs_1219.len(), 4);
    assert_eq!(defs_1219[0].get_str("type"), Some("minecraft:all_of"));
    let NbtTag::List(_, empty_defs) = defs_1219[0].get("definitions").unwrap() else {
        panic!("expected empty definitions");
    };
    assert!(empty_defs.is_empty());
    assert_eq!(defs_1219[1].get_str("type"), Some("minecraft:time_of_day"));
    assert!(defs_1219[1].get("clock").is_none());
    assert_eq!(defs_1219[1].get_i32("time"), Some(18000));

    // V26_1: passes untouched
    assert!(matches!(
        translate_preplay_clientbound(
            &reg,
            912,
            Version::V26_1,
            PrePlayState::Config,
            cb_config::REGISTRY_DATA,
            tew.as_slice(),
        )
        .unwrap(),
        PacketAction::Pass
    ));

    // V1_21_4: cancelled completely
    assert!(matches!(
        translate_preplay_clientbound(
            &reg,
            913,
            Version::V1_21_4,
            PrePlayState::Config,
            cb_config::REGISTRY_DATA,
            tew.as_slice(),
        )
        .unwrap(),
        PacketAction::Cancel { .. }
    ));

    // 2) test_instance: string reference kept; inline clock_time rewritten to time_of_day
    let mut always_pass = NbtTag::empty_compound();
    always_pass.insert("type", NbtTag::String("minecraft:function".to_owned()));
    always_pass.insert(
        "environment",
        NbtTag::String("minecraft:default".to_owned()),
    );
    always_pass.insert("structure", NbtTag::String("minecraft:empty".to_owned()));

    let mut inline_ct = NbtTag::empty_compound();
    inline_ct.insert("type", NbtTag::String("minecraft:clock_time".to_owned()));
    inline_ct.insert("clock", NbtTag::String("minecraft:overworld".to_owned()));
    inline_ct.insert("time", NbtTag::Int(6000));
    let mut inline_env = NbtTag::empty_compound();
    inline_env.insert("type", NbtTag::String("minecraft:all_of".to_owned()));
    inline_env.insert("definitions", NbtTag::List(10, vec![inline_ct]));

    let mut inline_inst = NbtTag::empty_compound();
    inline_inst.insert("type", NbtTag::String("minecraft:function".to_owned()));
    inline_inst.insert("environment", inline_env);
    inline_inst.insert("structure", NbtTag::String("minecraft:empty".to_owned()));

    let mut tiw = BufWriter::new();
    tiw.write_string("minecraft:test_instance");
    tiw.write_varint(2);
    tiw.write_string("minecraft:always_pass");
    tiw.write_bool(true);
    write_nameless(&mut tiw, Some(&always_pass));
    tiw.write_string("pumpkin:inline_environment");
    tiw.write_bool(true);
    write_nameless(&mut tiw, Some(&inline_inst));

    let act = translate_preplay_clientbound(
        &reg,
        914,
        Version::V1_21_11,
        PrePlayState::Config,
        cb_config::REGISTRY_DATA,
        tiw.as_slice(),
    )
    .unwrap();
    let PacketAction::Rewrite { payload, .. } = act else {
        panic!("expected Rewrite for test_instance");
    };
    let mut r = BufReader::new(&payload);
    assert_eq!(r.read_string().unwrap(), "minecraft:test_instance");
    assert_eq!(r.read_varint().unwrap(), 2);
    assert_eq!(r.read_string().unwrap(), "minecraft:always_pass");
    assert!(r.read_bool().unwrap());
    let inst0 = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(inst0.get_str("environment"), Some("minecraft:default"));
    assert_eq!(r.read_string().unwrap(), "pumpkin:inline_environment");
    assert!(r.read_bool().unwrap());
    let inst1 = read_nameless(&mut r).unwrap().unwrap();
    let env1 = inst1.get("environment").unwrap();
    let NbtTag::List(_, defs) = env1.get("definitions").unwrap() else {
        panic!("expected inline definitions");
    };
    assert_eq!(defs[0].get_str("type"), Some("minecraft:time_of_day"));
    assert!(defs[0].get("clock").is_none());
    assert_eq!(defs[0].get_i32("time"), Some(6000));

    // 3) UPDATE_TAGS potion remapping drops 26.4-only potion IDs (46, 47) on <= 26.3
    let mut ptw = BufWriter::new();
    ptw.write_varint(1);
    ptw.write_string("minecraft:potion");
    ptw.write_varint(1);
    ptw.write_string("minecraft:tradeable");
    ptw.write_varint(5);
    for id in [0, 4, 45, 46, 47] {
        ptw.write_varint(id);
    }
    for v in [Version::V1_21_11, Version::V26_3] {
        let act = translate_preplay_clientbound(
            &reg,
            915,
            v,
            PrePlayState::Config,
            cb_config::UPDATE_TAGS,
            ptw.as_slice(),
        )
        .unwrap();
        let PacketAction::Rewrite { payload, .. } = act else {
            panic!("expected Rewrite for {v:?}");
        };
        let mut r = BufReader::new(&payload);
        assert_eq!(r.read_varint().unwrap(), 1);
        assert_eq!(r.read_string().unwrap(), "minecraft:potion");
        assert_eq!(r.read_varint().unwrap(), 1);
        assert_eq!(r.read_string().unwrap(), "minecraft:tradeable");
        let n = r.read_varint().unwrap();
        let mut ids = Vec::new();
        for _ in 0..n {
            ids.push(r.read_varint().unwrap());
        }
        assert_eq!(ids, vec![0, 4, 45]);
        assert_eq!(r.remaining(), 0);
    }
}

#[test]
fn v26_4_passthrough_and_set_game_rule_26_4_1() {
    let reg = ConnRegistry::new();

    // Login keeps session_id, options byte, and CApplyOptions for 26.4 on 26.4.1 host
    let mut lw = BufWriter::new();
    lw.write_bytes(&[1u8; 16]);
    lw.write_string("Steve");
    lw.write_varint(0);
    lw.write_bytes(&[2u8; 16]);
    lw.write_u8(3);
    assert_eq!(
        translate_preplay_clientbound(
            &reg,
            920,
            Version::V26_4,
            PrePlayState::Login,
            2,
            lw.as_slice(),
        )
        .unwrap(),
        PacketAction::Pass
    );
    assert_eq!(
        translate_preplay_clientbound(&reg, 920, Version::V26_4, PrePlayState::Login, 6, &[1])
            .unwrap(),
        PacketAction::Pass
    );

    // Config passes through unchanged (including registries removed in <= 26.3)
    let mut rw = BufWriter::new();
    rw.write_string("minecraft:block_sound_set");
    rw.write_varint(0);
    assert_eq!(
        translate_preplay_clientbound(
            &reg,
            920,
            Version::V26_4,
            PrePlayState::Config,
            cb_config::REGISTRY_DATA,
            rw.as_slice(),
        )
        .unwrap(),
        PacketAction::Pass
    );
    assert_eq!(
        translate_preplay_serverbound(
            &reg,
            920,
            Version::V26_4,
            PrePlayState::Config,
            sb_config::FINISH_CONFIGURATION,
            &[],
        )
        .unwrap(),
        PacketAction::Pass
    );

    // Identity mappings and bounds checks for 26.4
    assert_eq!(mappings::remap_block_state(1234, Version::V26_4), 1234);
    let bs_table = mappings::block_state_table(Version::V26_4);
    assert_eq!(bs_table.len(), usize::from(BLOCK_STATE_COUNTS[9]));
    assert_eq!(bs_table[1234], 1234);
    assert_eq!(
        mappings::remap_name(
            "sounds",
            "minecraft:entity.nautilus.ambient",
            Version::V26_4
        ),
        Some("minecraft:entity.nautilus.ambient".to_owned())
    );
    assert_eq!(
        mappings::remap_cb_play(cb_play::LOGIN, Version::V26_4),
        Some(cb_play::LOGIN)
    );
    assert_eq!(mappings::remap_cb_play(145, Version::V26_4), None);
    assert_eq!(mappings::remap_sb_play(69, Version::V26_4), None);
    assert_eq!(mappings::remap_cb_config(22, Version::V26_4), None);
    assert_eq!(mappings::remap_sb_config(10, Version::V26_4), None);

    // PLAYER_ACTION status 7 is NOT shifted for 26.4, while 26.3 shifts it to 8
    let mut pa = BufWriter::new();
    pa.write_varint(7);
    pa.write_i64(0);
    pa.write_u8(0);
    pa.write_varint(0);
    assert_eq!(
        translate_play_serverbound(
            &reg,
            920,
            Version::V26_4,
            sb_play::PLAYER_ACTION,
            pa.as_slice(),
        )
        .unwrap(),
        PacketAction::Pass
    );
    let PacketAction::Rewrite { payload: pa263, .. } = translate_play_serverbound(
        &reg,
        921,
        Version::V26_3,
        sb_play::PLAYER_ACTION,
        pa.as_slice(),
    )
    .unwrap() else {
        panic!("expected Rewrite for 26.3 PLAYER_ACTION");
    };
    assert_eq!(BufReader::new(&pa263).read_varint().unwrap(), 8);

    // SET_GAME_RULE translates (String, String) -> (VarInt id, String) across 26.1..=26.4
    let mut gr = BufWriter::new();
    let entries = [
        ("command_blocks_work", "true"),
        ("minecraft:command_block_output", "false"),
        ("spawner_blocks_work", "true"),
        ("minecraft:spawn_mobs", "false"),
        ("unknown_rule", "1"),
        ("water_source_conversion", "true"),
    ];
    gr.write_varint(entries.len() as i32);
    for (k, val) in entries {
        gr.write_string(k);
        gr.write_string(val);
    }

    for (v, client_id) in [
        (Version::V26_1, 57),
        (Version::V26_2, 57),
        (Version::V26_3, sb_play::SET_GAME_RULE),
        (Version::V26_4, sb_play::SET_GAME_RULE),
    ] {
        let act = translate_play_serverbound(&reg, 922, v, client_id, gr.as_slice()).unwrap();
        let PacketAction::Rewrite {
            packet_id, payload, ..
        } = act
        else {
            panic!("expected Rewrite for {v:?} SET_GAME_RULE");
        };
        assert_eq!(packet_id, sb_play::SET_GAME_RULE);
        let mut r = BufReader::new(&payload);
        assert_eq!(r.read_varint().unwrap(), 5);
        let mut decoded = Vec::new();
        for _ in 0..5 {
            decoded.push((r.read_varint().unwrap(), r.read_string().unwrap()));
        }
        assert_eq!(
            decoded,
            vec![
                (5, "true".to_owned()),
                (6, "false".to_owned()),
                (46, "true".to_owned()),
                (47, "false".to_owned()),
                (58, "true".to_owned()),
            ]
        );
        assert_eq!(r.remaining(), 0);
    }
}

fn build_mod_list_payload(channel: &str, mod_id: &str, prop_id: &str) -> Vec<u8> {
    let mut w = BufWriter::new();
    w.write_string(channel);
    w.write_varint(1);
    w.write_string(mod_id);
    w.write_varint(1);
    w.write_string(prop_id);
    w.write_string("1.0");
    w.into_vec()
}

#[test]
fn s778_779_set_game_rule_edge_cases_and_mod_list() {
    let reg = ConnRegistry::new();

    // :rule empty namespace resolves to minecraft; foreign namespace & values > 64 UTF-16 units drop
    let val_64_ascii = "a".repeat(64);
    let val_65_ascii = "a".repeat(65);
    let val_64_utf16_emoji = "😀".repeat(32); // 32 * 2 = 64 UTF-16 code units
    let val_66_utf16_emoji = "😀".repeat(33); // 33 * 2 = 66 UTF-16 code units

    let mut gr = BufWriter::new();
    let entries = [
        (":keep_inventory", val_64_ascii.as_str()),
        ("minecraft:pvp", val_64_utf16_emoji.as_str()),
        ("raids", val_65_ascii.as_str()),
        ("mob_drops", val_66_utf16_emoji.as_str()),
        ("mymod:keep_inventory", "true"),
        ("minecraft:not_a_rule", "true"),
    ];
    gr.write_varint(entries.len() as i32);
    for (k, val) in entries {
        gr.write_string(k);
        gr.write_string(val);
    }
    let PacketAction::Rewrite {
        packet_id, payload, ..
    } = translate_play_serverbound(
        &reg,
        930,
        Version::V26_4,
        sb_play::SET_GAME_RULE,
        gr.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite for filtered SET_GAME_RULE");
    };
    assert_eq!(packet_id, sb_play::SET_GAME_RULE);
    let mut r = BufReader::new(&payload);
    assert_eq!(r.read_varint().unwrap(), 2);
    assert_eq!(r.read_varint().unwrap(), 18); // keep_inventory
    assert_eq!(r.read_string().unwrap(), val_64_ascii);
    assert_eq!(r.read_varint().unwrap(), 38); // pvp
    assert_eq!(r.read_string().unwrap(), val_64_utf16_emoji);
    assert_eq!(r.remaining(), 0);

    // All-invalid / empty SET_GAME_RULE is cancelled rather than sending 0 entries
    let mut empty_gr = BufWriter::new();
    empty_gr.write_varint(1);
    empty_gr.write_string("mymod:keep_inventory");
    empty_gr.write_string("true");
    assert_eq!(
        translate_play_serverbound(
            &reg,
            930,
            Version::V26_4,
            sb_play::SET_GAME_RULE,
            empty_gr.as_slice(),
        )
        .unwrap(),
        PacketAction::Cancel { extras: Vec::new() }
    );

    // >256 entries deduplicate last-write-wins so output fits 26.4.1's 256-entry cap
    let mut big_gr = BufWriter::new();
    big_gr.write_varint(300);
    for i in 0..300 {
        if i % 2 == 0 {
            big_gr.write_string("keep_inventory");
            big_gr.write_string(&format!("v{i}"));
        } else {
            big_gr.write_string(":pvp");
            big_gr.write_string(&format!("p{i}"));
        }
    }
    let PacketAction::Rewrite { payload, .. } = translate_play_serverbound(
        &reg,
        930,
        Version::V26_4,
        sb_play::SET_GAME_RULE,
        big_gr.as_slice(),
    )
    .unwrap() else {
        panic!("expected Rewrite for deduplicated SET_GAME_RULE");
    };
    let mut br = BufReader::new(&payload);
    assert_eq!(br.read_varint().unwrap(), 2);
    assert_eq!(br.read_varint().unwrap(), 18);
    assert_eq!(br.read_string().unwrap(), "v298");
    assert_eq!(br.read_varint().unwrap(), 38);
    assert_eq!(br.read_string().unwrap(), "p299");
    assert_eq!(br.remaining(), 0);

    // Impossible declared count fails cleanly instead of preallocating
    let mut bogus_gr = BufWriter::new();
    bogus_gr.write_varint(500);
    assert!(
        translate_play_serverbound(
            &reg,
            930,
            Version::V26_4,
            sb_play::SET_GAME_RULE,
            bogus_gr.as_slice(),
        )
        .is_err()
    );

    // Native 26.4.1 SET_GAME_RULE payloads (VarInt rule_id, String value) pass through when
    // Pumpkin's WIT 0.2.1 maps both 26.4 and 26.4.1 connections to JavaMinecraftVersion::V264.
    let mut native_rule0 = BufWriter::new();
    native_rule0.write_varint(1);
    native_rule0.write_varint(0); // advance_time
    native_rule0.write_string("false");
    assert_eq!(
        translate_play_serverbound(
            &reg,
            930,
            Version::V26_4,
            sb_play::SET_GAME_RULE,
            native_rule0.as_slice(),
        )
        .unwrap(),
        PacketAction::Pass
    );

    let mut native_multi = BufWriter::new();
    native_multi.write_varint(2);
    native_multi.write_varint(18); // keep_inventory
    native_multi.write_string("true");
    native_multi.write_varint(38); // pvp
    native_multi.write_string("false");
    assert_eq!(
        translate_play_serverbound(
            &reg,
            930,
            Version::V26_4,
            sb_play::SET_GAME_RULE,
            native_multi.as_slice(),
        )
        .unwrap(),
        PacketAction::Pass
    );

    // Contrived 26.4 payload whose first key byte is ':' (58) with 54-char value still translates
    let val_54 = "x".repeat(54);
    let mut colon_gr = BufWriter::new();
    colon_gr.write_varint(1);
    colon_gr.write_string(":pvp");
    colon_gr.write_string(&val_54);
    let PacketAction::Rewrite {
        payload: colon_out, ..
    } = translate_play_serverbound(
        &reg,
        930,
        Version::V26_4,
        sb_play::SET_GAME_RULE,
        colon_gr.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite for 26.4 :pvp SET_GAME_RULE");
    };
    let mut cr = BufReader::new(&colon_out);
    assert_eq!(cr.read_varint().unwrap(), 1);
    assert_eq!(cr.read_varint().unwrap(), 38);
    assert_eq!(cr.read_string().unwrap(), val_54);
    assert_eq!(cr.remaining(), 0);

    // minecraft:mod_list filtering in both Configuration and Play across versions
    let ok_mod = build_mod_list_payload("minecraft:mod_list", &"a".repeat(256), &"b".repeat(64));
    let long_mod = build_mod_list_payload("minecraft:mod_list", &"a".repeat(257), "v");
    let long_prop = build_mod_list_payload(":mod_list", "mod", &"b".repeat(65));
    let mut brand = BufWriter::new();
    brand.write_string("minecraft:brand");
    brand.write_string("vanilla");

    for (v, play_cp_id) in [
        (Version::V1_21_4, 20),
        (Version::V1_21_11, 21),
        (Version::V26_3, 22),
        (Version::V26_4, 22),
    ] {
        // Config state
        assert_eq!(
            translate_preplay_serverbound(
                &reg,
                931,
                v,
                PrePlayState::Config,
                sb_config::CUSTOM_PAYLOAD,
                &ok_mod,
            )
            .unwrap(),
            PacketAction::Pass
        );
        assert_eq!(
            translate_preplay_serverbound(
                &reg,
                931,
                v,
                PrePlayState::Config,
                sb_config::CUSTOM_PAYLOAD,
                &long_mod,
            )
            .unwrap(),
            PacketAction::Cancel { extras: Vec::new() }
        );
        assert_eq!(
            translate_preplay_serverbound(
                &reg,
                931,
                v,
                PrePlayState::Config,
                sb_config::CUSTOM_PAYLOAD,
                &long_prop,
            )
            .unwrap(),
            PacketAction::Cancel { extras: Vec::new() }
        );

        // Play state
        let ok_play = translate_play_serverbound(&reg, 931, v, play_cp_id, &ok_mod).unwrap();
        assert!(!matches!(ok_play, PacketAction::Cancel { .. }));
        assert_eq!(
            translate_play_serverbound(&reg, 931, v, play_cp_id, &long_mod).unwrap(),
            PacketAction::Cancel { extras: Vec::new() }
        );
        assert_eq!(
            translate_play_serverbound(&reg, 931, v, play_cp_id, &long_prop).unwrap(),
            PacketAction::Cancel { extras: Vec::new() }
        );
        let brand_play =
            translate_play_serverbound(&reg, 931, v, play_cp_id, brand.as_slice()).unwrap();
        assert!(!matches!(brand_play, PacketAction::Cancel { .. }));
    }
}

#[test]
fn diagnostics_bounded_rate_limiting_and_summary() {
    // Live warning rate limiting: 1..=ANNOUNCE_FAULTS announce, next is notice, rest suppressed
    let mut diag = ConnDiag::new();
    for i in 1..=ANNOUNCE_FAULTS {
        assert_eq!(
            diag.record_fault(PacketState::Play, PacketBound::Clientbound, 47, "eof"),
            FaultAnnouncement::Announce { occurrence: i }
        );
    }
    assert_eq!(
        diag.record_fault(PacketState::Play, PacketBound::Clientbound, 47, "eof2"),
        FaultAnnouncement::SuppressedNotice {
            occurrence: ANNOUNCE_FAULTS + 1
        }
    );
    assert_eq!(
        diag.record_fault(PacketState::Play, PacketBound::Clientbound, 47, "eof3"),
        FaultAnnouncement::Suppressed
    );
    assert_eq!(diag.fault_events.len(), 1);
    assert_eq!(diag.fault_events[0].first_error, "eof");
    assert_eq!(diag.fault_events[0].last_error, "eof3");

    // Routine drops are bounded separately and cannot crowd out faults
    let mut bounded = ConnDiag::new();
    for id in 0..(MAX_DROPS as i32 + 16) {
        bounded.record_drop(PacketState::Play, PacketBound::Clientbound, id);
    }
    assert_eq!(bounded.drop_events.len(), MAX_DROPS);
    assert_eq!(bounded.untracked_drops, 16);
    assert_eq!(bounded.dropped, MAX_DROPS as u64 + 16);

    for id in 0..(MAX_EVENTS as i32 + 10) {
        let ann = bounded.record_fault(PacketState::Play, PacketBound::Clientbound, id, "err");
        if (id as usize) < MAX_EVENTS {
            assert_eq!(ann, FaultAnnouncement::Announce { occurrence: 1 });
        } else {
            assert_eq!(ann, FaultAnnouncement::Suppressed);
        }
    }
    assert_eq!(bounded.fault_events.len(), MAX_EVENTS);
    assert_eq!(bounded.untracked_faults, 10);

    // Message clipping is UTF-8 boundary safe
    let long_utf8 = "ă".repeat(MAX_MESSAGE); // 2 bytes per char -> 480 bytes
    let clipped = clip_message(&long_utf8);
    assert!(clipped.ends_with("..."));
    assert!(clipped.len() <= MAX_MESSAGE + 3);

    // Packet names resolve host and version-remapped serverbound packet IDs
    assert_eq!(
        packet_name(
            Version::V1_21_11,
            PacketState::Play,
            PacketBound::Clientbound,
            cb_play::LEVEL_CHUNK_WITH_LIGHT,
        ),
        "level_chunk_with_light"
    );
    assert_eq!(
        packet_name(
            Version::V1_21_4,
            PacketState::Play,
            PacketBound::Serverbound,
            20,
        ),
        "custom_payload"
    );
    assert_eq!(
        packet_name(
            Version::V26_1,
            PacketState::Play,
            PacketBound::Serverbound,
            57,
        ),
        "set_game_rule"
    );

    // Tracked translation records into ConnRegistry and produces Display + JSON summary on leave
    let reg = ConnRegistry::new();
    let (res, ann) = translate_preplay_clientbound_tracked(
        &reg,
        940,
        Version::V1_21_11,
        PrePlayState::Login,
        2,
        &[0u8; 4],
    );
    assert!(res.is_err());
    assert_eq!(ann, FaultAnnouncement::Announce { occurrence: 1 });
    let summary = reg.remove_with_summary(940).unwrap();
    assert!(summary.has_faults());
    assert_eq!(summary.diag.faults, 1);
    let text = summary.to_string();
    assert!(text.contains("login_finished"));
    assert!(text.contains("faults=1"));
    let json = summary.to_json();
    assert!(json.contains("\"kind\":\"summary\""));
    assert!(json.contains("\"name\":\"login_finished\""));
    assert!(reg.remove_with_summary(940).is_none());
}

fn build_container_slot_26_4(item_id: i32, add_components: &[(i32, &[u8])]) -> Vec<u8> {
    let mut w = BufWriter::new();
    w.write_varint(0); // window_id
    w.write_varint(1); // state_id
    w.write_i16(36); // hotbar slot 0
    w.write_varint(1); // count
    w.write_varint(item_id);
    w.write_varint(add_components.len() as i32);
    w.write_varint(0); // removed
    for &(cid, bytes) in add_components {
        w.write_varint(cid);
        w.write_bytes(bytes);
    }
    w.into_vec()
}

#[test]
fn item_resource_pack_opt_in_delivery_injection_and_roundtrip() {
    // 1) Default config is disabled and produces zero pack delivery or item injections
    let default_cfg = ResourcePackConfig::from_toml(DEFAULT_CONFIG_TOML).unwrap();
    assert!(!default_cfg.enabled);
    for v in Version::ALL {
        assert!(default_cfg.resolve_for(v).is_none());
    }

    let disabled_reg = ConnRegistry::new();
    let login_payload = build_login_26_4_payload(42);
    let PacketAction::Rewrite { extras, .. } = translate_play_clientbound(
        &disabled_reg,
        950,
        Version::V1_21_4,
        cb_play::LOGIN,
        &login_payload,
    )
    .unwrap() else {
        panic!("expected Rewrite for disabled LOGIN");
    };
    assert!(extras.is_empty());

    // copper_sword = 1053 in 26.4 (added in 1.21.9)
    // With resource pack disabled, NO item_model/equippable is injected, only fallback item_name
    // and the always-on PumpkinVia custom_data preservation marker.
    let copper_sword_slot = build_container_slot_26_4(1053, &[]);
    let PacketAction::Rewrite { payload, .. } = translate_play_clientbound(
        &disabled_reg,
        950,
        Version::V1_21_4,
        cb_play::CONTAINER_SET_SLOT,
        &copper_sword_slot,
    )
    .unwrap() else {
        panic!("expected Rewrite for disabled slot");
    };
    let mut r = BufReader::new(&payload);
    assert_eq!(r.read_varint().unwrap(), 0);
    assert_eq!(r.read_varint().unwrap(), 1);
    assert_eq!(r.read_i16().unwrap(), 36);
    assert_eq!(r.read_varint().unwrap(), 1); // count
    let _mapped_item = r.read_varint().unwrap();
    assert_eq!(r.read_varint().unwrap(), 2); // fallback item_name + PumpkinVia custom_data
    assert_eq!(r.read_varint().unwrap(), 0);
    assert_eq!(r.read_varint().unwrap(), 6); // 1.21.4 ITEM_NAME (no ITEM_MODEL 7!)
    let fallback_name = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(fallback_name.get_str("fallback"), Some("Copper Sword"));
    assert_eq!(r.read_varint().unwrap(), 0); // CUSTOM_DATA
    let pv_cd = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(
        pv_cd
            .get(items::PV_CUSTOM_DATA_KEY)
            .and_then(|t| t.get_i32("id")),
        Some(1053)
    );
    assert_eq!(r.remaining(), 0);

    // 2) TOML parser supports templates, per-version overrides, and rejects invalid SHA-1 / keys
    let parsed = ResourcePackConfig::from_toml(
        r#"
[resource_pack]
enabled = true
url = "https://cdn.example/items-{version}-{protocol}.zip"
sha1 = "0123456789ABCDEF0123456789abcdef01234567"
forced = true
prompt = "Load newer item textures?"
inject_item_names = true

[resource_pack.versions."1.21.4"]
url = "https://cdn.example/override-1214.zip"
sha1 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
"#,
    )
    .unwrap();
    assert!(parsed.enabled);
    assert!(parsed.resolve_for(Version::V26_4).is_none());
    let pack_1214 = parsed.resolve_for(Version::V1_21_4).unwrap();
    assert_eq!(pack_1214.url, "https://cdn.example/override-1214.zip");
    assert_eq!(pack_1214.sha1, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let pack_12111 = parsed.resolve_for(Version::V1_21_11).unwrap();
    assert_eq!(pack_12111.url, "https://cdn.example/items-1.21.11-774.zip");
    assert_eq!(pack_12111.sha1, "0123456789abcdef0123456789abcdef01234567");
    assert!(ResourcePackConfig::from_toml("[resource_pack]\nsha1 = \"bad\"").is_err());
    assert!(ResourcePackConfig::from_toml("[resource_pack]\nnope = true").is_err());

    // 3) Enabled pack pushes RESOURCE_PACK_PUSH on LOGIN for 1.21.4..=26.3, not 26.4
    let reg = ConnRegistry::with_resource_pack(parsed);
    for v in Version::ALL {
        let cid = 960 + v.index() as u64;
        let act = translate_play_clientbound(&reg, cid, v, cb_play::LOGIN, &login_payload).unwrap();
        if v == Version::V26_4 {
            assert_eq!(act, PacketAction::Pass);
            continue;
        }
        let PacketAction::Rewrite { extras, .. } = act else {
            panic!("expected Rewrite for {v:?} LOGIN");
        };
        assert_eq!(extras.len(), 1);
        assert_eq!(
            extras[0].packet_id,
            mappings::remap_cb_play(cb_play::RESOURCE_PACK_PUSH, v).unwrap()
        );
        let mut pr = BufReader::new(&extras[0].payload);
        let uuid = pr.read_uuid().unwrap();
        assert_eq!(uuid[6] >> 4, 5); // UUID v5
        assert!(!pr.read_string().unwrap().is_empty());
        assert_eq!(pr.read_string().unwrap().len(), 40);
        assert!(pr.read_bool().unwrap()); // forced
        assert!(pr.read_bool().unwrap()); // has_prompt
        let prompt_nbt = read_nameless(&mut pr).unwrap().unwrap();
        assert_eq!(
            prompt_nbt.get_str("text"),
            Some("Load newer item textures?")
        );
        assert_eq!(pr.remaining(), 0);
    }

    // 4) copper_sword (1053) injects item_model + item_name on 1.21.4, NOT on 1.21.9+
    let PacketAction::Rewrite {
        payload: cs_1214, ..
    } = translate_play_clientbound(
        &reg,
        960,
        Version::V1_21_4,
        cb_play::CONTAINER_SET_SLOT,
        &copper_sword_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r = BufReader::new(&cs_1214);
    assert_eq!(r.read_varint().unwrap(), 0);
    assert_eq!(r.read_varint().unwrap(), 1);
    assert_eq!(r.read_i16().unwrap(), 36);
    assert_eq!(r.read_varint().unwrap(), 1);
    let _standin = r.read_varint().unwrap();
    assert_eq!(r.read_varint().unwrap(), 3); // item_model + item_name + custom_data marker
    assert_eq!(r.read_varint().unwrap(), 0);
    assert_eq!(r.read_varint().unwrap(), 7); // 1.21.4 ITEM_MODEL
    assert_eq!(r.read_string().unwrap(), "pumpkinvia:copper_sword");
    assert_eq!(r.read_varint().unwrap(), 6); // 1.21.4 ITEM_NAME
    let name_tag = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(
        name_tag.get_str("translate"),
        Some("pumpkinvia.item.copper_sword")
    );
    assert_eq!(name_tag.get_str("fallback"), Some("Copper Sword"));
    assert_eq!(r.read_varint().unwrap(), 0); // CUSTOM_DATA
    let cd_tag = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(
        cd_tag
            .get(items::PV_CUSTOM_DATA_KEY)
            .and_then(|t| t.get_i32("id")),
        Some(1053)
    );
    assert_eq!(r.remaining(), 0);

    // On 1.21.9, copper_sword exists natively -> 0 components injected
    let PacketAction::Rewrite {
        payload: cs_1219, ..
    } = translate_play_clientbound(
        &reg,
        964,
        Version::V1_21_9,
        cb_play::CONTAINER_SET_SLOT,
        &copper_sword_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r9 = BufReader::new(&cs_1219);
    let _ = (
        r9.read_varint().unwrap(),
        r9.read_varint().unwrap(),
        r9.read_i16().unwrap(),
        r9.read_varint().unwrap(),
        r9.read_varint().unwrap(),
    );
    assert_eq!(r9.read_varint().unwrap(), 0); // native item untouched

    // 5) copper_helmet (1095) injects item_model + item_name + equippable on 1.21.6
    let copper_helmet_slot = build_container_slot_26_4(1095, &[]);
    let PacketAction::Rewrite {
        payload: ch_1216, ..
    } = translate_play_clientbound(
        &reg,
        962,
        Version::V1_21_6,
        cb_play::CONTAINER_SET_SLOT,
        &copper_helmet_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r6 = BufReader::new(&ch_1216);
    let _ = (
        r6.read_varint().unwrap(),
        r6.read_varint().unwrap(),
        r6.read_i16().unwrap(),
        r6.read_varint().unwrap(),
        r6.read_varint().unwrap(),
    );
    assert_eq!(r6.read_varint().unwrap(), 4); // item_model + item_name + equippable + custom_data
    assert_eq!(r6.read_varint().unwrap(), 0);
    assert_eq!(r6.read_varint().unwrap(), 7);
    assert_eq!(r6.read_string().unwrap(), "pumpkinvia:copper_helmet");
    assert_eq!(r6.read_varint().unwrap(), 6);
    let _ = read_nameless(&mut r6).unwrap();
    assert_eq!(r6.read_varint().unwrap(), 28); // 1.21.6 EQUIPPABLE
    assert_eq!(r6.read_varint().unwrap(), 4); // HEAD slot
    assert_eq!(r6.read_varint().unwrap(), 0); // inline sound
    assert_eq!(r6.read_string().unwrap(), "minecraft:item.armor.equip_iron");
    assert!(!r6.read_bool().unwrap()); // no range
    assert!(r6.read_bool().unwrap()); // has asset_id
    assert_eq!(r6.read_string().unwrap(), "pumpkinvia:copper");

    // 6) Explicit server ITEM_MODEL & CUSTOM_NAME are preserved, never overwritten;
    //    custom_data marker is still attached so Creative roundtrip keeps the real 26.4 ID.
    let mut custom_model = BufWriter::new();
    custom_model.write_string("myserver:custom_blade");
    let mut custom_name = BufWriter::new();
    let mut cn_tag = NbtTag::empty_compound();
    cn_tag.insert("text", NbtTag::String("Excalibur".to_owned()));
    write_nameless(&mut custom_name, Some(&cn_tag));
    let explicit_slot = build_container_slot_26_4(
        1053,
        &[
            (comp_26_4::ITEM_MODEL, custom_model.as_slice()),
            (comp_26_4::CUSTOM_NAME, custom_name.as_slice()),
        ],
    );
    let PacketAction::Rewrite {
        payload: exp_out, ..
    } = translate_play_clientbound(
        &reg,
        960,
        Version::V1_21_4,
        cb_play::CONTAINER_SET_SLOT,
        &explicit_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut re = BufReader::new(&exp_out);
    let _ = (
        re.read_varint().unwrap(),
        re.read_varint().unwrap(),
        re.read_i16().unwrap(),
        re.read_varint().unwrap(),
        re.read_varint().unwrap(),
    );
    assert_eq!(re.read_varint().unwrap(), 3); // server's 2 components + PumpkinVia custom_data
    assert_eq!(re.read_varint().unwrap(), 0);
    assert_eq!(re.read_varint().unwrap(), 7);
    assert_eq!(re.read_string().unwrap(), "myserver:custom_blade");
    assert_eq!(re.read_varint().unwrap(), 5); // 1.21.4 CUSTOM_NAME
    let ex_name = read_nameless(&mut re).unwrap().unwrap();
    assert_eq!(ex_name.get_str("text"), Some("Excalibur"));
    assert_eq!(re.read_varint().unwrap(), 0); // CUSTOM_DATA preservation marker
    let ex_cd = read_nameless(&mut re).unwrap().unwrap();
    assert_eq!(
        ex_cd
            .get(items::PV_CUSTOM_DATA_KEY)
            .and_then(|t| t.get_i32("id")),
        Some(1053)
    );
    assert_eq!(re.remaining(), 0);

    // 7) Serverbound RESOURCE_PACK cancels our UUID & stops model injection on DECLINED;
    //    passes other UUIDs; keeps safe fallback item_name + custom_data preservation.
    let mut other_rp = BufWriter::new();
    other_rp.write_bytes(&[0x99u8; 16]);
    other_rp.write_varint(0);
    let sb_rp_1214 = 47; // 1.21.4 SB_PLAY RESOURCE_PACK -> host 50
    let other_act =
        translate_play_serverbound(&reg, 960, Version::V1_21_4, sb_rp_1214, other_rp.as_slice())
            .unwrap();
    assert!(matches!(
        other_act,
        PacketAction::Rewrite {
            packet_id: sb_play::RESOURCE_PACK,
            ..
        }
    ));

    let mut decline_rp = BufWriter::new();
    decline_rp.write_bytes(&pack_1214.uuid);
    decline_rp.write_varint(1); // DECLINED
    assert_eq!(
        translate_play_serverbound(
            &reg,
            960,
            Version::V1_21_4,
            sb_rp_1214,
            decline_rp.as_slice(),
        )
        .unwrap(),
        PacketAction::Cancel { extras: Vec::new() }
    );
    // After decline, new slots no longer inject ITEM_MODEL / EQUIPPABLE (only fallback name + custom_data)
    let PacketAction::Rewrite {
        payload: after_decline,
        ..
    } = translate_play_clientbound(
        &reg,
        960,
        Version::V1_21_4,
        cb_play::CONTAINER_SET_SLOT,
        &copper_sword_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut rd = BufReader::new(&after_decline);
    let _ = (
        rd.read_varint().unwrap(),
        rd.read_varint().unwrap(),
        rd.read_i16().unwrap(),
        rd.read_varint().unwrap(),
        rd.read_varint().unwrap(),
    );
    assert_eq!(rd.read_varint().unwrap(), 2); // item_name + custom_data (NO item_model!)
    assert_eq!(rd.read_varint().unwrap(), 0);
    assert_eq!(rd.read_varint().unwrap(), 6); // ITEM_NAME
    let _ = read_nameless(&mut rd).unwrap();
    assert_eq!(rd.read_varint().unwrap(), 0); // CUSTOM_DATA
    let _ = read_nameless(&mut rd).unwrap();
    assert_eq!(rd.remaining(), 0);

    // 8) Creative slot roundtrip on 1.21.6 restores copper_helmet (1095) and strips synthetic comps
    let mut model_bytes = BufWriter::new();
    model_bytes.write_string("pumpkinvia:copper_helmet");
    let mut name_bytes = BufWriter::new();
    let mut syn_name = NbtTag::empty_compound();
    syn_name.insert(
        "translate",
        NbtTag::String("pumpkinvia.item.copper_helmet".to_owned()),
    );
    syn_name.insert("fallback", NbtTag::String("Copper Helmet".to_owned()));
    write_nameless(&mut name_bytes, Some(&syn_name));
    let mut eq_bytes = BufWriter::new();
    eq_bytes.write_varint(4); // HEAD
    eq_bytes.write_varint(0); // inline sound
    eq_bytes.write_string("minecraft:item.armor.equip_iron");
    eq_bytes.write_bool(false); // no range
    eq_bytes.write_bool(true); // has asset_id
    eq_bytes.write_string("pumpkinvia:copper");
    eq_bytes.write_bool(false);
    eq_bytes.write_bool(false);
    eq_bytes.write_bool(true);
    eq_bytes.write_bool(true);
    eq_bytes.write_bool(true);
    eq_bytes.write_bool(false);
    eq_bytes.write_bool(false);
    eq_bytes.write_varint(0);
    eq_bytes.write_string("minecraft:intentionally_empty");
    eq_bytes.write_bool(false);

    let mut creative_in = BufWriter::new();
    creative_in.write_i16(36); // slot
    creative_in.write_varint(1); // count
    creative_in.write_varint(1); // stand-in item id
    creative_in.write_varint(3); // add_len
    creative_in.write_varint(0); // rem_len
    creative_in.write_varint(7); // 1.21.6 ITEM_MODEL
    creative_in.write_byte_array(model_bytes.as_slice());
    creative_in.write_varint(6); // 1.21.6 ITEM_NAME
    creative_in.write_byte_array(name_bytes.as_slice());
    creative_in.write_varint(28); // 1.21.6 EQUIPPABLE
    creative_in.write_byte_array(eq_bytes.as_slice());

    let sb_creative_1216 = 55; // 1.21.6 SB_PLAY SET_CREATIVE_MODE_SLOT -> host 57
    let PacketAction::Rewrite {
        packet_id: cr_id,
        payload: cr_out,
        ..
    } = translate_play_serverbound(
        &reg,
        962,
        Version::V1_21_6,
        sb_creative_1216,
        creative_in.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite for creative roundtrip");
    };
    assert_eq!(cr_id, sb_play::SET_CREATIVE_MODE_SLOT);
    let mut rc = BufReader::new(&cr_out);
    assert_eq!(rc.read_i16().unwrap(), 36);
    assert_eq!(rc.read_varint().unwrap(), 1); // count
    assert_eq!(rc.read_varint().unwrap(), 1095); // restored copper_helmet ID!
    assert_eq!(rc.read_varint().unwrap(), 0); // synthetic components stripped!
    assert_eq!(rc.read_varint().unwrap(), 0);
    assert_eq!(rc.remaining(), 0);
}

fn client_sb_packet_id(v: Version, host_id: i32) -> i32 {
    (0..128)
        .find(|&cid| mappings::remap_sb_play(cid, v) == Some(host_id))
        .expect("missing client sb_play packet id")
}

/// Converts a translated clientbound `CONTAINER_SET_SLOT` packet carrying simple NBT components
/// (`CUSTOM_DATA` / `ITEM_NAME` / `CUSTOM_NAME`) into the matching serverbound
/// `SET_CREATIVE_MODE_SLOT` packet that client version `v` sends back to the server.
fn cb_slot_to_creative_packet(v: Version, cb_slot_payload: &[u8]) -> Vec<u8> {
    let mut r = BufReader::new(cb_slot_payload);
    let _win = r.read_varint().unwrap();
    let _state = r.read_varint().unwrap();
    let slot_idx = r.read_i16().unwrap();
    if v <= Version::V1_21_4 {
        let mut w = BufWriter::new();
        w.write_i16(slot_idx);
        w.write_bytes(r.read_remaining());
        return w.into_vec();
    }
    let count = r.read_varint().unwrap();
    let mut w = BufWriter::new();
    w.write_i16(slot_idx);
    w.write_varint(count);
    if count <= 0 {
        return w.into_vec();
    }
    let item_id = r.read_varint().unwrap();
    let add_len = r.read_varint_len("test_add").unwrap();
    let rem_len = r.read_varint_len("test_rem").unwrap();
    w.write_varint(item_id);
    w.write_varint(add_len as i32);
    w.write_varint(rem_len as i32);
    for _ in 0..add_len {
        let cid = r.read_varint().unwrap();
        let start = r.position();
        let before = r.remaining_slice();
        let _ = read_nameless(&mut r).unwrap();
        let len = r.position() - start;
        w.write_varint(cid);
        w.write_byte_array(&before[..len]);
    }
    for _ in 0..rem_len {
        w.write_varint(r.read_varint().unwrap());
    }
    assert_eq!(r.remaining(), 0);
    w.into_vec()
}

#[test]
fn hash_ops_nbt_matches_vanilla_26_4_1_vectors() {
    let mut one = NbtTag::empty_compound();
    one.insert("Refract|773", NbtTag::Int(1651));
    let vectors: Vec<(&str, NbtTag, i32)> = vec![
        ("byte", NbtTag::Byte(-3), -722_991_802),
        ("short", NbtTag::Short(-300), 1_041_873_889),
        ("int", NbtTag::Int(70_000), -743_182_218),
        ("long", NbtTag::Long(-5_000_000_000), 1_145_392_769),
        ("float", NbtTag::Float(1.5), -1_709_970_540),
        ("double", NbtTag::Double(-0.1), 1_438_588_090),
        ("text", NbtTag::String("dør 😀".to_owned()), -472_567_871),
        ("", NbtTag::String(String::new()), 1_615_905_556),
        ("bytes", NbtTag::ByteArray(vec![1, -1]), 584_560_778),
        ("ints", NbtTag::IntArray(vec![1, -1]), -1_024_574_055),
        ("longs", NbtTag::LongArray(vec![1, -1]), -2_095_440_496),
        (
            "list",
            NbtTag::List(
                8,
                vec![
                    NbtTag::String("a".to_owned()),
                    NbtTag::String("b".to_owned()),
                ],
            ),
            1_583_971_709,
        ),
        ("none", NbtTag::List(0, Vec::new()), -1_978_007_022),
        ("inner", one, 1_027_325_616),
        ("empty", NbtTag::empty_compound(), -982_207_288),
        (
            "mixed",
            NbtTag::List(0, vec![NbtTag::Int(1), NbtTag::String("b".to_owned())]),
            -2_032_935_078,
        ),
    ];
    let mut all = NbtTag::empty_compound();
    for (name, tag, want) in vectors {
        assert_eq!(hash_ops_nbt(&tag) as i32, want, "vector {name}");
        all.insert(name, tag);
    }
    assert_eq!(hash_ops_nbt(&all) as i32, 1_527_992_519);
}

#[test]
fn newer_item_preservation_and_roundtrip_all_versions() {
    // Default config: resource pack is DISABLED, yet newer items (like sulfur=38 on 1.21.11)
    // must NEVER permanently downgrade to sandstone after Creative or Survival interactions.
    let reg = ConnRegistry::new();
    let sulfur_26_4 = 38;
    let sulfur_slot = build_container_slot_26_4(sulfur_26_4, &[]);

    // 1) Reviewer scenario: 1.21.11 takes sulfur (26.2 item) -> sees sandstone named "Sulfur"
    //    with PumpkinVia custom_data marker -> Creative roundtrip restores pristine sulfur (38)!
    let PacketAction::Rewrite {
        payload: cb_12111, ..
    } = translate_play_clientbound(
        &reg,
        1001,
        Version::V1_21_11,
        cb_play::CONTAINER_SET_SLOT,
        &sulfur_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r = BufReader::new(&cb_12111);
    assert_eq!(r.read_varint().unwrap(), 0);
    assert_eq!(r.read_varint().unwrap(), 1);
    assert_eq!(r.read_i16().unwrap(), 36);
    assert_eq!(r.read_varint().unwrap(), 1);
    let sandstone_12111 = r.read_varint().unwrap();
    assert_eq!(
        sandstone_12111,
        mappings::remap_item_n2o(sulfur_26_4, Version::V1_21_11)
    );
    assert_eq!(r.read_varint().unwrap(), 2); // ITEM_NAME + CUSTOM_DATA
    assert_eq!(r.read_varint().unwrap(), 0);
    let item_name_cid_12111 = r.read_varint().unwrap();
    assert_eq!(
        item_name_cid_12111,
        mappings::remap_data_component_n2o(comp_26_4::ITEM_NAME, Version::V1_21_11)
    );
    let name_tag = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(name_tag.get_str("fallback"), Some("Sulfur"));
    assert_eq!(r.read_varint().unwrap(), 0); // CUSTOM_DATA
    let cd_tag = read_nameless(&mut r).unwrap().unwrap();
    assert_eq!(
        cd_tag
            .get(items::PV_CUSTOM_DATA_KEY)
            .and_then(|t| t.get_i32("id")),
        Some(sulfur_26_4)
    );
    assert_eq!(r.remaining(), 0);

    // 1a) Creative roundtrip on 1.21.11 restores pristine sulfur (38), 0 extra components!
    let creative_pkt = cb_slot_to_creative_packet(Version::V1_21_11, &cb_12111);
    let sb_creative_12111 = client_sb_packet_id(Version::V1_21_11, sb_play::SET_CREATIVE_MODE_SLOT);
    let PacketAction::Rewrite {
        packet_id: cr_id,
        payload: cr_out,
        ..
    } = translate_play_serverbound(
        &reg,
        1001,
        Version::V1_21_11,
        sb_creative_12111,
        &creative_pkt,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    assert_eq!(cr_id, sb_play::SET_CREATIVE_MODE_SLOT);
    let mut rc = BufReader::new(&cr_out);
    assert_eq!(rc.read_i16().unwrap(), 36);
    assert_eq!(rc.read_varint().unwrap(), 1);
    assert_eq!(rc.read_varint().unwrap(), sulfur_26_4); // restored to sulfur!
    assert_eq!(rc.read_varint().unwrap(), 0); // 0 added components
    assert_eq!(rc.read_varint().unwrap(), 0); // 0 removed components
    assert_eq!(rc.remaining(), 0);

    // 1b) Survival / chest CONTAINER_CLICK HashedSlot on 1.21.11 restores sulfur (38) with 0 hashes!
    let cd_hash = hash_ops_nbt(&cd_tag) as i32;
    let name_hash = hash_ops_nbt(&name_tag) as i32;
    let mut click_in = BufWriter::new();
    click_in.write_varint(0); // sync_id
    click_in.write_varint(1); // state_id
    click_in.write_i16(36); // slot
    click_in.write_i8(0); // button
    click_in.write_varint(0); // mode
    click_in.write_varint(1); // 1 changed slot
    click_in.write_i16(36);
    click_in.write_bool(false); // slot now empty
    // carried_item = sandstone with client's custom_data + item_name hashes
    click_in.write_bool(true);
    click_in.write_varint(sandstone_12111);
    click_in.write_varint(1);
    click_in.write_varint(2);
    click_in.write_varint(item_name_cid_12111);
    click_in.write_i32(name_hash);
    click_in.write_varint(0); // CUSTOM_DATA
    click_in.write_i32(cd_hash);
    click_in.write_varint(0);

    let sb_click_12111 = client_sb_packet_id(Version::V1_21_11, sb_play::CONTAINER_CLICK);
    let PacketAction::Rewrite {
        packet_id: clk_id,
        payload: clk_out,
        ..
    } = translate_play_serverbound(
        &reg,
        1001,
        Version::V1_21_11,
        sb_click_12111,
        click_in.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    assert_eq!(clk_id, sb_play::CONTAINER_CLICK);
    let mut rclk = BufReader::new(&clk_out);
    assert_eq!(rclk.read_varint().unwrap(), 0);
    assert_eq!(rclk.read_varint().unwrap(), 1);
    assert_eq!(rclk.read_i16().unwrap(), 36);
    assert_eq!(rclk.read_i8().unwrap(), 0);
    assert_eq!(rclk.read_varint().unwrap(), 0);
    assert_eq!(rclk.read_varint().unwrap(), 1);
    assert_eq!(rclk.read_i16().unwrap(), 36);
    assert!(!rclk.read_bool().unwrap());
    assert!(rclk.read_bool().unwrap());
    assert_eq!(rclk.read_varint().unwrap(), sulfur_26_4); // restored sulfur!
    assert_eq!(rclk.read_varint().unwrap(), 1);
    assert_eq!(rclk.read_varint().unwrap(), 0); // synthetic hashes stripped!
    assert_eq!(rclk.read_varint().unwrap(), 0);
    assert_eq!(rclk.remaining(), 0);

    // 1c) Switching back to 26.2 sends native sulfur with 0 synthetic components
    let PacketAction::Rewrite {
        payload: cb_262, ..
    } = translate_play_clientbound(
        &reg,
        1002,
        Version::V26_2,
        cb_play::CONTAINER_SET_SLOT,
        &sulfur_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r262 = BufReader::new(&cb_262);
    let _ = (
        r262.read_varint().unwrap(),
        r262.read_varint().unwrap(),
        r262.read_i16().unwrap(),
        r262.read_varint().unwrap(),
    );
    assert_eq!(
        r262.read_varint().unwrap(),
        mappings::remap_item_n2o(sulfur_26_4, Version::V26_2)
    );
    assert_eq!(r262.read_varint().unwrap(), 0); // 0 added components on native 26.2!
    assert_eq!(r262.read_varint().unwrap(), 0);
    assert_eq!(r262.remaining(), 0);

    // 2) Exhaustive sweep: EVERY ONE of the 301 newer items across EVERY older version (1.21.4..26.3)
    //    where it doesn't exist natively survives CONTAINER_SET_SLOT -> SET_CREATIVE_MODE_SLOT!
    let mut tested_pairs = 0usize;
    for &v in &Version::ALL[..9] {
        let sb_cr = client_sb_packet_id(v, sb_play::SET_CREATIVE_MODE_SLOT);
        let conn_id = 1100 + v.index() as u64;
        for info in NEWER_ITEMS {
            if (v.index() as u8) >= info.first_version_idx {
                continue;
            }
            let id_26_4 = i32::from(info.id_26_4);
            let slot_in = build_container_slot_26_4(id_26_4, &[]);
            let PacketAction::Rewrite { payload: cb, .. } =
                translate_play_clientbound(&reg, conn_id, v, cb_play::CONTAINER_SET_SLOT, &slot_in)
                    .unwrap()
            else {
                panic!("expected Rewrite for {v:?} item {}", info.name);
            };
            let cr_in = cb_slot_to_creative_packet(v, &cb);
            let PacketAction::Rewrite {
                payload: cr_back, ..
            } = translate_play_serverbound(&reg, conn_id, v, sb_cr, &cr_in).unwrap()
            else {
                panic!("expected Rewrite for creative {v:?} item {}", info.name);
            };
            let mut rb = BufReader::new(&cr_back);
            assert_eq!(rb.read_i16().unwrap(), 36);
            assert_eq!(rb.read_varint().unwrap(), 1);
            assert_eq!(
                rb.read_varint().unwrap(),
                id_26_4,
                "failed to restore {} on {v:?}",
                info.name
            );
            assert_eq!(
                rb.read_varint().unwrap(),
                0,
                "leftover added comps for {} on {v:?}",
                info.name
            );
            assert_eq!(rb.read_varint().unwrap(), 0);
            assert_eq!(rb.remaining(), 0);
            tested_pairs += 1;
        }
    }
    assert!(tested_pairs > 1500, "tested {tested_pairs} pairs");

    // 3) Existing custom_data + custom_name on sulfur are preserved verbatim across roundtrip
    let mut orig_cd = NbtTag::empty_compound();
    orig_cd.insert("my_plugin", NbtTag::String("keep_me".to_owned()));
    let mut orig_cd_w = BufWriter::new();
    write_nameless(&mut orig_cd_w, Some(&orig_cd));
    let mut orig_cn = NbtTag::empty_compound();
    orig_cn.insert("text", NbtTag::String("My Sulfur".to_owned()));
    let mut orig_cn_w = BufWriter::new();
    write_nameless(&mut orig_cn_w, Some(&orig_cn));

    let tagged_sulfur = build_container_slot_26_4(
        sulfur_26_4,
        &[
            (comp_26_4::CUSTOM_DATA, orig_cd_w.as_slice()),
            (comp_26_4::CUSTOM_NAME, orig_cn_w.as_slice()),
        ],
    );
    let PacketAction::Rewrite { payload: cb_t, .. } = translate_play_clientbound(
        &reg,
        1003,
        Version::V1_21_11,
        cb_play::CONTAINER_SET_SLOT,
        &tagged_sulfur,
    )
    .unwrap() else {
        panic!("expected Rewrite");
    };
    let cr_t_in = cb_slot_to_creative_packet(Version::V1_21_11, &cb_t);
    let PacketAction::Rewrite {
        payload: cr_t_out, ..
    } = translate_play_serverbound(&reg, 1003, Version::V1_21_11, sb_creative_12111, &cr_t_in)
        .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut rt = BufReader::new(&cr_t_out);
    assert_eq!(rt.read_i16().unwrap(), 36);
    assert_eq!(rt.read_varint().unwrap(), 1);
    assert_eq!(rt.read_varint().unwrap(), sulfur_26_4);
    assert_eq!(rt.read_varint().unwrap(), 2); // CUSTOM_DATA + CUSTOM_NAME preserved
    assert_eq!(rt.read_varint().unwrap(), 0);
    assert_eq!(rt.read_varint().unwrap(), comp_26_4::CUSTOM_DATA);
    let cd_bytes = rt.read_byte_array().unwrap();
    let cd_restored = read_nameless(&mut BufReader::new(&cd_bytes))
        .unwrap()
        .unwrap();
    assert_eq!(cd_restored.get_str("my_plugin"), Some("keep_me"));
    assert!(cd_restored.get(items::PV_CUSTOM_DATA_KEY).is_none());
    assert_eq!(rt.read_varint().unwrap(), comp_26_4::CUSTOM_NAME);
    let cn_bytes = rt.read_byte_array().unwrap();
    let cn_restored = read_nameless(&mut BufReader::new(&cn_bytes))
        .unwrap()
        .unwrap();
    assert_eq!(cn_restored.get_str("text"), Some("My Sulfur"));
    assert_eq!(rt.remaining(), 0);

    // 4) Nested sulfur inside Shulker Box CONTAINER + dropped 26.4-only component
    //    (SULFUR_CUBE_CONTENT) survive Creative roundtrip on 1.21.11!
    let mut cont_26_4 = BufWriter::new();
    cont_26_4.write_varint(1); // 1 slot in container
    cont_26_4.write_bool(true); // present
    cont_26_4.write_varint(sulfur_26_4); // ItemTemplate: item_id=38, count=5
    cont_26_4.write_varint(5);
    cont_26_4.write_varint(0);
    cont_26_4.write_varint(0);
    let mut cube_content_26_4 = BufWriter::new();
    cube_content_26_4.write_varint(sulfur_26_4); // ItemTemplate: sulfur x1
    cube_content_26_4.write_varint(1);
    cube_content_26_4.write_varint(0);
    cube_content_26_4.write_varint(0);
    let shulker_slot = build_container_slot_26_4(
        1, // native item carrying both CONTAINER(sulfur) and dropped SULFUR_CUBE_CONTENT
        &[
            (comp_26_4::CONTAINER, cont_26_4.as_slice()),
            (comp_26_4::SULFUR_CUBE_CONTENT, cube_content_26_4.as_slice()),
        ],
    );
    let PacketAction::Rewrite {
        payload: cb_shulk, ..
    } = translate_play_clientbound(
        &reg,
        1004,
        Version::V1_21_11,
        cb_play::CONTAINER_SET_SLOT,
        &shulker_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    // Parse clientbound slot components (CONTAINER + CUSTOM_DATA backup) and repack as creative pkt
    let mut rs = BufReader::new(&cb_shulk);
    let _ = (
        rs.read_varint().unwrap(),
        rs.read_varint().unwrap(),
        rs.read_i16().unwrap(),
        rs.read_varint().unwrap(),
    );
    let shulk_item_client = rs.read_varint().unwrap();
    assert_eq!(rs.read_varint().unwrap(), 2); // CONTAINER + CUSTOM_DATA backup
    assert_eq!(rs.read_varint().unwrap(), 0);
    let cont_cid_12111 = rs.read_varint().unwrap();
    let cont_start = rs.position();
    let cont_slice = rs.remaining_slice();
    // Skip 1.21.11 CONTAINER: varint(1) + Slot(count=5, item=sandstone, 2 comps: ITEM_NAME, CUSTOM_DATA)
    assert_eq!(rs.read_varint().unwrap(), 1);
    assert_eq!(rs.read_varint().unwrap(), 5);
    assert_eq!(rs.read_varint().unwrap(), sandstone_12111);
    assert_eq!(rs.read_varint().unwrap(), 2);
    assert_eq!(rs.read_varint().unwrap(), 0);
    let _ = rs.read_varint().unwrap();
    let _ = read_nameless(&mut rs).unwrap();
    let _ = rs.read_varint().unwrap();
    let _ = read_nameless(&mut rs).unwrap();
    let cont_client_bytes = cont_slice[..(rs.position() - cont_start)].to_vec();
    assert_eq!(rs.read_varint().unwrap(), 0); // CUSTOM_DATA
    let backup_cd_bytes = rs.read_remaining().to_vec();

    let mut cr_shulk = BufWriter::new();
    cr_shulk.write_i16(36);
    cr_shulk.write_varint(1);
    cr_shulk.write_varint(shulk_item_client);
    cr_shulk.write_varint(2);
    cr_shulk.write_varint(0);
    cr_shulk.write_varint(cont_cid_12111);
    cr_shulk.write_byte_array(&cont_client_bytes);
    cr_shulk.write_varint(0);
    cr_shulk.write_byte_array(&backup_cd_bytes);

    let PacketAction::Rewrite {
        payload: cr_shulk_out,
        ..
    } = translate_play_serverbound(
        &reg,
        1004,
        Version::V1_21_11,
        sb_creative_12111,
        cr_shulk.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut rso = BufReader::new(&cr_shulk_out);
    assert_eq!(rso.read_i16().unwrap(), 36);
    assert_eq!(rso.read_varint().unwrap(), 1);
    assert_eq!(rso.read_varint().unwrap(), 1);
    assert_eq!(rso.read_varint().unwrap(), 2); // CONTAINER + restored SULFUR_CUBE_CONTENT
    assert_eq!(rso.read_varint().unwrap(), 0);
    assert_eq!(rso.read_varint().unwrap(), comp_26_4::CONTAINER);
    assert_eq!(rso.read_byte_array().unwrap(), cont_26_4.as_slice());
    assert_eq!(rso.read_varint().unwrap(), comp_26_4::SULFUR_CUBE_CONTENT);
    assert_eq!(rso.read_byte_array().unwrap(), cube_content_26_4.as_slice());
    assert_eq!(rso.remaining(), 0);

    // 5) Newly-stuffed Bundle in Creative on 1.21.11 (no outer backup!) recursively restores sulfur
    let mut bundle_12111 = BufWriter::new();
    bundle_12111.write_varint(1); // 1 item in bundle
    bundle_12111.write_varint(3); // Slot: count=3
    bundle_12111.write_varint(sandstone_12111);
    bundle_12111.write_varint(2); // ITEM_NAME + CUSTOM_DATA
    bundle_12111.write_varint(0);
    bundle_12111.write_varint(item_name_cid_12111);
    write_nameless(&mut bundle_12111, Some(&name_tag));
    bundle_12111.write_varint(0);
    write_nameless(&mut bundle_12111, Some(&cd_tag));
    let bundle_cid_12111 =
        mappings::remap_data_component_n2o(comp_26_4::BUNDLE_CONTENTS, Version::V1_21_11);
    let mut cr_bundle = BufWriter::new();
    cr_bundle.write_i16(36);
    cr_bundle.write_varint(1);
    cr_bundle.write_varint(1); // dummy outer item
    cr_bundle.write_varint(1);
    cr_bundle.write_varint(0);
    cr_bundle.write_varint(bundle_cid_12111);
    cr_bundle.write_byte_array(bundle_12111.as_slice());
    let PacketAction::Rewrite {
        payload: cr_bundle_out,
        ..
    } = translate_play_serverbound(
        &reg,
        1005,
        Version::V1_21_11,
        sb_creative_12111,
        cr_bundle.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut rbo = BufReader::new(&cr_bundle_out);
    let _ = (
        rbo.read_i16().unwrap(),
        rbo.read_varint().unwrap(),
        rbo.read_varint().unwrap(),
    );
    assert_eq!(rbo.read_varint().unwrap(), 1);
    assert_eq!(rbo.read_varint().unwrap(), 0);
    assert_eq!(rbo.read_varint().unwrap(), comp_26_4::BUNDLE_CONTENTS);
    let b_bytes = rbo.read_byte_array().unwrap();
    let mut rbi = BufReader::new(&b_bytes);
    assert_eq!(rbi.read_varint().unwrap(), 1);
    assert_eq!(rbi.read_varint().unwrap(), sulfur_26_4); // 26.4 ItemTemplate: item_id first!
    assert_eq!(rbi.read_varint().unwrap(), 3); // count
    assert_eq!(rbi.read_varint().unwrap(), 0); // synthetic comps stripped!
    assert_eq!(rbi.read_varint().unwrap(), 0);
    assert_eq!(rbi.remaining(), 0);

    // 6) Forged PumpkinVia marker on wrong stand-in item (stone claiming to be sulfur) is ignored
    let mut forged = NbtTag::empty_compound();
    let mut forged_pv = NbtTag::empty_compound();
    forged_pv.insert("id", NbtTag::Int(sulfur_26_4));
    forged_pv.insert("s", NbtTag::Byte(1));
    forged.insert(items::PV_CUSTOM_DATA_KEY, forged_pv);
    let mut forged_cd = BufWriter::new();
    write_nameless(&mut forged_cd, Some(&forged));
    let mut cr_forged = BufWriter::new();
    cr_forged.write_i16(36);
    cr_forged.write_varint(1);
    cr_forged.write_varint(1); // stone (NOT sandstone!)
    cr_forged.write_varint(1);
    cr_forged.write_varint(0);
    cr_forged.write_varint(0); // CUSTOM_DATA
    cr_forged.write_byte_array(forged_cd.as_slice());
    let PacketAction::Rewrite {
        payload: cr_forged_out,
        ..
    } = translate_play_serverbound(
        &reg,
        1006,
        Version::V1_21_11,
        sb_creative_12111,
        cr_forged.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut rfo = BufReader::new(&cr_forged_out);
    assert_eq!(rfo.read_i16().unwrap(), 36);
    assert_eq!(rfo.read_varint().unwrap(), 1);
    assert_eq!(
        rfo.read_varint().unwrap(),
        mappings::remap_item_o2n(1, Version::V1_21_11)
    ); // stays stone, NOT sulfur!
    assert_eq!(rfo.read_varint().unwrap(), 0);
    assert_eq!(rfo.read_varint().unwrap(), 0);
    assert_eq!(rfo.remaining(), 0);

    // 7) 1.21.4 CONTAINER_CLICK (full Slot) and SET_CREATIVE_MODE_SLOT with UNBREAKABLE + sulfur
    let PacketAction::Rewrite {
        payload: cb_1214, ..
    } = translate_play_clientbound(
        &reg,
        1007,
        Version::V1_21_4,
        cb_play::CONTAINER_SET_SLOT,
        &sulfur_slot,
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r4 = BufReader::new(&cb_1214);
    let _ = (
        r4.read_varint().unwrap(),
        r4.read_varint().unwrap(),
        r4.read_i16().unwrap(),
    );
    let raw_slot_1214 = r4.read_remaining();
    let mut click_1214 = BufWriter::new();
    click_1214.write_varint(0);
    click_1214.write_varint(1);
    click_1214.write_i16(36);
    click_1214.write_i8(0);
    click_1214.write_varint(0);
    click_1214.write_varint(0); // 0 changed slots
    click_1214.write_bytes(raw_slot_1214); // carried_item = 1.21.4 sulfur stand-in
    let sb_click_1214 = client_sb_packet_id(Version::V1_21_4, sb_play::CONTAINER_CLICK);
    let PacketAction::Rewrite {
        payload: clk_1214_out,
        ..
    } = translate_play_serverbound(
        &reg,
        1007,
        Version::V1_21_4,
        sb_click_1214,
        click_1214.as_slice(),
    )
    .unwrap()
    else {
        panic!("expected Rewrite");
    };
    let mut r4c = BufReader::new(&clk_1214_out);
    let _ = (
        r4c.read_varint().unwrap(),
        r4c.read_varint().unwrap(),
        r4c.read_i16().unwrap(),
        r4c.read_i8().unwrap(),
        r4c.read_varint().unwrap(),
        r4c.read_varint().unwrap(),
    );
    assert!(r4c.read_bool().unwrap());
    assert_eq!(r4c.read_varint().unwrap(), sulfur_26_4); // restored sulfur from 1.21.4 click!
    assert_eq!(r4c.read_varint().unwrap(), 1);
    assert_eq!(r4c.read_varint().unwrap(), 0);
    assert_eq!(r4c.read_varint().unwrap(), 0);
    assert_eq!(r4c.remaining(), 0);
}
