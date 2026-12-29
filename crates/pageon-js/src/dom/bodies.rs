//! Request and response bodies (Fetch): null, bytes, or a stream. Bytes stay bytes until a
//! script asks for `body`; from then on the stream is the body, so what a page reads from it
//! is gone for `text()` too, and a locked one refuses.

use std::rc::Rc;

use crate::cv::{self, Cx, Error, Obj, R, Value};
use crate::dom::blobs::{BlobData, Entry};
use crate::dom::net::{settle_promise, settled, slot};
use crate::generated::Iface;
use crate::realm::Slot;

/// The body of a `Request` or a `Response`.
#[derive(Debug, Clone)]
pub(crate) enum Body {
    /// None: reads as empty, as often as asked.
    Null,
    /// Bytes nobody has read.
    Bytes(Rc<Vec<u8>>),
    /// Read, and never seen as a stream.
    Used,
    /// The `ReadableStream` a script gave or was given.
    Stream(Value),
}

impl Body {
    /// A body of bytes.
    pub(crate) fn bytes(b: Vec<u8>) -> Self {
        Self::Bytes(Rc::new(b))
    }

    /// Whether there is one.
    pub(crate) fn some(&self) -> bool {
        !matches!(self, Self::Null)
    }

    /// Takes the body for a new owner; this one has been used from now on.
    pub(crate) fn take(&mut self) -> Self {
        match self {
            Self::Null => Self::Null,
            _ => std::mem::replace(self, Self::Used),
        }
    }
}

/// What a script asks a body to become.
#[derive(Debug, Clone, Copy)]
enum As {
    Text,
    Buffer,
    Bytes,
    Blob,
    Json,
    Form,
}

const KINDS: [As; 6] = [
    As::Text,
    As::Buffer,
    As::Bytes,
    As::Blob,
    As::Json,
    As::Form,
];

/// Where a context keeps the prelude's helpers: a private property of its global,
/// which no script can name (and which a startup snapshot can hold).
fn helpers_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    let name = v8::String::new(scope, "pageon.helpers");
    v8::Private::for_api(scope, name)
}

/// `host.helpers(helpers)`: keeps the prelude's helpers.
pub(crate) fn keep_helpers(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
) {
    let key = helpers_key(scope);
    let global = scope.get_current_context().global(scope);
    global.set_private(scope, key, args.get(0));
}

/// Calls the prelude's helper `name`.
pub(crate) fn helper<'s>(
    cx: &mut Cx<'_, 's, '_>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
) -> R<v8::Local<'s, v8::Value>> {
    let global = cx.scope.get_current_context().global(cx.scope);
    let helpers = helpers_key(cx.scope);
    let key = cx.str(name);
    let f = global
        .get_private(cx.scope, helpers)
        .and_then(|h| v8::Local::<v8::Object>::try_from(h).ok())
        .and_then(|h| h.get(cx.scope, key.into()))
        .and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
        .ok_or_else(|| Error::Type("not available here".into()))?;
    let this = v8::undefined(cx.scope).into();
    f.call(cx.scope, this, args).ok_or(Error::Terminated)
}

/// Whether a stream can still be read as a whole: not locked, nothing taken from it.
fn usable(cx: &mut Cx<'_, '_, '_>, s: &Value) -> R<bool> {
    let s = cx.local(s);
    Ok(helper(cx, "usable", &[s])?.is_true())
}

/// A stream of `bytes`; `spent`: already read to its end.
pub(crate) fn stream(cx: &mut Cx<'_, '_, '_>, bytes: Vec<u8>, spent: bool) -> R<Value> {
    let b = uint8(cx, bytes)?;
    let spent = v8::Boolean::new(cx.scope, spent).into();
    let s = helper(cx, "make", &[b, spent])?;
    Ok(cx.keep(s))
}

/// The promise of everything `s` still holds, as one `Uint8Array`.
fn drain<'s>(cx: &mut Cx<'_, 's, '_>, s: &Value) -> R<v8::Local<'s, v8::Promise>> {
    let s = cx.local(s);
    v8::Local::<v8::Promise>::try_from(helper(cx, "drain", &[s])?).map_err(|_| Error::Terminated)
}

fn buffer<'s>(cx: &mut Cx<'_, 's, '_>, bytes: Vec<u8>) -> v8::Local<'s, v8::ArrayBuffer> {
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    v8::ArrayBuffer::with_backing_store(cx.scope, &store)
}

fn uint8<'s>(cx: &mut Cx<'_, 's, '_>, bytes: Vec<u8>) -> R<v8::Local<'s, v8::Value>> {
    let len = bytes.len();
    let ab = buffer(cx, bytes);
    Ok(v8::Uint8Array::new(cx.scope, ab, 0, len)
        .ok_or(Error::Terminated)?
        .into())
}

/// The bytes of a buffer source.
fn buffer_source(v: v8::Local<'_, v8::Value>) -> Option<Vec<u8>> {
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(v) {
        let mut buf = vec![0; view.byte_length()];
        view.copy_contents(&mut buf);
        return Some(buf);
    }
    let ab = v8::Local::<v8::ArrayBuffer>::try_from(v).ok()?;
    let store = ab.get_backing_store();
    let len = ab.byte_length();
    Some(store.iter().take(len).map(std::cell::Cell::get).collect())
}

/// The body and content type of a `BodyInit`.
pub(crate) fn init(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
) -> R<(Body, Option<String>)> {
    if v.is_null_or_undefined() {
        return Ok((Body::Null, None));
    }
    let known = v.is_array_buffer_view() || cv::unwrap_any(cx, v).is_some();
    if v.is_object() && !known {
        let kept = cx.keep(v);
        let local = cx.local(&kept);
        if helper(cx, "is", &[local])?.is_true() {
            if !usable(cx, &kept)? {
                return Err(Error::Type(
                    "The provided ReadableStream is disturbed or locked".into(),
                ));
            }
            return Ok((Body::Stream(kept), None));
        }
    }
    let (b, ct) = bytes_init(cx, v)?;
    Ok((Body::bytes(b), ct))
}

/// The bytes and content type of a body that is no stream (`XMLHttpRequest`, `WebSocket`).
pub(crate) fn bytes_init(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
) -> R<(Vec<u8>, Option<String>)> {
    if v.is_null_or_undefined() {
        return Ok((Vec::new(), None));
    }
    if let Some((Obj::Slab(id), iface)) = cv::unwrap_any(cx, v) {
        match iface {
            Iface::URLSearchParams => {
                let pairs = slot(cx, id, |s| match s {
                    Slot::Params(p, _) => Some(p.clone()),
                    _ => None,
                })?;
                return Ok((
                    crate::dom::urls::serialize(&pairs).into_bytes(),
                    Some("application/x-www-form-urlencoded;charset=UTF-8".into()),
                ));
            }
            Iface::FormData => {
                let pairs = slot(cx, id, |s| match s {
                    Slot::FormData(p) => Some(p.clone()),
                    _ => None,
                })?;
                let (body, ct) = multipart(cx, &pairs);
                return Ok((body, Some(ct)));
            }
            Iface::Blob | Iface::File => {
                let b = slot(cx, id, |s| match s {
                    Slot::Blob(b) => Some(b.clone()),
                    _ => None,
                })?;
                let ct = (!b.content_type.is_empty()).then(|| b.content_type.clone());
                return Ok((b.bytes.to_vec(), ct));
            }
            _ => {}
        }
    }
    if let Some(b) = buffer_source(v) {
        return Ok((b, None));
    }
    let s = cv::string(cx, v)?;
    Ok((s.into_bytes(), Some("text/plain;charset=UTF-8".into())))
}

/// A `multipart/form-data` body and its content type. Boundaries count per page, not random:
/// loads replay identically.
pub(crate) fn multipart(cx: &Cx<'_, '_, '_>, pairs: &[(String, Entry)]) -> (Vec<u8>, String) {
    let n = {
        let mut sh = cx.realm.shared.borrow_mut();
        sh.seq += 1;
        sh.seq
    };
    let boundary = format!("----pageonFormBoundary{n:016x}");
    let esc = |s: &str| {
        s.replace('"', "%22")
            .replace('\r', "%0D")
            .replace('\n', "%0A")
    };
    let mut body: Vec<u8> = Vec::new();
    for (k, val) in pairs {
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"",
            esc(k)
        );
        body.extend(head.into_bytes());
        match val {
            Entry::Text(t) => body.extend(format!("\r\n\r\n{t}\r\n").into_bytes()),
            Entry::File(f) => {
                let name = f.file.as_ref().map(|(n, _)| n.as_str()).unwrap_or("blob");
                let ct = if f.content_type.is_empty() {
                    "application/octet-stream"
                } else {
                    &f.content_type
                };
                let rest = format!("; filename=\"{}\"\r\nContent-Type: {ct}\r\n\r\n", esc(name));
                body.extend(rest.into_bytes());
                body.extend_from_slice(&f.bytes);
                body.extend_from_slice(b"\r\n");
            }
        }
    }
    body.extend(format!("--{boundary}--\r\n").into_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

/// A parameter of a header value (`name="x"; filename="y"`), quotes removed.
fn param(header: &str, name: &str) -> Option<String> {
    let mut rest = header.split_once(';')?.1;
    loop {
        let (key, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let (value, next) = match after.strip_prefix('"') {
            Some(q) => {
                let end = q.find('"')?;
                (&q[..end], &q[end + 1..])
            }
            None => {
                let end = after.find(';').unwrap_or(after.len());
                (after[..end].trim(), &after[end..])
            }
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.to_string());
        }
        rest = next.trim_start().strip_prefix(';')?;
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The entries of a `multipart/form-data` body; `None` when it is malformed.
fn parse_multipart(body: &[u8], boundary: &str, now: i64) -> Option<Vec<(String, Entry)>> {
    let unesc = |s: String| {
        s.replace("%22", "\"")
            .replace("%0D", "\r")
            .replace("%0A", "\n")
    };
    let delimiter = format!("\r\n--{boundary}").into_bytes();
    let mut rest = body.strip_prefix(&delimiter[2..])?;
    let mut out = Vec::new();
    while !rest.starts_with(b"--") {
        rest = rest.strip_prefix(b"\r\n")?;
        let head = find(rest, b"\r\n\r\n")?;
        let headers = String::from_utf8_lossy(&rest[..head]).into_owned();
        rest = &rest[head + 4..];
        let end = find(rest, &delimiter)?;
        let data = &rest[..end];
        rest = &rest[end + delimiter.len()..];
        let header = |name: &str| {
            headers.split("\r\n").find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
            })
        };
        let disposition = header("content-disposition")?;
        let name = unesc(param(disposition, "name")?);
        let value = match param(disposition, "filename") {
            Some(file) => Entry::File(Rc::new(BlobData::file(
                unesc(file),
                header("content-type").unwrap_or("text/plain").to_string(),
                data.to_vec(),
                now,
            ))),
            None => Entry::Text(String::from_utf8_lossy(data).into_owned()),
        };
        out.push((name, value));
    }
    Some(out)
}

pub(crate) fn utf8(body: &[u8]) -> String {
    let b = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    String::from_utf8_lossy(b).into_owned()
}

fn convert<'s>(
    cx: &mut Cx<'_, 's, '_>,
    how: As,
    bytes: Vec<u8>,
    content_type: &str,
) -> R<v8::Local<'s, v8::Value>> {
    Ok(match how {
        As::Text => cx.str(&utf8(&bytes)).into(),
        As::Buffer => buffer(cx, bytes).into(),
        As::Bytes => uint8(cx, bytes)?,
        As::Blob => {
            let data = BlobData {
                bytes: bytes.into(),
                content_type: content_type.to_ascii_lowercase(),
                file: None,
            };
            let o = crate::dom::blobs::wrap(cx, Rc::new(data));
            cx.wrap(o).into()
        }
        As::Json => {
            let text = cx.str(&utf8(&bytes));
            let parsed = {
                let scope = &mut *cx.scope;
                v8::tc_scope!(let tc, scope);
                match v8::json::parse(tc, text) {
                    Some(v) => Ok(v8::Global::new(tc, v)),
                    None => Err(tc.exception().map(|e| v8::Global::new(tc, e))),
                }
            };
            match parsed {
                Ok(v) => cx.local(&v),
                Err(Some(e)) => return Err(Error::Thrown(e)),
                Err(None) => return Err(Error::Terminated),
            }
        }
        As::Form => {
            let essence = content_type.split(';').next().unwrap_or_default().trim();
            let now = cx.realm.shared.borrow().now as i64;
            let entries = if essence.eq_ignore_ascii_case("multipart/form-data") {
                param(content_type, "boundary").and_then(|b| parse_multipart(&bytes, &b, now))
            } else if essence.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
                Some(
                    url::form_urlencoded::parse(&bytes)
                        .map(|(k, v)| (k.into_owned(), Entry::Text(v.into_owned())))
                        .collect(),
                )
            } else {
                None
            };
            let entries = entries.ok_or_else(|| Error::Type("Failed to fetch".into()))?;
            let o = cx.alloc(Iface::FormData, Slot::FormData(entries));
            cx.wrap(o).into()
        }
    })
}

/// Runs `f` on the body of a `Request` or `Response`, and names its headers.
fn with<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut Body) -> T) -> R<(T, u32)> {
    let id = this.slab()?;
    let mut st = cx.realm.st.borrow_mut();
    match st.slot_mut(id) {
        Some(Slot::Request(r)) => Ok((f(&mut r.body), r.headers)),
        Some(Slot::Response(r)) => Ok((f(&mut r.body), r.headers)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// A native function that carries `data`.
fn function<'s>(
    cx: &mut Cx<'_, 's, '_>,
    data: &[v8::Local<'s, v8::Value>],
    f: impl v8::MapFnTo<v8::FunctionCallback>,
) -> R<v8::Local<'s, v8::Function>> {
    let data = v8::Array::new_with_elements(cx.scope, data);
    v8::Function::builder(f)
        .data(data.into())
        .build(cx.scope)
        .ok_or(Error::Terminated)
}

fn carried<'s>(
    cx: &mut Cx<'_, 's, '_>,
    data: v8::Local<'_, v8::Value>,
    i: u32,
) -> R<v8::Local<'s, v8::Value>> {
    v8::Local::<v8::Array>::try_from(data)
        .ok()
        .and_then(|a| a.get_index(cx.scope, i))
        .ok_or(Error::Terminated)
}

fn drained(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let how = carried(cx, args.data(), 0)?
            .uint32_value(cx.scope)
            .unwrap_or(0);
        let ct = carried(cx, args.data(), 1)?;
        let ct = cv::string(cx, ct)?;
        let bytes = buffer_source(args.get(0)).unwrap_or_default();
        let v = convert(cx, KINDS[how as usize % KINDS.len()], bytes, &ct)?;
        let v = cx.keep(v);
        cx.ret(v)
    });
}

/// Reads the body to its end: the promise of what it became.
fn consume(cx: &mut Cx<'_, '_, '_>, this: Obj, how: As) -> R<Value> {
    let ((body, spent), headers) = with(cx, this, |b| match b {
        Body::Null => (Body::Null, false),
        Body::Stream(s) => (Body::Stream(s.clone()), false),
        Body::Used => (Body::Null, true),
        Body::Bytes(_) => (b.take(), false),
    })?;
    let used = || Error::Type("body stream already read".into());
    if spent {
        return settled(cx, Err(used()));
    }
    let ct = super::headers::get(cx, Obj::Slab(headers), "content-type".into())?;
    let ct = ct.unwrap_or_default();
    let bytes = match body {
        Body::Stream(s) => {
            if !usable(cx, &s)? {
                return settled(cx, Err(used()));
            }
            let p = drain(cx, &s)?;
            let how = v8::Integer::new(cx.scope, how as i32).into();
            let ct = cx.str(&ct).into();
            let f = function(cx, &[how, ct], drained)?;
            let p = p.then(cx.scope, f).ok_or(Error::Terminated)?;
            return Ok(cx.keep(p.into()));
        }
        Body::Bytes(b) => Rc::try_unwrap(b).unwrap_or_else(|b| (*b).clone()),
        Body::Null | Body::Used => Vec::new(),
    };
    let v = convert(cx, how, bytes, &ct);
    settled(cx, v)
}

/// A copy of the body for `clone()`: bytes are shared, a stream is teed.
pub(crate) fn copy(cx: &mut Cx<'_, '_, '_>, this: Obj, what: &str) -> R<Body> {
    let (body, _) = with(cx, this, |b| b.clone())?;
    let used = || Error::Type(format!("{what} body is already used"));
    match body {
        Body::Used => Err(used()),
        Body::Stream(s) => {
            if !usable(cx, &s)? {
                return Err(used());
            }
            let s = cx.local(&s);
            let both = helper(cx, "tee", &[s])?;
            let both = v8::Local::<v8::Array>::try_from(both).map_err(|_| Error::Terminated)?;
            let half = |i| {
                let v = both.get_index(cx.scope, i).ok_or(Error::Terminated)?;
                Ok(Body::Stream(cx.keep(v)))
            };
            let (mine, copy) = (half(0)?, half(1)?);
            with(cx, this, |b| *b = mine)?;
            Ok(copy)
        }
        b => Ok(b),
    }
}

/// Takes the body of the `Request` `from`, for a new one made from it.
pub(crate) fn hand_over(cx: &mut Cx<'_, '_, '_>, from: Obj) -> R<Body> {
    let (body, _) = with(cx, from, |b| b.clone())?;
    let usable = match &body {
        Body::Used => false,
        Body::Stream(s) => usable(cx, s)?,
        _ => true,
    };
    if !usable {
        return Err(Error::Type(
            "Cannot construct a Request with a Request object that has already been used.".into(),
        ));
    }
    Ok(with(cx, from, Body::take)?.0)
}

/// Whether the body has been read (in part, for a stream).
pub(crate) fn used(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
    match with(cx, this, |b| b.clone())?.0 {
        Body::Null | Body::Bytes(_) => Ok(false),
        Body::Used => Ok(true),
        Body::Stream(s) => {
            let s = cx.local(&s);
            Ok(helper(cx, "disturbed", &[s])?.is_true())
        }
    }
}

fn uploaded(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let request = carried(cx, args.data(), 0)?
            .uint32_value(cx.scope)
            .unwrap_or(0);
        let resolver = slot(cx, request, |s| match s {
            Slot::Request(r) => r.resolver.clone(),
            _ => None,
        })?;
        if carried(cx, args.data(), 1)?.is_true() {
            settle_promise(cx, &resolver, Err(args.get(0)));
        } else {
            let bytes = buffer_source(args.get(0)).unwrap_or_default();
            with(cx, Obj::Slab(request), |b| *b = Body::bytes(bytes))?;
            crate::dom::net::send(cx, request, resolver)?;
        }
        cx.ret(())
    });
}

/// Reads the stream a request sends to its end, then sends the request (`request`: its slab
/// id); a stream that fails rejects its promise.
pub(crate) fn upload(cx: &mut Cx<'_, '_, '_>, request: u32, s: &Value) -> R<()> {
    let p = drain(cx, s)?;
    let id = v8::Integer::new_from_unsigned(cx.scope, request).into();
    let (sent, failed) = (
        v8::Boolean::new(cx.scope, false).into(),
        v8::Boolean::new(cx.scope, true).into(),
    );
    let ok = function(cx, &[id, sent], uploaded)?;
    let err = function(cx, &[id, failed], uploaded)?;
    p.then2(cx.scope, ok, err).ok_or(Error::Terminated)?;
    Ok(())
}

/// The `Body` mixin of `Request` and `Response`.
pub mod body {
    use super::*;

    pub fn get_body(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let ((bytes, spent), _) = with(cx, this, |b| match b {
            Body::Null => (Err(None), false),
            Body::Stream(s) => (Err(Some(s.clone())), false),
            Body::Used => (Ok(Rc::default()), true),
            Body::Bytes(b) => (Ok(b.clone()), false),
        })?;
        let bytes: Rc<Vec<u8>> = match bytes {
            Ok(b) => b,
            Err(known) => return Ok(known),
        };
        let s = stream(cx, (*bytes).clone(), spent)?;
        with(cx, this, |b| *b = Body::Stream(s.clone()))?;
        Ok(Some(s))
    }

    pub fn get_body_used(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        used(cx, this)
    }

    pub fn text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        consume(cx, this, As::Text)
    }

    pub fn array_buffer(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        consume(cx, this, As::Buffer)
    }

    pub fn bytes(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        consume(cx, this, As::Bytes)
    }

    pub fn blob(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        consume(cx, this, As::Blob)
    }

    pub fn json(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        consume(cx, this, As::Json)
    }

    pub fn form_data(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        consume(cx, this, As::Form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_bodies_parse() {
        let b = "--x\r\nContent-Disposition: form-data; name=\"a%22b\"\r\n\r\n1\r\n--x\r\n\
                 content-disposition: form-data; name=f; filename=\"n.txt\"\r\nContent-Type: a/b\r\n\r\nhi\r\n--x--\r\n";
        let e = parse_multipart(b.as_bytes(), "x", 0).unwrap();
        assert_eq!(e[0], ("a\"b".into(), Entry::Text("1".into())));
        assert_eq!(
            e[1],
            (
                "f".into(),
                Entry::File(Rc::new(BlobData::file(
                    "n.txt".into(),
                    "a/b".into(),
                    b"hi".to_vec(),
                    0
                )))
            )
        );
        for bad in [
            "",
            "--y--",
            "--x",
            "--x\r\n",
            "--x\r\nA: b\r\n\r\n1\r\n--x--",
        ] {
            assert_eq!(parse_multipart(bad.as_bytes(), "x", 0), None, "{bad:?}");
        }
        assert_eq!(parse_multipart(b"--x--", "x", 0), Some(Vec::new()));
    }

    #[test]
    fn parameters() {
        assert_eq!(param("a/b; Boundary=\"q;r\"", "boundary").unwrap(), "q;r");
        assert_eq!(param("a/b; c=1; boundary=q", "boundary").unwrap(), "q");
        assert_eq!(param("a/b", "boundary"), None);
    }
}
