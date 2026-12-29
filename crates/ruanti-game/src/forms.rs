//! Which form is on the screen and where its answers go (`game_formspec.cpp`).
use ruanti_sim::map::Map;
use ruanti_types::{I16Vec3, InventoryLocation};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormSource {
    /// The player's inventory.
    Inventory,
    /// Stored in the metadata of a node.
    Node(I16Vec3),
    /// Sent by the server under this name.
    Server(String),
    /// "You died", for servers before 5.10. Newer ones send a form.
    DeathScreen,
}

impl FormSource {
    /// The name the server knows the form by.
    pub fn name(&self) -> &str {
        match self {
            FormSource::Server(name) => name,
            FormSource::DeathScreen => "MT_DEATH_SCREEN",
            _ => "",
        }
    }

    /// What `context` means in inventory lists of the form.
    pub fn context(&self) -> InventoryLocation {
        match self {
            FormSource::Inventory => InventoryLocation::CurrentPlayer,
            FormSource::Node(p) => InventoryLocation::NodeMeta(*p),
            _ => InventoryLocation::Undefined,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenForm {
    pub source: FormSource,
    pub formspec: String,
}

#[derive(Clone, Debug, Default)]
pub struct Forms {
    /// The inventory form as set by the server; empty means it cannot be opened.
    pub inventory: String,
    /// Replaces `inventory` until it is opened again or changed.
    inventory_once: String,
    /// Put in front of every form, for a common look.
    pub prepend: String,
    pub open: Option<OpenForm>,
}

const DEATH_SCREEN: &str = "formspec_version[1]size[11,5.5,true]bgcolor[#320000b4;true]\
    label[4.85,1.35;You died]button_exit[4,3;3,0.5;btn_respawn;Respawn]";

/// Something happened to the open form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormChange {
    Opened,
    Updated,
    Closed,
}

impl Forms {
    fn show(&mut self, source: FormSource, formspec: String) -> FormChange {
        self.open = Some(OpenForm { source, formspec });
        FormChange::Opened
    }

    pub(crate) fn show_node(&mut self, at: I16Vec3, formspec: String) -> FormChange {
        self.show(FormSource::Node(at), formspec)
    }

    pub(crate) fn show_death_screen(&mut self) -> FormChange {
        self.show(FormSource::DeathScreen, DEATH_SCREEN.into())
    }

    /// Open the player's inventory, or `once` in its place.
    pub(crate) fn show_inventory(&mut self, once: Option<String>) -> Option<FormChange> {
        self.inventory_once = once.unwrap_or_default();
        let formspec = self.inventory_form().to_owned();
        (!formspec.is_empty()).then(|| self.show(FormSource::Inventory, formspec))
    }

    fn inventory_form(&self) -> &str {
        if self.inventory_once.is_empty() { &self.inventory } else { &self.inventory_once }
    }

    pub(crate) fn set_inventory(&mut self, formspec: String) {
        self.inventory = formspec;
        self.inventory_once.clear();
    }

    /// A form from the server. An empty one closes the open form of that name, or any.
    pub(crate) fn show_from_server(
        &mut self,
        name: String,
        formspec: String,
    ) -> Option<FormChange> {
        if !formspec.is_empty() {
            if name.is_empty() {
                return self.show_inventory(Some(formspec));
            }
            return Some(self.show(FormSource::Server(name), formspec));
        }
        let open = self.open.as_ref()?;
        (name.is_empty() || name == open.source.name()).then(|| self.close())
    }

    pub(crate) fn close(&mut self) -> FormChange {
        self.open = None;
        FormChange::Closed
    }

    /// Follow changes of the text the open form comes from.
    pub(crate) fn refresh(&mut self, map: &Map) -> Option<FormChange> {
        let open = self.open.as_ref()?;
        let now = match &open.source {
            FormSource::Inventory => self.inventory_form().into(),
            FormSource::Node(p) => {
                let form = map.meta(*p).and_then(|m| m.fields.get("formspec"));
                match form.filter(|f| !f.is_empty()) {
                    Some(form) => String::from_utf8_lossy(form),
                    None => return Some(self.close()),
                }
            }
            _ => return None,
        };
        if open.formspec == now {
            return None;
        }
        let now = now.into_owned();
        self.open.as_mut()?.formspec = now;
        Some(FormChange::Updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_forms() {
        let mut f = Forms::default();
        let map = Map::new();
        assert_eq!(f.show_inventory(None), None);
        f.set_inventory("size[8,9]".into());
        assert_eq!(f.show_inventory(None), Some(FormChange::Opened));
        assert_eq!(f.refresh(&map), None);
        f.set_inventory("size[9,9]".into());
        assert_eq!(f.refresh(&map), Some(FormChange::Updated));
        assert_eq!(f.show_from_server("a:b".into(), "size[1,1]".into()), Some(FormChange::Opened));
        assert_eq!(f.show_from_server("other".into(), "".into()), None);
        assert_eq!(f.open.as_ref().unwrap().source, FormSource::Server("a:b".into()));
        assert_eq!(f.show_from_server("a:b".into(), "".into()), Some(FormChange::Closed));
        assert_eq!(f.show_from_server("".into(), "".into()), None);
    }

    #[test]
    fn replaced_inventory() {
        let mut f = Forms::default();
        f.set_inventory("normal".into());
        f.show_from_server("".into(), "special".into());
        let open = |f: &Forms| f.open.clone().unwrap().formspec;
        assert_eq!(open(&f), "special");
        f.show_inventory(None);
        assert_eq!(open(&f), "normal");
    }
}
