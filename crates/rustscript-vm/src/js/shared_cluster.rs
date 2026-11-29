//! Agent-cluster state for shared memory: one admission account, shared
//! buffers made of stable pages, and the waiter list behind `Atomics.wait`,
//! `Atomics.waitAsync` and `Atomics.notify`.
//!
//! A cluster is the unit that shares memory: the agent that created it and
//! every agent an embedding starts with a clone of the same handle. Nothing in
//! here runs guest code, and no byte borrow leaves a call.
#![forbid(unsafe_code)]

use super::shared_memory::{
    AtomicOutcome, ByteOrder, MemoryError, RmwOp, ScalarAccess, SharedBlock, SharedBlockBuilder,
    SharedMemoryAccount,
};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// Pages are zeroed in one bounded initialization step each.
pub const PAGE_BYTES: u64 = 4096;
/// Admission for one page's reference-counted control block and table slot.
const PAGE_OVERHEAD: usize = 48;
/// Exported blocks an embedding has not yet taken.
const MAX_EXPORTS: usize = 64;
/// Bounded software retries of one contended store before reporting failure.
const WRITE_RETRIES: usize = 1024;

struct Account {
    used: AtomicUsize,
    /// The owning agent's local heap, as it last published it. The limit
    /// covers it together with the cluster's bytes.
    local: AtomicUsize,
    limit: usize,
}
impl SharedMemoryAccount for Account {
    fn try_acquire(&self, bytes: usize) -> bool {
        let local = self.local.load(Ordering::SeqCst);
        self.used
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |used| {
                used.checked_add(bytes)
                    .filter(|total| total.saturating_add(local) <= self.limit)
            })
            .is_ok()
    }
    fn release(&self, bytes: usize) {
        let _ = self
            .used
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |used| {
                Some(used.saturating_sub(bytes))
            });
    }
}

struct Waiter {
    id: u64,
    block: usize,
    offset: u64,
    notified: Arc<AtomicBool>,
}
#[derive(Default)]
struct Waiters {
    /// Waiting agents in the order they began to wait.
    list: Vec<Waiter>,
    next: u64,
    /// Counts notifications and embedding signals, so a sleeper cannot miss one.
    events: u64,
    /// Blocks an agent handed to its embedding, by token, until it is taken.
    exports: Vec<(u64, Arc<SharedBuffer>)>,
}
struct Cluster {
    account: Arc<Account>,
    waiters: Mutex<Waiters>,
    changed: Condvar,
}
impl Cluster {
    fn waiters(&self) -> MutexGuard<'_, Waiters> {
        self.waiters.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A handle to one agent cluster. Clones name the same cluster.
#[derive(Clone)]
pub struct JsSharedCluster(Arc<Cluster>);
impl JsSharedCluster {
    /// `limit_bytes` bounds all shared storage of the cluster together, plus
    /// the local heap of the agent that owns the cluster.
    pub fn new(limit_bytes: usize) -> Self {
        Self(Arc::new(Cluster {
            account: Arc::new(Account {
                used: AtomicUsize::new(0),
                local: AtomicUsize::new(0),
                limit: limit_bytes,
            }),
            waiters: Mutex::new(Waiters::default()),
            changed: Condvar::new(),
        }))
    }
    /// Bytes of shared storage the cluster currently owns.
    pub fn shared_bytes(&self) -> usize {
        self.0.account.used.load(Ordering::SeqCst)
    }
    /// Reserves part of the cluster's allowance for something that is not a
    /// shared buffer, such as another agent's local heap. Release exactly once.
    pub fn try_reserve(&self, bytes: usize) -> bool {
        self.0.account.try_acquire(bytes)
    }
    pub fn release(&self, bytes: usize) {
        self.0.account.release(bytes);
    }
    /// The owning agent publishes its local heap, so that an allocation by
    /// any agent is admitted against the owner's heap and the cluster's
    /// bytes together.
    pub(super) fn set_owner_heap(&self, bytes: usize) {
        self.0.account.local.store(bytes, Ordering::SeqCst);
    }
    /// The current event count. Pass it to `wait_event` to sleep until
    /// something happens after this point.
    pub fn events(&self) -> u64 {
        self.0.waiters().events
    }
    /// Wakes every thread sleeping in `wait_event` or in a bounded park.
    pub fn signal(&self) {
        let mut waiters = self.0.waiters();
        waiters.events = waiters.events.wrapping_add(1);
        self.0.changed.notify_all();
    }
    /// Sleeps until the event count differs from `seen` or `timeout` passes,
    /// and returns the current count.
    pub fn wait_event(&self, seen: u64, timeout: Duration) -> u64 {
        let deadline = Instant::now() + timeout;
        let mut waiters = self.0.waiters();
        while waiters.events == seen {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            waiters = self
                .0
                .changed
                .wait_timeout(waiters, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        waiters.events
    }
    /// Agents currently waiting anywhere in the cluster.
    pub fn waiting(&self) -> usize {
        self.0.waiters().list.len()
    }
    /// Takes a block an agent exported with the callable from
    /// `JsRuntime::create_shared_buffer_exporter`. A token works once.
    pub fn take_exported(&self, token: u64) -> Option<JsSharedBufferHandle> {
        let mut waiters = self.0.waiters();
        let index = waiters.exports.iter().position(|(id, _)| *id == token)?;
        Some(JsSharedBufferHandle(waiters.exports.swap_remove(index).1))
    }
    pub(super) fn export(&self, buffer: Arc<SharedBuffer>) -> Option<u64> {
        let mut waiters = self.0.waiters();
        if waiters.exports.len() >= MAX_EXPORTS || waiters.exports.try_reserve(1).is_err() {
            return None;
        }
        let token = waiters.next;
        waiters.next = waiters.next.wrapping_add(1);
        waiters.exports.push((token, buffer));
        Some(token)
    }
    pub(super) fn buffer(
        &self,
        capacity: u64,
        growable: bool,
    ) -> Result<Arc<SharedBuffer>, MemoryError> {
        if capacity > super::shared_memory::MAX_BYTE_LENGTH {
            return Err(MemoryError::AddressSpace);
        }
        Ok(Arc::new(SharedBuffer {
            pages: RwLock::new(Vec::new()),
            length: AtomicU64::new(0),
            capacity,
            growable,
            cluster: self.clone(),
        }))
    }
}

/// A registered waiter. Dropping it leaves the list, so a cancelled agent
/// never stays behind as a phantom waiter.
pub(super) struct WaitTicket {
    cluster: JsSharedCluster,
    id: u64,
    notified: Arc<AtomicBool>,
}
impl WaitTicket {
    pub(super) fn notified(&self) -> bool {
        self.notified.load(Ordering::SeqCst)
    }
    /// Leaves the list at a timeout. False means a notification arrived
    /// first, and the wait completes as notified.
    pub(super) fn expire(&self) -> bool {
        let mut waiters = self.cluster.0.waiters();
        let before = waiters.list.len();
        waiters.list.retain(|waiter| waiter.id != self.id);
        waiters.list.len() != before && !self.notified()
    }
    /// Blocks for at most `slice`, returning early when anything is notified.
    pub(super) fn park(&self, slice: Duration) {
        let waiters = self.cluster.0.waiters();
        if self.notified() {
            return;
        }
        let _ = self
            .cluster
            .0
            .changed
            .wait_timeout(waiters, slice)
            .unwrap_or_else(PoisonError::into_inner);
    }
}
impl Drop for WaitTicket {
    fn drop(&mut self) {
        let mut waiters = self.cluster.0.waiters();
        waiters.list.retain(|waiter| waiter.id != self.id);
    }
}

/// The 32- or 64-bit value a wait compares against, already converted.
#[derive(Clone, Copy)]
pub(super) struct Expected {
    pub bits: u64,
    pub width: usize,
}

/// One shared data block. Its pages never move once allocated; its length
/// only grows, and is published after the new pages are zeroed.
pub struct SharedBuffer {
    pages: RwLock<Vec<Arc<SharedBlock>>>,
    length: AtomicU64,
    capacity: u64,
    growable: bool,
    cluster: JsSharedCluster,
}
impl std::fmt::Debug for SharedBuffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SharedBuffer")
            .field("length", &self.byte_length())
            .field("capacity", &self.capacity)
            .field("growable", &self.growable)
            .finish()
    }
}
impl Drop for SharedBuffer {
    fn drop(&mut self) {
        let pages = self
            .pages
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        self.cluster.0.account.release(pages * PAGE_OVERHEAD);
    }
}
fn order() -> ByteOrder {
    if cfg!(target_endian = "little") {
        ByteOrder::Little
    } else {
        ByteOrder::Big
    }
}
impl SharedBuffer {
    pub fn byte_length(&self) -> u64 {
        self.length.load(Ordering::SeqCst)
    }
    pub fn max_byte_length(&self) -> u64 {
        self.capacity
    }
    pub fn is_growable(&self) -> bool {
        self.growable
    }
    /// The identity waiters are keyed by. Stable while any handle is alive.
    fn identity(self: &Arc<Self>) -> usize {
        Arc::as_ptr(self) as usize
    }
    fn page_size(&self, index: usize) -> u64 {
        (self.capacity - index as u64 * PAGE_BYTES).min(PAGE_BYTES)
    }
    /// Allocates and zeroes at most one page toward covering `length` bytes.
    /// Returns the bytes zeroed and whether the pages now cover `length`.
    pub(super) fn reserve_step(&self, length: u64) -> Result<(usize, bool), MemoryError> {
        if length > self.capacity {
            return Err(MemoryError::OutOfBounds);
        }
        let mut pages = self.pages.write().unwrap_or_else(PoisonError::into_inner);
        let covered = (pages.len() as u64 * PAGE_BYTES).min(self.capacity);
        if covered >= length {
            return Ok((0, true));
        }
        let size = self.page_size(pages.len());
        let account: Arc<dyn SharedMemoryAccount> = self.cluster.0.account.clone();
        if !account.try_acquire(PAGE_OVERHEAD) {
            return Err(MemoryError::AccountingLimit);
        }
        let built = SharedBlockBuilder::new(size, account.clone()).and_then(|mut builder| {
            let mut zeroed = 0;
            while builder.next_initialization_work() != 0 {
                zeroed += builder.initialize_chunk();
            }
            builder.finish().map(|block| (block, zeroed))
        });
        let (block, zeroed) = match built {
            Ok(built) => built,
            Err(error) => {
                account.release(PAGE_OVERHEAD);
                return Err(error);
            }
        };
        if pages.try_reserve(1).is_err() {
            account.release(PAGE_OVERHEAD);
            return Err(MemoryError::Allocation);
        }
        pages.push(Arc::new(block));
        let covered = (pages.len() as u64 * PAGE_BYTES).min(self.capacity);
        Ok((zeroed, covered >= length))
    }
    /// Publishes a length the pages already cover. Ok(false) means the length
    /// was already at least `length`; lengths never shrink.
    pub(super) fn publish(&self, length: u64) -> Result<bool, MemoryError> {
        let pages = self.pages.read().unwrap_or_else(PoisonError::into_inner);
        if length > (pages.len() as u64 * PAGE_BYTES).min(self.capacity) {
            return Err(MemoryError::Incomplete);
        }
        Ok(self
            .length
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                (length > current).then_some(length)
            })
            .is_ok())
    }
    fn range(&self, offset: u64, count: usize) -> Result<(), MemoryError> {
        let length = self.byte_length();
        if offset > length || count as u64 > length - offset {
            Err(MemoryError::OutOfBounds)
        } else {
            Ok(())
        }
    }
    /// Copies bytes out. Each covered cell is loaded once; across cells this
    /// is not a snapshot.
    pub(super) fn read_bytes(&self, offset: u64, output: &mut [u8]) -> Result<(), MemoryError> {
        self.range(offset, output.len())?;
        let pages = self.pages.read().unwrap_or_else(PoisonError::into_inner);
        let mut copied = 0;
        while copied < output.len() {
            let position = offset + copied as u64;
            let within = (position % PAGE_BYTES) as usize;
            let count = (PAGE_BYTES as usize - within).min(output.len() - copied);
            pages
                .get((position / PAGE_BYTES) as usize)
                .ok_or(MemoryError::OutOfBounds)?
                .read_bytes(within, &mut output[copied..copied + count])?;
            copied += count;
        }
        Ok(())
    }
    /// Copies bytes in, one atomic cell prefix at a time. An aligned scalar
    /// of up to eight bytes is one store and cannot tear.
    pub(super) fn write_bytes(&self, offset: u64, input: &[u8]) -> Result<(), MemoryError> {
        self.range(offset, input.len())?;
        let pages = self.pages.read().unwrap_or_else(PoisonError::into_inner);
        let mut written = 0;
        let mut retries = 0;
        while written < input.len() {
            let position = offset + written as u64;
            let within = (position % PAGE_BYTES) as usize;
            let count = (PAGE_BYTES as usize - within).min(input.len() - written);
            let step = pages
                .get((position / PAGE_BYTES) as usize)
                .ok_or(MemoryError::OutOfBounds)?
                .write_bytes_step(within, &input[written..written + count], 8)?;
            if step.written == 0 {
                retries += 1;
                if retries > WRITE_RETRIES {
                    return Err(MemoryError::Incomplete);
                }
                std::thread::yield_now();
            }
            written += step.written;
        }
        Ok(())
    }
    fn atomic<T>(
        &self,
        offset: u64,
        width: usize,
        operation: impl Fn(&SharedBlock, ScalarAccess) -> Result<T, MemoryError>,
    ) -> Result<T, MemoryError> {
        self.range(offset, width)?;
        let pages = self.pages.read().unwrap_or_else(PoisonError::into_inner);
        let page = pages
            .get((offset / PAGE_BYTES) as usize)
            .ok_or(MemoryError::OutOfBounds)?;
        operation(
            page,
            ScalarAccess {
                offset: (offset % PAGE_BYTES) as usize,
                width,
                order: order(),
            },
        )
    }
    fn settle(
        &self,
        offset: u64,
        width: usize,
        operation: impl Fn(&SharedBlock, ScalarAccess) -> Result<AtomicOutcome, MemoryError>,
    ) -> Result<u64, MemoryError> {
        for _ in 0..WRITE_RETRIES {
            if let AtomicOutcome::Complete(bits) = self.atomic(offset, width, &operation)? {
                return Ok(bits);
            }
            std::thread::yield_now();
        }
        Err(MemoryError::Incomplete)
    }
    /// A sequentially consistent load of an aligned element.
    pub(super) fn atomic_load(&self, offset: u64, width: usize) -> Result<u64, MemoryError> {
        self.atomic(offset, width, |page, access| page.atomic_load(access))
    }
    pub(super) fn atomic_store(
        &self,
        offset: u64,
        width: usize,
        bits: u64,
    ) -> Result<u64, MemoryError> {
        self.settle(offset, width, |page, access| {
            Ok(page.atomic_store(access, bits, 8)?.outcome)
        })
    }
    /// Returns the element's previous bits.
    pub(super) fn atomic_rmw(
        &self,
        offset: u64,
        width: usize,
        operation: RmwOp,
        bits: u64,
    ) -> Result<u64, MemoryError> {
        self.settle(offset, width, |page, access| {
            Ok(page.atomic_rmw(access, bits, operation, 8)?.outcome)
        })
    }
    /// Returns the element's previous bits, whether or not it was replaced.
    pub(super) fn atomic_compare_exchange(
        &self,
        offset: u64,
        width: usize,
        expected: u64,
        replacement: u64,
    ) -> Result<u64, MemoryError> {
        self.settle(offset, width, |page, access| {
            Ok(page
                .atomic_compare_exchange(access, expected, replacement, 8)?
                .outcome)
        })
    }
    /// Enters the waiter list if the element still holds `expected`. The load
    /// and the registration happen under the list's lock, the same lock a
    /// notification takes, so a notification cannot fall between them.
    pub(super) fn wait(
        self: &Arc<Self>,
        offset: u64,
        expected: Expected,
    ) -> Result<Option<WaitTicket>, MemoryError> {
        let mut waiters = self.cluster.0.waiters();
        let mask = if expected.width == 8 {
            u64::MAX
        } else {
            u64::MAX >> (64 - expected.width * 8)
        };
        if self.atomic_load(offset, expected.width)? & mask != expected.bits & mask {
            return Ok(None);
        }
        let id = waiters.next;
        waiters.next = waiters.next.wrapping_add(1);
        let notified = Arc::new(AtomicBool::new(false));
        if waiters.list.try_reserve(1).is_err() {
            return Err(MemoryError::Allocation);
        }
        waiters.list.push(Waiter {
            id,
            block: self.identity(),
            offset,
            notified: notified.clone(),
        });
        Ok(Some(WaitTicket {
            cluster: self.cluster.clone(),
            id,
            notified,
        }))
    }
    /// Wakes up to `count` waiters on this element, oldest first, and returns
    /// how many were woken.
    pub(super) fn notify(self: &Arc<Self>, offset: u64, count: u64) -> u64 {
        let block = self.identity();
        let mut waiters = self.cluster.0.waiters();
        let mut woken = 0;
        waiters.list.retain(|waiter| {
            if woken < count && waiter.block == block && waiter.offset == offset {
                waiter.notified.store(true, Ordering::SeqCst);
                woken += 1;
                false
            } else {
                true
            }
        });
        if woken != 0 {
            waiters.events = waiters.events.wrapping_add(1);
            self.cluster.0.changed.notify_all();
        }
        woken
    }
}

/// A shared buffer on its way to another agent of the same cluster.
#[derive(Clone)]
pub struct JsSharedBufferHandle(pub(super) Arc<SharedBuffer>);
impl JsSharedBufferHandle {
    pub fn byte_length(&self) -> u64 {
        self.0.byte_length()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(cluster: &JsSharedCluster, length: u64, capacity: u64) -> Arc<SharedBuffer> {
        let buffer = cluster.buffer(capacity, capacity != length).unwrap();
        while !buffer.reserve_step(length).unwrap().1 {}
        assert!(buffer.publish(length).unwrap());
        buffer
    }
    fn int32(bits: u64) -> Expected {
        Expected { bits, width: 4 }
    }

    #[test]
    fn pages_are_zeroed_accounted_and_span_reads_and_writes() {
        let cluster = JsSharedCluster::new(64 * 1024);
        let buffer = filled(&cluster, 10_000, 10_000);
        assert_eq!(
            (buffer.byte_length(), buffer.max_byte_length()),
            (10_000, 10_000)
        );
        assert!(!buffer.is_growable());
        assert!(cluster.shared_bytes() >= 10_000 + 3 * PAGE_OVERHEAD);
        let mut bytes = [1u8; 12];
        buffer.read_bytes(4090, &mut bytes).unwrap();
        assert_eq!(bytes, [0; 12]);
        // A write that crosses a page boundary lands on both pages.
        buffer
            .write_bytes(4090, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])
            .unwrap();
        buffer.read_bytes(4094, &mut bytes[..4]).unwrap();
        assert_eq!(bytes[..4], [5, 6, 7, 8]);
        assert_eq!(
            buffer.read_bytes(9_995, &mut bytes),
            Err(MemoryError::OutOfBounds)
        );
        assert_eq!(
            buffer.write_bytes(10_000, &[0]),
            Err(MemoryError::OutOfBounds)
        );
        assert_eq!(buffer.atomic_load(9_996, 4), Ok(0));
        assert_eq!(buffer.atomic_load(10_000, 4), Err(MemoryError::OutOfBounds));

        // A block larger than the cluster's allowance fails while it fills,
        // and gives back every page it took.
        let huge = cluster.buffer(1024 * 1024, false).unwrap();
        let error = loop {
            match huge.reserve_step(1024 * 1024) {
                Ok((_, false)) => {}
                Ok((_, true)) => panic!("the allowance admitted more than it holds"),
                Err(error) => break error,
            }
        };
        assert_eq!(error, MemoryError::AccountingLimit);
        assert!(cluster.shared_bytes() <= 64 * 1024);
        drop((buffer, huge));
        assert_eq!(cluster.shared_bytes(), 0);
    }

    #[test]
    fn lengths_only_grow_and_are_published_after_their_pages_exist() {
        let cluster = JsSharedCluster::new(64 * 1024);
        let buffer = cluster.buffer(3 * PAGE_BYTES, true).unwrap();
        assert!(buffer.is_growable());
        assert_eq!(buffer.byte_length(), 0);
        assert_eq!(buffer.publish(5_000), Err(MemoryError::Incomplete));
        assert_eq!(buffer.reserve_step(5_000), Ok((PAGE_BYTES as usize, false)));
        assert_eq!(buffer.byte_length(), 0);
        assert_eq!(buffer.reserve_step(5_000), Ok((PAGE_BYTES as usize, true)));
        assert_eq!(buffer.reserve_step(5_000), Ok((0, true)));
        assert_eq!(buffer.publish(5_000), Ok(true));
        assert_eq!(buffer.publish(4_000), Ok(false));
        assert_eq!(buffer.byte_length(), 5_000);
        assert_eq!(
            buffer.reserve_step(3 * PAGE_BYTES + 1),
            Err(MemoryError::OutOfBounds)
        );
        assert_eq!(
            cluster.buffer(u64::MAX, false).map(|_| ()),
            Err(MemoryError::AddressSpace)
        );
    }

    #[test]
    fn waiters_wake_oldest_first_and_a_dropped_ticket_leaves_the_list() {
        let cluster = JsSharedCluster::new(64 * 1024);
        let buffer = filled(&cluster, 16, 16);
        let other = filled(&cluster, 16, 16);
        let first = buffer.wait(0, int32(0)).unwrap().unwrap();
        let second = buffer.wait(0, int32(0)).unwrap().unwrap();
        let elsewhere = buffer.wait(4, int32(0)).unwrap().unwrap();
        // The comparison is part of entering the list, and uses the width.
        assert!(buffer.wait(0, int32(1)).unwrap().is_none());
        assert!(buffer.wait(0, int32(1 << 32)).unwrap().is_some());
        assert_eq!(cluster.waiting(), 3);
        // Another block at the same offset is another wait location.
        assert_eq!(other.notify(0, u64::MAX), 0);
        assert_eq!(buffer.notify(0, 0), 0);
        let seen = cluster.events();
        assert_eq!(buffer.notify(0, 1), 1);
        assert_ne!(cluster.events(), seen);
        assert!(first.notified() && !second.notified() && !elsewhere.notified());
        // A notification that arrived first wins over the timeout.
        assert!(!first.expire());
        drop(second);
        assert_eq!(cluster.waiting(), 1);
        assert_eq!(buffer.notify(0, u64::MAX), 0);
        assert!(elsewhere.expire());
        assert_eq!(cluster.waiting(), 0);
        assert_eq!(buffer.notify(4, 1), 0);
        assert!(!elsewhere.notified());
    }

    #[test]
    fn a_parked_thread_wakes_on_notify_and_sleepers_on_any_event() {
        let cluster = JsSharedCluster::new(64 * 1024);
        let buffer = filled(&cluster, 8, 8);
        let ticket = buffer.wait(0, int32(0)).unwrap().unwrap();
        let waker = {
            let buffer = buffer.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(10));
                buffer.notify(0, 1)
            })
        };
        let started = Instant::now();
        while !ticket.notified() {
            ticket.park(Duration::from_secs(5));
        }
        assert_eq!(waker.join().unwrap(), 1);
        assert!(started.elapsed() < Duration::from_secs(5));

        let seen = cluster.events();
        assert_eq!(cluster.wait_event(seen, Duration::from_millis(1)), seen);
        let signaller = {
            let cluster = cluster.clone();
            std::thread::spawn(move || cluster.signal())
        };
        assert_ne!(cluster.wait_event(seen, Duration::from_secs(5)), seen);
        signaller.join().unwrap();
    }

    #[test]
    fn the_allowance_covers_the_owners_local_heap_too() {
        let cluster = JsSharedCluster::new(64 * 1024);
        cluster.set_owner_heap(60 * 1024);
        assert!(!cluster.try_reserve(8 * 1024));
        assert!(cluster.try_reserve(4 * 1024));
        // Bytes already admitted stay admitted when the owner's heap grows.
        cluster.set_owner_heap(64 * 1024);
        assert_eq!(cluster.shared_bytes(), 4 * 1024);
        assert!(!cluster.try_reserve(1));
        cluster.release(4 * 1024);
        cluster.set_owner_heap(0);
        assert!(cluster.try_reserve(64 * 1024));
    }

    #[test]
    fn export_tokens_work_once_and_are_bounded() {
        let cluster = JsSharedCluster::new(64 * 1024);
        let buffer = filled(&cluster, 8, 8);
        let token = cluster.export(buffer.clone()).unwrap();
        assert_eq!(cluster.take_exported(token).unwrap().byte_length(), 8);
        assert!(cluster.take_exported(token).is_none());
        assert!(cluster.take_exported(token + 1).is_none());
        let tokens: Vec<u64> = (0..MAX_EXPORTS)
            .map(|_| cluster.export(buffer.clone()).unwrap())
            .collect();
        assert!(cluster.export(buffer.clone()).is_none());
        assert!(cluster.take_exported(tokens[0]).is_some());
        assert!(cluster.export(buffer).is_some());
    }
}
