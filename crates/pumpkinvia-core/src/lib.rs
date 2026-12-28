pub mod chunks;
pub mod codec;
pub mod config;
pub mod diag;
pub mod entities;
#[allow(clippy::all)]
#[rustfmt::skip]
pub mod generated;
pub mod items;
pub mod login;
pub mod mappings;
pub mod nbt;
pub mod pack;
pub mod particles;
pub mod play_cb;
pub mod play_sb;
pub mod state;
pub mod text;

pub use codec::CodecError;
pub use diag::{
    ConnDiag, ConnSummary, DiagDrop, DiagFault, FaultAnnouncement, PacketBound, PacketState,
    packet_name,
};
pub use pack::{
    DEFAULT_CONFIG_TOML, ITEM_PACK_NAMESPACE, ItemPackOptions, ResolvedItemPack,
    ResourcePackConfig, VersionPackOverride,
};
pub use state::{
    ConnRegistry, ConnState, ExtraPacket, HashedItemEntry, PacketAction, PrePlayState, Version,
};

const fn preplay_packet_state(state: PrePlayState) -> PacketState {
    match state {
        PrePlayState::Login => PacketState::Login,
        PrePlayState::Config => PacketState::Config,
    }
}

pub fn translate_preplay_clientbound_tracked(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    state: PrePlayState,
    packet_id: i32,
    payload: &[u8],
) -> (Result<PacketAction, CodecError>, FaultAnnouncement) {
    let pkt_state = preplay_packet_state(state);
    registry.with_conn(conn_id, version, |conn| {
        let result = match state {
            PrePlayState::Login => login::translate_clientbound(packet_id, payload, version),
            PrePlayState::Config => config::translate_clientbound(packet_id, payload, conn),
        };
        let announce =
            conn.diag
                .record_result(pkt_state, PacketBound::Clientbound, packet_id, &result);
        (result, announce)
    })
}

pub fn translate_preplay_clientbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    state: PrePlayState,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    translate_preplay_clientbound_tracked(registry, conn_id, version, state, packet_id, payload).0
}

pub fn translate_preplay_serverbound_tracked(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    state: PrePlayState,
    packet_id: i32,
    payload: &[u8],
) -> (Result<PacketAction, CodecError>, FaultAnnouncement) {
    let pkt_state = preplay_packet_state(state);
    registry.with_conn(conn_id, version, |conn| {
        let result = match state {
            PrePlayState::Login => login::translate_serverbound(packet_id, payload, version),
            PrePlayState::Config => config::translate_serverbound(packet_id, payload, conn),
        };
        let announce =
            conn.diag
                .record_result(pkt_state, PacketBound::Serverbound, packet_id, &result);
        (result, announce)
    })
}

pub fn translate_preplay_serverbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    state: PrePlayState,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    translate_preplay_serverbound_tracked(registry, conn_id, version, state, packet_id, payload).0
}

pub fn translate_play_clientbound_tracked(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    packet_id: i32,
    payload: &[u8],
) -> (Result<PacketAction, CodecError>, FaultAnnouncement) {
    registry.with_conn(conn_id, version, |conn| {
        let result = play_cb::translate_clientbound(packet_id, payload, conn);
        let announce = conn.diag.record_result(
            PacketState::Play,
            PacketBound::Clientbound,
            packet_id,
            &result,
        );
        (result, announce)
    })
}

pub fn translate_play_clientbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    translate_play_clientbound_tracked(registry, conn_id, version, packet_id, payload).0
}

pub fn translate_play_serverbound_tracked(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    packet_id: i32,
    payload: &[u8],
) -> (Result<PacketAction, CodecError>, FaultAnnouncement) {
    registry.with_conn(conn_id, version, |conn| {
        let result = play_sb::translate_serverbound(packet_id, payload, conn);
        let announce = conn.diag.record_result(
            PacketState::Play,
            PacketBound::Serverbound,
            packet_id,
            &result,
        );
        (result, announce)
    })
}

pub fn translate_play_serverbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    translate_play_serverbound_tracked(registry, conn_id, version, packet_id, payload).0
}
