pub mod chunks;
pub mod codec;
pub mod config;
pub mod entities;
#[rustfmt::skip]
pub mod generated;
pub mod items;
pub mod login;
pub mod mappings;
pub mod nbt;
pub mod particles;
pub mod play_cb;
pub mod play_sb;
pub mod state;
pub mod text;

pub use codec::CodecError;
pub use state::{ConnRegistry, ConnState, ExtraPacket, PacketAction, PrePlayState, Version};

pub fn translate_preplay_clientbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    state: PrePlayState,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    match state {
        PrePlayState::Login => login::translate_clientbound(packet_id, payload, version),
        PrePlayState::Config => {
            registry.with_conn(conn_id, version, |conn| {
                config::translate_clientbound(packet_id, payload, conn)
            })
        }
    }
}

pub fn translate_preplay_serverbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    state: PrePlayState,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    let _ = (registry, conn_id);
    match state {
        PrePlayState::Login => login::translate_serverbound(packet_id, payload, version),
        PrePlayState::Config => config::translate_serverbound(packet_id, payload, version),
    }
}

pub fn translate_play_clientbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    registry.with_conn(conn_id, version, |conn| {
        play_cb::translate_clientbound(packet_id, payload, conn)
    })
}

pub fn translate_play_serverbound(
    registry: &ConnRegistry,
    conn_id: u64,
    version: Version,
    packet_id: i32,
    payload: &[u8],
) -> Result<PacketAction, CodecError> {
    registry.with_conn(conn_id, version, |conn| {
        play_sb::translate_serverbound(packet_id, payload, conn)
    })
}
