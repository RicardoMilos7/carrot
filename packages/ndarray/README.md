# `ndarray`

Dense N-dimensional shapes, signed strides, borrowed views (`ArrayView<T>`, `ArrayViewMut<T>`), and owned backing (`Array<T>`) for Carrot numerics (issue #1920).

## Design

- **Core view contract only**: `ndarray` defines N-dimensional `Shape`, signed `Strides`, validated `Layout`, zero-copy borrowed views (`ArrayView<T>`, `ArrayViewMut<T>`), and an owned container (`Array<T>`). Optional math, BLAS, and GPU backends stay outside this core contract.
- **Checked layouts**: `Layout.from_shape_strides`, `Layout.contiguous`, and `Layout.from_2d` validate rank agreement, overflow-free extents, non-negative addressable offsets, and backing-slice bounds before any element is read or written.
- **No aliasing in mutable views**: `ArrayViewMut` validates that no two distinct multi-indices can alias the same backing element (rejecting zero strides on non-singleton axes and overlapping strides).
- **Zero-copy transforms**: `transpose`, `transpose_axes`, `slice_axis`, and checked `reshape` operate strictly on metadata without copying elements. `reshape` succeeds on contiguous or stride-compatible layouts and returns `NdError.NonContiguous` when a copy would be required.

```carrot
use ndarray.{Array, ArrayView, ArrayViewMut, Layout}

fn main() {
    let data = List.from([1.0, 2.0, 3.0, 4.0, 5.0, 6.0])
    let view = ArrayView<f64>.view_2d(data.as_slice(), 2, 3).unwrap()
    let t = view.transpose()
    assert_eq(t.shape(), [3, 2])
    assert_eq(t.get2(2, 1), Option.Some(6.0))
}
```
