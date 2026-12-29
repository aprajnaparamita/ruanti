//! Names of inventories, and carrying out inventory actions ahead of the server.
use crate::text::{atoi, split_plain};
use ruanti_proto::InventoryAction;
use ruanti_sim::inventory as sim;
use ruanti_types::{I16Vec3, Inventory, InventoryLocation, ItemDefs};

/// Parse `current_player`, `player:NAME`, `nodemeta:X,Y,Z` or `detached:NAME`.
pub fn parse_location(s: &str) -> Option<InventoryLocation> {
    let (kind, rest) = s.split_once(':').unwrap_or((s, ""));
    Some(match kind {
        "undefined" => InventoryLocation::Undefined,
        "current_player" => InventoryLocation::CurrentPlayer,
        "player" => InventoryLocation::Player(rest.to_owned()),
        "detached" => InventoryLocation::Detached(rest.to_owned()),
        "nodemeta" => {
            let mut v = split_plain(rest, ',').into_iter().map(|v| atoi(v) as i16);
            let mut next = || v.next().unwrap_or(0);
            InventoryLocation::NodeMeta(I16Vec3::new(next(), next(), next()))
        }
        _ => return None,
    })
}

/// Apply an action to the player's own inventory without waiting for the server's
/// answer, like the reference does. Returns whether anything changed.
pub fn predict(action: &InventoryAction, player: &str, inv: &mut Inventory, items: &ItemDefs) -> bool {
    let slot = |i: i16| usize::try_from(i).unwrap_or(usize::MAX);
    let action = match action.clone() {
        InventoryAction::Move { count, from, from_list, from_index, to, to_list, to_index } => {
            sim::InventoryAction::Move {
                count,
                from,
                from_list,
                from_slot: slot(from_index),
                to,
                to_list,
                to_slot: to_index.map(slot),
            }
        }
        InventoryAction::Drop { count, from, from_list, from_index } => {
            sim::InventoryAction::Drop { count, from, from_list, from_slot: slot(from_index) }
        }
        InventoryAction::Craft { count, inventory } => sim::InventoryAction::Craft { count, at: inventory },
    };
    sim::predict(&action, player, inv, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations() {
        let node = InventoryLocation::NodeMeta(I16Vec3::new(1, -2, 3));
        assert_eq!(parse_location("nodemeta:1,-2,3"), Some(node));
        assert_eq!(parse_location("detached:a:b"), Some(InventoryLocation::Detached("a:b".into())));
        assert_eq!(parse_location("player:x"), Some(InventoryLocation::Player("x".into())));
        assert_eq!(parse_location("current_player"), Some(InventoryLocation::CurrentPlayer));
        assert_eq!(parse_location("context"), None);
    }
}
