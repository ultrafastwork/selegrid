//! Gets the pictures in view onto the canvas: read, cropped and shrunk to
//! the size they are shown at on worker threads, only once they come into
//! view, a few at a time, and forgotten again when they take too much
//! memory.
//!
//! The canvas draws images by address only, and loads them itself, off the
//! UI thread. So each size of each image gets an address of ours, and the
//! loader asks [`Server`] for it: nothing goes over the network.

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

use fs_calc::drawing::{Media, Piece};
use fs_io::picture::{self, Pixels};
use fs_io::{Kept, Source};
use nsh_core::image::loader::{Get, Transport, loader, set_transport};
use nsh_core::image::{CacheHeaders, Fetched};

/// The most memory decoded pictures out of view take here, and in NSH's
/// cache (whose other images, the icons, are tiny).
const KEPT_BYTES: usize = 96 << 20;
const CACHE_BYTES: usize = 128 << 20;

/// The most pictures being made ready at once. The rest wait for a later
/// drawing, so a fast scroll asks only for what it stops at.
const MAX_ASKED: usize = 8;

/// One that never came back no longer counts as being made ready.
const GIVEN_UP: Duration = Duration::from_secs(10);

/// The longest side made ready, in pixels: what a big picture needs on a 4K
/// screen, and all that the loader takes uncompressed (64 MB).
const MAX_LONGEST: u32 = 3_840;

/// How long the canvas may need to show what it was handed: until then the
/// size it replaces stays under it.
pub const SETTLES: Duration = Duration::from_millis(250);

const ADDRESS: &str = "https://pictures.invalid/";

/// Every shelf in use, by its number.
static SHELVES: LazyLock<Mutex<HashMap<u64, Weak<Shelf>>>> = LazyLock::new(Mutex::default);

/// A picture came that the grid should draw again for.
static CAME: AtomicBool = AtomicBool::new(false);
static WAITING: Mutex<Option<Waker>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits until a picture is ready that the grid should draw again for.
pub async fn came() {
    poll_fn(|cx| {
        *lock(&WAITING) = Some(cx.waker().clone());
        if CAME.swap(false, Ordering::AcqRel) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

fn tell() {
    CAME.store(true, Ordering::Release);
    if let Some(waker) = lock(&WAITING).take() {
        waker.wake();
    }
}

/// Answers the loader's requests from the shelves. Call once, before any
/// image is drawn.
pub fn install() {
    set_transport(Arc::new(Server));
    nsh_core::image::budget().set_limit(CACHE_BYTES);
    // What we hand over is made again faster than it is worth keeping.
    loader().set_encoded_limit(0);
}

struct Server;

impl Transport for Server {
    fn get(&self, get: Get<'_>) -> Result<Fetched, String> {
        let png = serve(get.url)?;
        // Never onto the disk.
        let headers = CacheHeaders::from_pairs([("cache-control", "no-store")]);
        Ok(Fetched::new(200, headers, png))
    }
}

/// The PNG at `url`.
fn serve(url: &str) -> Result<Vec<u8>, String> {
    let refused = || format!("{url} isn't a picture of ours");
    let path = url.strip_prefix(ADDRESS).ok_or_else(refused)?;
    let mut parts = path.split('/').map(str::parse::<u64>);
    let (Some(Ok(shelf)), Some(Ok(number))) = (parts.next(), parts.next()) else {
        return Err(refused());
    };
    let shelf = lock(&SHELVES)
        .get(&shelf)
        .and_then(Weak::upgrade)
        .ok_or("its workbook is closed")?;
    shelf.make(number)
}

/// Which image, and which part of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    image: MediaKey,
    svg: Option<MediaKey>,
    crop: [u64; 4],
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MediaKey {
    Part(Arc<str>),
    New(u64),
}

impl MediaKey {
    fn of(media: &Media) -> Self {
        match media {
            Media::Part(path) => MediaKey::Part(path.clone()),
            Media::New(image) => MediaKey::New(image.id),
        }
    }
}

/// A size of an image.
#[derive(Debug)]
struct Print {
    number: u64,
    uri: Arc<str>,
    /// Its longest side, in pixels, as asked for.
    longest: u32,
    /// When it was handed to the canvas.
    ready: Option<Instant>,
    bytes: usize,
    /// The last drawing that used it.
    used: u64,
}

#[derive(Debug)]
struct Slot {
    image: Media,
    svg: Option<Media>,
    crop: [f64; 4],
    /// The longest side there is, once known.
    natural: Option<u32>,
    failed: bool,
    /// At most one that shows and one that replaces it.
    prints: Vec<Print>,
}

#[derive(Default)]
struct State {
    kept: Arc<Kept>,
    source: Option<Arc<Source>>,
    slots: Vec<Slot>,
    index: HashMap<Key, usize>,
    /// The slot of each print.
    numbers: HashMap<u64, usize>,
    next: u64,
    /// The prints being made, and since when.
    asked: Vec<(u64, Instant)>,
    drawing: u64,
    /// The last drawing left some out.
    left_out: bool,
    bytes: usize,
}

/// The pictures of a workbook, as the canvas shows them.
pub struct Shelf {
    id: u64,
    state: Mutex<State>,
}

/// What to draw for an image now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    /// One over the other.
    pub uris: Vec<Arc<str>>,
    /// It can't be read.
    pub missing: bool,
}

impl Drop for Shelf {
    fn drop(&mut self) {
        lock(&SHELVES).remove(&self.id);
    }
}

impl Shelf {
    /// The shelf of a workbook whose kept parts are `kept`, copied from
    /// `source`.
    pub fn new(kept: Arc<Kept>, source: Option<Arc<Source>>) -> Arc<Shelf> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let shelf = Arc::new(Shelf {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State {
                kept,
                source,
                ..State::default()
            }),
        });
        lock(&SHELVES).insert(shelf.id, Arc::downgrade(&shelf));
        shelf
    }

    /// A drawing starts.
    pub fn begin(&self) {
        let mut s = lock(&self.state);
        s.drawing += 1;
        s.left_out = false;
        s.asked.retain(|(_, since)| since.elapsed() < GIVEN_UP);
        s.forget();
    }

    /// What to draw for `piece`, `longest` pixels along its longer side;
    /// `hold`: its size is being changed, so any size will do.
    pub fn show(&self, piece: &Piece, longest: f64, hold: bool) -> Shown {
        let mut s = lock(&self.state);
        let key = Key {
            image: MediaKey::of(&piece.image),
            svg: piece.svg.as_ref().map(MediaKey::of),
            crop: piece.crop.map(f64::to_bits),
        };
        let at = match s.index.get(&key) {
            Some(&at) => at,
            None => {
                s.slots.push(Slot {
                    image: piece.image.clone(),
                    svg: piece.svg.clone(),
                    crop: piece.crop,
                    natural: None,
                    failed: false,
                    prints: Vec::new(),
                });
                let at = s.slots.len() - 1;
                s.index.insert(key, at);
                at
            }
        };
        s.show(self.id, at, longest, hold)
    }

    /// Makes print `number`, on a loader thread.
    fn make(&self, number: u64) -> Result<Vec<u8>, String> {
        let (images, crop, longest, kept, source) = {
            let s = lock(&self.state);
            let slot = s.numbers.get(&number).and_then(|&at| s.slots.get(at));
            let print = slot.and_then(|slot| slot.prints.iter().find(|p| p.number == number));
            let (Some(slot), Some(print)) = (slot, print) else {
                return Err("no longer needed".to_owned());
            };
            // The drawing first, if it can be read.
            let images: Vec<Media> = slot.svg.iter().chain([&slot.image]).cloned().collect();
            let kept = s.kept.clone();
            (images, slot.crop, print.longest, kept, s.source.clone())
        };
        let mut made = Err("no image".to_owned());
        for media in &images {
            made = kept
                .image(media, source.as_deref())
                .and_then(|bytes| picture::shown(&bytes, crop, longest, &draw_svg))
                .and_then(|shown| {
                    let png = shown.pixels.png(false)?;
                    Ok((png, shown.pixels.rgba.len(), shown.natural))
                });
            match &made {
                Ok(_) => break,
                Err(why) => log::warn!("a picture can't be shown: {why}"),
            }
        }
        let result = made
            .as_ref()
            .map(|(_, bytes, natural)| (*bytes, *natural))
            .map_err(|_| ());
        if lock(&self.state).made(number, result) {
            tell();
        }
        made.map(|(png, ..)| png)
    }
}

impl State {
    fn show(&mut self, shelf: u64, at: usize, longest: f64, hold: bool) -> Shown {
        let Some(slot) = self.slots.get_mut(at) else {
            return Shown::default();
        };
        if slot.failed {
            return Shown {
                uris: Vec::new(),
                missing: true,
            };
        }
        let most = slot.natural.unwrap_or(u32::MAX).min(MAX_LONGEST);
        let want = (longest.ceil().max(1.0) as u32).min(most);
        let fits = |p: &Print| p.longest >= want && p.longest <= want + want / 50;
        let found = slot
            .prints
            .iter()
            .position(|p| fits(p) || hold && p.ready.is_some());
        let found = match found {
            Some(i) => i,
            None if self.asked.len() < MAX_ASKED => {
                self.next += 1;
                let number = self.next;
                // A size asked for that is no longer wanted: not this one.
                let mut dropped = Vec::new();
                slot.prints.retain(|p| {
                    let stays = p.ready.is_some();
                    if !stays {
                        dropped.push(p.number);
                    }
                    stays
                });
                for n in dropped {
                    self.numbers.remove(&n);
                    self.asked.retain(|(a, _)| *a != n);
                }
                slot.prints.push(Print {
                    number,
                    uri: format!("{ADDRESS}{shelf}/{number}").into(),
                    longest: want,
                    ready: None,
                    bytes: 0,
                    used: self.drawing,
                });
                self.numbers.insert(number, at);
                self.asked.push((number, Instant::now()));
                slot.prints.len() - 1
            }
            None => {
                self.left_out = true;
                // What there is, until its turn comes.
                for p in &mut slot.prints {
                    p.used = self.drawing;
                }
                return Shown {
                    uris: slot.prints.iter().map(|p| p.uri.clone()).collect(),
                    missing: false,
                };
            }
        };
        let settled = slot
            .prints
            .get(found)
            .and_then(|p| p.ready)
            .is_some_and(|since| since.elapsed() >= SETTLES);
        if settled && slot.prints.len() > 1 {
            let stays = slot.prints.swap_remove(found);
            for old in std::mem::replace(&mut slot.prints, vec![stays]) {
                self.bytes = self.bytes.saturating_sub(old.bytes);
                self.numbers.remove(&old.number);
                self.asked.retain(|(n, _)| *n != old.number);
            }
        } else {
            // The one that replaces the others over them.
            let last = slot.prints.len() - 1;
            slot.prints.swap(found, last);
        }
        for p in &mut slot.prints {
            p.used = self.drawing;
        }
        Shown {
            uris: slot.prints.iter().map(|p| p.uri.clone()).collect(),
            missing: false,
        }
    }

    /// Print `number` was made (its bytes, and the longest side there is)
    /// or can't be. Whether the grid should draw again.
    fn made(&mut self, number: u64, result: Result<(usize, u32), ()>) -> bool {
        self.asked.retain(|(n, _)| *n != number);
        let left_out = self.left_out;
        let slot = self.numbers.get(&number).copied();
        let Some(slot) = slot.and_then(|at| self.slots.get_mut(at)) else {
            return left_out;
        };
        match result {
            Ok((bytes, natural)) => {
                slot.natural = Some(natural);
                let replaces = slot.prints.len() > 1;
                if let Some(p) = slot.prints.iter_mut().find(|p| p.number == number) {
                    // The loader may ask again for one it let go.
                    self.bytes = self.bytes.saturating_sub(p.bytes) + bytes;
                    p.bytes = bytes;
                    p.ready = Some(Instant::now());
                }
                left_out || replaces
            }
            Err(()) => {
                slot.failed = true;
                true
            }
        }
    }

    /// Forgets the pictures longest out of view while they take more than
    /// [`KEPT_BYTES`]: their next address is another, so they are asked for
    /// in their turn again.
    fn forget(&mut self) {
        if self.bytes <= KEPT_BYTES {
            return;
        }
        let last = self.drawing.saturating_sub(1);
        let mut old: Vec<(u64, u64)> = self
            .slots
            .iter()
            .flat_map(|s| &s.prints)
            .filter(|p| p.ready.is_some() && p.used < last)
            .map(|p| (p.used, p.number))
            .collect();
        old.sort_unstable();
        for (_, number) in old {
            if self.bytes <= KEPT_BYTES {
                break;
            }
            let Some(at) = self.numbers.remove(&number) else {
                continue;
            };
            if let Some(slot) = self.slots.get_mut(at)
                && let Some(i) = slot.prints.iter().position(|p| p.number == number)
            {
                self.bytes = self.bytes.saturating_sub(slot.prints.remove(i).bytes);
            }
        }
    }
}

/// An SVG drawn with its longest side `longest` pixels long, and its own
/// size.
pub fn draw_svg(bytes: &[u8], longest: u32) -> Result<(Pixels, (f64, f64)), String> {
    let raster = nsh_core::svg::rasterize(bytes, longest).map_err(|e| e.to_string())?;
    let size = (
        f64::from(raster.size.width.0),
        f64::from(raster.size.height.0),
    );
    let mut rgba = raster.pixels;
    // Out of the alpha again.
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                // At most 255 after the `min`.
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let pixels = Pixels {
        width: raster.width,
        height: raster.height,
        rgba,
    };
    Ok((pixels, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs_calc::drawing::NewImage;

    fn image(width: u32, height: u32) -> Piece {
        let pixels = Pixels {
            width,
            height,
            rgba: vec![200; (width * height * 4) as usize],
        };
        let png = match pixels.png(true) {
            Ok(png) => png,
            Err(why) => panic!("{why}"),
        };
        Piece::whole(Media::New(NewImage::new("png", png)), None)
    }

    fn shelf() -> Arc<Shelf> {
        Shelf::new(Arc::default(), None)
    }

    fn draw(shelf: &Shelf, piece: &Piece, longest: f64) -> Shown {
        shelf.begin();
        shelf.show(piece, longest, false)
    }

    /// As if its size had been handed over long ago.
    fn settle(shelf: &Shelf) {
        for p in lock(&shelf.state)
            .slots
            .iter_mut()
            .flat_map(|s| &mut s.prints)
        {
            p.ready = p.ready.and_then(|r| r.checked_sub(SETTLES));
        }
    }

    #[test]
    fn a_new_size_goes_over_the_old_one_until_it_shows() {
        let (shelf, piece) = (shelf(), image(400, 100));
        let first = draw(&shelf, &piece, 100.0);
        assert_eq!(first.uris.len(), 1);
        assert_eq!(draw(&shelf, &piece, 100.0), first, "asked for once");
        let png = serve(&first.uris[0]);
        assert!(png.is_ok_and(|p| p.starts_with(b"\x89PNG")));
        settle(&shelf);
        assert_eq!(draw(&shelf, &piece, 100.0), first);

        // While it is dragged larger, what there is will do.
        shelf.begin();
        assert_eq!(shelf.show(&piece, 200.0, true), first);
        let both = draw(&shelf, &piece, 200.0);
        assert_eq!(both.uris.len(), 2);
        assert_eq!(both.uris[0], first.uris[0], "the old one is under it");
        assert!(serve(&both.uris[1]).is_ok());
        assert_eq!(draw(&shelf, &piece, 200.0), both);
        settle(&shelf);
        assert_eq!(draw(&shelf, &piece, 200.0).uris, both.uris[1..]);
        assert!(serve(&first.uris[0]).is_err(), "forgotten");
        // Larger than the image itself: its own size, once.
        let own = draw(&shelf, &piece, 900.0);
        assert_eq!(own, draw(&shelf, &piece, 1_000.0));
    }

    #[test]
    fn few_are_asked_for_at_once() {
        let shelf = shelf();
        let pieces: Vec<Piece> = (0..MAX_ASKED + 3).map(|_| image(10, 10)).collect();
        let all = |shelf: &Shelf| -> Vec<Shown> {
            shelf.begin();
            pieces.iter().map(|p| shelf.show(p, 10.0, false)).collect()
        };
        let first = all(&shelf);
        let shown = |s: &[Shown]| s.iter().filter(|s| !s.uris.is_empty()).count();
        assert_eq!(shown(&first), MAX_ASKED);
        CAME.store(false, Ordering::Release);
        assert!(serve(&first[0].uris[0]).is_ok());
        assert!(CAME.load(Ordering::Acquire), "others wait for it");
        assert_eq!(shown(&all(&shelf)), MAX_ASKED + 1);
    }

    #[test]
    fn what_is_out_of_view_is_forgotten_when_it_takes_too_much() {
        let (shelf, a, b) = (shelf(), image(20, 20), image(20, 20));
        let first = draw(&shelf, &a, 20.0);
        assert!(serve(&first.uris[0]).is_ok());
        lock(&shelf.state).bytes += KEPT_BYTES;
        // Still in the last drawing, then not.
        assert_eq!(draw(&shelf, &a, 20.0), first);
        draw(&shelf, &b, 20.0);
        draw(&shelf, &b, 20.0);
        shelf.begin();
        assert_ne!(draw(&shelf, &a, 20.0), first, "another address");
    }

    #[test]
    fn what_cannot_be_read_is_missing() {
        let shelf = shelf();
        let bad = Media::New(NewImage::new("png", b"no picture".to_vec()));
        let piece = Piece::whole(bad, None);
        let asked = draw(&shelf, &piece, 10.0);
        assert!(serve(&asked.uris[0]).is_err());
        let shown = draw(&shelf, &piece, 10.0);
        assert!(shown.missing && shown.uris.is_empty());
        for url in [
            "https://example.com/a.png",
            ADDRESS,
            "https://pictures.invalid/0/x",
        ] {
            assert!(serve(url).is_err(), "{url}");
        }
        let uri = asked.uris[0].clone();
        drop(shelf);
        assert!(serve(&uri).is_err_and(|e| e.contains("closed")));
    }

    #[test]
    fn svgs_are_drawn_at_the_size_shown() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect width="40" height="20" fill="#ff0000" fill-opacity="0.5"/></svg>"##;
        let Ok((p, size)) = draw_svg(svg, 100) else {
            panic!("not drawn")
        };
        assert_eq!((p.width, p.height, size), (100, 50, (40.0, 20.0)));
        let middle = &p.rgba[(25 * 100 + 50) * 4..][..4];
        assert!(
            middle[0] >= 254 && middle[3].abs_diff(128) <= 1,
            "{middle:?}"
        );
    }
}
