//! Immutable, normalized integers for the JavaScript compatibility lane.
//!
//! Values through 64 magnitude bits need no allocation. Larger values retain
//! their admitted limb allocation directly; publishing never copies a second
//! complete integer. Arithmetic and parsing live in the metered runtime module.
use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

#[derive(Clone)]
pub struct JsBigInt(Repr);

#[derive(Clone)]
enum Repr {
    Small { negative: bool, magnitude: u64 },
    Large(Arc<Large>),
}

struct Large {
    negative: bool,
    limbs: Vec<u32>,
}

impl JsBigInt {
    pub const fn from_sign_magnitude(negative: bool, magnitude: u64) -> Self {
        Self(Repr::Small {
            negative: negative && magnitude != 0,
            magnitude,
        })
    }

    pub const fn from_u64(magnitude: u64) -> Self {
        Self(Repr::Small {
            negative: false,
            magnitude,
        })
    }

    pub const fn from_i64(value: i64) -> Self {
        Self(Repr::Small {
            negative: value < 0,
            magnitude: value.unsigned_abs(),
        })
    }

    /// The caller must have admitted the vector capacity and, for a large
    /// result, `allocation_bytes(0)` before publication. No limb scan occurs.
    /// `limbs` must already be normalized (no high zero limb).
    pub fn from_normalized_parts(negative: bool, limbs: Vec<u32>) -> Self {
        assert!(limbs.last().is_none_or(|limb| *limb != 0));
        if limbs.len() <= 2 {
            let magnitude = u64::from(limbs.first().copied().unwrap_or(0))
                | (u64::from(limbs.get(1).copied().unwrap_or(0)) << 32);
            Self::from_sign_magnitude(negative, magnitude)
        } else {
            Self(Repr::Large(Arc::new(Large { negative, limbs })))
        }
    }

    pub fn negative(&self) -> bool {
        match &self.0 {
            Repr::Small { negative, .. } => *negative,
            Repr::Large(value) => value.negative,
        }
    }

    pub fn limb_len(&self) -> usize {
        match &self.0 {
            Repr::Small { magnitude: 0, .. } => 0,
            Repr::Small { magnitude, .. } => {
                if *magnitude <= u64::from(u32::MAX) {
                    1
                } else {
                    2
                }
            }
            Repr::Large(value) => value.limbs.len(),
        }
    }

    /// Little-endian magnitude limb, with zero extension beyond the magnitude.
    pub fn limb(&self, index: usize) -> u32 {
        match &self.0 {
            Repr::Small { magnitude, .. } => match index {
                0 => *magnitude as u32,
                1 => (*magnitude >> 32) as u32,
                _ => 0,
            },
            Repr::Large(value) => value.limbs.get(index).copied().unwrap_or(0),
        }
    }

    pub fn bit_len(&self) -> u64 {
        let length = self.limb_len();
        if length == 0 {
            0
        } else {
            (length as u64 - 1) * 32 + u64::from(32 - self.limb(length - 1).leading_zeros())
        }
    }

    /// Low 64 bits in infinite two's-complement representation.
    pub fn low_u64(&self) -> u64 {
        let magnitude = u64::from(self.limb(0)) | (u64::from(self.limb(1)) << 32);
        if self.negative() {
            magnitude.wrapping_neg()
        } else {
            magnitude
        }
    }

    pub fn magnitude_u64(&self) -> Option<u64> {
        (self.limb_len() <= 2).then(|| u64::from(self.limb(0)) | (u64::from(self.limb(1)) << 32))
    }

    /// Retained allocation, conservatively counted for each live value owner.
    pub fn owned_bytes(&self) -> usize {
        match &self.0 {
            Repr::Small { .. } => 0,
            Repr::Large(value) => Self::allocation_bytes(value.limbs.capacity()),
        }
    }

    pub fn allocation_bytes(limb_capacity: usize) -> usize {
        std::mem::size_of::<Large>()
            .saturating_add(2 * std::mem::size_of::<usize>())
            .saturating_add(limb_capacity.saturating_mul(std::mem::size_of::<u32>()))
    }

    pub fn same_allocation(&self, other: &Self) -> bool {
        matches!((&self.0, &other.0), (Repr::Large(a), Repr::Large(b)) if Arc::ptr_eq(a,b))
    }

    /// Numeric comparison. VM callers must admit the inspected limbs first;
    /// the public value type has no runtime or authority to spend guest fuel.
    pub fn cmp_magnitude(&self, other: &Self) -> Ordering {
        self.limb_len().cmp(&other.limb_len()).then_with(|| {
            if self.same_allocation(other) {
                return Ordering::Equal;
            }
            for i in (0..self.limb_len()).rev() {
                let order = self.limb(i).cmp(&other.limb(i));
                if order != Ordering::Equal {
                    return order;
                }
            }
            Ordering::Equal
        })
    }
}

impl PartialEq for JsBigInt {
    fn eq(&self, other: &Self) -> bool {
        self.negative() == other.negative() && self.cmp_magnitude(other) == Ordering::Equal
    }
}
impl Eq for JsBigInt {}
impl PartialOrd for JsBigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for JsBigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative(), other.negative()) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (negative, _) => {
                let order = self.cmp_magnitude(other);
                if negative { order.reverse() } else { order }
            }
        }
    }
}
impl fmt::Debug for JsBigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(magnitude) = self.magnitude_u64() {
            return write!(
                f,
                "{}{}n",
                if self.negative() { "-" } else { "" },
                magnitude
            );
        }
        // Diagnostic formatting must not allocate or print an unbounded value.
        write!(
            f,
            "BigInt({}{} bits, high=0x{:08x})",
            if self.negative() { "-" } else { "" },
            self.bit_len(),
            self.limb(self.limb_len() - 1)
        )
    }
}
