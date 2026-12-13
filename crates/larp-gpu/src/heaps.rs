//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty; among
//! empty spares the most recently emptied heap is reused first (LIFO), so
//! idle burst spares age out cleanly. Each kind always keeps one permanent
//! empty spare ([`MIN_EMPTY_SPARES`]) so boundary frames never churn, even
//! while the card's use is past the layer's target. Beyond that spare, up to
//! [`MAX_BURST_SPARES`] extra empty heaps per kind (and at most
//! [`MAX_PC_BURST_SPARES`] across the three system-memory kinds combined) stay
//! cached for [`EMPTY_IDLE_HOLD`] while VRAM, physical RAM, and growable
//! commit headroom allow, then are released oldest-first by [`put_back`] or
//! the submission-driven [`trim_idle`] sweep. A heap's number stays its own
//! while it lives (pieces name it); a released one's number is taken by the
//! next heap made. Releasing is safe once every piece is free: a buffer's
//! piece is given back when the host destroys the buffer, and a [`Tiles`] only
//! once no tile is mapped to it and no submission may use it.
//!
//! **The locks.** `POOLS` protects the table of heaps and their free pieces.
//! Slow-path `CreateHeap` calls are serialized per kind by `CREATE_LOCKS` with
//! strict lock order `CREATE_LOCKS[kind] -> POOLS`, so concurrent misses share
//! one new 128 MiB heap while `POOLS` is never held across `CreateHeap`,
//! memory queries, or `drop(ID3D12Heap)` ([`take`], [`put_back`], [`trim_idle`]).

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
/// Permanent empty spare kept per kind regardless of idle age or pressure
/// (reclaimed only when `CreateHeap` hits out-of-memory).
const MIN_EMPTY_SPARES: usize = 1;
/// Maximum extra empty burst spares per kind beyond [`MIN_EMPTY_SPARES`].
const MAX_BURST_SPARES: usize = 3;
/// Aggregate cap on extra empty burst spares across the three system-memory
/// kinds (`Upload`, `ReadBack`, `Shared`) combined.
const MAX_PC_BURST_SPARES: usize = 4;
/// Free headroom required per extra 128 MiB burst spare so idle spares never
/// take more than half of remaining VRAM, physical RAM, or commit headroom.
const HEADROOM_PER_BURST_SPARE: u64 = 2 * HEAP;
/// Available physical RAM floor below which system-memory burst spares back
/// off so idle heaps do not push active pages to the page file.
const PHYS_HEADROOM_FLOOR: u64 = 2 << 30;
/// How long an unused burst spare stays cached before the submission-driven
/// [`trim_idle`] sweep returns it to the host.
const EMPTY_IDLE_HOLD: Duration = Duration::from_secs(10);

/// The piece a buffer of `size` bytes takes (whole 64 KiB steps); `None`
/// where it is larger than [`MOST`] (the caller commits it).
fn piece_len(size: u64) -> Option<u64> {
    let len = size.max(1).next_multiple_of(STEP);
    (len <= MOST).then_some(len)
}
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared];

    fn from_index(i: usize) -> Option<Kind> {
        Self::ALL.get(i).copied()
    }

    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self == Kind::Card { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }
}

/// Free-threaded D3D12 heap handle so `Pool<T>` auto-derives `Send` for any
/// `T: Send` rather than implementing `unsafe impl Send` on `Pool` directly.
#[derive(Clone)]
struct SendHeap(ID3D12Heap);

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for SendHeap {}

struct Heap<T = SendHeap> {
    heap: T,
    free: Free,
    /// When this heap's `CreateHeap` completed, so headroom math knows whether
    /// an OS/DXGI memory sample already reflects its `HEAP` bytes.
    created_at: Instant,
    /// When this heap became completely empty (`Some`) while sitting idle.
    empty_since: Option<Instant>,
}

impl<T> Heap<T> {
    fn empty(&self) -> bool {
        self.free.empty(HEAP)
    }
}

/// A heap's free pieces, apart from the heap (no device needed to test them).
struct Free {
    /// Offset to length, none touching another.
    pieces: BTreeMap<u64, u64>,
    /// Their bytes.
    bytes: u64,
}

impl Free {
    /// A new heap of `size` bytes whose first piece, `len` bytes at 0, is taken.
    fn first_taken(size: u64, len: u64) -> Free {
        let mut pieces = BTreeMap::new();
        if size > len {
            pieces.insert(len, size - len);
        }
        Free {
            pieces,
            bytes: size - len,
        }
    }

    /// The first free piece at least `len` long: its offset and length.
    fn fit(&self, len: u64) -> Option<(u64, u64)> {
        self.pieces
            .iter()
            .find(|&(_, &n)| n >= len)
            .map(|(&at, &n)| (at, n))
    }

    /// `len` bytes taken from the front of the free piece of `n` at `at` ([`Free::fit`]'s).
    fn take(&mut self, at: u64, n: u64, len: u64) {
        self.pieces.remove(&at);
        if n > len {
            self.pieces.insert(at + len, n - len);
        }
        self.bytes -= len;
    }

    /// A piece free again: joined with the free pieces beside it.
    fn give_back(&mut self, mut at: u64, mut len: u64) {
        self.bytes += len;
        if let Some((&before, &n)) = self.pieces.range(..at).next_back()
            && before + n == at
        {
            self.pieces.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = self.pieces.get(&(at + len)) {
            self.pieces.remove(&(at + len));
            len += n;
        }
        self.pieces.insert(at, len);
    }

    /// Every piece of a heap of `size` bytes is free.
    fn empty(&self, size: u64) -> bool {
        self.bytes == size
    }
}

/// Give memory pressure time to ease before another 128 MiB allocation.
const HEAP_RETRY_DELAY: Duration = Duration::from_secs(1);

enum HeapCreation {
    Ready(u64),
    Cooling(u64, Instant),
    Retrying(u64),
    Refused,
}

#[derive(Debug, PartialEq, Eq)]
enum CreationNotice {
    OutOfMemory,
    Refused,
}

impl HeapCreation {
    /// Read-only check whether a growth attempt could start now, used on the
    /// fast path before contending on `CREATE_LOCKS`.
    fn can_begin(&self, now: impl FnOnce() -> Instant) -> bool {
        match *self {
            Self::Ready(_) => true,
            Self::Cooling(_, until) => now() >= until,
            Self::Retrying(_) | Self::Refused => false,
        }
    }

    /// Open one retry after the cooldown. The caller holds the pool lock.
    fn begin(&mut self, now: impl FnOnce() -> Instant) -> Option<u64> {
        match *self {
            Self::Ready(epoch) => Some(epoch),
            Self::Cooling(epoch, until) if now() >= until => {
                *self = Self::Retrying(epoch);
                Some(epoch)
            }
            _ => None,
        }
    }

    fn failed(
        &mut self,
        attempt: u64,
        error: Option<HRESULT>,
        now: impl FnOnce() -> Instant,
    ) -> Option<CreationNotice> {
        if matches!(self, Self::Refused) {
            return None;
        }
        if error != Some(HRESULT(crate::object::E_OUTOFMEMORY)) {
            *self = Self::Refused;
            return Some(CreationNotice::Refused);
        }
        let notice = match *self {
            Self::Ready(epoch) if epoch == attempt => Some(CreationNotice::OutOfMemory),
            Self::Retrying(epoch) if epoch == attempt => None,
            _ => return None,
        };
        // A new epoch leaves outstanding allocations unable to move the
        // deadline or reopen creation, whichever order they finish in.
        *self = Self::Cooling(attempt.wrapping_add(1), now() + HEAP_RETRY_DELAY);
        notice
    }

    fn succeeded(&mut self, attempt: u64) -> bool {
        if matches!(*self, Self::Retrying(epoch) if epoch == attempt) {
            *self = Self::Ready(attempt);
            true
        } else {
            false
        }
    }
}

struct Pool<T = SendHeap> {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap<T>>>,
    creation: HeapCreation,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum HeapRequest<T> {
    Existing(T, usize, u64),
    Grow(u64),
}

impl<T> Pool<T> {
    fn install(&mut self, made: Heap<T>) -> usize {
        match self.heaps.iter().position(Option::is_none) {
            Some(i) => {
                self.heaps[i] = Some(made);
                i
            }
            None => {
                self.heaps.push(Some(made));
                self.heaps.len() - 1
            }
        }
    }

    fn empty_count(&self) -> usize {
        self.heaps.iter().filter(|h| h.as_ref().is_some_and(Heap::empty)).count()
    }

    fn burst_count(&self) -> usize {
        self.empty_count().saturating_sub(MIN_EMPTY_SPARES)
    }

    /// Signed byte delta `(sampled_heaps - base_heaps) * HEAP` between the
    /// live heaps already reflected in a memory sample taken at `sampled_at`
    /// (`created_at <= sampled_at`) and this pool's zero-burst-spare baseline
    /// (`total_heaps - burst_count`).
    ///
    /// Positive values credit resident burst spares already counted in the
    /// sample (preventing sawtooth self-eviction); negative values account for
    /// non-burst heaps allocated after `sampled_at` that are not yet reflected
    /// in the cached sample.
    fn sampled_vs_base_bytes(&self, sampled_at: Instant) -> i64 {
        let mut total = 0usize;
        let mut sampled = 0usize;
        let mut empty = 0usize;
        for h in self.heaps.iter().flatten() {
            total += 1;
            if h.created_at <= sampled_at {
                sampled += 1;
            }
            if h.empty() {
                empty += 1;
            }
        }
        let burst = empty.saturating_sub(MIN_EMPTY_SPARES);
        let base = total - burst;
        (sampled as i64 - base as i64).saturating_mul(HEAP as i64)
    }

    /// Oldest empty heap `(empty_since, index)` eligible for aggregate trimming
    /// (only when this pool has more than [`MIN_EMPTY_SPARES`] empty heaps).
    fn oldest_burst_empty(&self) -> Option<(Option<Instant>, usize)> {
        if self.empty_count() <= MIN_EMPTY_SPARES {
            return None;
        }
        self.heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                h.empty().then_some((h.empty_since, i))
            })
            .min_by_key(|&(since, i)| (since, i))
    }

    /// Removes every currently empty heap (including the permanent spare) to
    /// reclaim memory on a `CreateHeap` OOM before retrying once.
    fn drain_empty(&mut self) -> Vec<Heap<T>> {
        let mut released = Vec::new();
        for slot in &mut self.heaps {
            if slot.as_ref().is_some_and(Heap::empty)
                && let Some(h) = slot.take()
            {
                released.push(h);
            }
        }
        released
    }

    /// Returns a piece to `heap`; if that leaves the heap completely empty,
    /// stamps `empty_since = Some(now)` and returns the pool's current empty
    /// heap count (`0` when the heap is still non-empty or unknown).
    fn give_back(&mut self, heap: usize, at: u64, len: u64, now: Instant) -> usize {
        let Some(Some(h)) = self.heaps.get_mut(heap) else {
            return 0;
        };
        h.free.give_back(at, len);
        if !h.empty() {
            return 0;
        }
        h.empty_since = Some(now);
        self.empty_count()
    }

    /// Removes empty heaps (oldest `empty_since` first) that exceed
    /// `max_empty.max(MIN_EMPTY_SPARES)` or, when `now` is `Some`, have stayed
    /// empty for at least [`EMPTY_IDLE_HOLD`] beyond [`MIN_EMPTY_SPARES`].
    fn trim_empty(&mut self, now: Option<Instant>, max_empty: usize) -> Vec<Heap<T>> {
        let keep = max_empty.max(MIN_EMPTY_SPARES);
        let mut empty: Vec<(Option<Instant>, usize)> = self
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                h.empty().then_some((h.empty_since, i))
            })
            .collect();
        if empty.len() <= MIN_EMPTY_SPARES {
            return Vec::new();
        }
        empty.sort_by_key(|&(since, i)| (since, i));
        let mut released = Vec::new();
        let mut remaining = empty.len();
        for (since, i) in empty {
            if remaining <= MIN_EMPTY_SPARES {
                break;
            }
            let over_cap = remaining > keep;
            let expired =
                now.is_some_and(|n| since.is_none_or(|s| n.saturating_duration_since(s) >= EMPTY_IDLE_HOLD));
            if over_cap || expired {
                if let Some(h) = self.heaps[i].take() {
                    released.push(h);
                }
                remaining -= 1;
            }
        }
        released
    }
}

impl<T: Clone> Pool<T> {
    /// Takes `len` bytes from the fullest fitting heap; among empty spares
    /// (equal `free.bytes`), reuses the most recently emptied heap (LIFO) so
    /// older spares age out cleanly.
    fn try_take(&mut self, len: u64) -> Option<(T, usize, u64)> {
        let fullest = self
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                let (at, n) = h.free.fit(len)?;
                Some((h.free.bytes, Reverse(h.empty_since), i, at, n))
            })
            .min_by_key(|&(free, empty_rev, i, ..)| (free, empty_rev, i));
        let (_, _, i, at, n) = fullest?;
        let h = self.heaps[i].as_mut()?;
        h.free.take(at, n, len);
        h.empty_since = None;
        Some((h.heap.clone(), i, at))
    }

    /// Take an existing fit before consulting the growth cooldown.
    fn request(&mut self, len: u64, now: impl FnOnce() -> Instant) -> Option<HeapRequest<T>> {
        if let Some((heap, i, at)) = self.try_take(len) {
            return Some(HeapRequest::Existing(heap, i, at));
        }
        self.creation.begin(now).map(HeapRequest::Grow)
    }
}

/// Available host growable commit headroom and physical RAM, in bytes.
#[derive(Debug, Clone, Copy)]
struct HostHeadroom {
    commit: Option<u64>,
    phys: Option<u64>,
}

fn sample_host_headroom() -> (HostHeadroom, Instant) {
    let sampled_at = Instant::now();
    let headroom = HostHeadroom {
        commit: crate::pipeline::commit_headroom_bytes(),
        phys: crate::host::available_physical_ram(),
    };
    (headroom, sampled_at)
}

fn apply_signed_delta(value: u64, delta: i64) -> u64 {
    if delta >= 0 {
        value.saturating_add(delta as u64)
    } else {
        value.saturating_sub(delta.unsigned_abs())
    }
}

/// Computes `Kind::Card` burst-spare allowance from DXGI VRAM figures and the
/// signed delta between sampled card heaps and the zero-burst-spare baseline.
fn card_vram_extra(figures: Option<crate::cardmem::Figures>, sampled_vs_base_bytes: i64) -> usize {
    match figures {
        Some(f) => {
            let base_used = apply_signed_delta(f.used, sampled_vs_base_bytes.saturating_neg());
            let headroom = f.target().saturating_sub(f.reserve()).saturating_sub(base_used);
            (headroom / HEADROOM_PER_BURST_SPARE).min(MAX_BURST_SPARES as u64) as usize
        }
        None => 0,
    }
}

/// Computes aggregate burst-spare allowance from available host memory, the
/// signed delta between sampled heaps and the zero-burst-spare baseline, and
/// the floor below which burst retention collapses to 0.
fn headroom_extra(avail: u64, sampled_vs_base_bytes: i64, floor: u64) -> usize {
    (apply_signed_delta(avail, sampled_vs_base_bytes).saturating_sub(floor) / HEADROOM_PER_BURST_SPARE)
        .min(usize::MAX as u64) as usize
}

fn trim_aggregate<T>(
    pools: &mut [Pool<T>; 4],
    released: &mut [Vec<Heap<T>>; 4],
    kinds: std::ops::Range<usize>,
    max_burst: usize,
) {
    let mut total_burst: usize = kinds.clone().map(|k| pools[k].burst_count()).sum();
    while total_burst > max_burst {
        let oldest = kinds
            .clone()
            .filter_map(|k| {
                let (since, idx) = pools[k].oldest_burst_empty()?;
                Some((since, k, idx))
            })
            .min_by_key(|&(since, k, idx)| (since, k, idx));
        let Some((_, k, idx)) = oldest else { break };
        if let Some(h) = pools[k].heaps[idx].take() {
            released[k].push(h);
        }
        total_burst -= 1;
    }
}

/// Applies per-kind and aggregate empty burst-spare caps across all four pools,
/// returning removed heaps per kind to be dropped outside `POOLS`.
///
/// - `now`: `Some` also expires burst spares older than [`EMPTY_IDLE_HOLD`]
///   (used by [`trim_idle`]); `None` enforces size/pressure caps only
///   (used by [`put_back`]).
/// - `card_vram_sample`: `Some(sample)` applies `Kind::Card`'s VRAM headroom
///   cap (`Some(None)` collapses card burst spares to 0 when VRAM figures are
///   unavailable); `None` skips re-checking `Kind::Card` VRAM on PC-only paths.
/// - `host_mem`: `(HostHeadroom, sampled_at)` sampled right before reading
///   growable Windows commit and available physical RAM.
fn trim_pools<T>(
    pools: &mut [Pool<T>; 4],
    now: Option<Instant>,
    card_vram_sample: Option<Option<(crate::cardmem::Figures, Instant)>>,
    host_mem: (HostHeadroom, Instant),
) -> [Vec<Heap<T>>; 4] {
    let mut released: [Vec<Heap<T>>; 4] = std::array::from_fn(|_| Vec::new());

    // Compute fixed-point aggregate headroom caps before trimming any pool so
    // the result does not depend on pool iteration order or self-evict spares.
    let (mem, mem_at) = host_mem;
    let total_commit_cap = match mem.commit {
        Some(commit_avail) => {
            let all_delta: i64 = pools
                .iter()
                .map(|p| p.sampled_vs_base_bytes(mem_at))
                .fold(0i64, i64::saturating_add);
            headroom_extra(commit_avail, all_delta, crate::pipeline::DRAWN_LOW_COMMIT_HEADROOM_BYTES)
        }
        None => usize::MAX,
    };
    let total_phys_cap = match mem.phys {
        Some(phys_avail) => {
            let pc_delta: i64 = pools[1..]
                .iter()
                .map(|p| p.sampled_vs_base_bytes(mem_at))
                .fold(0i64, i64::saturating_add);
            headroom_extra(phys_avail, pc_delta, PHYS_HEADROOM_FLOOR)
        }
        None => usize::MAX,
    };

    for k in 0..4 {
        let max_extra = if k == Kind::Card as usize {
            match card_vram_sample {
                Some(Some((figures, sampled_at))) => {
                    card_vram_extra(Some(figures), pools[k].sampled_vs_base_bytes(sampled_at))
                }
                Some(None) => 0,
                None => MAX_BURST_SPARES,
            }
        } else {
            MAX_BURST_SPARES
        };
        released[k].extend(pools[k].trim_empty(now, MIN_EMPTY_SPARES + max_extra));
    }

    let pc_cap = MAX_PC_BURST_SPARES.min(total_phys_cap);
    trim_aggregate(pools, &mut released, 1..4, pc_cap);
    trim_aggregate(pools, &mut released, 0..4, total_commit_cap);

    released
}

static POOLS: Mutex<[Pool; 4]> = Mutex::new(
    [const { Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) } }; 4],
);

/// Per-kind slow-path serialization for `CreateHeap` (strict lock order:
/// `CREATE_LOCKS[kind] -> POOLS`; never acquired while holding `POOLS`).
static CREATE_LOCKS: [Mutex<()>; 4] = [const { Mutex::new(()) }; 4];

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; 4]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Drops released heaps outside `POOLS` and accounts them in `hostmem`/`COUNT`.
fn release_heaps(kind: Kind, released: Vec<Heap>) {
    if released.is_empty() {
        return;
    }
    let place = kind.place();
    for h in released {
        crate::hostmem::heap_of_pieces_gone(place, HEAP);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

fn log_creation_notice(kind: Kind, error: Option<HRESULT>, notice: Option<CreationNotice>) {
    match notice {
        Some(CreationNotice::OutOfMemory) => tracing::warn!(
            kind = kind as usize,
            cooldown = ?HEAP_RETRY_DELAY,
            "out of memory creating a heap for placed buffers; pausing heap creation of this kind"
        ),
        Some(CreationNotice::Refused) => tracing::warn!(
            kind = kind as usize,
            ?error,
            "no heap for placed buffers; disabling heap creation of this kind"
        ),
        None => (),
    }
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Taken<T> {
    heap: T,
    number: usize,
    at: u64,
    created: bool,
}

/// Core fast-path lookup, per-kind slow-path serialization (`create_locks[kind]
/// -> pools_lock`), OOM empty-spare drain with one retry, and `HeapCreation`
/// state transitions, decoupled from D3D12 `CreateHeap` so unit tests can
/// verify every OOM, rescue, and refusal path without a GPU.
#[allow(
    clippy::too_many_arguments,
    reason = "pure test seam decoupling CreateHeap, accounting hooks, and clock from D3D12"
)]
fn take_with_create<T: Clone>(
    pools_lock: &Mutex<[Pool<T>; 4]>,
    create_locks: &[Mutex<()>; 4],
    kind: Kind,
    len: u64,
    mut make_heap: impl FnMut() -> Result<T, Option<HRESULT>>,
    mut on_created: impl FnMut(&T),
    mut on_release: impl FnMut(Kind, Vec<Heap<T>>),
    mut on_notice: impl FnMut(Kind, Option<HRESULT>, Option<CreationNotice>),
    mut on_recovered: impl FnMut(Kind),
    mut now: impl FnMut() -> Instant,
) -> Option<Taken<T>> {
    {
        let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
        let pool = &mut pools[kind as usize];
        if let Some((heap, number, at)) = pool.try_take(len) {
            return Some(Taken { heap, number, at, created: false });
        }
        if !pool.creation.can_begin(&mut now) {
            return None;
        }
    }
    let _creating = create_locks[kind as usize].lock().unwrap_or_else(|e| e.into_inner());
    let attempt = {
        let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
        match pools[kind as usize].request(len, &mut now)? {
            HeapRequest::Existing(heap, number, at) => {
                return Some(Taken { heap, number, at, created: false });
            }
            HeapRequest::Grow(attempt) => attempt,
        }
    };
    let heap = match make_heap() {
        Ok(heap) => heap,
        Err(error) if error == Some(HRESULT(crate::object::E_OUTOFMEMORY)) => {
            // Re-check this pool for concurrently freed space, or drain all
            // idle empty spares across every kind outside `pools_lock` and retry once.
            let drained: [Vec<Heap<T>>; 4] = {
                let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((heap, number, at)) = pools[kind as usize].try_take(len) {
                    let notice = pools[kind as usize].creation.failed(attempt, error, &mut now);
                    drop(pools);
                    on_notice(kind, error, notice);
                    return Some(Taken { heap, number, at, created: false });
                }
                std::array::from_fn(|k| pools[k].drain_empty())
            };
            let mut any_drained = false;
            for (k, heaps) in drained.into_iter().enumerate() {
                if !heaps.is_empty() {
                    any_drained = true;
                    on_release(Kind::ALL[k], heaps);
                }
            }
            let retry = if any_drained { make_heap() } else { Err(error) };
            match retry {
                Ok(heap) => heap,
                Err(final_err) => {
                    let (rescued, notice) = {
                        let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
                        let pool = &mut pools[kind as usize];
                        let rescued = pool
                            .try_take(len)
                            .map(|(heap, number, at)| Taken { heap, number, at, created: false });
                        let notice = pool.creation.failed(attempt, final_err, &mut now);
                        (rescued, notice)
                    };
                    on_notice(kind, final_err, notice);
                    return rescued;
                }
            }
        }
        Err(error) => {
            let notice = {
                let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
                pools[kind as usize].creation.failed(attempt, error, &mut now)
            };
            on_notice(kind, error, notice);
            return None;
        }
    };
    let created_at = now();
    on_created(&heap);
    let made = Heap {
        heap: heap.clone(),
        free: Free::first_taken(HEAP, len),
        created_at,
        empty_since: None,
    };
    let (number, recovered) = {
        let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
        let pool = &mut pools[kind as usize];
        let number = pool.install(made);
        let recovered = pool.creation.succeeded(attempt);
        (number, recovered)
    };
    if recovered {
        on_recovered(kind);
    }
    Some(Taken { heap, number, at: 0, created: true })
}

/// A piece of `len` bytes of a heap of `kind`: the heap, its number and the
/// offset. Taken from the fullest heap with a free piece that long (LIFO among
/// empty spares), first fit within it; a heap is made when none has room.
///
/// `POOLS` protects the table only: on a miss, `POOLS` is dropped before
/// taking `CREATE_LOCKS[kind]` and re-checking `POOLS`, so concurrent misses
/// share one 128 MiB `CreateHeap` without blocking `put_back`, `trim_idle`,
/// or fast-path hits on any kind. On `E_OUTOFMEMORY`, idle empty spares across
/// all kinds are drained outside `POOLS` for one immediate retry before
/// entering the cooldown pause.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: match kind {
            Kind::Card => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let taken = take_with_create(
        &POOLS,
        &CREATE_LOCKS,
        kind,
        len,
        || {
            let mut heap: Option<ID3D12Heap> = None;
            // SAFETY: plain creation.
            let made = unsafe { device.CreateHeap(&desc, &mut heap) };
            match made {
                Ok(()) => heap.map(SendHeap).ok_or(None),
                Err(err) => Err(Some(err.code())),
            }
        },
        |heap| {
            crate::hostmem::heap_of_pieces(kind.place(), HEAP);
            crate::residency::set_heap(
                device,
                &heap.0,
                if kind == Kind::Card {
                    crate::residency::Priority::Critical
                } else {
                    crate::residency::Priority::Low
                },
            );
            crate::host::name(&heap.0, || "a heap of placed buffers".into());
        },
        release_heaps,
        log_creation_notice,
        |kind| tracing::info!(kind = kind as usize, "heap creation for placed buffers resumed"),
        Instant::now,
    )?;
    if taken.created {
        crate::made::at("heap of placed buffers", HEAP);
    }
    Some((taken.heap.0, taken.number, taken.at))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty stays cached within the per-kind and aggregate burst-spare
/// caps; any excess is released immediately outside `POOLS`.
fn put_back(kind: usize, heap: usize, at: u64, len: u64) {
    let Some(kind_enum) = Kind::from_index(kind) else { return };
    let empty_count = pools()[kind].give_back(heap, at, len, Instant::now());
    if empty_count <= MIN_EMPTY_SPARES {
        return;
    }
    let card_vram_sample = if kind_enum == Kind::Card {
        Some(crate::cardmem::figures_with_sampled_at())
    } else {
        None
    };
    let host_mem = sample_host_headroom();
    let released = {
        let mut pools = pools();
        if pools[kind].empty_count() <= MIN_EMPTY_SPARES {
            return;
        }
        trim_pools(&mut pools, None, card_vram_sample, host_mem)
    };
    for (k, heaps) in released.into_iter().enumerate() {
        release_heaps(Kind::ALL[k], heaps);
    }
}

/// Submission-driven periodic sweep (`crate::host::sweep`): releases empty
/// burst-spare heaps that have stayed empty for [`EMPTY_IDLE_HOLD`] or exceed
/// current VRAM, physical RAM, or growable Windows commit headroom caps.
/// Always keeps one permanent empty spare per kind.
pub(crate) fn trim_idle() {
    let needs: [bool; 4] = {
        let pools = pools();
        std::array::from_fn(|k| pools[k].empty_count() > MIN_EMPTY_SPARES)
    };
    if !needs.iter().any(|&n| n) {
        return;
    }
    let card_vram_sample = if needs[Kind::Card as usize] {
        Some(crate::cardmem::figures_with_sampled_at())
    } else {
        None
    };
    let host_mem = sample_host_headroom();
    let now = Instant::now();
    let released = {
        let mut pools = pools();
        trim_pools(&mut pools, Some(now), card_vram_sample, host_mem)
    };
    for (k, heaps) in released.into_iter().enumerate() {
        release_heaps(Kind::ALL[k], heaps);
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = piece_len(size)?;
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind as usize, self.number, self.at, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, len: u64) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, pool })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const OOM: Option<HRESULT> = Some(HRESULT(crate::object::E_OUTOFMEMORY));

    fn unexpected_clock() -> Instant {
        panic!("this creation state should not need the clock");
    }

    #[test]
    fn out_of_memory_allows_one_retry_per_cooldown_until_recovered() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(creation.begin(unexpected_clock), Some(attempt));
        assert_eq!(
            creation.failed(attempt, OOM, || start),
            Some(CreationNotice::OutOfMemory)
        );

        let due = start + HEAP_RETRY_DELAY;
        assert_eq!(creation.begin(|| due - Duration::from_millis(1)), None);
        let retry = creation.begin(|| due).unwrap();
        assert_eq!(creation.begin(unexpected_clock), None);

        let failed_at = due + HEAP_RETRY_DELAY;
        assert_eq!(creation.failed(retry, OOM, || failed_at), None);
        let next_due = failed_at + HEAP_RETRY_DELAY;
        assert_eq!(creation.begin(|| next_due - Duration::from_millis(1)), None);
        let retry = creation.begin(|| next_due).unwrap();
        assert_eq!(creation.begin(unexpected_clock), None);
        assert!(creation.succeeded(retry));

        let successful = creation.begin(unexpected_clock).unwrap();
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(successful, attempt);
        assert!(!creation.succeeded(successful));
        assert_eq!(
            creation.failed(attempt, OOM, || next_due),
            Some(CreationNotice::OutOfMemory)
        );
    }

    #[test]
    fn outstanding_creations_cannot_change_a_newer_retry_epoch() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        let attempt = creation.begin(unexpected_clock).unwrap();
        let early_oom = creation.begin(unexpected_clock).unwrap();
        let early_ok = creation.begin(unexpected_clock).unwrap();
        let late_ok = creation.begin(unexpected_clock).unwrap();
        let late_oom = creation.begin(unexpected_clock).unwrap();
        let after_recovery_oom = creation.begin(unexpected_clock).unwrap();
        assert_eq!(
            creation.failed(attempt, OOM, || start),
            Some(CreationNotice::OutOfMemory)
        );
        assert_eq!(creation.failed(early_oom, OOM, unexpected_clock), None);
        assert!(!creation.succeeded(early_ok));

        let retry = creation.begin(|| start + HEAP_RETRY_DELAY).unwrap();
        assert!(!creation.succeeded(late_ok));
        assert_eq!(creation.failed(late_oom, OOM, unexpected_clock), None);
        assert_eq!(creation.begin(unexpected_clock), None);
        assert!(creation.succeeded(retry));
        assert_eq!(creation.failed(after_recovery_oom, OOM, unexpected_clock), None);
        assert_eq!(creation.begin(unexpected_clock), Some(retry));
    }

    #[test]
    fn a_freed_range_bypasses_growth_during_cooldown_and_retry() {
        let start = Instant::now();
        let mut pool = Pool {
            heaps: vec![Some(Heap {
                heap: 17u8,
                free: Free::first_taken(HEAP, HEAP),
                created_at: start,
                empty_since: None,
            })],
            creation: HeapCreation::Ready(0),
        };
        let growth = |pool: &mut Pool<u8>, now| match pool.request(STEP, || now) {
            Some(HeapRequest::Grow(epoch)) => epoch,
            _ => panic!("expected to begin a heap creation"),
        };
        let initial_oom = growth(&mut pool, start);
        let old_oom = growth(&mut pool, start);
        let old_success = growth(&mut pool, start);
        assert_eq!(pool.creation.failed(initial_oom, OOM, || start), Some(CreationNotice::OutOfMemory));

        let first_due = start + HEAP_RETRY_DELAY;
        let failed_retry = growth(&mut pool, first_due);
        assert_eq!(pool.creation.failed(failed_retry, OOM, || first_due), None);
        assert_eq!(pool.creation.failed(old_oom, OOM, unexpected_clock), None);

        let reuse = |pool: &mut Pool<u8>| {
            pool.heaps[0].as_mut().unwrap().free.give_back(STEP, STEP);
            assert_eq!(pool.request(STEP, unexpected_clock), Some(HeapRequest::Existing(17, 0, STEP)));
        };
        reuse(&mut pool);
        let next_due = first_due + HEAP_RETRY_DELAY;
        assert_eq!(pool.request(STEP, || next_due - Duration::from_millis(1)), None);
        let active = growth(&mut pool, next_due);
        assert!(!pool.creation.succeeded(old_success));
        reuse(&mut pool);
        assert_eq!(pool.request(STEP, unexpected_clock), None);
        assert!(pool.creation.succeeded(active));
        assert_eq!(pool.request(STEP, unexpected_clock), Some(HeapRequest::Grow(active)));
    }

    #[test]
    fn a_permanent_failure_wins_over_an_outstanding_retry_for_its_kind() {
        let start = Instant::now();
        let invalid = Some(HRESULT(crate::object::E_INVALIDARG));
        for failure in [invalid, None] {
            let [mut creation, mut other_kind] = [HeapCreation::Ready(0), HeapCreation::Ready(0)];
            let attempt = creation.begin(unexpected_clock).unwrap();
            let will_refuse = creation.begin(unexpected_clock).unwrap();
            let second_refusal = creation.begin(unexpected_clock).unwrap();
            assert_eq!(
                creation.failed(attempt, OOM, || start),
                Some(CreationNotice::OutOfMemory)
            );
            let retry = creation.begin(|| start + HEAP_RETRY_DELAY).unwrap();
            assert_eq!(
                creation.failed(will_refuse, failure, unexpected_clock),
                Some(CreationNotice::Refused)
            );
            assert!(!creation.succeeded(retry));
            assert_eq!(creation.failed(second_refusal, failure, unexpected_clock), None);
            assert_eq!(creation.begin(unexpected_clock), None);
            assert_eq!(other_kind.begin(unexpected_clock), Some(0));
        }
    }

    #[test]
    fn a_piece_is_whole_steps_up_to_the_largest() {
        assert_eq!(piece_len(0), Some(STEP));
        assert_eq!(piece_len(STEP + 1), Some(2 * STEP));
        assert_eq!(piece_len(MOST - 1), Some(MOST));
        assert_eq!(piece_len(MOST), Some(MOST));
        // Larger buffers are committed, not placed.
        assert_eq!(piece_len(MOST + 1), None);
    }

    /// A heap as large as its largest piece: that piece fills it and
    /// leaves no free piece behind.
    #[test]
    fn a_heap_filled_by_one_piece_is_empty_once_it_is_back() {
        let mut free = Free::first_taken(MOST, MOST);
        assert!(free.pieces.is_empty());
        assert!(!free.empty(MOST));
        assert_eq!(free.fit(STEP), None);
        free.give_back(0, MOST);
        assert!(free.empty(MOST));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &MOST)]);
    }

    #[test]
    fn a_heap_is_empty_only_after_its_last_piece_is_back() {
        let mut free = Free::first_taken(HEAP, STEP);
        let mut taken = vec![(0, STEP)];
        for len in [3 * STEP, 8 * STEP, 100 * STEP] {
            let (at, n) = free.fit(len).expect("room");
            free.take(at, n, len);
            taken.push((at, len));
        }
        // The rest of the heap, so that no byte is free.
        let (at, n) = free.fit(STEP).expect("room");
        free.take(at, n, n);
        taken.push((at, n));
        assert_eq!(free.bytes, 0);
        // Back out of order, the last one between two free pieces.
        for &i in &[0, 2, 4, 1] {
            let (at, len) = taken[i];
            free.give_back(at, len);
            assert!(!free.empty(HEAP));
        }
        let (at, len) = taken[3];
        free.give_back(at, len);
        assert!(free.empty(HEAP));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &HEAP)]);
    }

    fn figures(budget: u64, used: u64) -> crate::cardmem::Figures {
        crate::cardmem::Figures { budget, system: budget, used }
    }

    fn empty_pools() -> [Pool<u32>; 4] {
        std::array::from_fn(|_| Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) })
    }

    fn host_mem(commit: u64, phys: u64) -> HostHeadroom {
        HostHeadroom { commit: Some(commit), phys: Some(phys) }
    }

    /// The burst-spare ceiling (`target() - reserve()`) of a 15,200 MiB budget under this
    /// fork's card memory margin (`crate::cardmem::Figures::target`).
    fn sixteen_gib_ceiling() -> u64 {
        let f = figures(15_200 << 20, 0);
        f.target() - f.reserve()
    }

    #[test]
    fn card_vram_and_host_headroom_caps_scale_smoothly_without_sawtooth() {
        let commit_floor = crate::pipeline::DRAWN_LOW_COMMIT_HEADROOM_BYTES;
        let phys_floor = PHYS_HEADROOM_FLOOR;

        // Card with no reported figures keeps 0 extra burst spares (1 permanent spare).
        assert_eq!(card_vram_extra(None, 0), 0);
        // Tight 8 GiB card (target 7680 MiB, reserve 512 MiB -> ceiling 7168 MiB, used 7500 MiB): 0 extra.
        assert_eq!(card_vram_extra(Some(figures(8192 << 20, 7500 << 20)), 0), 0);
        // 32 GiB card with ample headroom: full per-kind burst cushion (3 extra).
        assert_eq!(card_vram_extra(Some(figures(31_419 << 20, 18_644 << 20)), 0), MAX_BURST_SPARES);
        // 16 GiB card (target 14250 MiB, reserve 950 MiB -> ceiling 13300 MiB). The samples below
        // are derived from that ceiling, so they keep their boundary if the margin moves; the
        // ceiling itself is pinned so a change to the card memory policy is caught here.
        let ceiling = sixteen_gib_ceiling();
        assert_eq!(ceiling, 13_300 << 20);
        // U_0 = 12700 MiB (600 MiB below ceiling -> 2 burst spares); fixed-point crediting
        // keeps cap stable at 2 whether 3 (sampled 13084 MiB) or 2 (sampled 12956 MiB) burst
        // spares were resident at sample time.
        let u0 = ceiling - (600 << 20);
        assert_eq!(card_vram_extra(Some(figures(15_200 << 20, u0 + 3 * HEAP)), (3 * HEAP) as i64), 2);
        assert_eq!(card_vram_extra(Some(figures(15_200 << 20, u0 + 2 * HEAP)), (2 * HEAP) as i64), 2);
        // A sample 512 MiB below the ceiling (12788 MiB) allows 2 extra spares on its own; post-sample
        // non-burst allocations (negative delta = -384 MiB) increase effective base_used
        // (12788 + 384 = 13172 MiB -> 128 MiB below ceiling < 256 MiB) and collapse extra spares to 0.
        let before_burst = figures(15_200 << 20, ceiling - (512 << 20));
        assert_eq!(card_vram_extra(Some(before_burst), 0), 2);
        assert_eq!(card_vram_extra(Some(before_burst), -((3 * HEAP) as i64)), 0);
        // True VRAM pressure (U_0 = 13200 MiB -> 100 MiB below ceiling; sampled 13584 MiB)
        // collapses to 0 extra burst spares.
        let pressed = ceiling - (100 << 20);
        assert_eq!(card_vram_extra(Some(figures(15_200 << 20, pressed + 3 * HEAP)), (3 * HEAP) as i64), 0);

        // Commit and physical RAM floors collapse burst allowance to 0 at or below floor,
        // and reach a stable fixed point when resident burst spares are credited.
        assert_eq!(headroom_extra(commit_floor, 0, commit_floor), 0);
        assert_eq!(headroom_extra(commit_floor - (512 << 20), (3 * HEAP) as i64, commit_floor), 0);
        assert_eq!(headroom_extra(commit_floor + (216 << 20), (3 * HEAP) as i64, commit_floor), 2);
        assert_eq!(headroom_extra(commit_floor + (344 << 20), (2 * HEAP) as i64, commit_floor), 2);
        assert_eq!(headroom_extra(phys_floor, 0, phys_floor), 0);
        assert_eq!(headroom_extra(phys_floor + 2 * HEADROOM_PER_BURST_SPARE, 0, phys_floor), 2);
    }

    #[test]
    fn pool_reuses_empty_spares_lifo_and_trims_expired_or_excess_oldest_first() {
        let mut pool: Pool<u32> = Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) };
        let t0 = Instant::now();
        let created = [t0, t0, t0, t0 + Duration::from_secs(5)];
        let ids: Vec<usize> = (0u32..4)
            .map(|tag| {
                pool.install(Heap {
                    heap: tag,
                    free: Free::first_taken(HEAP, STEP),
                    created_at: created[tag as usize],
                    empty_since: None,
                })
            })
            .collect();
        assert_eq!(pool.give_back(ids[0], 0, STEP, t0), 1);
        assert_eq!(pool.give_back(ids[1], 0, STEP, t0 + Duration::from_secs(2)), 2);
        assert_eq!(pool.give_back(ids[2], 0, STEP, t0 + Duration::from_secs(4)), 3);
        assert_eq!(pool.give_back(ids[3], 0, STEP, t0 + Duration::from_secs(6)), 4);

        // 4 total empty heaps -> base_heaps = 1 (permanent spare).
        // At t0 + 1s, 3 heaps existed -> delta = (3 - 1) * HEAP = +2 * HEAP.
        // At t0 + 6s, all 4 existed -> delta = (4 - 1) * HEAP = +3 * HEAP.
        assert_eq!(pool.sampled_vs_base_bytes(t0 + Duration::from_secs(1)), (2 * HEAP) as i64);
        assert_eq!(pool.sampled_vs_base_bytes(t0 + Duration::from_secs(6)), (3 * HEAP) as i64);

        // LIFO reuse picks the most recently emptied spare (tag 3) and clears its empty_since.
        let (tag, idx, at) = pool.try_take(STEP).expect("reuses newest empty spare");
        assert_eq!((tag, idx, at), (3, ids[3], 0));
        assert_eq!(pool.empty_count(), 3);
        assert!(pool.heaps[ids[3]].as_ref().unwrap().empty_since.is_none());

        // Partial heap (tag 3) is preferred over all empty spares (tags 0, 1, 2).
        let (tag2, idx2, _) = pool.try_take(STEP).expect("prefers fullest non-empty heap");
        assert_eq!((tag2, idx2), (3, ids[3]));

        // At t0 + 11s, tag 0 (empty 11s) expires while tags 1 (9s) and 2 (7s) stay cached.
        let dropped = pool.trim_empty(Some(t0 + Duration::from_secs(11)), 4);
        assert_eq!(dropped.iter().map(|h| h.heap).collect::<Vec<_>>(), [0]);
        assert_eq!(pool.empty_count(), 2);

        // Pressure drops max_empty to 1: tag 1 (older) is evicted, tag 2 (newest) stays.
        let dropped = pool.trim_empty(None, 1);
        assert_eq!(dropped.iter().map(|h| h.heap).collect::<Vec<_>>(), [1]);
        assert_eq!(pool.empty_count(), 1);

        // The 1 permanent spare (tag 2) survives idle expiry, and is reclaimed only by drain_empty.
        assert!(pool.trim_empty(Some(t0 + Duration::from_secs(600)), 1).is_empty());
        assert_eq!(pool.empty_count(), 1);
        let drained = pool.drain_empty();
        assert_eq!(drained.iter().map(|h| h.heap).collect::<Vec<_>>(), [2]);
        assert_eq!(pool.empty_count(), 0);
        assert!(pool.heaps[ids[3]].is_some());
    }

    #[test]
    fn trim_pools_accounts_for_non_burst_heaps_created_after_cached_vram_sample() {
        let mut pools = empty_pools();
        let t0 = Instant::now();
        // At t0, Card had 0 heaps and 512 MiB below ceiling (13300 - 12788 = 512 MiB): on its own,
        // room for 2 extra spares.
        let sample = figures(15_200 << 20, sixteen_gib_ceiling() - (512 << 20));
        assert_eq!(card_vram_extra(Some(sample), 0), 2);
        // Within the same frame (t0 + 10ms), a burst creates 5 Card heaps: 2 live + 1 permanent
        // spare + 2 burst spares. Effective headroom at 0 burst spares is 512 - 384 = 128 MiB (< 256 MiB),
        // so both burst spares must be trimmed immediately instead of overshooting VRAM.
        let t1 = t0 + Duration::from_millis(10);
        for tag in 0u32..5 {
            let id = pools[Kind::Card as usize].install(Heap {
                heap: tag,
                free: Free::first_taken(HEAP, STEP),
                created_at: t1,
                empty_since: None,
            });
            if tag >= 2 {
                pools[Kind::Card as usize].give_back(id, 0, STEP, t1 + Duration::from_millis(tag as u64));
            }
        }
        assert_eq!(pools[Kind::Card as usize].sampled_vs_base_bytes(t0), -((3 * HEAP) as i64));
        let released = trim_pools(
            &mut pools,
            None,
            Some(Some((sample, t0))),
            (host_mem(64 << 30, 64 << 30), t1),
        );
        assert_eq!(released[Kind::Card as usize].iter().map(|h| h.heap).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(pools[Kind::Card as usize].empty_count(), MIN_EMPTY_SPARES);
    }

    #[test]
    fn aggregate_pc_burst_cap_and_pressure_bypass_evict_globally_oldest_before_expiry() {
        let mut pools = empty_pools();
        let t0 = Instant::now();
        // Empty 3 heaps in each of Upload (1), ReadBack (2), and Shared (3) inside the 10s hold
        // window (6 aggregate PC burst spares > MAX_PC_BURST_SPARES = 4) with staggered times.
        let mut next_tag = 0u32;
        let mut add_empty = |pools: &mut [Pool<u32>; 4], kind: Kind, emptied_at: Instant| {
            let tag = next_tag;
            next_tag += 1;
            let id = pools[kind as usize].install(Heap {
                heap: tag,
                free: Free::first_taken(HEAP, STEP),
                created_at: t0,
                empty_since: None,
            });
            pools[kind as usize].give_back(id, 0, STEP, emptied_at);
            tag
        };

        // Upload: tags 0 (t+1s), 1 (t+4s), 2 (t+7s)
        let u0 = add_empty(&mut pools, Kind::Upload, t0 + Duration::from_secs(1));
        let _u1 = add_empty(&mut pools, Kind::Upload, t0 + Duration::from_secs(4));
        let _u2 = add_empty(&mut pools, Kind::Upload, t0 + Duration::from_secs(7));
        // ReadBack: tags 3 (t+2s), 4 (t+5s), 5 (t+8s)
        let r0 = add_empty(&mut pools, Kind::ReadBack, t0 + Duration::from_secs(2));
        let _r1 = add_empty(&mut pools, Kind::ReadBack, t0 + Duration::from_secs(5));
        let _r2 = add_empty(&mut pools, Kind::ReadBack, t0 + Duration::from_secs(8));
        // Shared: tags 6 (t+3s), 7 (t+6s), 8 (t+9s)
        let _s0 = add_empty(&mut pools, Kind::Shared, t0 + Duration::from_secs(3));
        let _s1 = add_empty(&mut pools, Kind::Shared, t0 + Duration::from_secs(6));
        let _s2 = add_empty(&mut pools, Kind::Shared, t0 + Duration::from_secs(9));
        // Card: 3 empty heaps (2 burst spares) at t+1s, t+5s, t+8s
        let _c0 = add_empty(&mut pools, Kind::Card, t0 + Duration::from_secs(1));
        let _c1 = add_empty(&mut pools, Kind::Card, t0 + Duration::from_secs(5));
        let _c2 = add_empty(&mut pools, Kind::Card, t0 + Duration::from_secs(8));

        // Ample RAM & commit, inside 10s hold (now = None, like put_back):
        // PC burst spares drop from 6 -> MAX_PC_BURST_SPARES (4), evicting globally oldest u0 and r0,
        // while Card's VRAM spares stay untouched when card_vram_sample = None.
        let ample = (host_mem(64 << 30, 64 << 30), t0 + Duration::from_secs(9));
        let released = trim_pools(&mut pools, None, None, ample);
        assert_eq!(released[Kind::Upload as usize].iter().map(|h| h.heap).collect::<Vec<_>>(), [u0]);
        assert_eq!(released[Kind::ReadBack as usize].iter().map(|h| h.heap).collect::<Vec<_>>(), [r0]);
        assert!(released[Kind::Shared as usize].is_empty());
        assert!(released[Kind::Card as usize].is_empty());
        assert_eq!(pools[1..].iter().map(Pool::burst_count).sum::<usize>(), MAX_PC_BURST_SPARES);
        assert_eq!(pools[Kind::Card as usize].burst_count(), 2);

        // Low physical RAM (< PHYS_HEADROOM_FLOOR) collapses all PC burst spares immediately
        // while preserving 1 permanent warm spare in every PC kind and keeping Card burst spares
        // when commit headroom is still ample.
        let low_phys = (
            host_mem(64 << 30, PHYS_HEADROOM_FLOOR - (512 << 20)),
            t0 + Duration::from_secs(9),
        );
        let released = trim_pools(&mut pools, None, None, low_phys);
        assert_eq!(pools[1..].iter().map(Pool::burst_count).sum::<usize>(), 0);
        for k in 1..4 {
            assert_eq!(pools[k].empty_count(), MIN_EMPTY_SPARES);
        }
        assert_eq!(released[1..].iter().map(Vec::len).sum::<usize>(), MAX_PC_BURST_SPARES);
        assert_eq!(pools[Kind::Card as usize].burst_count(), 2);

        // Low growable commit headroom (< DRAWN_LOW_COMMIT_HEADROOM_BYTES) collapses Card burst
        // spares too, still keeping 1 permanent warm spare.
        let low_commit = (
            host_mem(crate::pipeline::DRAWN_LOW_COMMIT_HEADROOM_BYTES - (512 << 20), 64 << 30),
            t0 + Duration::from_secs(9),
        );
        let released = trim_pools(&mut pools, None, None, low_commit);
        assert_eq!(released[Kind::Card as usize].len(), 2);
        assert_eq!(pools[Kind::Card as usize].empty_count(), MIN_EMPTY_SPARES);
    }

    #[test]
    fn take_with_create_drains_spares_on_oom_and_never_wedges_retrying() {
        let t0 = Instant::now();
        let pools_lock = Mutex::new(empty_pools());
        let create_locks: [Mutex<()>; 4] = std::array::from_fn(|_| Mutex::new(()));

        // Seed Upload with one empty permanent spare and Card in Cooling (due at t0 + HEAP_RETRY_DELAY).
        {
            let mut pools = pools_lock.lock().unwrap();
            let id = pools[Kind::Upload as usize].install(Heap {
                heap: 10u32,
                free: Free::first_taken(HEAP, STEP),
                created_at: t0,
                empty_since: None,
            });
            pools[Kind::Upload as usize].give_back(id, 0, STEP, t0);
            let attempt = pools[Kind::Card as usize].creation.begin(|| t0).unwrap();
            assert_eq!(
                pools[Kind::Card as usize].creation.failed(attempt, OOM, || t0),
                Some(CreationNotice::OutOfMemory)
            );
        }

        // Case 1: Retrying Card hits OOM on first attempt -> drains Upload's spare -> retry succeeds
        // and recovers HeapCreation::Retrying back to Ready.
        let t_retry = t0 + HEAP_RETRY_DELAY;
        let mut calls = 0u32;
        let mut drained_kinds = Vec::new();
        let mut recovered = Vec::new();
        let got = take_with_create(
            &pools_lock,
            &create_locks,
            Kind::Card,
            STEP,
            || {
                calls += 1;
                if calls == 1 { Err(OOM) } else { Ok(99u32) }
            },
            |_| {},
            |kind, heaps| drained_kinds.push((kind as usize, heaps.len())),
            |_, _, _| panic!("unexpected creation notice when retry succeeds"),
            |kind| recovered.push(kind as usize),
            || t_retry,
        );
        assert_eq!(got, Some(Taken { heap: 99, number: 0, at: 0, created: true }));
        assert_eq!(calls, 2);
        assert_eq!(drained_kinds, [(Kind::Upload as usize, 1)]);
        assert_eq!(recovered, [Kind::Card as usize]);
        assert!(pools_lock.lock().unwrap()[Kind::Card as usize].creation.can_begin(|| t_retry));

        // Case 2: Card enters Cooling -> Retrying, make_heap OOMs while another thread frees space
        // in Card -> try_take rescues the caller AND settles Retrying -> Cooling (never wedged).
        {
            let mut pools = pools_lock.lock().unwrap();
            // Fill Card heap 0 completely so the next take misses and triggers growth.
            let (at, n) = pools[Kind::Card as usize].heaps[0].as_ref().unwrap().free.fit(HEAP - STEP).unwrap();
            pools[Kind::Card as usize].heaps[0].as_mut().unwrap().free.take(at, n, HEAP - STEP);
            let attempt = pools[Kind::Card as usize].creation.begin(|| t_retry).unwrap();
            pools[Kind::Card as usize].creation.failed(attempt, OOM, || t_retry);
        }
        let t_retry2 = t_retry + HEAP_RETRY_DELAY;
        let rescued = take_with_create(
            &pools_lock,
            &create_locks,
            Kind::Card,
            STEP,
            || {
                // Simulate concurrent put_back freeing STEP in Card heap 0 during CreateHeap OOM.
                pools_lock.lock().unwrap()[Kind::Card as usize].give_back(0, 0, STEP, t_retry2);
                Err(OOM)
            },
            |_| {},
            |_, _| panic!("should not drain other pools when own pool already rescued"),
            |_, _, _| {},
            |_| panic!("rescue after OOM must not report recovery"),
            || t_retry2,
        );
        assert_eq!(rescued, Some(Taken { heap: 99, number: 0, at: 0, created: false }));
        // Confirm Retrying was settled to Cooling (not wedged): false before delay, true at delay.
        assert!(!pools_lock.lock().unwrap()[Kind::Card as usize].creation.can_begin(|| t_retry2));
        assert!(
            pools_lock.lock().unwrap()[Kind::Card as usize]
                .creation
                .can_begin(|| t_retry2 + HEAP_RETRY_DELAY)
        );

        // Case 3: Drain-then-retry still OOMs -> settles Cooling and returns None (no wedge).
        {
            let mut pools = pools_lock.lock().unwrap();
            let id = pools[Kind::Upload as usize].install(Heap {
                heap: 55u32,
                free: Free::first_taken(HEAP, STEP),
                created_at: t0,
                empty_since: None,
            });
            pools[Kind::Upload as usize].give_back(id, 0, STEP, t0);
        }
        let t_retry3 = t_retry2 + HEAP_RETRY_DELAY;
        let mut oom_calls = 0u32;
        let mut drained_retry = Vec::new();
        let mut retry_notices = Vec::new();
        let failed_after_drain = take_with_create(
            &pools_lock,
            &create_locks,
            Kind::Card,
            STEP,
            || {
                oom_calls += 1;
                Err(OOM)
            },
            |_| {},
            |kind, heaps| drained_retry.push((kind as usize, heaps.len())),
            |kind, err, notice| retry_notices.push((kind as usize, err, notice)),
            |_| panic!("failed retry must not report recovery"),
            || t_retry3,
        );
        assert_eq!(failed_after_drain, None);
        assert_eq!(oom_calls, 2);
        assert_eq!(drained_retry, [(Kind::Upload as usize, 1)]);
        // Retrying -> Cooling emits no duplicate OutOfMemory notice and cools for HEAP_RETRY_DELAY.
        assert_eq!(retry_notices, [(Kind::Card as usize, OOM, None)]);
        assert!(!pools_lock.lock().unwrap()[Kind::Card as usize].creation.can_begin(|| t_retry3));
        assert!(
            pools_lock.lock().unwrap()[Kind::Card as usize]
                .creation
                .can_begin(|| t_retry3 + HEAP_RETRY_DELAY)
        );

        // Case 4: Non-OOM failure (E_INVALIDARG) does not drain empty spares and latches Refused.
        {
            let mut pools = pools_lock.lock().unwrap();
            let id = pools[Kind::ReadBack as usize].install(Heap {
                heap: 77u32,
                free: Free::first_taken(HEAP, STEP),
                created_at: t0,
                empty_since: None,
            });
            pools[Kind::ReadBack as usize].give_back(id, 0, STEP, t0);
        }
        let invalid = Some(HRESULT(crate::object::E_INVALIDARG));
        let mut notices = Vec::new();
        let failed = take_with_create(
            &pools_lock,
            &create_locks,
            Kind::Shared,
            STEP,
            || Err(invalid),
            |_| {},
            |_, _| panic!("non-OOM error must not drain spares"),
            |kind, err, notice| notices.push((kind as usize, err, notice)),
            |_| {},
            || t_retry3,
        );
        assert_eq!(failed, None);
        assert_eq!(notices, [(Kind::Shared as usize, invalid, Some(CreationNotice::Refused))]);
        assert_eq!(pools_lock.lock().unwrap()[Kind::ReadBack as usize].empty_count(), 1);
        assert!(!pools_lock.lock().unwrap()[Kind::Shared as usize].creation.can_begin(|| t_retry3));
    }

    #[test]
    fn concurrent_slow_path_misses_share_one_heap_creation() {
        use std::sync::{Arc, Barrier};

        let threads = 8usize;
        let pools_lock = Arc::new(Mutex::new(empty_pools()));
        let create_locks: Arc<[Mutex<()>; 4]> =
            Arc::new(std::array::from_fn(|_| Mutex::new(())));
        let barrier = Arc::new(Barrier::new(threads));
        let created = Arc::new(AtomicU32::new(0));

        let results: Vec<Taken<u32>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    let pools_lock = Arc::clone(&pools_lock);
                    let create_locks = Arc::clone(&create_locks);
                    let barrier = Arc::clone(&barrier);
                    let created = Arc::clone(&created);
                    s.spawn(move || {
                        barrier.wait();
                        take_with_create(
                            &pools_lock,
                            &create_locks,
                            Kind::Upload,
                            STEP,
                            || {
                                let id = created.fetch_add(1, Ordering::Relaxed) + 1;
                                Ok(id)
                            },
                            |_| {},
                            |_, _| {},
                            |_, _, _| {},
                            |_| {},
                            Instant::now,
                        )
                        .expect("every thread gets a piece")
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

        assert_eq!(created.load(Ordering::Relaxed), 1, "only one 128 MiB heap created under contention");
        assert_eq!(results.iter().filter(|t| t.created).count(), 1);
        let mut offsets: Vec<u64> = results
            .iter()
            .map(|t| {
                assert_eq!((t.heap, t.number), (1, 0));
                t.at
            })
            .collect();
        offsets.sort_unstable();
        let expected: Vec<u64> = (0..threads as u64).map(|i| i * STEP).collect();
        assert_eq!(offsets, expected);
        let pools = pools_lock.lock().unwrap();
        assert_eq!(pools[Kind::Upload as usize].heaps.iter().flatten().count(), 1);
        assert_eq!(
            pools[Kind::Upload as usize].heaps[0].as_ref().unwrap().free.bytes,
            HEAP - (threads as u64) * STEP
        );
    }

    #[test]
    fn can_begin_matches_heap_creation_readiness_without_mutating_state() {
        let start = Instant::now();
        let mut creation = HeapCreation::Ready(0);
        assert!(creation.can_begin(unexpected_clock));
        let attempt = creation.begin(unexpected_clock).unwrap();
        assert_eq!(creation.failed(attempt, OOM, || start), Some(CreationNotice::OutOfMemory));
        let due = start + HEAP_RETRY_DELAY;
        assert!(!creation.can_begin(|| due - Duration::from_millis(1)));
        // Calling can_begin at `due` returns true without consuming the retry slot.
        assert!(creation.can_begin(|| due));
        let retry = creation.begin(|| due).unwrap();
        assert!(!creation.can_begin(unexpected_clock));
        assert!(creation.succeeded(retry));
        assert!(creation.can_begin(unexpected_clock));
        assert_eq!(creation.failed(retry, None, unexpected_clock), Some(CreationNotice::Refused));
        assert!(!creation.can_begin(unexpected_clock));
    }
}

/// Releases every empty heap across all buffer pools, each kind's warm spare
/// included, instead of keeping the spares [`put_back`] and [`trim_idle`]
/// keep: this fork's reclaim under DXGI over-budget VRAM pressure and on a
/// paging cliff (`crate::host`'s `reclaim_over_budget`). The heaps released
/// and their bytes. Each kind's heap creation state is left as it is.
pub(crate) fn trim_empty() -> (usize, u64) {
    drain_every_empty(&POOLS, release_heaps)
}

/// [`trim_empty`] over `pools_lock`: every empty heap of each kind is taken
/// out under the lock ([`Pool::drain_empty`]), then handed to `on_release`
/// once per kind that had any, with the lock let go, as every release of a
/// heap is ([`release_heaps`] counts it in `crate::hostmem` and the line of
/// `crate::made`). Occupied heaps keep their numbers and pieces.
fn drain_every_empty<T>(
    pools_lock: &Mutex<[Pool<T>; 4]>,
    mut on_release: impl FnMut(Kind, Vec<Heap<T>>),
) -> (usize, u64) {
    let drained: [Vec<Heap<T>>; 4] = {
        let mut pools = pools_lock.lock().unwrap_or_else(|e| e.into_inner());
        std::array::from_fn(|k| pools[k].drain_empty())
    };
    let count: usize = drained.iter().map(Vec::len).sum();
    for (k, heaps) in drained.into_iter().enumerate() {
        if !heaps.is_empty() {
            on_release(Kind::ALL[k], heaps);
        }
    }
    (count, count as u64 * HEAP)
}

/// This fork's cases for the allocator ported above: the over-budget drain
/// beside the idle trim and the out-of-memory rescue, and the limits the
/// three keep. Local pools of tagged fakes, a supplied clock, no device.
#[cfg(test)]
mod trim_tests {
    use std::collections::BTreeSet;

    use super::*;

    const OOM: Option<HRESULT> = Some(HRESULT(crate::object::E_OUTOFMEMORY));

    #[test]
    fn trim_empty_is_safe_on_empty_pools() {
        assert_eq!(trim_empty(), (0, 0));
    }

    fn no_pools() -> [Pool<u32>; 4] {
        std::array::from_fn(|_| Pool { heaps: Vec::new(), creation: HeapCreation::Ready(0) })
    }

    /// A heap tagged `tag` installed in `pool` with its first piece taken, given back at
    /// `emptied` (an empty spare from then) or kept (an occupied heap). Its number.
    fn add(pool: &mut Pool<u32>, tag: u32, created_at: Instant, emptied: Option<Instant>) -> usize {
        let id = pool.install(Heap { heap: tag, free: Free::first_taken(HEAP, STEP), created_at, empty_since: None });
        if let Some(at) = emptied {
            pool.give_back(id, 0, STEP, at);
        }
        id
    }

    /// A heap tagged `tag` with every byte taken. Its number.
    fn add_full(pool: &mut Pool<u32>, tag: u32, created_at: Instant) -> usize {
        pool.install(Heap { heap: tag, free: Free::first_taken(HEAP, HEAP), created_at, empty_since: None })
    }

    /// A creation state, comparable.
    fn state(c: &HeapCreation) -> (u8, u64, Option<Instant>) {
        match *c {
            HeapCreation::Ready(epoch) => (0, epoch, None),
            HeapCreation::Cooling(epoch, until) => (1, epoch, Some(until)),
            HeapCreation::Retrying(epoch) => (2, epoch, None),
            HeapCreation::Refused => (3, 0, None),
        }
    }

    /// Each number's heap: its tag and free pieces.
    fn layout(pool: &Pool<u32>) -> Vec<Option<(u32, Vec<(u64, u64)>)>> {
        pool.heaps
            .iter()
            .map(|h| h.as_ref().map(|h| (h.heap, h.free.pieces.iter().map(|(&at, &n)| (at, n)).collect())))
            .collect()
    }

    fn tags(heaps: &[Heap<u32>]) -> Vec<u32> {
        let mut tags: Vec<u32> = heaps.iter().map(|h| h.heap).collect();
        tags.sort_unstable();
        tags
    }

    fn ample(at: Instant) -> (HostHeadroom, Instant) {
        (HostHeadroom { commit: Some(64 << 30), phys: Some(64 << 30) }, at)
    }

    /// The over-budget drain takes every empty heap of every kind, warm spares included,
    /// releases each kind's once with the pool lock let go, counts exactly what it released,
    /// and leaves occupied heaps (their numbers and pieces) and creation states alone.
    #[test]
    fn the_over_budget_drain_releases_every_empty_heap_once_and_nothing_else() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut pools = no_pools();
        // Card: an occupied heap with more pieces cut, its warm spare and two burst spares.
        let card = &mut pools[Kind::Card as usize];
        let occupied = add(card, 0, t0, None);
        for len in [3 * STEP, 8 * STEP] {
            let free = &mut card.heaps[occupied].as_mut().unwrap().free;
            let (at, n) = free.fit(len).unwrap();
            free.take(at, n, len);
        }
        for tag in 1..=3 {
            add(card, tag, t0, Some(t0 + s(tag.into())));
        }
        // Upload: an occupied heap and its warm spare. ReadBack: an occupied heap only.
        // Shared: a warm spare and a burst spare, no occupied heap.
        add(&mut pools[Kind::Upload as usize], 10, t0, None);
        add(&mut pools[Kind::Upload as usize], 11, t0, Some(t0 + s(1)));
        add(&mut pools[Kind::ReadBack as usize], 20, t0, None);
        add(&mut pools[Kind::Shared as usize], 30, t0, Some(t0 + s(2)));
        add(&mut pools[Kind::Shared as usize], 31, t0, Some(t0 + s(3)));
        // Card cooling after an out-of-memory error, Upload retrying, ReadBack refused.
        let attempt = pools[Kind::Card as usize].creation.begin(|| t0).unwrap();
        pools[Kind::Card as usize].creation.failed(attempt, OOM, || t0);
        let upload = &mut pools[Kind::Upload as usize].creation;
        let attempt = upload.begin(|| t0).unwrap();
        upload.failed(attempt, OOM, || t0);
        upload.begin(|| t0 + HEAP_RETRY_DELAY).unwrap();
        let readback = &mut pools[Kind::ReadBack as usize].creation;
        let attempt = readback.begin(|| t0).unwrap();
        readback.failed(attempt, Some(HRESULT(crate::object::E_INVALIDARG)), || t0);
        let states: Vec<_> = pools.iter().map(|p| state(&p.creation)).collect();
        assert_eq!(states.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2, 3, 0]);
        let occupied_before: Vec<_> =
            pools.iter().map(|p| layout(p).into_iter().flatten().filter(|(_, free)| free.len() != 1 || free[0] != (0, HEAP)).collect::<Vec<_>>()).collect();

        let lock = Mutex::new(pools);
        let mut released = Vec::new();
        let got = drain_every_empty(&lock, |kind, heaps| {
            assert!(lock.try_lock().is_ok(), "released with the pool lock let go");
            released.push((kind as usize, tags(&heaps)));
        });
        assert_eq!(got, (6, 6 * HEAP));
        assert_eq!(released, [(0, vec![1, 2, 3]), (1, vec![11]), (3, vec![30, 31])]);

        let pools = lock.lock().unwrap();
        for (k, pool) in pools.iter().enumerate() {
            assert_eq!(pool.empty_count(), 0);
            assert_eq!(state(&pool.creation), states[k], "kind {k}'s creation state");
            let occupied_after: Vec<_> = layout(pool).into_iter().flatten().collect();
            assert_eq!(occupied_after, occupied_before[k], "kind {k}'s occupied heaps");
        }
        // Occupied heaps keep their numbers; the drained numbers are free for the next heap.
        assert_eq!(layout(&pools[Kind::Card as usize]).iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, false, false]);
        assert_eq!(pools[Kind::Card as usize].heaps[occupied].as_ref().unwrap().free.bytes, HEAP - 12 * STEP);
        drop(pools);

        // Nothing is left to release a second time.
        assert_eq!(drain_every_empty(&lock, |_, _| panic!("released twice")), (0, 0));
    }

    /// The idle sweep then the over-budget drain, and the other way round: each empty heap is
    /// released exactly once, and occupied heaps stay.
    #[test]
    fn the_idle_sweep_and_the_over_budget_drain_never_release_a_heap_twice() {
        let t0 = Instant::now();
        let late = t0 + Duration::from_secs(60);
        let seed = || {
            let mut pools = no_pools();
            for (k, pool) in pools.iter_mut().enumerate() {
                let base = 10 * k as u32;
                add(pool, base, t0, None);
                for i in 1..=3 {
                    add(pool, base + i, t0, Some(t0 + Duration::from_secs(i.into())));
                }
            }
            pools
        };
        let empties: BTreeSet<u32> = (0..4).flat_map(|k| (1..=3).map(move |i| 10 * k + i)).collect();
        let check = |released: &[u32], lock: &Mutex<[Pool<u32>; 4]>| {
            let once: BTreeSet<u32> = released.iter().copied().collect();
            assert_eq!(once.len(), released.len(), "a heap released twice: {released:?}");
            assert_eq!(once, empties);
            for (k, pool) in lock.lock().unwrap().iter().enumerate() {
                assert_eq!(pool.empty_count(), 0);
                assert_eq!(layout(pool).into_iter().flatten().map(|(tag, _)| tag).collect::<Vec<_>>(), [10 * k as u32]);
            }
        };

        // The idle sweep keeps each kind's newest empty heap; the drain then takes those.
        let lock = Mutex::new(seed());
        let swept = trim_pools(&mut lock.lock().unwrap(), Some(late), None, ample(t0));
        assert_eq!(swept.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 2, 2]);
        let mut released: Vec<u32> = swept.iter().flat_map(|heaps| tags(heaps)).collect();
        for (k, pool) in lock.lock().unwrap().iter().enumerate() {
            assert_eq!(pool.empty_count(), MIN_EMPTY_SPARES);
            assert!(layout(pool).into_iter().flatten().any(|(tag, _)| tag == 10 * k as u32 + 3));
        }
        let got = drain_every_empty(&lock, |_, heaps| released.extend(tags(&heaps)));
        assert_eq!(got, (4, 4 * HEAP));
        check(&released, &lock);

        // The drain first leaves the sweep nothing.
        let lock = Mutex::new(seed());
        let mut released = Vec::new();
        let got = drain_every_empty(&lock, |_, heaps| released.extend(tags(&heaps)));
        assert_eq!(got, (12, 12 * HEAP));
        let swept = trim_pools(&mut lock.lock().unwrap(), Some(late), None, ample(t0));
        assert!(swept.iter().all(Vec::is_empty));
        check(&released, &lock);
    }

    /// `LARP_OVERBUDGET_RECLAIM=0` (and profile Safe) stops only `crate::host`'s
    /// `reclaim_over_budget`, the one caller of [`trim_empty`]: the idle sweep and the
    /// out-of-memory rescue never ask for it. With the drain never called, the sweep still
    /// takes the expired burst spares, and a creation that runs out of memory still takes the
    /// warm spares left and makes its heap; with nothing left to take, it does not retry at once.
    #[test]
    fn without_the_over_budget_drain_the_idle_sweep_and_the_oom_rescue_still_free_spares() {
        let t0 = Instant::now();
        let lock = Mutex::new(no_pools());
        let create_locks: [Mutex<()>; 4] = std::array::from_fn(|_| Mutex::new(()));
        {
            let mut pools = lock.lock().unwrap();
            for (k, base) in [(Kind::Card, 0u32), (Kind::Upload, 10)] {
                for i in 0..3 {
                    add(&mut pools[k as usize], base + i, t0, Some(t0 + Duration::from_secs(i.into())));
                }
            }
        }
        let swept = trim_pools(&mut lock.lock().unwrap(), Some(t0 + Duration::from_secs(60)), None, ample(t0));
        assert_eq!(swept.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 0, 0]);

        // ReadBack has no heap: its creation runs out of memory, the two warm spares go, the
        // retry makes the heap.
        let mut calls = 0;
        let mut drained = Vec::new();
        let got = take_with_create(
            &lock,
            &create_locks,
            Kind::ReadBack,
            STEP,
            || {
                calls += 1;
                if calls == 1 { Err(OOM) } else { Ok(40u32) }
            },
            |_| {},
            |kind, heaps| drained.push((kind as usize, tags(&heaps))),
            |_, _, _| panic!("no notice when the retry succeeds"),
            |_| {},
            || t0,
        );
        assert_eq!(got, Some(Taken { heap: 40, number: 0, at: 0, created: true }));
        assert_eq!(calls, 2);
        assert_eq!(drained, [(0, vec![2]), (1, vec![12])]);

        // Shared runs out of memory with no empty heap anywhere: one call, no retry, cooling.
        let mut calls = 0;
        let mut notices = Vec::new();
        let got = take_with_create(
            &lock,
            &create_locks,
            Kind::Shared,
            STEP,
            || {
                calls += 1;
                Err(OOM)
            },
            |_| {},
            |_, _| panic!("nothing is left to drain"),
            |kind, error, notice| notices.push((kind as usize, error, notice)),
            |_| panic!("no recovery"),
            || t0,
        );
        assert_eq!(got, None);
        assert_eq!(calls, 1, "no immediate retry without a drained heap");
        assert_eq!(notices, [(Kind::Shared as usize, OOM, Some(CreationNotice::OutOfMemory))]);
        assert_eq!(state(&lock.lock().unwrap()[Kind::Shared as usize].creation), (1, 1, Some(t0 + HEAP_RETRY_DELAY)));
    }

    /// Out of memory with no empty heap anywhere: no immediate retry, no attempt during the
    /// cooldown, then one retry that recovers the kind.
    #[test]
    fn out_of_memory_with_nothing_to_drain_waits_for_its_cooldown() {
        let t0 = Instant::now();
        let lock = Mutex::new(no_pools());
        let create_locks: [Mutex<()>; 4] = std::array::from_fn(|_| Mutex::new(()));
        {
            let mut pools = lock.lock().unwrap();
            for (k, pool) in pools.iter_mut().enumerate() {
                add_full(pool, k as u32, t0);
            }
        }
        let mut calls = 0;
        let got = take_with_create(
            &lock,
            &create_locks,
            Kind::Card,
            STEP,
            || {
                calls += 1;
                Err(OOM)
            },
            |_| {},
            |_, _| panic!("nothing to drain"),
            |_, _, _| {},
            |_| panic!("no recovery"),
            || t0,
        );
        assert_eq!((got, calls), (None, 1));

        let cooling = take_with_create(
            &lock,
            &create_locks,
            Kind::Card,
            STEP,
            || panic!("no attempt during the cooldown"),
            |_| {},
            |_, _| panic!("nothing to drain"),
            |_, _, _| panic!("no notice during the cooldown"),
            |_| panic!("no recovery"),
            || t0 + HEAP_RETRY_DELAY - Duration::from_millis(1),
        );
        assert_eq!(cooling, None);

        let mut recovered = Vec::new();
        let got = take_with_create(
            &lock,
            &create_locks,
            Kind::Card,
            STEP,
            || Ok(9u32),
            |_| {},
            |_, _| panic!("nothing to drain"),
            |_, _, _| panic!("no notice when the retry succeeds"),
            |kind| recovered.push(kind as usize),
            || t0 + HEAP_RETRY_DELAY,
        );
        assert_eq!(got, Some(Taken { heap: 9, number: 1, at: 0, created: true }));
        assert_eq!(recovered, [Kind::Card as usize]);
        assert_eq!(state(&lock.lock().unwrap()[Kind::Card as usize].creation).0, 0);
    }

    /// The driver call and the release of drained heaps run with the pool lock let go, under
    /// the creating kind's creation lock only.
    #[test]
    fn creation_and_release_run_with_the_pool_lock_let_go() {
        let t0 = Instant::now();
        let lock = Mutex::new(no_pools());
        let create_locks: [Mutex<()>; 4] = std::array::from_fn(|_| Mutex::new(()));
        add(&mut lock.lock().unwrap()[Kind::Shared as usize], 7, t0, Some(t0));
        let mut calls = 0;
        let got = take_with_create(
            &lock,
            &create_locks,
            Kind::Upload,
            STEP,
            || {
                assert!(lock.try_lock().is_ok(), "CreateHeap with the pool lock let go");
                assert!(create_locks[Kind::Upload as usize].try_lock().is_err(), "under its kind's creation lock");
                for other in [Kind::Card, Kind::ReadBack, Kind::Shared] {
                    assert!(create_locks[other as usize].try_lock().is_ok(), "other kinds' creation not held up");
                }
                calls += 1;
                if calls == 1 { Err(OOM) } else { Ok(1u32) }
            },
            |_| assert!(lock.try_lock().is_ok(), "accounting with the pool lock let go"),
            |kind, heaps| {
                assert!(lock.try_lock().is_ok(), "drained heaps released with the pool lock let go");
                assert_eq!((kind as usize, tags(&heaps)), (Kind::Shared as usize, vec![7]));
            },
            |_, _, _| panic!("no notice when the retry succeeds"),
            |_| {},
            || t0,
        );
        assert_eq!(got, Some(Taken { heap: 1, number: 0, at: 0, created: true }));
        assert_eq!(calls, 2);
    }

    /// Unknown host readings skip only their own limits: the per-kind and system-memory caps
    /// still bind. A Card check without DXGI figures keeps no Card extra, only its warm spare;
    /// a return of another kind does not check the Card and keeps its fixed cap.
    #[test]
    fn unknown_readings_keep_the_fixed_caps_and_unknown_card_figures_keep_no_card_extra() {
        let t0 = Instant::now();
        let mut pools = no_pools();
        // A warm spare and four burst spares of every kind: one past the per-kind cap, and
        // twelve system-memory extras past their combined cap.
        for (k, pool) in pools.iter_mut().enumerate() {
            for i in 0..5u32 {
                add(pool, 10 * k as u32 + i, t0, Some(t0 + Duration::from_millis((10 * k as u32 + i).into())));
            }
        }
        let unknown = (HostHeadroom { commit: None, phys: None }, t0);
        let released = trim_pools(&mut pools, None, None, unknown);
        assert_eq!(tags(&released[Kind::Card as usize]), [0], "the oldest past the per-kind cap");
        assert_eq!(pools[Kind::Card as usize].burst_count(), MAX_BURST_SPARES);
        assert_eq!(pools[1..].iter().map(Pool::burst_count).sum::<usize>(), MAX_PC_BURST_SPARES);
        assert_eq!(released[1..].iter().map(Vec::len).sum::<usize>(), 12 - MAX_PC_BURST_SPARES);
        for pool in &pools {
            assert!(pool.empty_count() >= MIN_EMPTY_SPARES);
        }

        let released = trim_pools(&mut pools, None, Some(None), unknown);
        assert_eq!(released[Kind::Card as usize].len(), MAX_BURST_SPARES);
        assert_eq!(pools[Kind::Card as usize].empty_count(), MIN_EMPTY_SPARES);
        assert!(released[1..].iter().all(Vec::is_empty));
    }

    /// Card spares the cached sample already counts are not evicted by it: with room for two
    /// extras at zero spares, two resident ones stay; once one leaves by another path, the
    /// sample (still counting its bytes) does not evict the one left.
    #[test]
    fn card_spares_already_in_the_sample_are_not_evicted_by_it() {
        let t0 = Instant::now();
        let sampled_at = t0 + Duration::from_secs(1);
        let budget = 15_200 << 20;
        let figures = |used| crate::cardmem::Figures { budget, system: budget, used };
        let ceiling = figures(0).target() - figures(0).reserve();
        assert_eq!(ceiling, 13_300 << 20);
        let mut pools = no_pools();
        let card = &mut pools[Kind::Card as usize];
        add(card, 0, t0, None);
        add(card, 1, t0, None);
        for tag in 2..5u32 {
            add(card, tag, t0, Some(t0 + Duration::from_millis(tag.into())));
        }
        // 600 MiB under the ceiling without the two burst spares, which the sample counts.
        let sample = Some(Some((figures(ceiling - (600 << 20) + 2 * HEAP), sampled_at)));
        assert_eq!(pools[Kind::Card as usize].sampled_vs_base_bytes(sampled_at), (2 * HEAP) as i64);
        assert!(trim_pools(&mut pools, None, sample, ample(sampled_at)).iter().all(Vec::is_empty));
        assert_eq!(pools[Kind::Card as usize].burst_count(), 2);

        let left = pools[Kind::Card as usize].trim_empty(None, MIN_EMPTY_SPARES + 1);
        assert_eq!(tags(&left), [2]);
        assert_eq!(pools[Kind::Card as usize].sampled_vs_base_bytes(sampled_at), HEAP as i64);
        assert!(trim_pools(&mut pools, None, sample, ample(sampled_at)).iter().all(Vec::is_empty));
        assert_eq!(pools[Kind::Card as usize].burst_count(), 1);
    }
}
