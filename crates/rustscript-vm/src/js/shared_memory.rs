//! Fixed-length shared byte blocks. This kernel does not install JavaScript
//! intrinsics, implement growth/waiters, or grant an agent access to a block.
//!
//! Every byte access uses the same aligned AtomicU64 cells; there are no plain
//! byte aliases or overlapping atomics of different widths. Cell bits encode
//! bytes in increasing-address, little-endian order independently of the host.
//! Public numeric operations take an explicit byte order and already converted
//! raw bits. JavaScript coercion, brands, witnesses and quota errors belong to
//! the VM integration, which must charge work before calling this kernel.
#![cfg(target_has_atomic = "64")]
#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Same portable signed-byte-index domain as the nonshared buffer backend.
pub const MAX_BYTE_LENGTH: u64 = i32::MAX as u64;
pub const INITIALIZE_CHUNK_BYTES: usize = 4096;
pub const READ_CHUNK_BYTES: usize = 4096;
pub const MAX_CAS_ATTEMPTS: u8 = 8;
const CELL_BYTES: usize = std::mem::size_of::<AtomicU64>();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    AddressSpace,
    AccountingLimit,
    Allocation,
    Incomplete,
    InvalidWidth,
    Misaligned,
    OutOfBounds,
    ChunkTooLarge,
}

/// A cluster-owned admission account, not a per-wrapper byte counter.
///
/// Implementations must be thread-safe, bounded, and never call guest code.
/// Failed acquisition leaves the account unchanged. Release must not fail or
/// panic. The account's own allocation is owned by the embedding, not charged
/// again for every block. A block retains this account until its final owner
/// drops, including cancellation of an unpublished builder.
pub trait SharedMemoryAccount: Send + Sync {
    fn try_acquire(&self, bytes: usize) -> bool;
    fn release(&self, bytes: usize);
}

struct Storage {
    cells: Vec<AtomicU64>,
    byte_length: usize,
    account: Arc<dyn SharedMemoryAccount>,
    charged_bytes: usize,
}

impl Drop for Storage {
    fn drop(&mut self) {
        // Free before refunding: another agent may spend the admission as soon
        // as release returns. No guest-visible block can observe this drop.
        drop(std::mem::take(&mut self.cells));
        self.account.release(self.charged_bytes);
    }
}

/// An admitted allocation that cannot be read/shared until fully initialized.
pub struct SharedBlockBuilder {
    storage: Storage,
}

impl SharedBlockBuilder {
    /// Computes the minimum retained charge without allocating. The charge
    /// includes inline storage metadata and rounded cell capacity, not a future
    /// Arc control block, local JS wrapper, or agent message containing it.
    pub fn required_bytes(byte_length: u64) -> Result<usize, MemoryError> {
        let length = checked_length(byte_length)?;
        cell_count(length)
            .checked_mul(CELL_BYTES)
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<Storage>()))
            .ok_or(MemoryError::AddressSpace)
    }

    /// Allocation is fallible and admitted before asking the allocator. Rust's
    /// reserve_exact may provide excess capacity; any excess is admitted before
    /// retaining it, or the allocation is immediately freed and refunded.
    pub fn new(
        byte_length: u64,
        account: Arc<dyn SharedMemoryAccount>,
    ) -> Result<Self, MemoryError> {
        let length = checked_length(byte_length)?;
        let required = Self::required_bytes(byte_length)?;
        if !account.try_acquire(required) {
            return Err(MemoryError::AccountingLimit);
        }
        let mut storage = Storage {
            cells: Vec::new(),
            byte_length: length,
            account,
            charged_bytes: required,
        };
        storage
            .cells
            .try_reserve_exact(cell_count(length))
            .map_err(|_| MemoryError::Allocation)?;
        let actual = storage
            .cells
            .capacity()
            .checked_mul(CELL_BYTES)
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<Storage>()))
            .ok_or(MemoryError::AddressSpace)?;
        let extra = actual
            .checked_sub(required)
            .ok_or(MemoryError::Allocation)?;
        if extra != 0 {
            if !storage.account.try_acquire(extra) {
                return Err(MemoryError::AccountingLimit);
            }
            storage.charged_bytes = actual;
        }
        Ok(Self { storage })
    }

    /// Exact conservative charge for the next initialization step, including
    /// padding. A ready builder has no initialization work left.
    pub fn next_initialization_work(&self) -> usize {
        self.next_cell_count() * CELL_BYTES
    }

    /// Initializes at most 4 KiB, without allocating. The caller must admit
    /// next_initialization_work() before this call. Returns newly zeroed bytes.
    pub fn initialize_chunk(&mut self) -> usize {
        let count = self.next_cell_count();
        for _ in 0..count {
            self.storage.cells.push(AtomicU64::new(0));
        }
        count * CELL_BYTES
    }

    fn next_cell_count(&self) -> usize {
        (cell_count(self.storage.byte_length) - self.storage.cells.len())
            .min(INITIALIZE_CHUNK_BYTES / CELL_BYTES)
    }

    pub fn accounted_bytes(&self) -> usize {
        self.storage.charged_bytes
    }

    /// Failure consumes and releases an incomplete builder; no partially
    /// initialized storage can escape through a SharedBlock.
    pub fn finish(self) -> Result<SharedBlock, MemoryError> {
        if self.storage.cells.len() != cell_count(self.storage.byte_length) {
            return Err(MemoryError::Incomplete);
        }
        Ok(SharedBlock {
            storage: self.storage,
        })
    }
}

fn checked_length(length: u64) -> Result<usize, MemoryError> {
    if length > MAX_BYTE_LENGTH {
        return Err(MemoryError::AddressSpace);
    }
    usize::try_from(length).map_err(|_| MemoryError::AddressSpace)
}

fn cell_count(bytes: usize) -> usize {
    bytes.div_ceil(CELL_BYTES)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteOrder {
    Little,
    Big,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScalarAccess {
    pub offset: usize,
    pub width: usize,
    pub order: ByteOrder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RmwOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Exchange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomicOutcome {
    /// Load/RMW/CAS return observed old bits. Store returns stored low bits;
    /// the JS integration must instead return its original converted argument.
    Complete(u64),
    /// No mutation linearized. Preserve converted arguments and retry later;
    /// do not rerun guest coercion. Other agents may have changed the block.
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtomicStep {
    pub outcome: AtomicOutcome,
    /// Conservative work actually attempted, bounded by mutation_work_bound.
    pub work_units: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteStep {
    /// A successfully written prefix, at most one cell. Zero with nonempty
    /// input means Retry. Advance the caller's cursor only by this amount.
    pub written: usize,
    pub work_units: u64,
}

/// Upper bound to admit before an atomic mutation or one raw write step. Zero
/// attempts deliberately does no memory access, allowing an exhausted quantum
/// to retain an operation without performing work. Inputs are still validated.
pub fn mutation_work_bound(max_attempts: u8) -> u64 {
    let attempts = max_attempts.min(MAX_CAS_ATTEMPTS);
    if attempts == 0 {
        0
    } else {
        1 + 4 * u64::from(attempts)
    }
}

/// Upper bound to admit before a bounded raw/scalar read. The block validates
/// the actual byte range separately; this function neither reads nor allocates.
pub fn read_work_bound(offset: usize, count: usize) -> Result<u64, MemoryError> {
    if count > READ_CHUNK_BYTES {
        return Err(MemoryError::ChunkTooLarge);
    }
    let cells = if count == 0 {
        0
    } else {
        (offset % CELL_BYTES + count).div_ceil(CELL_BYTES)
    };
    Ok((count + cells) as u64)
}

#[derive(Clone, Copy)]
enum Mutation {
    Store(u64),
    Rmw(RmwOp, u64),
    CompareExchange { expected: u64, replacement: u64 },
}

/// A fixed-length shared block. Wrap it in an admitted Arc to share ownership;
/// cloning a block's data is deliberately not supported. The account owns the
/// allocation once, independent of the number of VM wrappers or agent handles.
pub struct SharedBlock {
    storage: Storage,
}

impl SharedBlock {
    pub fn byte_length(&self) -> usize {
        self.storage.byte_length
    }

    pub fn accounted_bytes(&self) -> usize {
        self.storage.charged_bytes
    }

    fn range(&self, offset: usize, length: usize) -> Result<(), MemoryError> {
        if offset > self.byte_length() || length > self.byte_length() - offset {
            Err(MemoryError::OutOfBounds)
        } else {
            Ok(())
        }
    }

    fn atomic_location(&self, offset: usize, width: usize) -> Result<(), MemoryError> {
        check_width(width)?;
        if !offset.is_multiple_of(width) {
            return Err(MemoryError::Misaligned);
        }
        self.range(offset, width)
    }

    /// A single no-tear SeqCst load. Caller charges fixed scalar work separately.
    pub fn atomic_load(&self, access: ScalarAccess) -> Result<u64, MemoryError> {
        let ScalarAccess {
            offset,
            width,
            order,
        } = access;
        self.atomic_location(offset, width)?;
        let word = self.storage.cells[offset / CELL_BYTES].load(Ordering::SeqCst);
        Ok(decode(
            (word >> ((offset % CELL_BYTES) * 8)) & mask(width),
            width,
            order,
        ))
    }

    pub fn atomic_store(
        &self,
        access: ScalarAccess,
        bits: u64,
        max_attempts: u8,
    ) -> Result<AtomicStep, MemoryError> {
        let ScalarAccess {
            offset,
            width,
            order,
        } = access;
        self.atomic_location(offset, width)?;
        Ok(self.mutate(offset, width, order, Mutation::Store(bits), max_attempts))
    }

    pub fn atomic_rmw(
        &self,
        access: ScalarAccess,
        bits: u64,
        operation: RmwOp,
        max_attempts: u8,
    ) -> Result<AtomicStep, MemoryError> {
        let ScalarAccess {
            offset,
            width,
            order,
        } = access;
        self.atomic_location(offset, width)?;
        Ok(self.mutate(
            offset,
            width,
            order,
            Mutation::Rmw(operation, bits),
            max_attempts,
        ))
    }

    pub fn atomic_compare_exchange(
        &self,
        access: ScalarAccess,
        expected: u64,
        replacement: u64,
        max_attempts: u8,
    ) -> Result<AtomicStep, MemoryError> {
        let ScalarAccess {
            offset,
            width,
            order,
        } = access;
        self.atomic_location(offset, width)?;
        Ok(self.mutate(
            offset,
            width,
            order,
            Mutation::CompareExchange {
                expected,
                replacement,
            },
            max_attempts,
        ))
    }

    /// Copy a bounded raw byte range through uniform atomic cells. Each covered
    /// cell is read once; across cells this is intentionally not a snapshot.
    /// Returns a conservative charge: bytes copied plus atomic loads.
    pub fn read_bytes(&self, offset: usize, output: &mut [u8]) -> Result<u64, MemoryError> {
        read_work_bound(offset, output.len())?;
        self.range(offset, output.len())?;
        let mut copied = 0;
        let mut loads = 0;
        while copied < output.len() {
            let position = offset + copied;
            let within = position % CELL_BYTES;
            let count = (CELL_BYTES - within).min(output.len() - copied);
            let word = self.storage.cells[position / CELL_BYTES]
                .load(Ordering::SeqCst)
                .to_le_bytes();
            output[copied..copied + count].copy_from_slice(&word[within..within + count]);
            copied += count;
            loads += 1;
        }
        Ok((copied + loads) as u64)
    }

    /// Ordinary typed/DataView scalar read, including unaligned accesses.
    /// Aligned integer elements fit one cell and cannot tear. An unaligned
    /// DataView access spanning cells may observe separate concurrent writes.
    pub fn read_scalar(&self, access: ScalarAccess) -> Result<u64, MemoryError> {
        let ScalarAccess {
            offset,
            width,
            order,
        } = access;
        check_width(width)?;
        let mut bytes = [0u8; CELL_BYTES];
        self.read_bytes(offset, &mut bytes[..width])?;
        Ok(decode(u64::from_le_bytes(bytes), width, order))
    }

    /// Writes at most the prefix ending at the current cell boundary. The
    /// entire input range is validated before mutation; no byte borrow or
    /// pointer into storage escapes. Repeat with the remaining input after a
    /// successful prefix; a retry does not rewrite any earlier prefix.
    pub fn write_bytes_step(
        &self,
        offset: usize,
        bytes: &[u8],
        max_attempts: u8,
    ) -> Result<WriteStep, MemoryError> {
        self.range(offset, bytes.len())?;
        if bytes.is_empty() {
            return Ok(WriteStep {
                written: 0,
                work_units: 0,
            });
        }
        let count = (CELL_BYTES - offset % CELL_BYTES).min(bytes.len());
        let mut encoded = [0u8; CELL_BYTES];
        encoded[..count].copy_from_slice(&bytes[..count]);
        let step = self.mutate(
            offset,
            count,
            ByteOrder::Little,
            Mutation::Store(u64::from_le_bytes(encoded)),
            max_attempts,
        );
        Ok(WriteStep {
            written: match step.outcome {
                AtomicOutcome::Complete(_) => count,
                AtomicOutcome::Retry => 0,
            },
            work_units: step.work_units,
        })
    }

    /// Encodes a scalar once conceptually and advances its caller-owned byte
    /// cursor. An unaligned cross-cell write may tear, as permitted for DataView.
    /// The same converted bits/order/width must be retained until completion.
    pub fn write_scalar_step(
        &self,
        access: ScalarAccess,
        bits: u64,
        written: usize,
        max_attempts: u8,
    ) -> Result<WriteStep, MemoryError> {
        let ScalarAccess {
            offset,
            width,
            order,
        } = access;
        check_width(width)?;
        self.range(offset, width)?;
        if written > width {
            return Err(MemoryError::OutOfBounds);
        }
        let bytes = decode(bits & mask(width), width, order).to_le_bytes();
        self.write_bytes_step(offset + written, &bytes[written..width], max_attempts)
    }

    // The caller validates that this nonempty byte range fits one cell. Width
    // may be 1..8 for raw byte writes, but numeric atomic APIs allow 1/2/4/8.
    fn mutate(
        &self,
        offset: usize,
        width: usize,
        order: ByteOrder,
        operation: Mutation,
        max_attempts: u8,
    ) -> AtomicStep {
        let attempts = max_attempts.min(MAX_CAS_ATTEMPTS);
        if attempts == 0 {
            return AtomicStep {
                outcome: AtomicOutcome::Retry,
                work_units: 0,
            };
        }
        let cell = &self.storage.cells[offset / CELL_BYTES];
        // Full-cell primitive operations do not need a software retry loop.
        // Big-endian arithmetic uses the same bounded CAS path as subwords.
        if width == CELL_BYTES && order == ByteOrder::Little {
            let result = match operation {
                Mutation::Store(bits) => {
                    cell.store(bits, Ordering::SeqCst);
                    bits
                }
                Mutation::CompareExchange {
                    expected,
                    replacement,
                } => cell
                    .compare_exchange(expected, replacement, Ordering::SeqCst, Ordering::SeqCst)
                    .unwrap_or_else(|observed| observed),
                Mutation::Rmw(operation, bits) => match operation {
                    RmwOp::Add => cell.fetch_add(bits, Ordering::SeqCst),
                    RmwOp::Sub => cell.fetch_sub(bits, Ordering::SeqCst),
                    RmwOp::And => cell.fetch_and(bits, Ordering::SeqCst),
                    RmwOp::Or => cell.fetch_or(bits, Ordering::SeqCst),
                    RmwOp::Xor => cell.fetch_xor(bits, Ordering::SeqCst),
                    RmwOp::Exchange => cell.swap(bits, Ordering::SeqCst),
                },
            };
            return AtomicStep {
                outcome: AtomicOutcome::Complete(result),
                work_units: 1,
            };
        }
        let bits_mask = mask(width);
        let shift = offset % CELL_BYTES * 8;
        let cell_mask = bits_mask << shift;
        let mut observed = cell.load(Ordering::SeqCst);
        let mut work_units = 1;
        for _ in 0..attempts {
            let old = decode((observed >> shift) & bits_mask, width, order);
            let replacement = match operation {
                Mutation::Store(bits) => bits,
                Mutation::Rmw(operation, bits) => match operation {
                    RmwOp::Add => old.wrapping_add(bits),
                    RmwOp::Sub => old.wrapping_sub(bits),
                    RmwOp::And => old & bits,
                    RmwOp::Or => old | bits,
                    RmwOp::Xor => old ^ bits,
                    RmwOp::Exchange => bits,
                },
                Mutation::CompareExchange {
                    expected,
                    replacement,
                } => {
                    if old != expected & bits_mask {
                        // The preceding SeqCst load/failed CAS supplies this
                        // unsuccessful comparison's linearization point.
                        return AtomicStep {
                            outcome: AtomicOutcome::Complete(old),
                            work_units,
                        };
                    }
                    replacement
                }
            } & bits_mask;
            let next = (observed & !cell_mask) | (decode(replacement, width, order) << shift);
            work_units += 4;
            match cell.compare_exchange_weak(observed, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => {
                    return AtomicStep {
                        outcome: AtomicOutcome::Complete(match operation {
                            Mutation::Store(_) => replacement,
                            _ => old,
                        }),
                        work_units,
                    };
                }
                Err(current) => observed = current,
            }
        }
        AtomicStep {
            outcome: AtomicOutcome::Retry,
            work_units,
        }
    }
}

fn check_width(width: usize) -> Result<(), MemoryError> {
    if matches!(width, 1 | 2 | 4 | 8) {
        Ok(())
    } else {
        Err(MemoryError::InvalidWidth)
    }
}

fn mask(width: usize) -> u64 {
    u64::MAX >> ((CELL_BYTES - width) * 8)
}

// Reversing the low `width` bytes is its own inverse, so the same function
// converts between encoded cell bits and the caller's chosen byte order.
fn decode(bits: u64, width: usize, order: ByteOrder) -> u64 {
    match order {
        ByteOrder::Little => bits,
        ByteOrder::Big => bits.swap_bytes() >> ((CELL_BYTES - width) * 8),
    }
}

#[cfg(test)]
#[path = "shared_memory_tests.rs"]
mod tests;
