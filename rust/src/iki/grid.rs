//! Two behaviours specific to Iki lattices. A mesh lands on the lattice edge even when its
//! current vertex lies outside it. A child matrix rides the pivot's displacement and the rotation
//! of the grid there, without acquiring the grid's stretch or shear.

use crate::bone_deform::Mat4;
use serde_json::Value;

type Point = [f64; 2];

pub(crate) struct Cell {
    corners: [Point; 4],
    uv: Point,
    size: Point,
}

fn coordinate(axis: &[f64], pos: f64) -> (usize, f64, f64) {
    // On an interior boundary use the cell to the right or below for the local derivative.
    let i = axis.partition_point(|x| *x <= pos).clamp(1, axis.len() - 1) - 1;
    let span = axis[i + 1] - axis[i];
    (i, ((pos - axis[i]) / span).clamp(0.0, 1.0), span)
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    [0, 1].map(|i| a[i] * (1.0 - t) + b[i] * t)
}

impl Cell {
    /// The axes and points have already passed the scene's grid geometry checks.
    pub(crate) fn at(x: &[f64], y: &[f64], points: &[Point], p: Point) -> Self {
        let (col, u, w) = coordinate(x, p[0]);
        let (row, v, h) = coordinate(y, p[1]);
        let a = row * x.len() + col;
        let b = a + x.len();
        Self { corners: [points[a], points[a + 1], points[b], points[b + 1]], uv: [u, v], size: [w, h] }
    }

    pub(crate) fn position(&self) -> Point {
        let [a, b, c, d] = self.corners;
        let [u, v] = self.uv;
        mix(mix(a, b, u), mix(c, d, u), v)
    }

    fn rotation(&self) -> f64 {
        let [a, b, c, d] = self.corners;
        let [u, v] = self.uv;
        let [width, height] = self.size;
        let difference = |a: Point, b: Point, span: f64| [0, 1].map(|i| (b[i] - a[i]) / span);
        let dx = difference(mix(a, c, v), mix(b, d, v), width);
        let dy = difference(mix(a, b, u), mix(c, d, u), height);
        // Rotation of the orthogonal factor in the polar decomposition of the 2x2 Jacobian.
        (dx[1] - dy[0]).atan2(dx[0] + dy[1])
    }
}

pub(crate) fn frame(pivot: &Value, x: &[f64], y: &[f64], points: &[Point]) -> Result<(Mat4, f64), String> {
    let component = |i: usize| pivot[i].as_f64().filter(|v| v.is_finite()).ok_or("invalid Iki rigid pivot");
    let (px, py) = (component(0)?, component(1)?);
    let cell = Cell::at(x, y, points, [px, py]);
    let [qx, qy] = cell.position();
    let angle = cell.rotation();
    let (s, c) = angle.sin_cos();
    let matrix = [
        [c, -s, 0.0, qx - c * px + s * py],
        [s, c, 0.0, qy - s * px - c * py],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    Ok((matrix, angle))
}
