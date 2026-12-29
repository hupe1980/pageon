//! Web Storage: `localStorage`, kept by the session (`pageon-net`), and `sessionStorage`, kept
//! by the tab ([`crate::windows`]), across loads. A change is told to the other documents that
//! see the area.

use super::broadcast::{storage_changed, storage_key};
use crate::cv::{Cx, Error, Obj, R, Text};
use crate::generated::Iface;
use crate::realm::Slot;

/// Runs `f` on the storage area behind a `Storage` object.
pub(crate) fn area<T>(
    cx: &Cx<'_, '_, '_>,
    this: Obj,
    f: impl FnOnce(&mut pageon_net::Storage) -> T,
) -> R<T> {
    let local = match cx.realm.st.borrow().slot(this.slab()?) {
        Some(Slot::Storage(l)) => *l,
        _ => return Err(Error::Type("Illegal invocation".into())),
    };
    let key = storage_key(&cx.realm);
    if !local && let Some((windows, own)) = crate::frames::own_place(cx) {
        let mut windows = windows.borrow_mut();
        if let Some(area) = windows.session_storage(own, &key) {
            return Ok(f(area));
        }
    }
    let net = cx.st().net.clone();
    let mut net = net.borrow_mut();
    let area = if local {
        net.local_storage(&key)
    } else {
        net.session_storage(&key)
    };
    Ok(f(area))
}

/// Whether a `Storage` object is `localStorage`.
fn is_local(cx: &Cx<'_, '_, '_>, this: Obj) -> R<bool> {
    match cx.st().slot(this.slab()?) {
        Some(Slot::Storage(l)) => Ok(*l),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

fn quota() -> Error {
    Error::dom(
        "QuotaExceededError",
        "The quota has been exceeded (5 MiB per origin).",
    )
}

/// Sets an item (shared with the named-property interceptor).
pub(crate) fn set(cx: &Cx<'_, '_, '_>, this: Obj, key: &str, value: &str) -> R<()> {
    let old = area(cx, this, |a| {
        let old = a.get(key).map(str::to_owned);
        if old.as_deref() == Some(value) {
            return Ok(old);
        }
        a.set(key, value).map(|()| old)
    })?
    .map_err(|_| quota())?;
    if old.as_deref() != Some(value) {
        storage_changed(cx, is_local(cx, this)?, Some(key), old, Some(value));
    }
    Ok(())
}

/// Removes an item (shared with the named-property interceptor); whether there was one.
pub(crate) fn remove(cx: &Cx<'_, '_, '_>, this: Obj, key: &str) -> R<bool> {
    let old = area(cx, this, |a| {
        let old = a.get(key).map(str::to_owned);
        a.remove(key);
        old
    })?;
    let had = old.is_some();
    if had {
        storage_changed(cx, is_local(cx, this)?, Some(key), old, None);
    }
    Ok(had)
}

/// `Storage`.
pub mod storage {
    use super::*;

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        area(cx, this, |a| u32::try_from(a.len()).unwrap_or(u32::MAX))
    }

    pub fn key(cx: &mut Cx<'_, '_, '_>, this: Obj, n: u32) -> R<Option<Text>> {
        area(cx, this, |a| a.key(n as usize).map(|k| Text(k.to_owned())))
    }

    pub fn get_item(cx: &mut Cx<'_, '_, '_>, this: Obj, key: Text) -> R<Option<Text>> {
        area(cx, this, |a| a.get(&key.0).map(|v| Text(v.to_owned())))
    }

    pub fn set_item(cx: &mut Cx<'_, '_, '_>, this: Obj, key: Text, value: Text) -> R<()> {
        set(cx, this, &key.0, &value.0)
    }

    pub fn remove_item(cx: &mut Cx<'_, '_, '_>, this: Obj, key: Text) -> R<()> {
        remove(cx, this, &key.0).map(|_| ())
    }

    pub fn clear(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let had = area(cx, this, |a| {
            let had = !a.is_empty();
            a.clear();
            had
        })?;
        if had {
            storage_changed(cx, is_local(cx, this)?, None, None, None);
        }
        Ok(())
    }
}

/// `localStorage` or `sessionStorage`: one object each.
pub(crate) fn object(cx: &mut Cx<'_, '_, '_>, local: bool) -> Obj {
    let key = if local {
        "localStorage"
    } else {
        "sessionStorage"
    };
    if let Some(&id) = cx.st().window_same.get(key) {
        return Obj::Slab(id);
    }
    let o = cx.alloc(Iface::Storage, Slot::Storage(local));
    if let Obj::Slab(id) = o {
        cx.st().window_same.insert(key, id);
    }
    o
}

/// `WindowLocalStorage`.
pub mod window_local_storage {
    use super::*;

    pub fn get_local_storage(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        crate::dom::opaque_storage(cx, "localStorage")?;
        Ok(object(cx, true))
    }
}

/// `WindowSessionStorage`.
pub mod window_session_storage {
    use super::*;

    pub fn get_session_storage(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Obj> {
        crate::dom::opaque_storage(cx, "sessionStorage")?;
        Ok(object(cx, false))
    }
}

/// `StorageEvent`: pages make them to tell their own parts of a change.
pub mod storage_event {
    use super::*;
    use crate::generated::StorageEventInit;
    use crate::realm::{EventData, StorageChange};

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: StorageEventInit) -> R<Obj> {
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time: crate::dom::event_now(cx),
            storage: Some(Box::new(StorageChange {
                key: init.key,
                old: init.old_value,
                new: init.new_value,
                url: init.url,
                area: init.storage_area,
            })),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::StorageEvent, Slot::Event(Box::new(data))))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn init_storage_event(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        bubbles: bool,
        cancelable: bool,
        key: Option<String>,
        old: Option<String>,
        new: Option<String>,
        url: String,
        area: Option<Obj>,
    ) -> R<()> {
        crate::dom::events::event::init_event(cx, this, ty, bubbles, cancelable)?;
        if let Some(Slot::Event(e)) = cx.st().slot_mut(this.slab()?) {
            e.storage = Some(Box::new(StorageChange {
                key,
                old,
                new,
                url,
                area,
            }));
        }
        Ok(())
    }

    fn change<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&StorageChange) -> T) -> R<T> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Event(e)) => {
                Ok(f(e.storage.as_deref().unwrap_or(&StorageChange::default())))
            }
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Text>> {
        change(cx, this, |c| c.key.clone().map(Text))
    }

    pub fn get_old_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Text>> {
        change(cx, this, |c| c.old.clone().map(Text))
    }

    pub fn get_new_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Text>> {
        change(cx, this, |c| c.new.clone().map(Text))
    }

    pub fn get_url(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Text> {
        change(cx, this, |c| Text(c.url.clone()))
    }

    pub fn get_storage_area(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        change(cx, this, |c| c.area)
    }
}
