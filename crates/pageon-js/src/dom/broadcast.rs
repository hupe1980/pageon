//! What the documents and workers of a site tell each other: `BroadcastChannel` messages and
//! `storage` events. Those of this tab are realms of one engine and get a task each; the other
//! tabs of the session get theirs by [`crate::windows::Windows`], if they asked for them.

use std::cell::RefCell;
use std::rc::Rc;

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::Iface;
use crate::realm::{EventData, Mail, Realm, Shared, Slot, StorageChange, Target};

/// Most channels a tab holds open at once.
const MAX_CHANNELS: usize = 1024;

/// What a site tells its other documents.
#[derive(Debug, PartialEq, Eq)]
pub enum Cast {
    /// `BroadcastChannel.postMessage`.
    Message {
        /// The channel's name.
        name: String,
        /// The sender's origin.
        origin: String,
        /// The structured clone.
        data: Vec<u8>,
    },
    /// A storage area changed.
    Storage {
        /// `localStorage` (else `sessionStorage`).
        local: bool,
        /// The key (`None`: `clear()`).
        key: Option<String>,
        /// The value before.
        old: Option<String>,
        /// The value now.
        new: Option<String>,
        /// The address of the document that changed it.
        url: String,
    },
    /// About the databases of the site, for one document.
    Database(pageon_net::idb::turns::Notice),
}

/// A `BroadcastChannel` that is open.
#[derive(Debug, Clone)]
pub struct Channel {
    /// Its realm.
    pub realm: usize,
    /// Its object there.
    pub to: u32,
    /// Whose it is ([`site_key`]).
    pub key: String,
    /// Its name.
    pub name: String,
}

/// Whose storage a document sees: its origin, under the top-level site when a frame of another
/// site is on the way to it.
pub(crate) fn storage_key(realm: &Realm) -> String {
    let st = realm.st.borrow();
    st.client.storage_key(&st.origin)
}

/// Whose channels and locks a document or worker shares: those of its storage; an opaque
/// origin is alone with the workers it made.
pub(crate) fn site_key(cx: &Cx<'_, '_, '_>) -> String {
    let alone = |r: &Realm| r.st.borrow().client.opaque();
    if !alone(&cx.realm) {
        return storage_key(&cx.realm);
    }
    let mut realm = cx.realm.clone();
    while let Some(link) = realm.worker {
        let owner = realm.shared.borrow().realms.get(link.owner).cloned();
        match owner.and_then(|r| r.upgrade()).filter(|r| alone(r)) {
            Some(r) => realm = r,
            None => break,
        }
    }
    format!("null {} {}", realm.shared.borrow().engine, realm.id)
}

/// Asks for what the other tabs tell documents of `key`: messages of the channel `name`, or
/// storage changes (`None`).
fn hear(cx: &Cx<'_, '_, '_>, key: String, name: Option<String>) {
    if let Some((windows, own)) = crate::frames::own_place(cx) {
        windows.borrow_mut().hear(own, key, name);
    }
}

/// A listener for `event` came to `target`.
pub(crate) fn listens(cx: &Cx<'_, '_, '_>, target: Target, event: &str) {
    if event == "storage" && target == Target::Window && cx.realm.worker.is_none() {
        hear(cx, storage_key(&cx.realm), None);
    }
}

/// Queues a task for each document and worker of this engine that `cast` is for, but the
/// sender's own (`from`: its realm, and its channel). `false`: too many wait.
pub(crate) fn here(
    shared: &RefCell<Shared>,
    key: &str,
    cast: &Rc<Cast>,
    from: Option<(usize, Option<u32>)>,
) -> bool {
    let to: Vec<(usize, Option<u32>)> = match &**cast {
        Cast::Database(_) => {
            let mut sh = shared.borrow_mut();
            if let Some(mail) = crate::indexeddb::mine(&sh, cast) {
                sh.post(mail);
            }
            return true;
        }
        Cast::Message { name, .. } => {
            let sh = shared.borrow();
            let mine = sh
                .channels
                .iter()
                .filter(|c| c.key == key && c.name == *name);
            mine.map(|c| (c.realm, Some(c.to)))
                .filter(|to| Some(*to) != from)
                .collect()
        }
        Cast::Storage { .. } => {
            let realms = shared.borrow().realms.clone();
            let others = realms.iter().filter_map(std::rc::Weak::upgrade);
            others
                .filter(|r| r.worker.is_none() && from.is_none_or(|(own, _)| own != r.id))
                .filter(|r| !r.st.borrow().closed && storage_key(r) == key && listening(r))
                .map(|r| (r.id, None))
                .collect()
        }
    };
    let mut sh = shared.borrow_mut();
    for (realm, to) in to {
        if sh.mail.len() >= super::workers::MAX_MAIL {
            return false;
        }
        let cast = cast.clone();
        sh.post(Mail::Cast { realm, to, cast });
    }
    true
}

/// Whether a document may have someone who hears `storage`: a listener, or a `<body>` with
/// the attribute.
fn listening(r: &Realm) -> bool {
    let st = r.st.borrow();
    let set = st.listeners.get(&Target::Window);
    set.is_some_and(|l| l.iter().any(|l| l.ty == "storage"))
        || r.dom.try_borrow().is_ok_and(|d| {
            let is = |n, name| d.get(n).is_some_and(|n| n.is_html(name));
            let html = d.children(d.root()).find(|&n| is(n, "html"));
            html.and_then(|h| d.children(h).find(|&n| is(n, "body")))
                .and_then(|b| d.get(b))
                .is_some_and(|b| b.attr("onstorage").is_some())
        })
}

/// Tells this tab and, unless the change stays in it, the others.
fn tell(cx: &Cx<'_, '_, '_>, key: &str, cast: Cast, channel: Option<u32>, what: &str) {
    let cast = Rc::new(cast);
    if !here(&cx.realm.shared, key, &cast, Some((cx.realm.id, channel))) {
        crate::frames::mail_full_at(cx, what, super::workers::MAX_MAIL);
    }
    if !matches!(*cast, Cast::Storage { local: false, .. })
        && let Some((windows, own)) = crate::frames::own_place(cx)
        && !windows.borrow_mut().cast(own, key, &cast)
    {
        crate::frames::mail_full(cx, what);
    }
}

/// A storage area changed: the other documents that see it are told.
pub(crate) fn storage_changed(
    cx: &Cx<'_, '_, '_>,
    local: bool,
    key: Option<&str>,
    old: Option<String>,
    new: Option<&str>,
) {
    let cast = Cast::Storage {
        local,
        key: key.map(str::to_string),
        old,
        new: new.map(str::to_string),
        url: cx.st().url.clone(),
    };
    tell(cx, &storage_key(&cx.realm), cast, None, "storage");
}

/// Delivers a cast to a channel, or to the window.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, to: Option<u32>, cast: &Cast) -> R<()> {
    let time = crate::dom::event_now(cx);
    let mut ev = EventData {
        initialized: true,
        trusted: true,
        time,
        ..EventData::default()
    };
    let (target, iface) = match cast {
        Cast::Message { origin, data, .. } => {
            let to = to.filter(|id| open(cx, *id) && crate::frames::active(&cx.realm));
            let Some(id) = to else {
                return Ok(());
            };
            ev.message = Some(Box::new((origin.clone(), String::new(), None)));
            match super::session::deserialize(cx, data) {
                Ok(data) => {
                    ev.ty = "message".into();
                    ev.detail = Some(data);
                }
                Err(_) => ev.ty = "messageerror".into(),
            }
            (Target::Object(id), Iface::MessageEvent)
        }
        Cast::Storage {
            local,
            key,
            old,
            new,
            url,
        } => {
            ev.ty = "storage".into();
            ev.storage = Some(Box::new(StorageChange {
                key: key.clone(),
                old: old.clone(),
                new: new.clone(),
                url: url.clone(),
                area: Some(super::webstorage::object(cx, *local)),
            }));
            (Target::Window, Iface::StorageEvent)
        }
        Cast::Database(_) => return Ok(()),
    };
    let e = cx.alloc(iface, Slot::Event(Box::new(ev)));
    crate::dom::event_target::dispatch(cx, target, e).map(|_| ())
}

fn open(cx: &Cx<'_, '_, '_>, id: u32) -> bool {
    matches!(cx.st().slot(id), Some(Slot::Broadcast(_, true)))
}

pub mod broadcast_channel {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, name: String) -> R<Obj> {
        if cx.realm.shared.borrow().channels.len() >= MAX_CHANNELS {
            return Err(Error::dom(
                "QuotaExceededError",
                format!(
                    "Failed to construct 'BroadcastChannel': {MAX_CHANNELS} channels are open."
                ),
            ));
        }
        let key = site_key(cx);
        let channel = Slot::Broadcast(name.clone(), true);
        let o = cx.alloc(Iface::BroadcastChannel, channel);
        hear(cx, key.clone(), Some(name.clone()));
        let channel = Channel {
            realm: cx.realm.id,
            to: o.slab()?,
            key,
            name,
        };
        cx.realm.shared.borrow_mut().channels.push(channel);
        Ok(o)
    }

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Broadcast(name, _)) => Ok(name.clone()),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn post_message(cx: &mut Cx<'_, '_, '_>, this: Obj, message: Value) -> R<()> {
        let id = this.slab()?;
        if !open(cx, id) {
            return Err(Error::dom(
                "InvalidStateError",
                "Failed to execute 'postMessage' on 'BroadcastChannel': Channel is closed",
            ));
        }
        let data = crate::dom::session::serialize(cx, &message)?;
        if !crate::frames::active(&cx.realm) {
            return Ok(());
        }
        let cast = Cast::Message {
            name: get_name(cx, this)?,
            origin: cx.st().origin.clone(),
            data,
        };
        tell(cx, &site_key(cx), cast, Some(id), "BroadcastChannel");
        Ok(())
    }

    pub fn close(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.slab()?;
        if let Some(Slot::Broadcast(_, open)) = cx.st().slot_mut(id) {
            *open = false;
        }
        let own = cx.realm.id;
        let mut sh = cx.realm.shared.borrow_mut();
        sh.channels.retain(|c| (c.realm, c.to) != (own, id));
        Ok(())
    }

    pub fn get_onmessage(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        crate::cv::handler_get(cx, this, "message")
    }

    pub fn set_onmessage(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Value>) -> R<()> {
        crate::cv::handler_set(cx, this, "message", v)
    }

    pub fn get_onmessageerror(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        crate::cv::handler_get(cx, this, "messageerror")
    }

    pub fn set_onmessageerror(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Value>) -> R<()> {
        crate::cv::handler_set(cx, this, "messageerror", v)
    }
}
