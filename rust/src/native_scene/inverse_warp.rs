//! Inverse of the mapped warp grid used by the native preview.

use super::WarpGrid;
use crate::authoring_values::Budget;

type Point = [f64; 2];

fn delta(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn orientation(a: Point, b: Point) -> Result<f64, String> {
    let det = cross(a, b);
    let length = a[0].hypot(a[1]) * b[0].hypot(b[1]);
    if !det.is_finite() || det.abs() <= length * 1e-12 {
        return Err("deformer reparent cannot invert a singular Warp cell".into());
    }
    Ok(det.signum())
}

fn coordinates(p: Point, x: Point, y: Point) -> Point {
    let det = cross(x, y);
    [cross(p, y) / det, cross(x, p) / det]
}

const EDGE: f64 = 1e-10;

fn triangle(a: Point, b: Point, c: Point, p: Point) -> Option<Point> {
    let [u, v] = coordinates(delta(p, a), delta(b, a), delta(c, a));
    (u >= -EDGE && v >= -EDGE && u + v <= 1.0 + EDGE).then_some([u, v])
}

// In a convex bilinear cell each fixed u traces a segment. Bisect on the side
// of this segment containing p. This stays stable even for nearly affine cells.
fn bilinear([a, b, c, d]: [Point; 4], p: Point, sign: f64) -> Option<Point> {
    let side = |u| {
        let top = mix(a, b, u);
        sign * cross(delta(p, top), delta(mix(c, d, u), top))
    };
    if side(-EDGE) < 0.0 || side(1.0 + EDGE) > 0.0 {
        return None;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..56 {
        let mid = (low + high) * 0.5;
        if side(mid) > 0.0 {
            low = mid;
        } else {
            high = mid;
        }
    }
    let u = (low + high) * 0.5;
    let top = mix(a, b, u);
    let span = delta(mix(c, d, u), top);
    let i = usize::from(span[1].abs() > span[0].abs());
    let v = (p[i] - top[i]) / span[i];
    (-EDGE..=1.0 + EDGE).contains(&v).then_some([u, v])
}

struct Cell {
    corners: [Point; 4],
    from: Point,
    to: Point,
    quad: bool,
}

impl Cell {
    fn validate(&self, sign: f64) -> Result<(), String> {
        let [a, b, c, d] = self.corners;
        let (top, bottom, left, right) = (delta(b, a), delta(d, c), delta(c, a), delta(d, b));
        if orientation(top, left)? != sign
            || orientation(bottom, right)? != sign
            || (self.quad && (orientation(top, right)? != sign || orientation(bottom, left)? != sign))
        {
            return Err("deformer reparent cannot invert a folded Warp grid".into());
        }
        Ok(())
    }

    fn inverse(&self, p: Point, sign: f64) -> Option<Point> {
        if (0..2).any(|i| self.corners.iter().all(|q| p[i] < q[i]) || self.corners.iter().all(|q| p[i] > q[i])) {
            return None;
        }
        let [a, b, c, d] = self.corners;
        let [u, v] = if self.quad {
            bilinear(self.corners, p, sign)
        } else {
            triangle(a, b, c, p).or_else(|| triangle(d, c, b, p).map(|[u, v]| [1.0 - u, 1.0 - v]))
        }?;
        Some([self.from[0] + (self.to[0] - self.from[0]) * u, self.from[1] + (self.to[1] - self.from[1]) * v])
    }
}

pub(super) struct InverseWarp {
    pub(super) grid: WarpGrid,
    // The outer boundary of the extrapolation ring is one affine parallelogram.
    corner: Point,
    x: Point,
    y: Point,
    sign: f64,
    affine: bool,
}

impl InverseWarp {
    pub(super) fn new(grid: WarpGrid, budget: &mut Budget) -> Result<Self, String> {
        let corner = grid.map([-2.0, -2.0])?;
        let x = delta(grid.map([3.0, -2.0])?, corner);
        let y = delta(grid.map([-2.0, 3.0])?, corner);
        let sign = orientation(x, y)?;
        let mut warp = Self { grid, corner, x, y, sign, affine: true };
        budget.consume(warp.cell_count())?;
        // With this affine boundary, a common nonzero orientation on all
        // pieces rules out folds throughout the grid and its border.
        for cell in warp.cells() {
            cell.validate(sign)?;
        }
        for (i, point) in warp.grid.positions.chunks_exact(2).enumerate() {
            let stride = warp.grid.columns + 1;
            let uv = [(i % stride) as f64 / warp.grid.columns as f64, (i / stride) as f64 / warp.grid.rows as f64];
            let local = warp.outer_inverse([point[0], point[1]]);
            if (0..2).any(|axis| (local[axis] - uv[axis]).abs() > 1e-13) {
                warp.affine = false;
                break;
            }
        }
        Ok(warp)
    }

    fn cell_count(&self) -> usize {
        (self.grid.columns + 2).saturating_mul(self.grid.rows + 2)
    }

    pub(super) fn is_affine(&self) -> bool {
        self.affine
    }

    pub(super) fn reserve(&self, queries: usize, budget: &mut Budget) -> Result<(), String> {
        if !self.affine {
            budget.consume(queries.saturating_mul(self.cell_count()))?;
        }
        Ok(())
    }

    fn outer_inverse(&self, point: Point) -> Point {
        let [u, v] = coordinates(delta(point, self.corner), self.x, self.y);
        [5.0 * u - 2.0, 5.0 * v - 2.0]
    }

    pub(super) fn local(&self, point: Point) -> Result<Point, String> {
        let outer = self.outer_inverse(point);
        if self.affine || outer.iter().any(|v| !(-2.0..=3.0).contains(v)) {
            return Ok(outer);
        }
        let mut result: Option<Point> = None;
        for candidate in self.cells().filter_map(|cell| cell.inverse(point, self.sign)) {
            if result.is_some_and(|previous| (0..2).any(|i| (previous[i] - candidate[i]).abs() > 1e-8)) {
                return Err("deformer reparent found an ambiguous Warp inverse".into());
            }
            result = Some(candidate);
        }
        result.ok_or_else(|| "deformer reparent could not locate a point in the Warp grid".into())
    }

    fn cells(&self) -> impl Iterator<Item = Cell> + '_ {
        let (cols, rows) = (self.grid.columns, self.grid.rows);
        let axis = |i: usize, count: usize| {
            if i == 0 {
                -2.0
            } else if i == count + 2 {
                3.0
            } else {
                (i - 1) as f64 / count as f64
            }
        };
        (0..=rows + 1).flat_map(move |j| {
            (0..=cols + 1).map(move |i| {
                let node = |i, j| {
                    if i == 0 || i == cols + 2 || j == 0 || j == rows + 2 {
                        let (u, v) = ((axis(i, cols) + 2.0) / 5.0, (axis(j, rows) + 2.0) / 5.0);
                        let at = |k: usize| self.corner[k] + self.x[k] * u + self.y[k] * v;
                        [at(0), at(1)]
                    } else {
                        let k = 2 * ((j - 1) * (cols + 1) + i - 1);
                        [self.grid.positions[k], self.grid.positions[k + 1]]
                    }
                };
                Cell {
                    corners: [node(i, j), node(i + 1, j), node(i, j + 1), node(i + 1, j + 1)],
                    from: [axis(i, cols), axis(j, rows)],
                    to: [axis(i + 1, cols), axis(j + 1, rows)],
                    quad: self.grid.quad && (1..=cols).contains(&i) && (1..=rows).contains(&j),
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inverse(positions: Vec<f64>, quad: bool) -> Result<InverseWarp, String> {
        let grid = WarpGrid { positions, columns: 1, rows: 1, quad };
        InverseWarp::new(grid, &mut Budget::new(1_000))
    }

    #[test]
    fn reparent_inverts_both_warp_modes_and_their_extrapolation_rings() {
        let samples = [-2.5, -2.0, -0.5, 0.0, 0.23, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 3.75];
        for quad in [true, false] {
            for reflected in [true, false] {
                let x = |v| if reflected { 20.0 - v } else { v };
                let warp = inverse(vec![x(1.0), 2.0, x(11.0), 2.0, x(1.0), 12.0, x(16.0), 12.0], quad).unwrap();
                let expected = [x(if quad { 4.4375 } else { 3.5 }), 9.5];
                let point = warp.local(expected).unwrap();
                assert!((point[0] - 0.25).abs() < 1e-12 && (point[1] - 0.75).abs() < 1e-12);
                for u in samples {
                    for v in samples {
                        let mapped = warp.grid.map([u, v]).unwrap();
                        let result = warp.local(mapped).unwrap();
                        assert!(
                            (result[0] - u).abs() < 1e-10 && (result[1] - v).abs() < 1e-10,
                            "{u} {v} -> {mapped:?} -> {result:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn reparent_inverts_a_nearly_affine_quad_and_refuses_singular_or_folded_warps() {
        let warp = inverse(vec![1.0, 1.0, 11.0, 1.0, 1.0, 11.0, 11.0, 11.00000000001], true).unwrap();
        let p = [0.37, 0.19];
        let result = warp.local(warp.grid.map(p).unwrap()).unwrap();
        assert!((result[0] - p[0]).abs() < 1e-12 && (result[1] - p[1]).abs() < 1e-12);
        assert!(warp.reserve(1_000, &mut Budget::new(100)).is_err());
        for quad in [false, true] {
            assert!(inverse(vec![0.0, 0.0, 2.0, 0.0, 0.0, 1.0, 0.5, 0.2], quad).is_err());
            assert!(inverse(vec![0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0], quad).is_err());
        }
    }
}
