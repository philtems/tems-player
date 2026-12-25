#![forbid(unsafe_code)]
use crate::range::RangeEncoder;

/// Adaptive frequency model used by the OptimFROG residual coder.
///
/// The binary tree stores, at every internal node, the total weight of its
/// left subtree. Leaves live in `tree[m .. m + n]`.
#[derive(Clone, Debug)]
pub(crate) struct AdaptiveModel {
    n: usize,
    m: usize,
    total: u32,
    threshold: u32,
    tree: Vec<u32>,
}

impl AdaptiveModel {
    pub(crate) fn new(n: usize, threshold: u32) -> Self {
        assert!(n > 0 && n <= 0x1_0000);
        let mut m = 1usize;
        while m < n {
            m <<= 1;
        }
        let mut tree = vec![0u32; 2 * m];
        for i in 0..n {
            tree[m + i] = 1;
        }
        let mut model = Self {
            n,
            m,
            total: n as u32,
            threshold,
            tree,
        };
        model.rebuild();
        model
    }

    fn rebuild(&mut self) {
        let m = self.m;
        let mut sums = vec![0u32; 2 * m];
        for i in 0..m {
            sums[m + i] = self.tree[m + i];
        }
        for idx in (1..m).rev() {
            sums[idx] = sums[2 * idx].wrapping_add(sums[2 * idx + 1]);
        }
        for idx in 1..m {
            self.tree[idx] = sums[2 * idx];
        }
    }

    fn rescale(&mut self) {
        let mut total = 0u32;
        for i in 0..self.n {
            let idx = self.m + i;
            let w = self.tree[idx];
            let nw = ((w - 1) >> 1) + 1;
            self.tree[idx] = nw;
            total = total.wrapping_add(nw);
        }
        for i in self.n..self.m {
            self.tree[self.m + i] = 0;
        }
        self.total = total;
        self.rebuild();
    }

    fn cumulative_and_frequency(&self, symbol: usize) -> (u64, u64) {
        let mut idx = 1usize;
        let mut lo = 0usize;
        let mut hi = self.m;
        let mut cum = 0u64;
        while idx < self.m {
            let mid = (lo + hi) / 2;
            if symbol < mid {
                idx *= 2;
                hi = mid;
            } else {
                cum += self.tree[idx] as u64;
                idx = idx * 2 + 1;
                lo = mid;
            }
        }
        let freq = self.tree[self.m + symbol] as u64;
        (cum, freq)
    }

    pub(crate) fn encode(&mut self, symbol: usize, range: &mut RangeEncoder) {
        debug_assert!(symbol < self.n);
        let (cum, freq) = self.cumulative_and_frequency(symbol);
        range.encode_interval(cum, freq, self.total as u64);

        // Update leaf and the left-subtree sums along the path.
        self.tree[self.m + symbol] = self.tree[self.m + symbol].wrapping_add(2);
        let mut idx = self.m + symbol;
        while idx > 1 {
            let parent = idx / 2;
            if idx % 2 == 0 {
                self.tree[parent] = self.tree[parent].wrapping_add(2);
            }
            idx = parent;
        }
        self.total = self.total.wrapping_add(2);
        if self.total >= self.threshold {
            self.rescale();
        }
    }
}
