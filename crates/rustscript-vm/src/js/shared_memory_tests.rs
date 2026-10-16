use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};

struct Account {
    limit: usize,
    used: AtomicUsize,
    peak: AtomicUsize,
    acquisitions: AtomicUsize,
    releases: AtomicUsize,
}

impl Account {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            acquisitions: AtomicUsize::new(0),
            releases: AtomicUsize::new(0),
        })
    }

    fn used(&self) -> usize {
        self.used.load(Ordering::SeqCst)
    }
}

impl SharedMemoryAccount for Account {
    fn try_acquire(&self, bytes: usize) -> bool {
        match self
            .used
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                current
                    .checked_add(bytes)
                    .filter(|total| *total <= self.limit)
            }) {
            Ok(previous) => {
                self.peak.fetch_max(previous + bytes, Ordering::SeqCst);
                self.acquisitions.fetch_add(1, Ordering::SeqCst);
                true
            }
            Err(_) => false,
        }
    }

    fn release(&self, bytes: usize) {
        let previous = self.used.fetch_sub(bytes, Ordering::SeqCst);
        assert!(previous >= bytes);
        self.releases.fetch_add(1, Ordering::SeqCst);
    }
}

fn block(length: u64) -> (Arc<SharedBlock>, Arc<Account>) {
    let account = Account::new(1024 * 1024);
    let mut builder = SharedBlockBuilder::new(length, account.clone()).unwrap();
    while builder.next_initialization_work() != 0 {
        let expected = builder.next_initialization_work();
        assert!(expected <= INITIALIZE_CHUNK_BYTES);
        assert_eq!(builder.initialize_chunk(), expected);
    }
    let block = Arc::new(builder.finish().unwrap());
    assert_eq!(account.used(), block.accounted_bytes());
    (block, account)
}

fn access(offset: usize, width: usize, order: ByteOrder) -> ScalarAccess {
    ScalarAccess {
        offset,
        width,
        order,
    }
}

fn complete(mut operation: impl FnMut() -> Result<AtomicStep, MemoryError>) -> u64 {
    // Tests never let a broken retry path hang the process. Production retries
    // instead consume the ordinary VM continuation's fixed resource budget.
    for _ in 0..100_000 {
        let step = operation().unwrap();
        assert!(step.work_units <= mutation_work_bound(MAX_CAS_ATTEMPTS));
        if let AtomicOutcome::Complete(value) = step.outcome {
            return value;
        }
        std::thread::yield_now();
    }
    panic!("bounded test retry budget exhausted");
}

fn store(block: &SharedBlock, at: ScalarAccess, bits: u64) {
    assert_eq!(
        complete(|| block.atomic_store(at, bits, MAX_CAS_ATTEMPTS)),
        bits & mask(at.width),
    );
}

fn write_scalar(block: &SharedBlock, at: ScalarAccess, bits: u64) {
    let mut written = 0;
    for _ in 0..100_000 {
        let step = block
            .write_scalar_step(at, bits, written, MAX_CAS_ATTEMPTS)
            .unwrap();
        assert!(step.work_units <= mutation_work_bound(MAX_CAS_ATTEMPTS));
        written += step.written;
        if written == at.width {
            return;
        }
        std::thread::yield_now();
    }
    panic!("bounded scalar write retry budget exhausted");
}

#[test]
fn construction_is_zeroed_bounded_and_charged_once_until_last_owner_drops() {
    let account = Account::new(64 * 1024);
    let mut builder = SharedBlockBuilder::new(8193, account.clone()).unwrap();
    let charge = builder.accounted_bytes();
    assert_eq!(account.used(), charge);
    assert!(charge >= SharedBlockBuilder::required_bytes(8193).unwrap());
    assert_eq!(builder.initialize_chunk(), 4096);
    assert_eq!(builder.initialize_chunk(), 4096);
    assert_eq!(builder.initialize_chunk(), 8);
    assert_eq!(builder.next_initialization_work(), 0);
    assert_eq!(builder.initialize_chunk(), 0);
    let block = Arc::new(builder.finish().unwrap());
    let second = block.clone();
    assert_eq!(block.byte_length(), 8193);
    assert_eq!(block.accounted_bytes(), charge);
    let mut cursor = 0;
    while cursor < block.byte_length() {
        let mut bytes = [1u8; READ_CHUNK_BYTES];
        let count = bytes.len().min(block.byte_length() - cursor);
        let actual = block.read_bytes(cursor, &mut bytes[..count]).unwrap();
        assert_eq!(actual, read_work_bound(cursor, count).unwrap());
        assert!(bytes[..count].iter().all(|byte| *byte == 0));
        cursor += count;
    }
    drop(block);
    assert_eq!(account.used(), charge);
    drop(second);
    assert_eq!(account.used(), 0);
    assert_eq!(account.releases.load(Ordering::SeqCst), 1);
}

#[test]
fn admission_address_space_and_cancelled_initialization_do_not_leak() {
    let required = SharedBlockBuilder::required_bytes(32).unwrap();
    let too_small = Account::new(required - 1);
    assert!(matches!(
        SharedBlockBuilder::new(32, too_small.clone()),
        Err(MemoryError::AccountingLimit)
    ));
    assert_eq!(too_small.used(), 0);
    assert_eq!(too_small.acquisitions.load(Ordering::SeqCst), 0);

    let account = Account::new(64 * 1024);
    assert!(matches!(
        SharedBlockBuilder::new(MAX_BYTE_LENGTH + 1, account.clone()),
        Err(MemoryError::AddressSpace)
    ));
    assert_eq!(account.used(), 0);
    assert_eq!(account.acquisitions.load(Ordering::SeqCst), 0);
    // The declared backend boundary can be checked without allocating 2 GiB.
    assert!(SharedBlockBuilder::required_bytes(MAX_BYTE_LENGTH).is_ok());
    assert_eq!(
        SharedBlockBuilder::required_bytes(u64::MAX),
        Err(MemoryError::AddressSpace)
    );

    let mut builder = SharedBlockBuilder::new(8192, account.clone()).unwrap();
    builder.initialize_chunk();
    assert!(account.used() >= 8192);
    drop(builder);
    assert_eq!(account.used(), 0);

    let builder = SharedBlockBuilder::new(8, account.clone()).unwrap();
    assert!(matches!(builder.finish(), Err(MemoryError::Incomplete)));
    assert_eq!(account.used(), 0);
    assert_eq!(account.releases.load(Ordering::SeqCst), 2);
}

#[test]
fn empty_block_has_metadata_charge_and_no_addressable_padding() {
    let (empty, account) = block(0);
    assert_eq!(empty.byte_length(), 0);
    assert_eq!(empty.accounted_bytes(), std::mem::size_of::<Storage>());
    assert_eq!(empty.read_bytes(0, &mut []), Ok(0));
    assert_eq!(empty.write_bytes_step(0, &[], 8).unwrap().written, 0);
    assert_eq!(
        empty.atomic_load(access(0, 1, ByteOrder::Little)),
        Err(MemoryError::OutOfBounds)
    );
    drop(empty);
    assert_eq!(account.used(), 0);

    let (partial, _) = block(9);
    assert_eq!(partial.atomic_load(access(8, 1, ByteOrder::Little)), Ok(0));
    assert_eq!(
        partial.atomic_load(access(9, 1, ByteOrder::Little)),
        Err(MemoryError::OutOfBounds)
    );
    assert_eq!(
        partial.atomic_load(access(8, 8, ByteOrder::Little)),
        Err(MemoryError::OutOfBounds)
    );
}

#[test]
fn atomic_width_alignment_range_and_work_are_checked_before_mutation() {
    let (block, _) = block(16);
    for width in [0, 3, 5, 6, 7, 9, usize::MAX] {
        assert_eq!(
            block.atomic_load(access(0, width, ByteOrder::Little)),
            Err(MemoryError::InvalidWidth)
        );
    }
    assert_eq!(
        block.atomic_store(access(1, 4, ByteOrder::Little), 3, 8),
        Err(MemoryError::Misaligned)
    );
    assert_eq!(
        block.atomic_load(access(usize::MAX, 1, ByteOrder::Little)),
        Err(MemoryError::OutOfBounds)
    );
    assert_eq!(
        block.write_bytes_step(15, &[1, 2], 8),
        Err(MemoryError::OutOfBounds)
    );
    assert_eq!(
        block.read_scalar(access(0, 3, ByteOrder::Big)),
        Err(MemoryError::InvalidWidth)
    );
    assert_eq!(
        block.read_bytes(0, &mut [0; READ_CHUNK_BYTES + 1]),
        Err(MemoryError::ChunkTooLarge)
    );
    assert_eq!(
        block.write_scalar_step(access(0, 8, ByteOrder::Big), 0, 9, 8),
        Err(MemoryError::OutOfBounds)
    );
    assert_eq!(block.atomic_load(access(8, 8, ByteOrder::Little)), Ok(0));
    assert_eq!(
        mutation_work_bound(255),
        mutation_work_bound(MAX_CAS_ATTEMPTS)
    );
}

#[test]
fn zero_attempts_retry_without_writes_and_all_mutations_preserve_neighbors() {
    let (block, _) = block(8);
    let full = access(0, 8, ByteOrder::Little);
    store(&block, full, 0x8877_6655_4433_2211);
    for at in [
        access(0, 1, ByteOrder::Little),
        access(4, 4, ByteOrder::Big),
        full,
    ] {
        for step in [
            block.atomic_store(at, 0, 0).unwrap(),
            block.atomic_rmw(at, 1, RmwOp::Add, 0).unwrap(),
            block.atomic_compare_exchange(at, 0, 1, 0).unwrap(),
        ] {
            assert_eq!(
                step,
                AtomicStep {
                    outcome: AtomicOutcome::Retry,
                    work_units: 0
                }
            );
        }
    }
    assert_eq!(block.atomic_load(full), Ok(0x8877_6655_4433_2211));
    assert_eq!(block.write_bytes_step(2, &[1, 2, 3], 0).unwrap().written, 0);
    assert_eq!(block.atomic_load(full), Ok(0x8877_6655_4433_2211));

    let middle = access(2, 2, ByteOrder::Little);
    assert_eq!(
        complete(|| block.atomic_compare_exchange(middle, 0, 0xffff, 8)),
        0x4433
    );
    assert_eq!(block.atomic_load(full), Ok(0x8877_6655_4433_2211));
    assert_eq!(
        complete(|| block.atomic_compare_exchange(middle, 0x4433, 0xabcde, 8)),
        0x4433
    );
    assert_eq!(block.atomic_load(full), Ok(0x8877_6655_bcde_2211));
}

#[test]
fn every_atomic_width_and_byte_order_wraps_and_returns_old_raw_bits() {
    let (block, _) = block(8);
    for width in [1, 2, 4, 8] {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let at = access(0, width, order);
            let maximum = mask(width);
            store(&block, at, maximum);
            assert_eq!(complete(|| block.atomic_rmw(at, 1, RmwOp::Add, 8)), maximum);
            assert_eq!(block.atomic_load(at), Ok(0));
            assert_eq!(complete(|| block.atomic_rmw(at, 1, RmwOp::Sub, 8)), 0);
            assert_eq!(block.atomic_load(at), Ok(maximum));
            assert_eq!(
                complete(|| block.atomic_rmw(at, 0x55, RmwOp::And, 8)),
                maximum
            );
            assert_eq!(complete(|| block.atomic_rmw(at, 0xa0, RmwOp::Or, 8)), 0x55);
            assert_eq!(complete(|| block.atomic_rmw(at, 0xff, RmwOp::Xor, 8)), 0xf5);
            assert_eq!(
                complete(|| block.atomic_rmw(at, 0x71, RmwOp::Exchange, 8)),
                0x0a
            );
            assert_eq!(block.atomic_load(at), Ok(0x71));
            assert_eq!(
                complete(|| block.atomic_compare_exchange(at, 0x71, 0x9a, 8)),
                0x71
            );
            assert_eq!(block.atomic_load(at), Ok(0x9a));
        }
    }
}

#[test]
fn raw_and_unaligned_scalar_access_share_cells_with_explicit_byte_order() {
    let (block, _) = block(24);
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let at = access(5, 8, order);
        let bits = 0x8877_6655_4433_2211;
        let first = block.write_scalar_step(at, bits, 0, 8).unwrap();
        assert_eq!(first.written, 3);
        let second = block.write_scalar_step(at, bits, first.written, 8).unwrap();
        assert_eq!(second.written, 5);
        assert_eq!(block.read_scalar(at), Ok(bits));
        let mut bytes = [0; 8];
        assert_eq!(block.read_bytes(5, &mut bytes), Ok(10));
        assert_eq!(
            bytes,
            match order {
                ByteOrder::Little => bits.to_le_bytes(),
                ByteOrder::Big => bits.to_be_bytes(),
            }
        );
        assert_eq!(block.atomic_load(access(4, 1, ByteOrder::Little)), Ok(0));
        assert_eq!(block.atomic_load(access(13, 1, ByteOrder::Little)), Ok(0));
    }
    // An ordinary aligned Int32 access and an Atomics access use the same bytes.
    let at = access(16, 4, ByteOrder::Big);
    write_scalar(&block, at, 0x1234_5678);
    assert_eq!(block.atomic_load(at), Ok(0x1234_5678));
    assert_eq!(
        block.atomic_load(access(16, 4, ByteOrder::Little)),
        Ok(0x7856_3412)
    );
}

#[test]
fn concurrent_fetch_add_has_no_lost_updates_and_unique_old_values() {
    for width in [4, 8] {
        let (block, _) = block(8);
        let at = access(0, width, ByteOrder::Little);
        let start = std::sync::Barrier::new(4);
        let mut observed = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..4 {
                let block = &block;
                let start = &start;
                workers.push(scope.spawn(move || {
                    let mut values = Vec::new();
                    start.wait();
                    for _ in 0..1000 {
                        values.push(complete(|| block.atomic_rmw(at, 1, RmwOp::Add, 8)));
                    }
                    values
                }));
            }
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(block.atomic_load(at), Ok(4000));
        observed.sort_unstable();
        assert_eq!(observed, (0..4000).collect::<Vec<_>>());
    }
}

#[test]
fn concurrent_subword_updates_preserve_other_bytes_in_the_same_cell() {
    let (block, _) = block(8);
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for lane in 0..4 {
            let block = &block;
            let start = &start;
            scope.spawn(move || {
                let at = access(lane * 2, 2, ByteOrder::Little);
                start.wait();
                for _ in 0..2000 {
                    complete(|| block.atomic_rmw(at, 1, RmwOp::Add, 1));
                }
            });
        }
    });
    for lane in 0..4 {
        assert_eq!(
            block.atomic_load(access(lane * 2, 2, ByteOrder::Little)),
            Ok(2000)
        );
    }
}

#[test]
fn seq_cst_flag_publishes_an_ordinary_shared_scalar_write() {
    let (block, _) = block(16);
    let payload = access(0, 8, ByteOrder::Little);
    let flag = access(8, 4, ByteOrder::Little);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            write_scalar(&block, payload, 0x1234_5678_9abc_def0);
            store(&block, flag, 1);
        });
        let reader = scope.spawn(|| {
            for _ in 0..1_000_000 {
                if block.atomic_load(flag).unwrap() == 1 {
                    assert_eq!(block.read_scalar(payload), Ok(0x1234_5678_9abc_def0));
                    return;
                }
                std::thread::yield_now();
            }
            panic!("bounded publication wait exhausted");
        });
        reader.join().unwrap();
    });
}

#[test]
fn naturally_aligned_ordinary_scalar_reads_do_not_tear() {
    for width in [4, 8] {
        let (block, _) = block(8);
        let at = access(0, width, ByteOrder::Little);
        let first = 0xaaaa_aaaa_aaaa_aaaa & mask(width);
        let second = 0x5555_5555_5555_5555 & mask(width);
        store(&block, at, first);
        let done = AtomicBool::new(false);
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..2000 {
                    write_scalar(&block, at, second);
                    write_scalar(&block, at, first);
                }
                done.store(true, Ordering::SeqCst);
            });
            let reader = scope.spawn(|| {
                start.wait();
                for _ in 0..1_000_000 {
                    let bits = block.read_scalar(at).unwrap();
                    assert!(bits == first || bits == second, "torn scalar {bits:x}");
                    if done.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::yield_now();
                }
                panic!("bounded no-tear test deadline exhausted");
            });
            reader.join().unwrap();
        });
    }
}

#[test]
fn concurrent_block_admission_cannot_exceed_a_shared_account() {
    let required = SharedBlockBuilder::required_bytes(4096).unwrap();
    let account = Account::new(required * 2);
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let account = &account;
            let barrier = &barrier;
            scope.spawn(move || {
                let builder = SharedBlockBuilder::new(4096, account.clone());
                barrier.wait();
                if let Ok(builder) = builder {
                    assert!(builder.accounted_bytes() >= required);
                    drop(builder);
                }
            });
        }
    });
    assert!(account.peak.load(Ordering::SeqCst) <= account.limit);
    assert_eq!(account.used(), 0);
}
