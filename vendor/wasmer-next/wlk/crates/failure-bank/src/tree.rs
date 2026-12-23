//! A complete binary tree whose nodes hold the sum and the minimum of their leaves.

#[derive(Clone, Copy)]
struct Node {
    sum: f64,
    min: f64,
    /// Entry that owns `min`. Ties go to the smallest id, the oldest entry.
    id: u64,
}

const EMPTY: Node = Node {
    sum: 0.0,
    min: f64::INFINITY,
    id: u64::MAX,
};

/// Slot `i` lives at `nodes[leaves + i]`. The root is `nodes[1]`.
pub(crate) struct Tree {
    leaves: usize,
    nodes: Vec<Node>,
}

impl Tree {
    /// Returns `None` if the nodes cannot be allocated.
    pub(crate) fn new(slots: usize) -> Option<Self> {
        let leaves = slots.checked_next_power_of_two()?;
        let len = leaves.checked_mul(2)?;
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(len).ok()?;
        nodes.resize(len, EMPTY);
        Some(Self { leaves, nodes })
    }

    /// `weight` must be positive and finite.
    pub(crate) fn set(&mut self, slot: usize, id: u64, weight: f64) {
        self.write(
            slot,
            Node {
                sum: weight,
                min: weight,
                id,
            },
        );
    }

    pub(crate) fn clear(&mut self, slot: usize) {
        self.write(slot, EMPTY);
    }

    // Recompute every parent from both children instead of adding a difference,
    // so rounding errors never accumulate.
    fn write(&mut self, slot: usize, node: Node) {
        let mut index = self.leaves + slot;
        self.nodes[index] = node;
        while index > 1 {
            index /= 2;
            let (left, right) = (self.nodes[2 * index], self.nodes[2 * index + 1]);
            let lower = if (right.min, right.id) < (left.min, left.id) {
                right
            } else {
                left
            };
            self.nodes[index] = Node {
                sum: left.sum + right.sum,
                ..lower
            };
        }
    }

    pub(crate) fn weight(&self, slot: usize) -> f64 {
        self.nodes[self.leaves + slot].sum
    }

    pub(crate) fn total(&self) -> f64 {
        self.nodes[1].sum
    }

    /// The smallest weight and the entry that owns it.
    pub(crate) fn lowest(&self) -> Option<(f64, u64)> {
        let root = self.nodes[1];
        (root.sum > 0.0).then_some((root.min, root.id))
    }

    /// The slot whose share of the running total covers `mass`. The tree must
    /// not be empty. An empty slot is never returned, even if rounding pushes
    /// `mass` to the total.
    pub(crate) fn find(&self, mut mass: f64) -> usize {
        let mut index = 1;
        while index < self.leaves {
            index *= 2;
            let left = self.nodes[index].sum;
            if mass >= left && self.nodes[index + 1].sum > 0.0 {
                mass -= left;
                index += 1;
            }
        }
        index - self.leaves
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_never_select_an_empty_slot() {
        let mut tree = Tree::new(5).expect("tree");
        assert!(tree.lowest().is_none());
        tree.set(1, 10, 2.0);
        tree.set(4, 11, 3.0);
        assert_eq!(tree.total(), 5.0);
        for (mass, slot) in [(0.0, 1), (1.999, 1), (2.0, 4), (5.0, 4), (9.0, 4)] {
            assert_eq!(tree.find(mass), slot, "mass {mass}");
        }
        tree.clear(4);
        assert_eq!(tree.find(5.0), 1);
        assert_eq!(tree.lowest(), Some((2.0, 10)));
    }

    #[test]
    fn equal_weights_name_the_oldest_and_totals_do_not_drift() {
        let mut tree = Tree::new(8).expect("tree");
        for slot in 0..8 {
            tree.set(slot, 20 - slot as u64, 0.1);
        }
        assert_eq!(tree.lowest(), Some((0.1, 13)));
        let before = tree.total();
        for round in 0..10_000 {
            tree.set(3, 17, 1e12 + f64::from(round));
        }
        tree.set(3, 17, 0.1);
        assert_eq!(tree.total().to_bits(), before.to_bits());
    }

    #[test]
    fn impossible_sizes_are_refused() {
        assert!(Tree::new(usize::MAX).is_none());
        assert!(Tree::new(1 << 60).is_none());
    }
}
