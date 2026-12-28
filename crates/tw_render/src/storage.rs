//! Small texts that outlive the session: files under `saves/`, or the local storage of the browser.

#[cfg(not(target_arch = "wasm32"))]
mod place {
    pub fn write(name: &str, text: &str) -> Result<(), String> {
        std::fs::create_dir_all("saves").and_then(|()| std::fs::write(format!("saves/{name}.json"), text)).map_err(|e| e.to_string())
    }

    pub fn read(name: &str) -> Option<String> {
        std::fs::read_to_string(format!("saves/{name}.json")).ok()
    }
}

#[cfg(target_arch = "wasm32")]
mod place {
    fn store() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    fn key(name: &str) -> String {
        format!("virtual-taiwan-{}", name.replace('_', "-"))
    }

    pub fn write(name: &str, text: &str) -> Result<(), String> {
        store().ok_or("no local storage")?.set_item(&key(name), text).map_err(|_| "local storage is full".to_string())
    }

    pub fn read(name: &str) -> Option<String> {
        store()?.get_item(&key(name)).ok()?
    }
}

pub use place::{read, write};
