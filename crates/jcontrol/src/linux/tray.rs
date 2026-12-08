//! The Linux tray: a StatusNotifierItem and its dbusmenu on the session bus, registered with
//! the StatusNotifierWatcher. Without a watcher (GNOME with the AppIndicator extension
//! turned off) there is no tray, so [`LinuxTray::start`] fails and closing the window quits.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use eframe::egui::Context;
use zbus::Connection;
use zbus::names::BusName;

use super::dbusmenu::{self, DbusMenu};
use super::sni::{self, Shared, StatusNotifierItem};
use crate::tray::Tray;
use crate::tray::menu::{TrayAction, TrayMenu};

/// The watcher's well-known name, path and interface.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// Why the tray couldn't start.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StartError {
    /// No StatusNotifierWatcher is running: on GNOME, the AppIndicator extension is off.
    #[error("no tray area: no StatusNotifierWatcher is running")]
    NoWatcher,
    /// The session bus failed.
    #[error("D-Bus: {0}")]
    Bus(#[from] zbus::Error),
}

/// A running Linux tray icon.
pub(crate) struct LinuxTray {
    conn: Connection,
    shared: Arc<Shared>,
}

impl LinuxTray {
    /// Serves the item and its menu on the session bus and registers it with the watcher.
    /// Clicks arrive on `actions`, and each one wakes `ctx`.
    pub(crate) fn start(
        ctx: &Context,
        actions: Sender<TrayAction>,
        menu: &TrayMenu,
    ) -> Result<Self, StartError> {
        let wake = ctx.clone();
        let shared = Shared::new(menu, move |action| {
            let _ = actions.send(action);
            wake.request_repaint();
        });
        let conn = zruntime::block_on(async {
            let conn = serve(zbus::conn::Builder::session(), &shared).await?;
            register(&conn).await?;
            Ok::<_, StartError>(conn)
        })?;
        Ok(LinuxTray { conn, shared })
    }
}

/// Builds a connection that serves the item and the menu for `shared`.
async fn serve(
    builder: zbus::conn::Builder<'_>,
    shared: &Arc<Shared>,
) -> Result<Connection, StartError> {
    Ok(builder
        .serve_at(
            sni::PATH,
            StatusNotifierItem {
                shared: Arc::clone(shared),
            },
        )
        .serve_at(
            dbusmenu::PATH,
            DbusMenu {
                shared: Arc::clone(shared),
            },
        )
        .build()
        .await?)
}

/// Takes the item's well-known name and tells the watcher about it.
async fn register(conn: &Connection) -> Result<(), StartError> {
    let has_watcher: bool = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(WATCHER,),
        )
        .await?
        .body()
        .deserialize()?;
    if !has_watcher {
        return Err(StartError::NoWatcher);
    }
    let name = item_name(std::process::id());
    conn.request_name(name.as_str()).await?;
    conn.call_method(
        Some(WATCHER),
        WATCHER_PATH,
        Some(WATCHER),
        "RegisterStatusNotifierItem",
        &(name.as_str(),),
    )
    .await?;
    Ok(())
}

/// The item's bus name, as the StatusNotifierItem specification spells it.
fn item_name(pid: u32) -> String {
    format!("org.kde.StatusNotifierItem-{pid}-1")
}

/// Tells hosts the menu and tooltip changed.
async fn announce(conn: &Connection, revision: u32) -> zbus::Result<()> {
    conn.emit_signal(
        None::<BusName<'_>>,
        dbusmenu::PATH,
        dbusmenu::INTERFACE,
        "LayoutUpdated",
        &(revision, 0i32),
    )
    .await?;
    conn.emit_signal(
        None::<BusName<'_>>,
        sni::PATH,
        sni::INTERFACE,
        "NewToolTip",
        &(),
    )
    .await
}

/// Tells hosts the icon changed: the transfer ring moved, came or went.
async fn announce_icon(conn: &Connection) -> zbus::Result<()> {
    conn.emit_signal(
        None::<BusName<'_>>,
        sni::PATH,
        sni::INTERFACE,
        "NewIcon",
        &(),
    )
    .await
}

impl Tray for LinuxTray {
    fn show(&mut self, menu: &TrayMenu) {
        if let Some(revision) = self.shared.replace(menu)
            && let Err(e) = zruntime::block_on(announce(&self.conn, revision))
        {
            eprintln!("jcontrol: tray menu: {e}");
        }
        // Both run, so each flag is up to date.
        let ring = self.shared.set_ring(crate::tray::progress::current());
        let dot = self.shared.set_dot(crate::tray::agent::current());
        if (ring || dot)
            && let Err(e) = zruntime::block_on(announce_icon(&self.conn))
        {
            eprintln!("jcontrol: tray icon: {e}");
        }
    }

    /// GNOME's top bar is dark in both styles, so the mark stays white.
    fn set_dark(&mut self, _dark: bool) {}
}

#[cfg(test)]
mod tests {
    //! Serves the item and the menu on one end of a socket pair and calls them from the
    //! other, as a host would, with no bus or desktop needed.

    use std::collections::HashMap;
    use std::os::unix::net::UnixStream;
    use std::sync::Mutex;

    use zbus::{Guid, OwnedVariant};

    use super::*;
    use crate::tray::menu::TrayPc;

    struct Pair {
        host: Connection,
        _item: Connection,
        shared: Arc<Shared>,
        clicks: Arc<Mutex<Vec<TrayAction>>>,
    }

    fn pair(menu: &TrayMenu) -> Pair {
        let clicks = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&clicks);
        let shared = Shared::new(menu, move |a| seen.lock().expect("lock").push(a));
        let (a, b) = UnixStream::pair().expect("socket pair");
        let guid = Guid::generate();
        let serving = Arc::clone(&shared);
        let (item, host) = zruntime::block_on(async move {
            let item = async move {
                serve(
                    zbus::conn::Builder::unix_stream(a).server(guid).p2p(),
                    &serving,
                )
                .await
            };
            let host = zbus::conn::Builder::unix_stream(b).p2p().build();
            let (item, host) = futures_join(item, host).await;
            (item.expect("item"), host.expect("host"))
        });
        Pair {
            host,
            _item: item,
            shared,
            clicks,
        }
    }

    /// Runs both futures to completion; each side's handshake needs the other's.
    async fn futures_join<A, B>(a: A, b: B) -> (A::Output, B::Output)
    where
        A: Future + Send + 'static,
        A::Output: Send + 'static,
        B: Future,
    {
        let a = zruntime::spawn(a);
        let b = b.await;
        (a.await.expect("task"), b)
    }

    fn call<B, R>(p: &Pair, path: &str, iface: &str, method: &str, body: &B) -> R
    where
        B: serde::Serialize + zbus::Type,
        R: for<'d> serde::Deserialize<'d> + zbus::Type,
    {
        zruntime::block_on(async {
            p.host
                .call_method(None::<BusName<'_>>, path, Some(iface), method, body)
                .await
                .expect("call")
                .body()
                .deserialize::<R>()
                .expect("reply")
        })
    }

    fn get(p: &Pair, path: &str, iface: &str, prop: &str) -> OwnedVariant {
        call(
            p,
            path,
            "org.freedesktop.DBus.Properties",
            "Get",
            &(iface, prop),
        )
    }

    /// A dbusmenu layout node, as a host reads it.
    type Node = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

    fn menu() -> TrayMenu {
        TrayMenu {
            pcs: vec![TrayPc {
                name: "Office-PC".to_owned(),
                colour: [255, 180, 0],
                connected: true,
            }],
            paused: false,
            files_too_large: false,
            update: crate::tray::menu::UpdateLine::Check,
            agent: false,
        }
    }

    #[test]
    fn a_left_click_opens_the_settings_window() {
        let p = pair(&menu());
        let () = call(&p, sni::PATH, sni::INTERFACE, "Activate", &(10i32, 10i32));
        assert_eq!(*p.clicks.lock().expect("lock"), [TrayAction::OpenSettings]);
        assert_eq!(
            get(&p, sni::PATH, sni::INTERFACE, "ItemIsMenu").to_string(),
            "false"
        );
        assert_eq!(
            get(&p, sni::PATH, sni::INTERFACE, "Menu").to_string(),
            "objectpath \"/MenuBar\""
        );
    }

    #[test]
    fn the_host_reads_the_menu_and_clicks_its_items() {
        let p = pair(&menu());
        let (revision, layout): (u32, Node) = call(
            &p,
            dbusmenu::PATH,
            dbusmenu::INTERFACE,
            "GetLayout",
            &(0i32, -1i32, Vec::<String>::new()),
        );
        assert_eq!(revision, 1);
        assert_eq!(layout.0, 0);
        assert_eq!(layout.2.len(), 11);
        let () = call(
            &p,
            dbusmenu::PATH,
            dbusmenu::INTERFACE,
            "Event",
            &(9i32, "clicked", OwnedVariant::from(0i32), 0u32),
        );
        let unknown: Vec<i32> = call(
            &p,
            dbusmenu::PATH,
            dbusmenu::INTERFACE,
            "EventGroup",
            &(vec![
                (5i32, "clicked", OwnedVariant::from(0i32), 0u32),
                (77i32, "clicked", OwnedVariant::from(0i32), 0u32),
            ],),
        );
        assert_eq!(unknown, [77]);
        assert_eq!(
            *p.clicks.lock().expect("lock"),
            [TrayAction::Quit, TrayAction::TogglePause]
        );
        assert_eq!(
            get(&p, dbusmenu::PATH, dbusmenu::INTERFACE, "Version").to_string(),
            "uint32 3"
        );
    }

    #[test]
    fn a_new_menu_reaches_the_host_with_a_new_revision() {
        let p = pair(&menu());
        let mut tray = LinuxTray {
            conn: p._item.clone(),
            shared: Arc::clone(&p.shared),
        };
        tray.show(&TrayMenu::default());
        let (revision, layout): (u32, Node) = call(
            &p,
            dbusmenu::PATH,
            dbusmenu::INTERFACE,
            "GetLayout",
            &(0i32, -1i32, Vec::<String>::new()),
        );
        assert_eq!(revision, 2);
        assert_eq!(layout.2.len(), 9);
        let tip = get(&p, sni::PATH, sni::INTERFACE, "ToolTip").to_string();
        assert!(tip.contains("JControl: Sharing with 0 PCs"), "{tip}");
    }

    #[test]
    fn the_item_name_follows_the_specification() {
        assert_eq!(item_name(4242), "org.kde.StatusNotifierItem-4242-1");
    }
}
