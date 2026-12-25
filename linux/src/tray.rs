//! The drive in the tray, for desktops that have one.
//!
//! An extra: nothing waits for it, and without a desktop, a tray or D-Bus
//! there just is none. It speaks the protocol that KDE brought and most others
//! took over, StatusNotifierItem. GNOME needs an extension for it, which
//! Ubuntu brings along.

use crate::{
    account,
    drive::{Board, Drive, Shown},
    icon::{self, Look},
};
use std::{
    collections::HashMap,
    future::poll_fn,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use zbus::{
    Connection, MatchRule, MessageStream, ObjectPath, OwnedVariant, Result, Variant, connection, export::futures_core::Stream, interface,
    object_server::SignalEmitter,
};

/// Dots go less than a pixel or two in that time, and each frame goes through
/// D-Bus.
const FRAME: Duration = Duration::from_millis(100);
/// How long to wait for a D-Bus that isn't there.
const LATER: Duration = Duration::from_secs(60);
/// Trays take the one that fits, or the next larger one.
const SIZES: [u16; 3] = [22, 32, 48];

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";

/// Shows the board in the tray whenever there is one.
pub async fn show(board: Board) {
    loop {
        if let Err(e) = follow(&board).await {
            tracing::debug!("no tray: {e}");
        }
        tokio::time::sleep(LATER).await;
    }
}

async fn next(stream: &mut MessageStream) -> Result<()> {
    match poll_fn(|context| Pin::new(&mut *stream).poll_next(context)).await {
        Some(message) => message.map(drop),
        None => Err(zbus::Error::Failure("the connection ended".into())),
    }
}

async fn is_there(bus: &Connection, name: &str) -> Result<bool> {
    let bus_name = "org.freedesktop.DBus";
    bus.call_method(Some(bus_name), "/org/freedesktop/DBus", Some(bus_name), "NameHasOwner", &name).await?.body().deserialize()
}

/// Waits for a tray to come, and for it to go.
async fn follow(board: &Board) -> Result<()> {
    let bus = Connection::session().await?;
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.DBus").member("NameOwnerChanged");
    let mut changes = MessageStream::for_match_rule(rule.arg(0, WATCHER).build()?, &bus, None).await?;
    let mut accounts = board.look();
    loop {
        if is_there(&bus, WATCHER).await? && !accounts.borrow_and_update().is_empty() {
            tokio::select! {
                changed = next(&mut changes) => changed?,
                done = stay(&bus, board) => if let Err(e) = done {
                    // Such as a tray that doesn't want it.
                    tracing::debug!("not in the tray: {e}");
                    tokio::time::timeout(LATER, next(&mut changes)).await.unwrap_or(Ok(()))?;
                },
            }
        } else {
            tokio::select! {
                changed = next(&mut changes) => changed?,
                _ = accounts.changed() => {}
            }
        }
    }
}

/// Keeps the icon there for as long as there are accounts.
async fn stay(bus: &Connection, board: &Board) -> Result<()> {
    let rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).interface("org.freedesktop.portal.Settings").member("SettingChanged");
    let mut news = MessageStream::for_match_rule(rule.build()?, bus, None).await?;
    // That can take a while just after someone signs in. The icon doesn't wait.
    let mut taste = Taste { is_still: false, is_light: true };
    let (mut asking, mut is_asking) = (Box::pin(Taste::ask(bus)), true);
    let mut accounts = board.look();
    let mut look = Look::from(Drive::Offline);
    let face = Arc::new(Mutex::new(Face::default()));
    // The icon has a connection of its own, and goes away with it.
    let own = connection::Builder::session().serve_at(ITEM, Item(face.clone())).serve_at(MENU, Menu(face.clone())).build().await?;
    let mut is_registered = false;
    let mut drawn = None;
    loop {
        let (drive, words, rows) = {
            let all = accounts.borrow_and_update();
            let Some(drive) = Drive::of(all.values().map(Shown::drive)) else { return Ok(()) };
            let (words, rows) = describe(all.values().cloned().collect(), drive);
            (drive, words, rows)
        };
        let goal = Look::from(drive);
        if taste.is_still {
            look = goal;
        }
        let is_new = drawn != Some((look, taste.is_light));
        if is_new {
            let pictures = SIZES.map(|size| (i32::from(size), i32::from(size), icon::draw(&look, size, taste.is_light)));
            face.lock().unwrap().pictures = pictures.into();
            drawn = Some((look, taste.is_light));
        }
        let has_words = {
            let mut face = face.lock().unwrap();
            let is_new = face.words != words || face.rows != rows;
            if is_new {
                (face.words, face.rows, face.version) = (words, rows, face.version + 1);
            }
            is_new
        };
        if is_registered {
            tell(&own, &face, is_new, has_words).await?;
        } else {
            let name = own.unique_name().map(|name| name.as_str()).unwrap_or_default();
            own.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some(WATCHER), "RegisterStatusNotifierItem", &name).await?;
            is_registered = true;
        }
        let is_moving = !taste.is_still && look.is_moving(&goal);
        tokio::select! {
            () = tokio::time::sleep(FRAME), if is_moving => look.step(&goal, FRAME.as_secs_f32()),
            _ = accounts.changed(), if !is_moving => {}
            answer = &mut asking, if is_asking => (taste, is_asking) = (answer, false),
            changed = next(&mut news) => {
                changed?;
                asking.set(Taste::ask(bus));
                is_asking = true;
            }
            () = own.closed() => return Err(zbus::Error::Failure("the connection ended".into())),
        }
    }
}

/// Has the tray fetch what is new.
async fn tell(own: &Connection, face: &Mutex<Face>, picture: bool, words: bool) -> Result<()> {
    let item = SignalEmitter::new(own, ITEM)?;
    if words {
        let version = face.lock().unwrap().version;
        Item::new_tool_tip(&item).await?;
        Menu::layout_updated(&SignalEmitter::new(own, MENU)?, version, 0).await?;
    }
    if picture || words {
        // This also has GNOME fetch what a screen reader says.
        Item::new_icon(&item).await?;
    }
    Ok(())
}

/// All of it in a few words, and line by line for the menu.
fn describe(all: Vec<Shown>, drive: Drive) -> (String, Vec<String>) {
    let home = account::home().unwrap_or_default();
    let line = |shown: &Shown| {
        let folder = shown.folder().strip_prefix(&home).map_or_else(|_| shown.folder().display().to_string(), |path| format!("~/{}", path.display()));
        format!("{folder}: {}", shown.words())
    };
    let words = match &all[..] {
        [one] => one.words().to_owned(),
        _ => all.iter().map(line).collect::<Vec<_>>().join("\n"),
    };
    let mut rows: Vec<_> = all.iter().map(line).collect();
    if drive == Drive::Problem {
        rows.push("To see more, run: filer status".into());
    }
    (words, rows)
}

/// What the desktop says of its looks, as far as it does.
#[derive(Debug)]
struct Taste {
    /// The person wants nothing to move.
    is_still: bool,
    /// The icon has to be light, as the panel is dark.
    is_light: bool,
}

impl Taste {
    async fn ask(bus: &Connection) -> Self {
        type Settings = HashMap<String, HashMap<String, OwnedVariant>>;
        let ask = async {
            let which = ["org.freedesktop.appearance", "org.gnome.desktop.interface", "org.kde.kdeglobals.KDE"];
            let (portal, settings) = ("org.freedesktop.portal.Desktop", "org.freedesktop.portal.Settings");
            let answer = bus.call_method(Some(portal), "/org/freedesktop/portal/desktop", Some(settings), "ReadAll", &(&which[..],)).await?;
            answer.body().deserialize::<Settings>()
        };
        let known = tokio::time::timeout(Duration::from_secs(5), ask).await.unwrap_or_else(|_| Ok(Settings::new())).unwrap_or_default();
        // GNOME's bar is dark with light windows, too.
        let is_gnome = is_there(bus, "org.gnome.Shell").await.unwrap_or(false);
        Self::from(is_gnome, |group, name| known.get(group)?.get(name).map(|value| &**value))
    }

    fn from<'a>(is_gnome: bool, known: impl Fn(&str, &str) -> Option<&'a Variant<'a>>) -> Self {
        let is = |group: &str, name: &str, number: u32| matches!(known(group, name), Some(Variant::U32(found)) if *found == number);
        Self {
            is_still: is("org.freedesktop.appearance", "reduced-motion", 1)
                || matches!(known("org.gnome.desktop.interface", "enable-animations"), Some(Variant::Bool(false)))
                || matches!(known("org.kde.kdeglobals.KDE", "AnimationDurationFactor"), Some(Variant::Str(factor)) if factor.parse() == Ok(0.0)),
            is_light: is_gnome || !is("org.freedesktop.appearance", "color-scheme", 2),
        }
    }
}

/// What the tray can ask for.
#[derive(Default)]
struct Face {
    pictures: Vec<Picture>,
    words: String,
    rows: Vec<String>,
    /// Of the menu.
    version: u32,
}

type Picture = (i32, i32, Vec<u8>);

struct Item(Arc<Mutex<Face>>);

#[interface(name = "org.kde.StatusNotifierItem", introspection_docs = false)]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "filer"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Filer"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Picture> {
        self.0.lock().unwrap().pictures.clone()
    }

    #[zbus(property)]
    fn icon_accessible_desc(&self) -> String {
        format!("Filer, {}", self.0.lock().unwrap().words)
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Picture>, String, String) {
        (String::new(), vec![], "Filer".into(), self.0.lock().unwrap().words.clone())
    }

    /// There is nothing but the menu.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked(MENU)
    }

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> Result<()>;
}

/// The state in words. GNOME shows no icon without a menu, and no tooltip.
struct Menu(Arc<Mutex<Face>>);

type Properties = HashMap<String, Variant<'static>>;
type Entry = (i32, Properties, Vec<Variant<'static>>);

impl Menu {
    /// The menu itself is 0, and its lines follow.
    fn properties(&self, id: i32) -> Option<Properties> {
        if id == 0 {
            return Some(HashMap::from([("children-display".into(), Variant::from("submenu"))]));
        }
        let face = self.0.lock().unwrap();
        let row = face.rows.get(usize::try_from(id).ok()? - 1)?;
        // A single one would underline the next letter.
        Some(HashMap::from([("label".into(), Variant::from(row.replace('_', "__"))), ("enabled".into(), Variant::from(false))]))
    }

    fn entry(&self, id: i32, depth: i32) -> Option<Entry> {
        let count = self.0.lock().unwrap().rows.len() as i32;
        let below = 1..=if id == 0 && depth != 0 { count } else { 0 };
        Some((id, self.properties(id)?, below.filter_map(|id| self.entry(id, 0)).map(Variant::from).collect()))
    }
}

#[interface(name = "com.canonical.dbusmenu", introspection_docs = false)]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        vec![]
    }

    #[zbus(out_args("revision", "layout"))]
    fn get_layout(&self, parent_id: i32, recursion_depth: i32, _property_names: Vec<String>) -> zbus::fdo::Result<(u32, Entry)> {
        let entry = self.entry(parent_id, recursion_depth).ok_or_else(|| zbus::fdo::Error::InvalidArgs("There is no such line.".into()))?;
        Ok((self.0.lock().unwrap().version, entry))
    }

    fn get_group_properties(&self, ids: Vec<i32>, _property_names: Vec<String>) -> Vec<(i32, Properties)> {
        ids.into_iter().filter_map(|id| Some((id, self.properties(id)?))).collect()
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<Variant<'static>> {
        self.properties(id).and_then(|mut all| all.remove(name)).ok_or_else(|| zbus::fdo::Error::InvalidArgs("There is no such property.".into()))
    }

    fn event(&self, _id: i32, _event_id: &str, _data: Variant<'_>, _timestamp: u32) {}

    fn event_group(&self, _events: Vec<(i32, String, OwnedVariant, u32)>) -> Vec<i32> {
        vec![]
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (vec![], vec![])
    }

    #[zbus(signal)]
    async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_what_the_desktop_says() {
        let taste = |is_gnome, group: &str, name: &str, value: Variant<'static>| {
            let known = Taste::from(is_gnome, |g, n| (g == group && n == name).then_some(&value));
            (known.is_still, known.is_light)
        };
        assert_eq!(taste(false, "org.freedesktop.appearance", "color-scheme", 2u32.into()), (false, false));
        assert_eq!(taste(true, "org.freedesktop.appearance", "color-scheme", 2u32.into()), (false, true), "its bar is dark all the same");
        assert_eq!(taste(false, "org.freedesktop.appearance", "color-scheme", 1u32.into()), (false, true));
        assert_eq!(taste(false, "org.freedesktop.appearance", "reduced-motion", 1u32.into()), (true, true));
        assert_eq!(taste(true, "org.gnome.desktop.interface", "enable-animations", false.into()), (true, true));
        assert_eq!(taste(false, "org.kde.kdeglobals.KDE", "AnimationDurationFactor", "0".into()), (true, true));
        assert_eq!(taste(false, "org.kde.kdeglobals.KDE", "AnimationDurationFactor", "0.5".into()), (false, true));
    }
}
