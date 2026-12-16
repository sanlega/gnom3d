//! Bounding volume hierarchy builder for the path tracer (binned SAH, built on the CPU).
//! The same builder makes the per-mesh BLAS (over triangles) and the instance TLAS.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

/// 32 bytes, read as-is by `pathtrace.wgsl`. Leaf when `n > 0`: items `a..a + n` of the build
/// order. Inner node (`n == 0`): its children are nodes `a` and `a + 1`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Node {
    pub lo: [f32; 3],
    pub a: u32,
    pub hi: [f32; 3],
    pub n: u32,
}

#[derive(Clone, Copy)]
pub struct Aabb {
    pub lo: Vec3,
    pub hi: Vec3,
}

impl Aabb {
    pub const EMPTY: Aabb = Aabb { lo: Vec3::splat(f32::MAX), hi: Vec3::splat(f32::MIN) };

    pub fn grow(&mut self, o: &Aabb) {
        self.lo = self.lo.min(o.lo);
        self.hi = self.hi.max(o.hi);
    }

    fn area(&self) -> f32 {
        let e = (self.hi - self.lo).max(Vec3::ZERO);
        2.0 * (e.x * e.y + e.y * e.z + e.z * e.x)
    }

    fn centre(&self) -> Vec3 {
        (self.lo + self.hi) * 0.5
    }
}

const BINS: usize = 12;
/// Past this depth every split is a median split, so the traversal stack (64 in the shader) never overflows.
const SAH_DEPTH: u32 = 40;

/// Builds a BVH over `boxes` with at most `max_leaf` items per leaf. Returns the nodes (root is
/// node 0) and the item order the leaves index into.
pub fn build(boxes: &[Aabb], max_leaf: usize) -> (Vec<Node>, Vec<u32>) {
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    // An inverted box no ray enters, for the empty case.
    let mut nodes = vec![Node { lo: [f32::MAX; 3], a: 0, hi: [f32::MIN; 3], n: 0 }];
    if !boxes.is_empty() {
        split(boxes, &mut order, 0, 0, &mut nodes, max_leaf, 0);
    }
    (nodes, order)
}

fn split(boxes: &[Aabb], idx: &mut [u32], start: usize, node: usize, nodes: &mut Vec<Node>, max_leaf: usize, depth: u32) {
    let mut b = Aabb::EMPTY;
    let mut cb = Aabb::EMPTY;
    for &i in idx.iter() {
        b.grow(&boxes[i as usize]);
        let c = boxes[i as usize].centre();
        cb.grow(&Aabb { lo: c, hi: c });
    }
    let items = idx.len();
    let leaf = |nodes: &mut Vec<Node>| nodes[node] = Node { lo: b.lo.to_array(), a: start as u32, hi: b.hi.to_array(), n: items as u32 };
    let ext = cb.hi - cb.lo;
    let axis = if ext.x >= ext.y && ext.x >= ext.z {
        0
    } else if ext.y >= ext.z {
        1
    } else {
        2
    };
    if idx.len() <= max_leaf.min(2) || (idx.len() <= max_leaf && ext[axis] <= 0.0) {
        return leaf(nodes);
    }
    let mut mid = idx.len() / 2;
    let median = |idx: &mut [u32]| {
        idx.select_nth_unstable_by(idx.len() / 2, |&x, &y| boxes[x as usize].centre()[axis].total_cmp(&boxes[y as usize].centre()[axis]));
    };
    if ext[axis] <= 0.0 || depth >= SAH_DEPTH {
        median(idx);
    } else {
        let bin_of =
            |i: u32| (((boxes[i as usize].centre()[axis] - cb.lo[axis]) / ext[axis]) * BINS as f32).min(BINS as f32 - 1.0) as usize;
        let mut count = [0usize; BINS];
        let mut bb = [Aabb::EMPTY; BINS];
        for &i in idx.iter() {
            let k = bin_of(i);
            count[k] += 1;
            bb[k].grow(&boxes[i as usize]);
        }
        // Sweep: cost of splitting after bin k = area(left) * n(left) + area(right) * n(right).
        let (mut left_cost, mut acc, mut n) = ([0.0f32; BINS], Aabb::EMPTY, 0);
        for k in 0..BINS - 1 {
            acc.grow(&bb[k]);
            n += count[k];
            left_cost[k] = if n > 0 { acc.area() * n as f32 } else { f32::MAX };
        }
        let (mut best, mut best_k, mut acc, mut n) = (f32::MAX, 0, Aabb::EMPTY, 0);
        for k in (0..BINS - 1).rev() {
            acc.grow(&bb[k + 1]);
            n += count[k + 1];
            let c = if n > 0 { left_cost[k] + acc.area() * n as f32 } else { f32::MAX };
            if c < best {
                (best, best_k) = (c, k);
            }
        }
        if idx.len() <= max_leaf && best >= b.area() * idx.len() as f32 {
            return leaf(nodes);
        }
        // In-place partition by bin.
        let (mut i, mut j) = (0, idx.len());
        while i < j {
            if bin_of(idx[i]) <= best_k {
                i += 1;
            } else {
                j -= 1;
                idx.swap(i, j);
            }
        }
        if i == 0 || i == idx.len() {
            median(idx);
        } else {
            mid = i;
        }
    }
    let left = nodes.len();
    nodes.push(Node::zeroed());
    nodes.push(Node::zeroed());
    nodes[node] = Node { lo: b.lo.to_array(), a: left as u32, hi: b.hi.to_array(), n: 0 };
    let (l, r) = idx.split_at_mut(mid);
    split(boxes, l, start, left, nodes, max_leaf, depth + 1);
    split(boxes, r, start + mid, left + 1, nodes, max_leaf, depth + 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_lands_in_exactly_one_leaf_inside_its_bounds() {
        // A line of boxes plus a pile at one spot: exercises SAH and the median fallback.
        let mut boxes: Vec<Aabb> =
            (0..200).map(|i| Aabb { lo: Vec3::new(i as f32, 0.0, 0.0), hi: Vec3::new(i as f32 + 0.5, 1.0, 1.0) }).collect();
        boxes.extend((0..50).map(|_| Aabb { lo: Vec3::splat(-5.0), hi: Vec3::splat(-4.0) }));
        let (nodes, order) = build(&boxes, 4);
        let mut seen = vec![0; boxes.len()];
        let mut stack = vec![(0usize, Aabb { lo: Vec3::splat(f32::MIN), hi: Vec3::splat(f32::MAX) })];
        while let Some((n, parent)) = stack.pop() {
            let node = nodes[n];
            let (lo, hi) = (Vec3::from(node.lo), Vec3::from(node.hi));
            assert!(lo.cmpge(parent.lo).all() && hi.cmple(parent.hi).all(), "child escapes its parent");
            let me = Aabb { lo, hi };
            if node.n == 0 {
                stack.push((node.a as usize, me));
                stack.push((node.a as usize + 1, me));
            } else {
                for &i in &order[node.a as usize..(node.a + node.n) as usize] {
                    let b = boxes[i as usize];
                    assert!(b.lo.cmpge(lo).all() && b.hi.cmple(hi).all(), "item outside its leaf");
                    seen[i as usize] += 1;
                }
            }
        }
        assert!(seen.iter().all(|&s| s == 1));
    }
}
