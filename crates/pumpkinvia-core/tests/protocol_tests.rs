#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use pumpkinvia_core::codec::{
    BufReader, BufWriter, ceil_log2, convert_bitset_26_3_to_legacy, decode_block_pos,
    encode_block_pos, legacy_i16_to_vel, vel_to_legacy_i16,
};
use pumpkinvia_core::generated::ids::{BED_STATE_MIN_26_4, arg_26_4, comp_26_4, entity_26_4};
use pumpkinvia_core::generated::packets::{cb_config, cb_play, sb_config, sb_play};
use pumpkinvia_core::items;
use pumpkinvia_core::mappings;
use pumpkinvia_core::nbt::{NbtTag, nbt_to_text_json, read_nameless, write_nameless};
use pumpkinvia_core::{
    ConnRegistry, PacketAction, PrePlayState, Version, translate_play_clientbound,
    translate_play_serverbound, translate_preplay_clientbound, translate_preplay_serverbound,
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
    assert_eq!(Version::from_protocol(778), None);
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
        assert!(matches!(act, PacketAction::Rewrite { .. }));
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
