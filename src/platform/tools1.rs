//! Serves `org.malaysia.Tools1`, Malaysia's tool interface for AI clients (docs/linux-integration.md §16): the
//! desktop's aggregator lists the tools of each provider in `malaysia/tool-providers` and calls them over D-Bus.

use std::io;
use std::path::PathBuf;
use std::sync::OnceLock;

use ctappearance::preferences;
use serde_json::Value;
use zbus::Connection;
use zbus::fdo::{self, DBusProxy};
use zbus::message::Header;
use zbus::names::{BusName, UniqueName};
use zbus::object_server::SignalEmitter;

use crate::ID;

/// The bus name each running aggregator holds, before its process id, and its program's name.
const AGGREGATOR: (&str, &str) = ("org.malaysia.Mcp.p", "malaysia-mcp");
/// The bus name Malaysia's compositor holds: the aggregator is installed beside it.
const COMPOSITOR: &str = "org.malaysia.Compositor.Tools";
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

    async fn call_tool(
        &self,
        #[zbus(connection)] connection: &Connection,
        #[zbus(header)] header: Header<'_>,
        name: String,
        arguments_json: String,
    ) -> fdo::Result<String> {
        let bus = DBusProxy::new(connection).await?;
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::AccessDenied("no sender".to_owned()))?;
        let pid = admitted(&bus, sender).await?;
        if !is_aggregator(&bus, sender, pid).await.unwrap_or(false) {
            let privacy: Value = preferences::read("privacy").try_into().unwrap_or_default();
            permitted(&privacy, destroys(&(self.list)(), &name))
                .map_err(|refusal| fdo::Error::AccessDenied(refusal.to_owned()))?;
        }
        let call = self.call;
        Ok(blocking::unblock(move || call(&name, &arguments_json)).await)
    }

    #[zbus(signal)]
    async fn tools_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

// The checks Malaysia's own providers make (its `malaysia-tools` crate): no caller in a sandbox, and one that is not
// the aggregator, which asks the person itself, gets only what Settings > Assistant allows without asking.
async fn admitted(bus: &DBusProxy<'_>, sender: &UniqueName<'_>) -> fdo::Result<u32> {
    let caller = bus
        .get_connection_credentials(BusName::from(sender.to_owned()))
        .await?;
    match caller.process_id() {
        Some(pid) if !sandboxed(pid) => Ok(pid),
        _ => Err(fdo::Error::AccessDenied(
            "only unsandboxed processes may do this".to_owned(),
        )),
    }
}

fn sandboxed(pid: u32) -> bool {
    match std::fs::symlink_metadata(format!("/proc/{pid}/root/.flatpak-info")) {
        Ok(_) => true,
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

fn program(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

// By the owner of its bus name and, as any program may take that name, by its program beside the running compositor's.
async fn is_aggregator(
    bus: &DBusProxy<'_>,
    sender: &UniqueName<'_>,
    pid: u32,
) -> zbus::Result<bool> {
    let (name, file) = AGGREGATOR;
    let owner = bus
        .get_name_owner(BusName::try_from(format!("{name}{pid}"))?)
        .await?;
    let compositor = bus
        .get_connection_unix_process_id(BusName::try_from(COMPOSITOR)?)
        .await?;
    Ok(owner == *sender
        && program(compositor)
            .is_some_and(|desktop| program(pid) == Some(desktop.with_file_name(file))))
}

/// Whether the catalog says `tool` destroys; a tool it does not list counts as one that does.
fn destroys(catalog: &str, tool: &str) -> bool {
    let tools: Vec<Value> = serde_json::from_str(catalog).unwrap_or_default();
    tools
        .iter()
        .find(|listed| listed["name"] == tool)
        .is_none_or(|listed| {
            let hints = &listed["annotations"];
            hints["readOnlyHint"] != true && hints["destructiveHint"] != false
        })
}

fn permitted(privacy: &Value, destroys: bool) -> Result<(), &'static str> {
    if privacy["agent-control"] != true {
        Err("the person has not turned on the Assistant in Settings › Assistant")
    } else if privacy["agent-apps"][ID]["allowed"] != true {
        Err("the person has not allowed this app in Settings › Assistant")
    } else if destroys && privacy["agent-changes-without-asking"] != true {
        Err("the person is asked before this tool runs, and only malaysia-mcp asks them")
    } else {
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_caller_that_is_not_the_aggregator_needs_the_assistant_and_fushi_on_and_destroys_nothing_unasked()
     {
        let privacy = |control: bool, allowed: bool, unasked: bool| {
            json!({
                "agent-control": control,
                "agent-changes-without-asking": unasked,
                "agent-apps": { ID: { "allowed": allowed } },
            })
        };
        assert!(permitted(&json!({}), false).is_err());
        assert!(permitted(&privacy(false, true, true), false).is_err());
        assert!(permitted(&privacy(true, false, true), false).is_err());
        assert!(permitted(&privacy(true, true, false), false).is_ok());
        assert!(permitted(&privacy(true, true, false), true).is_err());
        assert!(permitted(&privacy(true, true, true), true).is_ok());
        let catalog = crate::tools::list();
        for (tool, destructive) in [
            ("move", true),
            ("list_folder", false),
            ("rename", false),
            ("unknown", true),
        ] {
            assert_eq!(destroys(&catalog, tool), destructive, "{tool}");
        }
    }
}
