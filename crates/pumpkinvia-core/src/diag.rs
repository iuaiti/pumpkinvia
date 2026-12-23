use std::fmt::{self, Write as _};

use crate::codec::CodecError;
use crate::generated::packets::{
    HOST_CB_CONFIG_COUNT, HOST_CB_PLAY_COUNT, HOST_SB_CONFIG_COUNT, HOST_SB_PLAY_COUNT,
};
use crate::mappings;
use crate::state::{PacketAction, Version};

/// Maximum distinct fault keys retained per connection.
pub const MAX_EVENTS: usize = 64;

/// Maximum distinct routine-drop keys retained per connection (tracked separately from faults
/// so intentional packet drops can never crowd out real translation errors).
pub const MAX_DROPS: usize = 64;

/// Maximum error message length kept per fault entry, in UTF-8 bytes.
pub const MAX_MESSAGE: usize = 240;

/// Number of occurrences of a given fault key that trigger an immediate live warning.
/// Occurrence `ANNOUNCE_FAULTS + 1` triggers one suppression notice; further occurrences
/// are only counted and emitted in the disconnect summary.
pub const ANNOUNCE_FAULTS: u64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacketState {
    Login,
    Config,
    Play,
}

impl PacketState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Config => "config",
            Self::Play => "play",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacketBound {
    Clientbound,
    Serverbound,
}

impl PacketBound {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clientbound => "clientbound",
            Self::Serverbound => "serverbound",
        }
    }

    #[must_use]
    pub const fn arrow(self) -> &'static str {
        match self {
            Self::Clientbound => "S>C",
            Self::Serverbound => "C>S",
        }
    }
}

/// Whether a live warning should be emitted immediately for the latest packet outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultAnnouncement {
    None,
    Announce { occurrence: u64 },
    SuppressedNotice { occurrence: u64 },
    Suppressed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagFault {
    pub state: PacketState,
    pub bound: PacketBound,
    pub packet_id: i32,
    pub count: u64,
    pub first_error: String,
    pub last_error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagDrop {
    pub state: PacketState,
    pub bound: PacketBound,
    pub packet_id: i32,
    pub count: u64,
}

/// Bounded per-connection translation diagnostics.
///
/// Tracks total packet outcomes plus bounded tables of distinct translation faults and
/// intentional packet drops so long-lived connections or repeating errors cannot grow
/// memory or spam logs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnDiag {
    pub passed: u64,
    pub rewritten: u64,
    pub extras_emitted: u64,
    pub dropped: u64,
    pub faults: u64,
    pub fault_events: Vec<DiagFault>,
    pub untracked_faults: u64,
    pub drop_events: Vec<DiagDrop>,
    pub untracked_drops: u64,
}

impl ConnDiag {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn total_packets(&self) -> u64 {
        self.passed
            .saturating_add(self.rewritten)
            .saturating_add(self.dropped)
            .saturating_add(self.faults)
    }

    #[must_use]
    pub const fn has_faults(&self) -> bool {
        self.faults > 0
    }

    pub fn record_result(
        &mut self,
        state: PacketState,
        bound: PacketBound,
        packet_id: i32,
        result: &Result<PacketAction, CodecError>,
    ) -> FaultAnnouncement {
        match result {
            Ok(PacketAction::Pass) => {
                self.passed = self.passed.saturating_add(1);
                FaultAnnouncement::None
            }
            Ok(PacketAction::Rewrite { extras, .. }) => {
                self.rewritten = self.rewritten.saturating_add(1);
                self.extras_emitted = self.extras_emitted.saturating_add(extras.len() as u64);
                FaultAnnouncement::None
            }
            Ok(PacketAction::Cancel { extras }) => {
                self.extras_emitted = self.extras_emitted.saturating_add(extras.len() as u64);
                self.record_drop(state, bound, packet_id);
                FaultAnnouncement::None
            }
            Err(err) => self.record_fault(state, bound, packet_id, &err.to_string()),
        }
    }

    pub fn record_drop(&mut self, state: PacketState, bound: PacketBound, packet_id: i32) {
        self.dropped = self.dropped.saturating_add(1);
        if let Some(ev) = self
            .drop_events
            .iter_mut()
            .find(|e| e.state == state && e.bound == bound && e.packet_id == packet_id)
        {
            ev.count = ev.count.saturating_add(1);
            return;
        }
        if self.drop_events.len() >= MAX_DROPS {
            self.untracked_drops = self.untracked_drops.saturating_add(1);
            return;
        }
        self.drop_events.push(DiagDrop {
            state,
            bound,
            packet_id,
            count: 1,
        });
    }

    pub fn record_fault(
        &mut self,
        state: PacketState,
        bound: PacketBound,
        packet_id: i32,
        message: &str,
    ) -> FaultAnnouncement {
        self.faults = self.faults.saturating_add(1);
        if let Some(ev) = self
            .fault_events
            .iter_mut()
            .find(|e| e.state == state && e.bound == bound && e.packet_id == packet_id)
        {
            ev.count = ev.count.saturating_add(1);
            let clipped = clip_message(message);
            if ev.last_error != clipped {
                ev.last_error = clipped;
            }
            return announcement_for_count(ev.count);
        }
        if self.fault_events.len() >= MAX_EVENTS {
            self.untracked_faults = self.untracked_faults.saturating_add(1);
            return FaultAnnouncement::Suppressed;
        }
        let clipped = clip_message(message);
        self.fault_events.push(DiagFault {
            state,
            bound,
            packet_id,
            count: 1,
            first_error: clipped.clone(),
            last_error: clipped,
        });
        announcement_for_count(1)
    }

    #[must_use]
    pub fn summary(&self, conn_id: u64, version: Version) -> ConnSummary {
        ConnSummary {
            conn_id,
            version,
            diag: self.clone(),
        }
    }
}

const fn announcement_for_count(count: u64) -> FaultAnnouncement {
    if count <= ANNOUNCE_FAULTS {
        FaultAnnouncement::Announce { occurrence: count }
    } else if count == ANNOUNCE_FAULTS + 1 {
        FaultAnnouncement::SuppressedNotice { occurrence: count }
    } else {
        FaultAnnouncement::Suppressed
    }
}

/// Clips an error message to at most `MAX_MESSAGE` UTF-8 bytes (plus `"..."` when truncated).
#[must_use]
pub fn clip_message(msg: &str) -> String {
    if msg.len() <= MAX_MESSAGE {
        return msg.to_owned();
    }
    let mut end = MAX_MESSAGE;
    while end > 0 && !msg.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 3);
    out.push_str(&msg[..end]);
    out.push_str("...");
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnSummary {
    pub conn_id: u64,
    pub version: Version,
    pub diag: ConnDiag,
}

impl ConnSummary {
    #[must_use]
    pub const fn has_faults(&self) -> bool {
        self.diag.has_faults()
    }

    #[must_use]
    pub const fn total_packets(&self) -> u64 {
        self.diag.total_packets()
    }

    /// Formats the diagnostics summary as a single-line JSON object.
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "{{\"kind\":\"summary\",\"conn_id\":{},\"protocol\":{},\"version\":\"{:?}\",\"total\":{},\"passed\":{},\"rewritten\":{},\"extras\":{},\"dropped\":{},\"faults\":{},\"untracked_faults\":{},\"untracked_drops\":{},\"fault_events\":[",
            self.conn_id,
            self.version.protocol(),
            self.version,
            self.diag.total_packets(),
            self.diag.passed,
            self.diag.rewritten,
            self.diag.extras_emitted,
            self.diag.dropped,
            self.diag.faults,
            self.diag.untracked_faults,
            self.diag.untracked_drops,
        );
        for (idx, ev) in self.diag.fault_events.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let name = packet_name(self.version, ev.state, ev.bound, ev.packet_id);
            let _ = write!(
                out,
                "{{\"state\":\"{}\",\"bound\":\"{}\",\"id\":{},\"name\":\"{}\",\"count\":{},\"first\":",
                ev.state.as_str(),
                ev.bound.as_str(),
                ev.packet_id,
                name,
                ev.count,
            );
            push_json_string(&mut out, &ev.first_error);
            out.push_str(",\"last\":");
            push_json_string(&mut out, &ev.last_error);
            out.push('}');
        }
        out.push_str("],\"drop_events\":[");
        for (idx, ev) in self.diag.drop_events.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let name = packet_name(self.version, ev.state, ev.bound, ev.packet_id);
            let _ = write!(
                out,
                "{{\"state\":\"{}\",\"bound\":\"{}\",\"id\":{},\"name\":\"{}\",\"count\":{}}}",
                ev.state.as_str(),
                ev.bound.as_str(),
                ev.packet_id,
                name,
                ev.count,
            );
        }
        out.push_str("]}");
        out
    }
}

impl fmt::Display for ConnSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "conn_id={} version={:?}({}) packets={} passed={} rewritten={} extras={} dropped={} faults={}",
            self.conn_id,
            self.version,
            self.version.protocol(),
            self.diag.total_packets(),
            self.diag.passed,
            self.diag.rewritten,
            self.diag.extras_emitted,
            self.diag.dropped,
            self.diag.faults,
        )?;
        if !self.diag.fault_events.is_empty() {
            f.write_str(" fault_details=[")?;
            for (idx, ev) in self.diag.fault_events.iter().take(8).enumerate() {
                if idx > 0 {
                    f.write_str(", ")?;
                }
                let name = packet_name(self.version, ev.state, ev.bound, ev.packet_id);
                write!(
                    f,
                    "{} {} {}(0x{:02x})x{}: {}",
                    ev.state.as_str(),
                    ev.bound.arrow(),
                    name,
                    ev.packet_id,
                    ev.count,
                    ev.last_error,
                )?;
            }
            if self.diag.fault_events.len() > 8 {
                write!(f, ", +{} more kinds", self.diag.fault_events.len() - 8)?;
            }
            if self.diag.untracked_faults > 0 {
                write!(f, ", +{} untracked", self.diag.untracked_faults)?;
            }
            f.write_char(']')?;
        }
        if !self.diag.drop_events.is_empty() {
            f.write_str(" drops=[")?;
            for (idx, ev) in self.diag.drop_events.iter().take(8).enumerate() {
                if idx > 0 {
                    f.write_str(", ")?;
                }
                let name = packet_name(self.version, ev.state, ev.bound, ev.packet_id);
                write!(
                    f,
                    "{} {} {}(0x{:02x})x{}",
                    ev.state.as_str(),
                    ev.bound.arrow(),
                    name,
                    ev.packet_id,
                    ev.count,
                )?;
            }
            if self.diag.drop_events.len() > 8 {
                write!(f, ", +{} more kinds", self.diag.drop_events.len() - 8)?;
            }
            if self.diag.untracked_drops > 0 {
                write!(f, ", +{} untracked", self.diag.untracked_drops)?;
            }
            f.write_char(']')?;
        }
        Ok(())
    }
}

/// Appends a JSON-escaped quoted string to `out`.
pub fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Returns a human-readable packet name for diagnostics.
///
/// For clientbound packets, `packet_id` is in host (26.4.1) space.
/// For serverbound packets, `packet_id` is in `version` space and mapped to host 26.4.1 first.
#[must_use]
pub fn packet_name(
    version: Version,
    state: PacketState,
    bound: PacketBound,
    packet_id: i32,
) -> &'static str {
    match (state, bound) {
        (PacketState::Login, PacketBound::Clientbound) => lookup_name(&CB_LOGIN_NAMES, packet_id),
        (PacketState::Login, PacketBound::Serverbound) => lookup_name(&SB_LOGIN_NAMES, packet_id),
        (PacketState::Config, PacketBound::Clientbound) => lookup_name(&CB_CONFIG_NAMES, packet_id),
        (PacketState::Config, PacketBound::Serverbound) => {
            let Some(host_id) = mappings::remap_sb_config(packet_id, version) else {
                return "unmapped";
            };
            lookup_name(&SB_CONFIG_NAMES, host_id)
        }
        (PacketState::Play, PacketBound::Clientbound) => lookup_name(&CB_PLAY_NAMES, packet_id),
        (PacketState::Play, PacketBound::Serverbound) => {
            let Some(host_id) = mappings::remap_sb_play(packet_id, version) else {
                return "unmapped";
            };
            lookup_name(&SB_PLAY_NAMES, host_id)
        }
    }
}

fn lookup_name(table: &[&'static str], id: i32) -> &'static str {
    usize::try_from(id)
        .ok()
        .and_then(|idx| table.get(idx).copied())
        .unwrap_or("unknown")
}

const CB_LOGIN_NAMES: [&str; 7] = [
    "disconnect",
    "hello",
    "login_finished",
    "login_compression",
    "custom_query",
    "cookie_request",
    "apply_options",
];

const SB_LOGIN_NAMES: [&str; 5] = [
    "hello",
    "key",
    "custom_query_answer",
    "login_acknowledged",
    "cookie_response",
];

const CB_CONFIG_NAMES: [&str; HOST_CB_CONFIG_COUNT] = [
    "cookie_request",
    "custom_payload",
    "disconnect",
    "finish_configuration",
    "keep_alive",
    "ping",
    "reset_chat",
    "registry_data",
    "resource_pack_pop",
    "resource_pack_push",
    "post_effects",
    "store_cookie",
    "transfer",
    "update_enabled_features",
    "update_tags",
    "select_known_packs",
    "custom_report_details",
    "server_links",
    "clear_dialog",
    "show_dialog",
    "code_of_conduct",
    "commands",
];

const SB_CONFIG_NAMES: [&str; HOST_SB_CONFIG_COUNT] = [
    "client_information",
    "cookie_response",
    "custom_payload",
    "finish_configuration",
    "keep_alive",
    "pong",
    "resource_pack",
    "select_known_packs",
    "custom_click_action",
    "accept_code_of_conduct",
];

const CB_PLAY_NAMES: [&str; HOST_CB_PLAY_COUNT] = [
    "bundle_delimiter",
    "add_entity",
    "add_entity_motion",
    "animate",
    "award_stats",
    "block_changed_ack",
    "block_destruction",
    "block_entity_data",
    "block_event",
    "block_update",
    "boss_event",
    "change_difficulty",
    "chunk_batch_finished",
    "chunk_batch_start",
    "chunks_biomes",
    "clear_titles",
    "command_suggestions",
    "commands",
    "container_close",
    "container_set_content",
    "container_set_data",
    "container_set_slot",
    "cookie_request",
    "cooldown",
    "custom_chat_completions",
    "custom_payload",
    "damage_event",
    "debug_block_value",
    "debug_chunk_value",
    "debug_entity_value",
    "debug_event",
    "debug_sample",
    "delete_chat",
    "disconnect",
    "disguised_chat",
    "entity_event",
    "entity_position_sync",
    "explode",
    "add_transient_block",
    "forget_level_chunk",
    "game_event",
    "game_rule_values",
    "game_test_highlight_pos",
    "mount_screen_open",
    "hurt_animation",
    "initialize_border",
    "keep_alive",
    "level_chunk_with_light",
    "level_event",
    "level_particles",
    "light_update",
    "login",
    "low_disk_space_warning",
    "map_item_data",
    "merchant_offers",
    "move_entity_pos",
    "move_entity_pos_rot",
    "move_minecart_along_track",
    "move_entity_rot",
    "move_vehicle",
    "open_book",
    "open_screen",
    "open_sign_editor",
    "ping",
    "pong_response",
    "place_ghost_recipe",
    "player_abilities",
    "player_chat",
    "player_combat_end",
    "player_combat_enter",
    "player_combat_kill",
    "player_info_remove",
    "player_info_update",
    "player_look_at",
    "player_position",
    "player_rotation",
    "recipe_book_add",
    "recipe_book_remove",
    "recipe_book_settings",
    "remove_entities",
    "remove_mob_effect",
    "reset_score",
    "resource_pack_pop",
    "resource_pack_push",
    "post_effects",
    "respawn",
    "rotate_head",
    "section_blocks_update",
    "select_advancements_tab",
    "server_data",
    "set_action_bar_text",
    "set_border_center",
    "set_border_lerp_size",
    "set_border_size",
    "set_border_warning_delay",
    "set_border_warning_distance",
    "set_camera",
    "set_chunk_cache_center",
    "set_chunk_cache_radius",
    "set_cursor_item",
    "set_default_spawn_position",
    "set_display_objective",
    "set_entity_data",
    "set_entity_link",
    "set_entity_motion",
    "set_equipment",
    "set_experience",
    "set_health",
    "set_held_slot",
    "set_objective",
    "set_passengers",
    "set_player_inventory",
    "set_player_team",
    "set_score",
    "set_simulation_distance",
    "set_subtitle_text",
    "set_time",
    "set_title_text",
    "set_titles_animation",
    "sound_entity",
    "sound",
    "start_configuration",
    "stop_sound",
    "store_cookie",
    "swing_animation",
    "system_chat",
    "tab_list",
    "tag_query",
    "take_item_entity",
    "teleport_entity",
    "test_instance_block_status",
    "ticking_state",
    "ticking_step",
    "transfer",
    "update_advancements",
    "update_attributes",
    "update_mob_effect",
    "update_recipes",
    "update_tags",
    "projectile_power",
    "custom_report_details",
    "server_links",
    "tracked_waypoint",
    "clear_dialog",
    "show_dialog",
];

const SB_PLAY_NAMES: [&str; HOST_SB_PLAY_COUNT] = [
    "accept_teleportation",
    "attack",
    "block_entity_tag_query",
    "bundle_item_selected",
    "change_difficulty",
    "change_game_mode",
    "chat_ack",
    "chat_command",
    "chat_command_signed",
    "chat",
    "chat_session_update",
    "chunk_batch_received",
    "client_command",
    "client_tick_end",
    "client_information",
    "command_suggestion",
    "configuration_acknowledged",
    "container_button_click",
    "container_click",
    "container_close",
    "container_slot_state_changed",
    "cookie_response",
    "custom_payload",
    "debug_subscription_request",
    "edit_book",
    "entity_tag_query",
    "interact",
    "jigsaw_generate",
    "keep_alive",
    "lock_difficulty",
    "move_player_pos",
    "move_player_pos_rot",
    "move_player_rot",
    "move_player_status_only",
    "move_vehicle",
    "paddle_boat",
    "pick_item_from_block",
    "pick_item_from_entity",
    "ping_request",
    "place_recipe",
    "player_abilities",
    "player_action",
    "player_command",
    "player_input",
    "player_loaded",
    "pong",
    "punch",
    "recipe_book_change_settings",
    "recipe_book_seen_recipe",
    "rename_item",
    "resource_pack",
    "seen_advancements",
    "select_trade",
    "set_beacon",
    "set_carried_item",
    "set_command_block",
    "set_command_minecart",
    "set_creative_mode_slot",
    "set_game_rule",
    "set_jigsaw_block",
    "set_structure_block",
    "set_test_block",
    "sign_update",
    "spectator_action",
    "teleport_to_entity",
    "test_instance_block_action",
    "use_item_on",
    "use_item",
    "custom_click_action",
];
