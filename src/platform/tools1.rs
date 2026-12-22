//! Serves `org.malaysia.Tools1`, Malaysia's tool interface for AI clients (docs/linux-integration.md §16): the
//! desktop's aggregator lists the tools of each provider in `malaysia/tool-providers` and calls them over D-Bus.

use std::sync::OnceLock;

use zbus::object_server::SignalEmitter;

pub const BUS_NAME: &str = "org.malaysia.Fushi.Tools";
pub const OBJECT_PATH: &str = "/org/malaysia/Fushi/Tools";

struct Tools {
    list: fn() -> String,
    call: fn(&str, &str) -> String,
}

#[zbus::interface(name = "org.malaysia.Tools1")]
impl Tools {
    fn list_tools(&self) -> String {
        (self.list)()
    }

    async fn call_tool(&self, name: String, arguments_json: String) -> String {
        let call = self.call;
        blocking::unblock(move || call(&name, &arguments_json)).await
    }

    #[zbus(signal)]
    async fn tools_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

static SERVER: OnceLock<zbus::blocking::Connection> = OnceLock::new();

pub fn serve(list: fn() -> String, call: fn(&str, &str) -> String) -> zbus::Result<()> {
    if SERVER.get().is_some() {
        return Ok(());
    }
    let connection = zbus::blocking::connection::Builder::session()?
        .serve_at(OBJECT_PATH, Tools { list, call })?
        .name(BUS_NAME)?
        .build()?;
    let _ = SERVER.set(connection);
    Ok(())
}
