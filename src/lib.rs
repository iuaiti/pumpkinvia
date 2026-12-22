use std::sync::LazyLock;

use pumpkin_plugin_api::{
    Context, EventHandler, EventPriority, EventRef, JavaMinecraftVersion, Plugin, PluginMetadata,
    Result, Server,
    events::{
        JavaConnectionPacketReceivedEvent, JavaConnectionPacketSentEvent, PacketReceivedEvent,
        PacketSentEvent, PlayerLeaveEvent,
    },
    events_wit::{JavaConnectionState, RawPacket},
    register_plugin,
};
use pumpkinvia_core::{
    ConnRegistry, PacketAction, PrePlayState, Version, translate_play_clientbound,
    translate_play_serverbound, translate_preplay_clientbound, translate_preplay_serverbound,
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

        match translate_preplay_serverbound(
            &REGISTRY,
            ev.connection_id,
            version,
            state,
            ev.packet_id,
            &ev.raw_payload,
        ) {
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
            Err(err) => {
                tracing::warn!(
                    conn_id = ev.connection_id,
                    ?version,
                    packet_id = ev.packet_id,
                    error = %err,
                    "PumpkinVia pre-play inbound translation failed"
                );
            }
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

        match translate_preplay_clientbound(
            &REGISTRY,
            ev.connection_id,
            version,
            state,
            ev.packet_id,
            &ev.raw_payload,
        ) {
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
            Err(err) => {
                tracing::warn!(
                    conn_id = ev.connection_id,
                    ?version,
                    packet_id = ev.packet_id,
                    error = %err,
                    "PumpkinVia pre-play outbound translation failed"
                );
            }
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

        match translate_play_serverbound(&REGISTRY, conn_id, version, ev.packet_id, &ev.raw_payload)
        {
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
            Err(err) => {
                tracing::warn!(
                    conn_id,
                    ?version,
                    packet_id = ev.packet_id,
                    error = %err,
                    "PumpkinVia play inbound translation failed"
                );
            }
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

        match translate_play_clientbound(&REGISTRY, conn_id, version, ev.packet_id, &ev.raw_payload)
        {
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
            Err(err) => {
                tracing::warn!(
                    conn_id,
                    ?version,
                    packet_id = ev.packet_id,
                    error = %err,
                    "PumpkinVia play outbound translation failed"
                );
            }
        }
    }
}

struct PlayerLeaveCleanup;

impl EventHandler<PlayerLeaveEvent> for PlayerLeaveCleanup {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        let Ok(ev) = event.get() else {
            return;
        };
        if let Some(java) = ev.player.as_java() {
            REGISTRY.remove(java.get_connection_id());
        }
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
            permissions: Vec::new(),
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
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

        tracing::info!("PumpkinVia loaded: supporting Java 1.21.4 - 26.4 on Pumpkin 26.4.1");
        Ok(())
    }

    async fn on_unload(&self, _context: Context) -> Result<()> {
        REGISTRY.clear();
        Ok(())
    }
}

register_plugin!(PumpkinVia);
