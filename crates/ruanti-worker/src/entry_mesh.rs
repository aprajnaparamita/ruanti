//! What `mesh-worker.js` calls.
//!
//! What cannot be meshed gives an error that is a string. Anything else that is thrown out of
//! here is a trap: then the memory of this module can be in any state, and the worker has to be
//! replaced.
use crate::mesher::Mesher;
use js_sys::Function;
use std::cell::RefCell;
use wasm_bindgen::prelude::*;

thread_local! {
    /// The mesher, or why there is none.
    static MESHER: RefCell<Result<Mesher, String>> =
        RefCell::new(Err("the mesher is not configured".into()));
}

/// Has the text of a panic passed to `report`. The trap that follows says only "unreachable".
#[wasm_bindgen]
pub fn mesh_on_panic(report: Function) {
    std::panic::set_hook(Box::new(move |info| {
        // There is nobody left to tell about a second failure.
        let _ = report.call1(&JsValue::NULL, &info.to_string().into());
    }));
}

/// Takes the bytes of [`Mesher::config_bytes`]. If they are bad, every block fails with the
/// reason until better ones come.
#[wasm_bindgen]
pub fn mesh_configure(config: &[u8]) {
    // Drop the old one first: the module's memory grows with the peak and never shrinks.
    MESHER.set(Err(String::new()));
    MESHER.set(Mesher::from_bytes(config).map_err(|e| e.to_string()));
}

/// Takes a snapshot in the form of `MeshInput::to_bytes` and gives a packed mesh.
#[wasm_bindgen]
pub fn mesh_block(input: &[u8]) -> Result<Vec<u8>, String> {
    MESHER.with_borrow(|mesher| {
        let mesher = mesher.as_ref().map_err(String::clone)?;
        mesher.mesh(input).map_err(|e| e.to_string())
    })
}
