//! Command numbers of both directions, and how each client command travels.
//!
//! Every Luanti packet starts with a big-endian `u16` command. The numbers are plain constants
//! rather than enums so that they can be used directly in patterns by the packet parsers.

macro_rules! commands {
    ($($name:ident = $value:literal,)*) => {
        $(pub const $name: u16 = $value;)*

        /// Name of the command as the reference spells it, without the direction prefix.
        pub const fn name(command: u16) -> Option<&'static str> {
            match command {
                $($name => Some(stringify!($name)),)*
                _ => None,
            }
        }

        /// Every command of this direction, in numerical order.
        pub const ALL: &[u16] = &[$($name),*];
    };
}

/// Server to client (`TOCLIENT_*`).
pub mod to_client {
    commands! {
        HELLO = 0x02,
        AUTH_ACCEPT = 0x03,
        ACCEPT_SUDO_MODE = 0x04,
        DENY_SUDO_MODE = 0x05,
        ACCESS_DENIED = 0x0a,
        BLOCKDATA = 0x20,
        ADDNODE = 0x21,
        REMOVENODE = 0x22,
        INVENTORY = 0x27,
        TIME_OF_DAY = 0x29,
        CSM_RESTRICTION_FLAGS = 0x2a,
        PLAYER_SPEED = 0x2b,
        MEDIA_PUSH = 0x2c,
        CHAT_MESSAGE = 0x2f,
        ACTIVE_OBJECT_REMOVE_ADD = 0x31,
        ACTIVE_OBJECT_MESSAGES = 0x32,
        HP = 0x33,
        MOVE_PLAYER = 0x34,
        ACCESS_DENIED_LEGACY = 0x35,
        FOV = 0x36,
        DEATHSCREEN_LEGACY = 0x37,
        MEDIA = 0x38,
        NODEDEF = 0x3a,
        ANNOUNCE_MEDIA = 0x3c,
        ITEMDEF = 0x3d,
        PLAY_SOUND = 0x3f,
        STOP_SOUND = 0x40,
        PRIVILEGES = 0x41,
        INVENTORY_FORMSPEC = 0x42,
        DETACHED_INVENTORY = 0x43,
        SHOW_FORMSPEC = 0x44,
        MOVEMENT = 0x45,
        SPAWN_PARTICLE = 0x46,
        ADD_PARTICLESPAWNER = 0x47,
        CAMERA = 0x48,
        HUDADD = 0x49,
        HUDRM = 0x4a,
        HUDCHANGE = 0x4b,
        HUD_SET_FLAGS = 0x4c,
        HUD_SET_PARAM = 0x4d,
        BREATH = 0x4e,
        SET_SKY = 0x4f,
        OVERRIDE_DAY_NIGHT_RATIO = 0x50,
        LOCAL_PLAYER_ANIMATIONS = 0x51,
        EYE_OFFSET = 0x52,
        DELETE_PARTICLESPAWNER = 0x53,
        CLOUD_PARAMS = 0x54,
        FADE_SOUND = 0x55,
        UPDATE_PLAYER_LIST = 0x56,
        MODCHANNEL_MSG = 0x57,
        MODCHANNEL_SIGNAL = 0x58,
        NODEMETA_CHANGED = 0x59,
        SET_SUN = 0x5a,
        SET_MOON = 0x5b,
        SET_STARS = 0x5c,
        MOVE_PLAYER_REL = 0x5d,
        SRP_BYTES_S_B = 0x60,
        FORMSPEC_PREPEND = 0x61,
        MINIMAP_MODES = 0x62,
        SET_LIGHTING = 0x63,
        SPAWN_PARTICLE_BATCH = 0x64,
    }
}

/// Client to server (`TOSERVER_*`).
pub mod to_server {
    commands! {
        INIT = 0x02,
        INIT2 = 0x11,
        MODCHANNEL_JOIN = 0x17,
        MODCHANNEL_LEAVE = 0x18,
        MODCHANNEL_MSG = 0x19,
        PLAYERPOS = 0x23,
        GOTBLOCKS = 0x24,
        DELETEDBLOCKS = 0x25,
        INVENTORY_ACTION = 0x31,
        CHAT_MESSAGE = 0x32,
        DAMAGE = 0x35,
        PLAYERITEM = 0x37,
        RESPAWN_LEGACY = 0x38,
        INTERACT = 0x39,
        REMOVED_SOUNDS = 0x3a,
        NODEMETA_FIELDS = 0x3b,
        INVENTORY_FIELDS = 0x3c,
        REQUEST_MEDIA = 0x40,
        HAVE_MEDIA = 0x41,
        CLIENT_READY = 0x43,
        FIRST_SRP = 0x50,
        SRP_BYTES_A = 0x51,
        SRP_BYTES_M = 0x52,
        UPDATE_CLIENT_INFO = 0x53,
    }
}

/// Channel and reliability a client command is sent with.
///
/// Order is only kept inside one channel, so commands that act on the same thing share one:
/// 2 is for notifications such as `GOTBLOCKS`, 1 for login, 0 for the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub channel: u8,
    pub reliable: bool,
}

/// How a client command must be sent, or `None` if there is no such command.
pub const fn delivery(command: u16) -> Option<Delivery> {
    use to_server::*;
    let (channel, reliable) = match command {
        PLAYERPOS => (0, false),
        MODCHANNEL_JOIN | MODCHANNEL_LEAVE | MODCHANNEL_MSG | INVENTORY_ACTION | CHAT_MESSAGE
        | DAMAGE | PLAYERITEM | RESPAWN_LEGACY | INTERACT | NODEMETA_FIELDS | INVENTORY_FIELDS => {
            (0, true)
        }
        INIT => (1, false),
        INIT2 | REQUEST_MEDIA | CLIENT_READY | FIRST_SRP | SRP_BYTES_A | SRP_BYTES_M => (1, true),
        GOTBLOCKS | DELETEDBLOCKS | REMOVED_SOUNDS | HAVE_MEDIA | UPDATE_CLIENT_INFO => (2, true),
        _ => return None,
    };
    Some(Delivery { channel, reliable })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_client_command_has_a_delivery() {
        for &command in to_server::ALL {
            assert!(
                delivery(command).is_some(),
                "{:?}",
                to_server::name(command)
            );
        }
        assert_eq!(delivery(0x03), None);
        assert_eq!(delivery(0x54), None);
    }

    #[test]
    fn only_init_and_player_position_are_unreliable() {
        let unreliable: Vec<u16> = to_server::ALL
            .iter()
            .copied()
            .filter(|&c| delivery(c).is_some_and(|d| !d.reliable))
            .collect();
        assert_eq!(unreliable, [to_server::INIT, to_server::PLAYERPOS]);
    }
}
