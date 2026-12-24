use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

use pumpkin_plugin_api::{
    Context, EventHandler, EventPriority, EventRef, JavaMinecraftVersion, Plugin, PluginMetadata,
    Result, Server,
    events::{
        JavaConnectionPacketReceivedEvent, JavaConnectionPacketSentEvent, PacketReceivedEvent,
        PacketSentEvent, PlayerLeaveEvent,
    },
    events_wit::{JavaConnectionState, RawPacket},
    permissions, register_plugin,
};
use pumpkinvia_core::{
    CodecError, ConnRegistry, DEFAULT_CONFIG_TOML, FaultAnnouncement, PacketAction, PacketBound,
    PacketState, PrePlayState, ResourcePackConfig, Version, packet_name,
    translate_play_clientbound_tracked, translate_play_serverbound_tracked,
    translate_preplay_clientbound_tracked, translate_preplay_serverbound_tracked,
};

static REGISTRY: LazyLock<ConnRegistry> = LazyLock::new(ConnRegistry::new);

const fn map_version(version: JavaMinecraftVersion) -> Option<Version> {
    match version {
        JavaMinecraftVersion::V1214 => Some(Version::V1_21_4),
        JavaMinecraftVersion::V1215 => Some(Version::V1_21_5),
        JavaMinecraftVersion::V1216 => Some(Version::V1_21_6),
        JavaMinecraftVersion::V1217 => Some(Version::V1_21_7),
        JavaMinecraftVersion::V1219 => Some(Version::V1_21_9),
        JavaMinecraftVersion::V12111 => Some(Version::V1_21_11),
        JavaMinecraftVersion::V261 => Some(Version::V26_1),
        JavaMinecraftVersion::V262 => Some(Version::V26_2),
        JavaMinecraftVersion::V263 => Some(Version::V26_3),
        JavaMinecraftVersion::V264 => Some(Version::V26_4),
        _ => None,
    }
}

const fn map_preplay_state(state: JavaConnectionState) -> Option<PrePlayState> {
    match state {
        JavaConnectionState::Login => Some(PrePlayState::Login),
        JavaConnectionState::Config => Some(PrePlayState::Config),
        _ => None,
    }
}

const fn preplay_packet_state(state: PrePlayState) -> PacketState {
    match state {
        PrePlayState::Login => PacketState::Login,
        PrePlayState::Config => PacketState::Config,
    }
}

fn log_fault(
    conn_id: u64,
    version: Version,
    state: PacketState,
    bound: PacketBound,
    packet_id: i32,
    announcement: FaultAnnouncement,
    err: &CodecError,
) {
    let name = packet_name(version, state, bound, packet_id);
    match announcement {
        FaultAnnouncement::Announce { occurrence } => {
            tracing::warn!(
                conn_id,
                ?version,
                state = state.as_str(),
                bound = bound.as_str(),
                packet_id,
                packet = name,
                occurrence,
                error = %err,
                "PumpkinVia packet translation failed"
            );
        }
        FaultAnnouncement::SuppressedNotice { occurrence } => {
            tracing::warn!(
                conn_id,
                ?version,
                state = state.as_str(),
                bound = bound.as_str(),
                packet_id,
                packet = name,
                occurrence,
                error = %err,
                "PumpkinVia suppressing further live warnings for this fault (will summarize on leave)"
            );
        }
        FaultAnnouncement::Suppressed | FaultAnnouncement::None => {}
    }
}

fn apply_inbound(
    action: PacketAction,
    packet_id: &mut i32,
    raw_payload: &mut Vec<u8>,
    cancelled: &mut bool,
) -> bool {
    match action {
        PacketAction::Pass => false,
        PacketAction::Rewrite {
            packet_id: new_id,
            payload,
            ..
        } => {
            *packet_id = new_id;
            *raw_payload = payload;
            true
        }
        PacketAction::Cancel { .. } => {
            *cancelled = true;
            true
        }
    }
}

fn apply_outbound(
    action: PacketAction,
    packet_id: &mut i32,
    raw_payload: &mut Vec<u8>,
    extra_packets: &mut Vec<RawPacket>,
    cancelled: &mut bool,
) -> bool {
    match action {
        PacketAction::Pass => false,
        PacketAction::Rewrite {
            packet_id: new_id,
            payload,
            extras,
        } => {
            *packet_id = new_id;
            *raw_payload = payload;
            extra_packets.extend(extras.into_iter().map(|e| RawPacket {
                packet_id: e.packet_id,
                payload: e.payload,
            }));
            true
        }
        PacketAction::Cancel { extras } => {
            *cancelled = true;
            extra_packets.extend(extras.into_iter().map(|e| RawPacket {
                packet_id: e.packet_id,
                payload: e.payload,
            }));
            true
        }
    }
}

struct PrePlayInboundHandler;

impl EventHandler<JavaConnectionPacketReceivedEvent> for PrePlayInboundHandler {
    async fn handle(
        &self,
        _server: Server,
        event: EventRef<'_, JavaConnectionPacketReceivedEvent>,
    ) {
        let Ok(mut ev) = event.get() else {
            return;
        };
        if ev.cancelled {
            return;
        }
        let Some(version) = map_version(ev.version) else {
            return;
        };
        let Some(state) = map_preplay_state(ev.state) else {
            return;
        };

        let (result, announcement) = translate_preplay_serverbound_tracked(
            &REGISTRY,
            ev.connection_id,
            version,
            state,
            ev.packet_id,
            &ev.raw_payload,
        );
        match result {
            Ok(action) => {
                if apply_inbound(
                    action,
                    &mut ev.packet_id,
                    &mut ev.raw_payload,
                    &mut ev.cancelled,
                ) {
                    let _ = event.set(ev);
                }
            }
            Err(err) => log_fault(
                ev.connection_id,
                version,
                preplay_packet_state(state),
                PacketBound::Serverbound,
                ev.packet_id,
                announcement,
                &err,
            ),
        }
    }
}

struct PrePlayOutboundHandler;

impl EventHandler<JavaConnectionPacketSentEvent> for PrePlayOutboundHandler {
    async fn handle(&self, _server: Server, event: EventRef<'_, JavaConnectionPacketSentEvent>) {
        let Ok(mut ev) = event.get() else {
            return;
        };
        if ev.cancelled {
            return;
        }
        let Some(version) = map_version(ev.version) else {
            return;
        };
        let Some(state) = map_preplay_state(ev.state) else {
            return;
        };

        let (result, announcement) = translate_preplay_clientbound_tracked(
            &REGISTRY,
            ev.connection_id,
            version,
            state,
            ev.packet_id,
            &ev.raw_payload,
        );
        match result {
            Ok(action) => {
                if apply_outbound(
                    action,
                    &mut ev.packet_id,
                    &mut ev.raw_payload,
                    &mut ev.extra_packets,
                    &mut ev.cancelled,
                ) {
                    let _ = event.set(ev);
                }
            }
            Err(err) => log_fault(
                ev.connection_id,
                version,
                preplay_packet_state(state),
                PacketBound::Clientbound,
                ev.packet_id,
                announcement,
                &err,
            ),
        }
    }
}

struct PlayInboundHandler;

impl EventHandler<PacketReceivedEvent> for PlayInboundHandler {
    async fn handle(&self, _server: Server, event: EventRef<'_, PacketReceivedEvent>) {
        let Ok(mut ev) = event.get() else {
            return;
        };
        if ev.cancelled {
            return;
        }
        let Some(java) = ev.player.as_java() else {
            return;
        };
        let Some(version) = map_version(java.get_version()) else {
            return;
        };
        let conn_id = java.get_connection_id();

        let (result, announcement) = translate_play_serverbound_tracked(
            &REGISTRY,
            conn_id,
            version,
            ev.packet_id,
            &ev.raw_payload,
        );
        match result {
            Ok(action) => {
                if apply_inbound(
                    action,
                    &mut ev.packet_id,
                    &mut ev.raw_payload,
                    &mut ev.cancelled,
                ) {
                    let _ = event.set(ev);
                }
            }
            Err(err) => log_fault(
                conn_id,
                version,
                PacketState::Play,
                PacketBound::Serverbound,
                ev.packet_id,
                announcement,
                &err,
            ),
        }
    }
}

struct PlayOutboundHandler;

impl EventHandler<PacketSentEvent> for PlayOutboundHandler {
    async fn handle(&self, _server: Server, event: EventRef<'_, PacketSentEvent>) {
        let Ok(mut ev) = event.get() else {
            return;
        };
        if ev.cancelled {
            return;
        }
        let Some(java) = ev.player.as_java() else {
            return;
        };
        let Some(version) = map_version(java.get_version()) else {
            return;
        };
        let conn_id = java.get_connection_id();

        let (result, announcement) = translate_play_clientbound_tracked(
            &REGISTRY,
            conn_id,
            version,
            ev.packet_id,
            &ev.raw_payload,
        );
        match result {
            Ok(action) => {
                if apply_outbound(
                    action,
                    &mut ev.packet_id,
                    &mut ev.raw_payload,
                    &mut ev.extra_packets,
                    &mut ev.cancelled,
                ) {
                    let _ = event.set(ev);
                }
            }
            Err(err) => log_fault(
                conn_id,
                version,
                PacketState::Play,
                PacketBound::Clientbound,
                ev.packet_id,
                announcement,
                &err,
            ),
        }
    }
}

struct PlayerLeaveCleanup;

impl EventHandler<PlayerLeaveEvent> for PlayerLeaveCleanup {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(ev) = event.get() else {
            return;
        };
        if let Some(java) = ev.player.as_java()
            && let Some(summary) = REGISTRY.remove_with_summary(java.get_connection_id())
        {
            if summary.has_faults() {
                tracing::warn!(%summary, "PumpkinVia session summary (with faults)");
            } else if summary.total_packets() > 0 {
                tracing::info!(%summary, "PumpkinVia session summary");
            }
        }
    }
}

fn load_resource_pack_config(data_folder: &str) -> ResourcePackConfig {
    let normalized = data_folder.replace('\\', "/");
    if normalized.is_empty() {
        return ResourcePackConfig::default();
    }
    let dir = PathBuf::from(&normalized);
    let path = dir.join("config.toml");

    if path.exists() {
        let content = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "Failed to read PumpkinVia config.toml; item resource pack stays disabled"
                );
                return ResourcePackConfig::default();
            }
        };
        match ResourcePackConfig::from_toml(&content) {
            Ok(cfg) => cfg,
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "Invalid PumpkinVia config.toml; item resource pack stays disabled"
                );
                ResourcePackConfig::default()
            }
        }
    } else {
        if let Err(err) = fs::create_dir_all(&dir) {
            tracing::warn!(
                dir = %dir.display(),
                error = %err,
                "Could not create PumpkinVia data folder; item resource pack stays disabled"
            );
            return ResourcePackConfig::default();
        }
        if let Err(err) = fs::write(&path, DEFAULT_CONFIG_TOML) {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "Could not write default PumpkinVia config.toml; item resource pack stays disabled"
            );
        }
        ResourcePackConfig::default()
    }
}

pub struct PumpkinVia;

impl Plugin for PumpkinVia {
    fn new() -> Self {
        Self
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: "pumpkinvia".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            authors: vec!["iuaititi".to_owned()],
            description: "In-process Minecraft Java Edition multiversion (1.21.4 - 26.4) plugin for Pumpkin 26.4.1".to_owned(),
            dependencies: Vec::new(),
            permissions: vec![
                permissions::FS_READ_DATA.to_owned(),
                permissions::FS_WRITE_DATA.to_owned(),
            ],
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
        let rp_config = load_resource_pack_config(&context.get_data_folder());
        let rp_active = rp_config.enabled
            && Version::ALL
                .iter()
                .any(|&v| rp_config.resolve_for(v).is_some());
        if rp_config.enabled && !rp_active {
            tracing::warn!(
                "PumpkinVia [resource_pack] enabled = true, but no pack URL is configured; skipping pack delivery"
            );
        }
        REGISTRY.set_resource_pack(rp_config);

        context.register_java_versions(&[
            JavaMinecraftVersion::V1214,
            JavaMinecraftVersion::V1215,
            JavaMinecraftVersion::V1216,
            JavaMinecraftVersion::V1217,
            JavaMinecraftVersion::V1219,
            JavaMinecraftVersion::V12111,
            JavaMinecraftVersion::V261,
            JavaMinecraftVersion::V262,
            JavaMinecraftVersion::V263,
            JavaMinecraftVersion::V264,
        ]);

        context.register_event_handler::<JavaConnectionPacketReceivedEvent, _>(
            PrePlayInboundHandler,
            EventPriority::Highest,
            true,
        );
        context.register_event_handler::<JavaConnectionPacketSentEvent, _>(
            PrePlayOutboundHandler,
            EventPriority::Lowest,
            true,
        );
        context.register_event_handler::<PacketReceivedEvent, _>(
            PlayInboundHandler,
            EventPriority::Highest,
            true,
        );
        context.register_event_handler::<PacketSentEvent, _>(
            PlayOutboundHandler,
            EventPriority::Lowest,
            true,
        );
        context.register_event_handler::<PlayerLeaveEvent, _>(
            PlayerLeaveCleanup,
            EventPriority::Lowest,
            false,
        );

        if rp_active {
            tracing::info!(
                "PumpkinVia loaded: supporting Java 1.21.4 - 26.4 on Pumpkin 26.4.1 (newer-item resource pack: enabled for 1.21.4 - 26.3)"
            );
        } else {
            tracing::info!(
                "PumpkinVia loaded: supporting Java 1.21.4 - 26.4 on Pumpkin 26.4.1 (newer-item resource pack: disabled)"
            );
        }
        Ok(())
    }

    async fn on_unload(&self, _context: Context) -> Result<()> {
        REGISTRY.clear();
        Ok(())
    }
}

register_plugin!(PumpkinVia);
