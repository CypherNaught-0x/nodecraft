//! What peers and the relay send each other: one binary message per frame, a tag byte and its
//! payload. Every length is checked before anything is kept, so a hostile frame costs at most
//! its own size.
use std::fmt;
use std::str::FromStr;

use nodecraft_graph::Comment;
use nodecraft_types::{CanvasId, CommentId, Error, ErrorKind};
use serde::{Deserialize, Serialize};

use crate::presence::{Person, Presence};
use crate::role::{Grant, Role};

/// The protocol version a hello names; a relay refuses any other. 2 added share links (#121),
/// 3 assets in parts (#700), 4 presence (#120), 5 a bad copy of an asset asked for again (#842).
pub const PROTOCOL: u32 = 5;
/// The largest update a frame carries: a whole shared project, as a late joiner receives it.
pub const MAX_UPDATE_BYTES: usize = 64 << 20;
/// The largest asset a frame carries, the same as the project's own asset limit.
pub const MAX_ASSET_BYTES: usize = 16 << 20;
/// The largest asset shared in parts ([`Frame::AssetPart`]), the same as the largest a native
/// project holds.
pub const MAX_SHARED_ASSET_BYTES: u64 = 8 << 30;
/// The most bytes one part carries.
pub const PART_BYTES: usize = 4 << 20;
/// What a peer sends of an asset that comes in parts when it is asked for the asset whole; the
/// asker asks for the rest as it arrives ([`Frame::AssetFrom`]), so no more than about this much
/// of one asset is on its way at a time.
pub const WINDOW_BYTES: u64 = 16 << 20;
/// The largest frame of any kind.
pub const MAX_FRAME_BYTES: usize = MAX_UPDATE_BYTES + 64;
/// The most assets one request names.
pub(crate) const MAX_ASKED: usize = 4096;
const HASH: usize = 32;

const HELLO: u8 = 0;
const STEP1: u8 = 1;
const STEP2: u8 = 2;
const UPDATE: u8 = 3;
const ASSET_PUT: u8 = 4;
const ASSET_GET: u8 = 5;
const REFUSED: u8 = 6;
/// Ends the reason of a refusal that may pass ([`Frame::RefusedForNow`]). A control character:
/// a peer that doesn't know it leaves it out of what it shows.
const FOR_NOW: u8 = 0x11;
const HELLO_LINK: u8 = 7;
const WELCOME: u8 = 8;
const LINK_PUT: u8 = 9;
const LINK_REVOKE: u8 = 10;
const COMMENT_PUT: u8 = 11;
const COMMENT_DONE: u8 = 12;
const ASSET_PART: u8 = 13;
const ASSET_FROM: u8 = 14;
const PRESENCE: u8 = 15;
const PERSON: u8 = 16;
const GONE: u8 = 17;
const ASSET_BAD: u8 = 18;

/// A room's name, which is also what lets a peer in: 32 random bytes, shared only with the people
/// invited, so it can't be guessed.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomId(String);

impl RoomId {
    /// A room named by `bytes`, which the caller draws from the platform's random source.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for RoomId {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        if value.len() == 2 * HASH && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Error::new(ErrorKind::InvalidInput, "a room is 64 lowercase hex digits"))
        }
    }
}

impl fmt::Display for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The room id stays out of logs: it is the key to the room.
impl fmt::Debug for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RoomId(..)")
    }
}

/// A share link's key (#121): 32 random bytes that let whoever holds them into one room with
/// one role. The relay keeps only its hash, so a relay's memory never holds a working link.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LinkKey(String);

impl LinkKey {
    /// A key made of `bytes`, which the caller draws from the platform's random source.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// What the relay knows the link by.
    pub fn hash(&self) -> [u8; HASH] {
        *blake3::hash(self.0.as_bytes()).as_bytes()
    }
}

impl FromStr for LinkKey {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        if value.len() == 2 * HASH && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Error::new(ErrorKind::InvalidInput, "a share link is 64 lowercase hex digits"))
        }
    }
}

impl fmt::Display for LinkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A link key stays out of logs, as a room id does.
impl fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LinkKey(..)")
    }
}

/// What a relay may ask of whoever opens a project on it: a word its operator hands out. Kept
/// out of logs, as a room id is.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    /// What someone who opens a project says when they have none: the relay then tells them it
    /// needs one, where someone joining is told to come back.
    pub fn none() -> Self {
        Self(String::new())
    }
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }
    /// What a relay keeps of the token it asks for.
    pub fn hash(&self) -> blake3::Hash {
        blake3::hash(self.0.as_bytes())
    }
}

impl FromStr for AccessToken {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        if (16..=256).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic()) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Error::new(ErrorKind::InvalidInput, "an access token is 16 to 256 letters, digits and signs, without spaces"))
        }
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(..)")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HelloLink {
    protocol: u32,
    link: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Welcome {
    role: Role,
    name: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkPut {
    hash: String,
    grant: Grant,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentPut {
    seq: u64,
    canvas: CanvasId,
    id: CommentId,
    base: Option<Comment>,
    comment: Option<Comment>,
}

#[derive(Serialize, Deserialize)]
struct Hello {
    protocol: u32,
    room: String,
    /// Not known to NodeCraft 0.6.0, whose relay passes over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    /// Passed over by relays from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Passed over by relays from before it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    links: bool,
}

/// One message between a peer and the relay.
#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// A peer's first frame: which room, in which protocol. Whoever opens the room says a
    /// token, or [`AccessToken::none`]; whoever joins one that should be there says nothing.
    /// `name` is what the peer wants to be called. Nobody checks it: a room id names no one.
    /// `links`: it reads which link each person came by ([`Person::link`]), as NodeCraft 0.6.0
    /// doesn't.
    Hello { protocol: u32, room: RoomId, token: Option<AccessToken>, name: Option<String>, links: bool },
    /// "This is what I have": a state vector, answered with a `Step2`.
    Step1(Vec<u8>),
    /// What the asker lacks, as one update.
    Step2(Vec<u8>),
    /// A change made since, as one update.
    Update(Vec<u8>),
    /// An asset a card uses, under its content hash.
    AssetPut { hash: [u8; HASH], bytes: Vec<u8> },
    /// "Send me these assets." One that is too large for a single frame comes in parts.
    AssetGet(Vec<[u8; HASH]>),
    /// `bytes` of an asset of `total` bytes, from `offset`. The parts of one asset come in order;
    /// its hash is checked once the last has arrived.
    AssetPart { hash: [u8; HASH], total: u64, offset: u64, bytes: Vec<u8> },
    /// "Send me `len` bytes of this asset from `offset`": the next stretch of one coming in
    /// parts, asked for as the last arrives, or where it left off before a reconnect.
    AssetFrom { hash: [u8; HASH], offset: u64, len: u64 },
    /// "The parts of this asset I was sent don't make it": the relay no longer passes this
    /// asker the parts of whoever sent them, and asks everyone else for the asset from the start.
    /// Sent back by the relay when there is nobody else to ask.
    AssetBad([u8; HASH]),
    /// The relay won't go on, and why.
    Refused(String),
    /// The relay can't take this peer now, and why, but may a little later: it comes back by
    /// itself. NodeCraft 0.6.0 reads it as a [`Frame::Refused`] and stops there.
    RefusedForNow(String),
    /// A peer's first frame when it comes in through a share link instead of the room id.
    HelloLink { protocol: u32, link: LinkKey },
    /// The relay to a peer that came in through a link: what the link lets it do, and the name
    /// it was made for. An editor is then asked what it has; anyone else asks for the project.
    Welcome { role: Role, name: Option<String> },
    /// The room's owner (who joined by room id) adds or changes a link, by the link's hash.
    LinkPut { hash: [u8; HASH], grant: Grant },
    /// The room's owner takes a link back: whoever is in through it is put out.
    LinkRevoke([u8; HASH]),
    /// A commenter's change to one discussion: as it was (`base`) and as they made it (`None`
    /// on either side: it didn't exist, or they deleted it). Commenters don't write the shared
    /// document themselves: the relay checks each change is theirs to make, applies it to the
    /// discussion as it is now, and sends the result to everyone as an update.
    CommentPut { seq: u64, canvas: CanvasId, id: CommentId, base: Option<Box<Comment>>, comment: Option<Box<Comment>> },
    /// The relay has applied (or had nothing to apply for) the commenter's puts up to `seq`;
    /// the update holding them came first. `refused` says why the put `seq` wasn't the
    /// commenter's to make: it is dropped, and they stay in the room.
    CommentDone { seq: u64, refused: Option<String> },
    /// Where this peer is now (#120); the relay passes it on to the others as a [`Frame::Person`].
    Presence(Presence),
    /// The relay to a peer: someone else in the room, and where they are.
    Person(Box<Person>),
    /// The relay to a peer: this one has left.
    Gone(u64),
}

impl Frame {
    /// The frame as one message.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let (mut frame, rest) = self.wire()?;
        frame.extend_from_slice(rest);
        Ok(frame)
    }

    /// The frame as it goes on the wire, in two pieces: its tag and what is small, then the bytes
    /// it carries (an update or an asset), borrowed. Whoever sends one frame to many peers, or
    /// keeps it waiting, then holds those bytes once.
    pub fn wire(&self) -> Result<(Vec<u8>, &[u8]), Error> {
        match self {
            Self::Step2(update) => Ok((vec![STEP2], checked(update, MAX_UPDATE_BYTES, "update")?)),
            Self::Update(update) => Ok((vec![UPDATE], checked(update, MAX_UPDATE_BYTES, "update")?)),
            Self::AssetPut { hash, bytes } => {
                let mut head = Vec::with_capacity(HASH + 1);
                head.push(ASSET_PUT);
                head.extend_from_slice(hash);
                Ok((head, checked(bytes, MAX_ASSET_BYTES, "asset")?))
            }
            Self::AssetPart { hash, total, offset, bytes } => {
                part(*total, *offset, bytes.len())?;
                let mut head = Vec::with_capacity(PART_HEAD + 1);
                head.push(ASSET_PART);
                head.extend_from_slice(hash);
                head.extend_from_slice(&total.to_le_bytes());
                head.extend_from_slice(&offset.to_le_bytes());
                Ok((head, bytes))
            }
            _ => Ok((self.small()?, &[])),
        }
    }

    /// A frame that carries no bulk, whole.
    fn small(&self) -> Result<Vec<u8>, Error> {
        let (tag, body) = match self {
            Self::Hello { protocol, room, token, name, links } => {
                let token = token.as_ref().map(|token| token.0.clone());
                let hello = Hello { protocol: *protocol, room: room.0.clone(), token, name: name.clone(), links: *links };
                let body = serde_json::to_vec(&hello).map_err(|_| Error::new(ErrorKind::Internal, "the hello can't be written"))?;
                (HELLO, body)
            }
            Self::Step1(sv) => (STEP1, sv.clone()),
            Self::Step2(_) | Self::Update(_) | Self::AssetPut { .. } | Self::AssetPart { .. } => {
                return Err(Error::new(ErrorKind::Internal, "the frame can't be written"));
            }
            Self::AssetGet(hashes) => {
                if hashes.len() > MAX_ASKED {
                    return Err(Error::new(ErrorKind::Overflow, "too many assets asked for at once"));
                }
                (ASSET_GET, hashes.iter().flatten().copied().collect())
            }
            Self::AssetFrom { hash, offset, len } => {
                stretch(*offset, *len)?;
                let mut body = hash.to_vec();
                body.extend_from_slice(&offset.to_le_bytes());
                body.extend_from_slice(&len.to_le_bytes());
                (ASSET_FROM, body)
            }
            Self::Refused(message) => (REFUSED, message.trim_end_matches(char::from(FOR_NOW)).as_bytes().to_vec()),
            Self::RefusedForNow(message) => {
                let mut body = message.as_bytes().to_vec();
                body.push(FOR_NOW);
                (REFUSED, body)
            }
            Self::HelloLink { protocol, link } => (HELLO_LINK, body(&HelloLink { protocol: *protocol, link: link.0.clone() })?),
            Self::Welcome { role, name } => (WELCOME, body(&Welcome { role: *role, name: name.clone() })?),
            Self::LinkPut { hash, grant } => (LINK_PUT, body(&LinkPut { hash: hex(hash), grant: grant.clone() })?),
            Self::LinkRevoke(hash) => (LINK_REVOKE, hash.to_vec()),
            Self::CommentPut { seq, canvas, id, base, comment } => {
                (COMMENT_PUT, body(&CommentPut { seq: *seq, canvas: *canvas, id: *id, base: base.as_deref().cloned(), comment: comment.as_deref().cloned() })?)
            }
            Self::CommentDone { seq, refused } => {
                let mut body = seq.to_le_bytes().to_vec();
                body.extend_from_slice(checked(refused.as_deref().unwrap_or_default().as_bytes(), MAX_SMALL_BYTES, "reason")?);
                (COMMENT_DONE, body)
            }
            Self::Presence(presence) => (PRESENCE, checked(&body(presence)?, MAX_PRESENCE_BYTES, "presence")?.to_vec()),
            Self::Person(person) => (PERSON, checked(&body(person)?, MAX_PRESENCE_BYTES, "presence")?.to_vec()),
            Self::Gone(peer) => (GONE, peer.to_le_bytes().to_vec()),
            Self::AssetBad(hash) => (ASSET_BAD, hash.to_vec()),
        };
        let mut frame = Vec::with_capacity(body.len().saturating_add(1));
        frame.push(tag);
        frame.extend_from_slice(&body);
        checked(&frame, MAX_FRAME_BYTES, "frame")?;
        Ok(frame)
    }

    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        checked(frame, MAX_FRAME_BYTES, "frame")?;
        let (&tag, body) = frame.split_first().ok_or_else(|| invalid("an empty frame"))?;
        Ok(match tag {
            HELLO => {
                let hello: Hello = serde_json::from_slice(body).map_err(|_| invalid("the hello isn't readable"))?;
                let token = match hello.token {
                    Some(token) if token.is_empty() => Some(AccessToken::none()),
                    Some(token) => Some(token.parse()?),
                    None => None,
                };
                // A name that won't do keeps nobody out: they are called what the nameless are.
                let name = hello.name.filter(|name| nodecraft_graph::validate_author(name).is_ok());
                Self::Hello { protocol: hello.protocol, room: hello.room.parse()?, token, name, links: hello.links }
            }
            STEP1 => Self::Step1(body.to_vec()),
            STEP2 => Self::Step2(checked(body, MAX_UPDATE_BYTES, "update")?.to_vec()),
            UPDATE => Self::Update(checked(body, MAX_UPDATE_BYTES, "update")?.to_vec()),
            ASSET_PUT => {
                let (hash, bytes) = body.split_at_checked(HASH).ok_or_else(|| invalid("an asset without its hash"))?;
                let hash: [u8; HASH] = hash.try_into().map_err(|_| invalid("an asset without its hash"))?;
                let bytes = checked(bytes, MAX_ASSET_BYTES, "asset")?;
                if blake3::hash(bytes).as_bytes() != &hash {
                    return Err(invalid("an asset that doesn't match its hash"));
                }
                Self::AssetPut { hash, bytes: bytes.to_vec() }
            }
            ASSET_GET => {
                if body.len() % HASH != 0 || body.len() / HASH > MAX_ASKED {
                    return Err(invalid("the asset request isn't readable"));
                }
                Self::AssetGet(body.as_chunks::<HASH>().0.to_vec())
            }
            ASSET_PART => {
                let (head, bytes) = body.split_at_checked(PART_HEAD).ok_or_else(|| invalid("an asset part without its place"))?;
                let (hash, total, offset) = head_of(head).ok_or_else(|| invalid("an asset part without its place"))?;
                part(total, offset, bytes.len())?;
                Self::AssetPart { hash, total, offset, bytes: bytes.to_vec() }
            }
            ASSET_FROM => {
                let (hash, offset, len) =
                    (body.len() == PART_HEAD).then(|| head_of(body)).flatten().ok_or_else(|| invalid("the asset request isn't readable"))?;
                stretch(offset, len)?;
                Self::AssetFrom { hash, offset, len }
            }
            REFUSED => {
                let said = |body| String::from_utf8_lossy(body).chars().take(512).collect();
                match body.split_last() {
                    Some((&FOR_NOW, reason)) => Self::RefusedForNow(said(reason)),
                    _ => Self::Refused(said(body)),
                }
            }
            HELLO_LINK => {
                let hello: HelloLink = small(body).and_then(|b| serde_json::from_slice(b).ok()).ok_or_else(|| invalid("the hello isn't readable"))?;
                Self::HelloLink { protocol: hello.protocol, link: hello.link.parse()? }
            }
            WELCOME => {
                let welcome: Welcome = small(body).and_then(|b| serde_json::from_slice(b).ok()).ok_or_else(|| invalid("the welcome isn't readable"))?;
                Self::Welcome { role: welcome.role, name: welcome.name }
            }
            LINK_PUT => {
                let put: LinkPut = small(body).and_then(|b| serde_json::from_slice(b).ok()).ok_or_else(|| invalid("the share link isn't readable"))?;
                put.grant.validate()?;
                Self::LinkPut { hash: unhex(&put.hash).ok_or_else(|| invalid("the share link isn't readable"))?, grant: put.grant }
            }
            LINK_REVOKE => Self::LinkRevoke(body.try_into().map_err(|_| invalid("the share link isn't readable"))?),
            COMMENT_PUT => {
                let put: CommentPut =
                    serde_json::from_slice(checked(body, MAX_COMMENT_FRAME_BYTES, "discussion")?).map_err(|_| invalid("the discussion isn't readable"))?;
                for comment in put.base.iter().chain(&put.comment) {
                    if comment.id != put.id {
                        return Err(invalid("the discussion isn't the one named"));
                    }
                    comment.validate_payload()?;
                }
                Self::CommentPut { seq: put.seq, canvas: put.canvas, id: put.id, base: put.base.map(Box::new), comment: put.comment.map(Box::new) }
            }
            COMMENT_DONE => {
                let (seq, reason) = small(body).and_then(|b| b.split_at_checked(8)).ok_or_else(|| invalid("the discussion answer isn't readable"))?;
                let seq = u64::from_le_bytes(seq.try_into().map_err(|_| invalid("the discussion answer isn't readable"))?);
                let refused = (!reason.is_empty()).then(|| String::from_utf8_lossy(reason).into_owned());
                Self::CommentDone { seq, refused }
            }
            PRESENCE => {
                let presence: Presence =
                    serde_json::from_slice(checked(body, MAX_PRESENCE_BYTES, "presence")?).map_err(|_| invalid("the presence isn't readable"))?;
                presence.validate()?;
                Self::Presence(presence)
            }
            PERSON => {
                let person: Person =
                    serde_json::from_slice(checked(body, MAX_PRESENCE_BYTES, "presence")?).map_err(|_| invalid("the presence isn't readable"))?;
                person.presence.validate()?;
                if person.name.trim().is_empty() || person.name.chars().count() > MAX_NAME_CHARS {
                    return Err(invalid("the person's name isn't readable"));
                }
                if person.link.as_deref().is_some_and(|link| unhex(link).is_none()) {
                    return Err(invalid("the person's link isn't readable"));
                }
                Self::Person(Box::new(person))
            }
            GONE => Self::Gone(u64::from_le_bytes(body.try_into().map_err(|_| invalid("the departure isn't readable"))?)),
            ASSET_BAD => Self::AssetBad(body.try_into().map_err(|_| invalid("the asset report isn't readable"))?),
            _ => return Err(invalid("a frame of an unknown kind")),
        })
    }
}

/// The largest discussion frame: a thread at its limit twice over, written as JSON (escapes
/// included).
const MAX_COMMENT_FRAME_BYTES: usize = 16 << 20;
/// The largest hello, welcome or link frame.
const MAX_SMALL_BYTES: usize = 4096;
/// The largest presence: a full selection of ids, written as JSON.
const MAX_PRESENCE_BYTES: usize = 16 << 10;
/// The longest name a person is shown by.
const MAX_NAME_CHARS: usize = 200;

/// A part's hash, total and offset.
const PART_HEAD: usize = HASH + 16;

fn head_of(head: &[u8]) -> Option<([u8; HASH], u64, u64)> {
    let hash = head.get(..HASH)?.try_into().ok()?;
    let total = u64::from_le_bytes(head.get(HASH..HASH + 8)?.try_into().ok()?);
    let offset = u64::from_le_bytes(head.get(HASH + 8..PART_HEAD)?.try_into().ok()?);
    Some((hash, total, offset))
}

/// A part holds something, no more than a part may, and lies inside an asset that may be shared.
fn part(total: u64, offset: u64, len: usize) -> Result<(), Error> {
    if len == 0 || len > PART_BYTES {
        return Err(invalid("an asset part of the wrong size"));
    }
    match offset.checked_add(len as u64) {
        Some(end) if end <= total && total <= MAX_SHARED_ASSET_BYTES => Ok(()),
        _ => Err(invalid("an asset part outside its asset")),
    }
}

/// A stretch asked for lies inside an asset that may be shared.
fn stretch(offset: u64, len: u64) -> Result<(), Error> {
    match offset.checked_add(len) {
        Some(end) if len > 0 && end <= MAX_SHARED_ASSET_BYTES => Ok(()),
        _ => Err(invalid("the asset request isn't readable")),
    }
}

fn small(body: &[u8]) -> Option<&[u8]> {
    (body.len() <= MAX_SMALL_BYTES).then_some(body)
}

fn body(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(value).map_err(|_| Error::new(ErrorKind::Internal, "the frame can't be written"))
}

fn hex(bytes: &[u8; HASH]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; HASH]> {
    let mut out = [0; HASH];
    if text.len() != 2 * HASH {
        return None;
    }
    for (slot, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
        *slot = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn checked<'a>(bytes: &'a [u8], limit: usize, what: &str) -> Result<&'a [u8], Error> {
    if bytes.len() > limit { Err(Error::new(ErrorKind::Overflow, format!("the {what} is too large to share"))) } else { Ok(bytes) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn room() -> RoomId {
        RoomId::from_bytes([0xab; 32])
    }

    #[test]
    fn every_frame_comes_back_as_it_went() {
        let bytes = b"pixels".to_vec();
        let hash = *blake3::hash(&bytes).as_bytes();
        for frame in [
            Frame::Hello { protocol: PROTOCOL, room: room(), token: None, name: None, links: false },
            Frame::Hello { protocol: PROTOCOL, room: room(), token: Some(AccessToken::none()), name: Some("Ana".into()), links: true },
            Frame::Hello { protocol: PROTOCOL, room: room(), token: Some("a-word-of-sixteen".parse().unwrap()), name: None, links: false },
            Frame::Step1(vec![1, 2]),
            Frame::Step2(vec![3]),
            Frame::Update(Vec::new()),
            Frame::AssetPut { hash, bytes },
            Frame::AssetGet(vec![hash, [0; 32]]),
            Frame::AssetPart { hash, total: 10, offset: 4, bytes: b"pixels".to_vec() },
            Frame::AssetFrom { hash, offset: 4, len: 6 },
            Frame::Refused("full".into()),
            Frame::RefusedForNow("full".into()),
            Frame::RefusedForNow("é".repeat(400)),
            Frame::HelloLink { protocol: PROTOCOL, link: LinkKey::from_bytes([0xcd; 32]) },
            Frame::Welcome { role: Role::Comment, name: Some("Ana".into()) },
            Frame::LinkPut { hash, grant: Grant { role: Role::View, name: "Bo".into(), expires: Some(9) } },
            Frame::LinkRevoke(hash),
            Frame::CommentPut {
                seq: 4,
                canvas: CanvasId::from_bytes([1; 16]),
                id: CommentId::from_bytes([2; 16]),
                base: None,
                comment: Some(Box::new(Comment::new(CommentId::from_bytes([2; 16]), "Hi", nodecraft_graph::Position { x: 0.0, y: 0.0 }))),
            },
            Frame::CommentDone { seq: 4, refused: None },
            Frame::CommentDone { seq: 5, refused: Some("not yours".into()) },
            Frame::Presence(Presence::default()),
            Frame::Person(Box::new(Person {
                peer: 3,
                name: "Ana".into(),
                role: Role::Edit,
                presence: Presence {
                    canvas: Some(CanvasId::from_bytes([1; 16])),
                    cursor: Some([1.5, -2.0]),
                    selection: vec![nodecraft_types::NodeId::from_bytes([2; 16]); crate::presence::MAX_SELECTION],
                },
                link: Some(hex(&hash)),
            })),
            Frame::Gone(3),
            Frame::AssetBad([5; 32]),
        ] {
            assert_eq!(Frame::decode(&frame.encode().unwrap()).unwrap(), frame);
        }
    }

    /// A peer of 0.6.0 knows one kind of refusal: a passing one still reads as one there, with
    /// its reason and a control character it doesn't show.
    #[test]
    fn a_refusal_for_now_is_still_a_refusal_to_a_peer_that_knows_only_one_kind() {
        let bytes = Frame::RefusedForNow("the relay is full".into()).encode().unwrap();
        assert_eq!(bytes.first(), Some(&REFUSED));
        let shown: String = String::from_utf8(bytes[1..].to_vec()).unwrap().chars().filter(|c| !c.is_control()).collect();
        assert_eq!(shown, "the relay is full");
    }

    #[test]
    fn an_asset_must_match_its_hash() {
        let mut frame = Frame::AssetPut { hash: [7; 32], bytes: b"x".to_vec() }.encode().unwrap();
        assert!(Frame::decode(&frame).is_err());
        frame.truncate(10);
        assert!(Frame::decode(&frame).is_err());
    }

    #[test]
    fn a_part_lies_inside_its_asset() {
        let part = |total, offset, bytes: Vec<u8>| Frame::AssetPart { hash: [1; 32], total, offset, bytes };
        for bad in [
            part(10, 5, b"pixels".to_vec()),
            part(10, 0, Vec::new()),
            part(u64::MAX, u64::MAX, b"x".to_vec()),
            part(MAX_SHARED_ASSET_BYTES + 1, 0, b"x".to_vec()),
        ] {
            assert!(bad.encode().is_err(), "{bad:?}");
        }
        assert!(part(10, 0, vec![0; PART_BYTES + 1]).encode().is_err());
        // Read as sent, a frame that claims an end past its total doesn't decode either.
        let mut frame = part(10, 4, b"pixels".to_vec()).encode().unwrap();
        frame[1 + 32] = 9;
        assert!(Frame::decode(&frame).is_err());
        for bad in [Frame::AssetFrom { hash: [1; 32], offset: 0, len: 0 }, Frame::AssetFrom { hash: [1; 32], offset: u64::MAX, len: 1 }] {
            assert!(bad.encode().is_err());
        }
        let mut ask = Frame::AssetFrom { hash: [1; 32], offset: 1, len: 1 }.encode().unwrap();
        ask.push(0);
        assert!(Frame::decode(&ask).is_err());
    }

    #[test]
    fn a_room_id_is_hex_and_stays_out_of_debug_output() {
        assert_eq!(room().to_string().parse::<RoomId>().unwrap(), room());
        assert!("AB".repeat(32).parse::<RoomId>().is_err());
        assert!("ab".parse::<RoomId>().is_err());
        assert!(!format!("{:?}", room()).contains("ab"));
    }

    #[test]
    fn an_access_token_stays_out_of_debug_output_and_a_hello_without_one_is_as_before() {
        let token: AccessToken = "a-word-of-sixteen".parse().unwrap();
        let hello = Frame::Hello { protocol: PROTOCOL, room: room(), token: Some(token), name: None, links: false };
        assert!(!format!("{hello:?}").contains("word"));
        for bad in ["too short", "with a space in it", &"x".repeat(257), "sixteen-or-more\n"] {
            assert!(bad.parse::<AccessToken>().is_err(), "{bad:?}");
        }
        let plain = Frame::Hello { protocol: PROTOCOL, room: room(), token: None, name: None, links: false }.encode().unwrap();
        assert_eq!(plain[1..], *serde_json::to_vec(&serde_json::json!({"protocol": PROTOCOL, "room": room().as_str()})).unwrap());
    }

    #[test]
    fn a_name_that_will_not_do_is_left_out_of_the_hello_and_keeps_nobody_out() {
        for bad in [String::new(), "  ".into(), "two\nlines".into(), "x".repeat(4096)] {
            let frame = Frame::Hello { protocol: PROTOCOL, room: room(), token: None, name: Some(bad), links: false }.encode().unwrap();
            assert_eq!(Frame::decode(&frame).unwrap(), Frame::Hello { protocol: PROTOCOL, room: room(), token: None, name: None, links: false });
        }
    }

    #[test]
    fn a_link_is_hex_stays_out_of_debug_output_and_is_known_by_its_hash() {
        let link = LinkKey::from_bytes([0xcd; 32]);
        assert_eq!(link.to_string().parse::<LinkKey>().unwrap(), link);
        assert!(!format!("{link:?}").contains("cd"));
        assert_ne!(link.hash(), [0xcd; 32]);
        // A grant that makes an owner, or has no name, doesn't decode.
        for grant in [Grant { role: Role::Owner, name: "Bo".into(), expires: None }, Grant { role: Role::View, name: " ".into(), expires: None }] {
            let mut frame = vec![LINK_PUT];
            frame.extend(serde_json::to_vec(&LinkPut { hash: hex(&[1; 32]), grant }).unwrap());
            assert!(Frame::decode(&frame).is_err());
        }
    }

    #[test]
    fn a_presence_that_isnt_on_a_canvas_or_a_nameless_person_doesnt_decode() {
        for body in [r#"{"cursor":[1.0,2.0]}"#, r#"{"canvas":"01010101-0101-0101-0101-010101010101","cursor":[1e30,0.0]}"#, r#"{"canvas":null,"extra":1}"#] {
            let mut frame = vec![PRESENCE];
            frame.extend_from_slice(body.as_bytes());
            assert!(Frame::decode(&frame).is_err(), "{body}");
        }
        let person = Person { peer: 1, name: "  ".into(), role: Role::View, presence: Presence::default(), link: None };
        for bad in [person.clone(), Person { name: "Ana".into(), link: Some("not a link".into()), ..person }] {
            let mut frame = vec![PERSON];
            frame.extend(serde_json::to_vec(&bad).unwrap());
            assert!(Frame::decode(&frame).is_err());
        }
        assert!(Frame::decode(&[GONE, 1, 2]).is_err());
        assert!(Frame::decode(&[ASSET_BAD, 1, 2]).is_err());
    }

    proptest! {
        #[test]
        fn any_bytes_decode_without_panicking(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
            let _ = Frame::decode(&bytes);
        }
    }
}
