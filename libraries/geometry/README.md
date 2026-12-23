# irox-geometry

Geometry primitives for points, vectors, line segments and rectangles. The crate
supports `no_std` by default. Enable `alloc` for polygons, quadtrees and network fixtures, or
`std` to include allocation and use the standard library's math functions.

## Index a snapshot of positions

`Quadtree<T, S>` indexes XY coordinates of type `T` and holds a summary of
type `S` in each occupied cell. Use `Quadtree::new(&points)` for a slice of
`Point<T>` when you only need traversal. Use `rebuild_by` to extract coordinates
from vectors or application records. The projection runs once per input item.
Use `f32` or `f64` for coordinates. Cell midpoints are computed through `f64`,
so fixed-point types with lossy conversions can give incorrect results.

```rust
use irox_geometry::{Contents, Quadtree, QuadtreeError, Vector, Visit};

fn main() -> Result<(), QuadtreeError> {
    let positions = [Vector::new(-1.0, 2.0), Vector::new(3.0, 4.0)];
    let mut tree = Quadtree::<f64, usize>::default();
    tree.rebuild_by(&positions, |v| (v.vx, v.vy))?;
    tree.summarize(|contents| match contents {
        Contents::Leaf(indices) => indices.len(),
        Contents::Branch(children) => children.into_iter().flatten().sum(),
    })?;

    // Count positions with negative X, skipping entire subtrees when possible.
    let mut count = 0;
    tree.try_visit(|cell| {
        if cell.bounds.min.vx >= 0.0 {
            return Ok(Visit::Prune);
        }
        if cell.bounds.max.vx <= 0.0 {
            count += *cell.summary;
            return Ok(Visit::Prune);
        }
        if cell.is_leaf() {
            for &id in cell.indices {
                let p = positions.get(id).ok_or(QuadtreeError::InvalidTopology)?;
                count += usize::from(p.vx < 0.0);
            }
        }
        Ok(Visit::Descend)
    })?;
    assert_eq!(count, 1);
    Ok(())
}
```

The tree keeps input indices. Keep their order and positions fixed while using
a snapshot. Rebuild after movement to reset summaries. Repeated rebuilds alternate
between two reusable sets of node and index buffers. A failed rebuild preserves
the previous snapshot, including its summaries.

- Cell bounds include the minimum edges and exclude the maximum edges. Ordinary
  rectangles include both edges. A point on a split goes to the high side.
- `visit` walks parents before children and can skip an entire subtree in one
  step. `visit_after` and `summarize` process children first. Both walks use
  borrowed slices and allocate no traversal stack. These operations return an
  error if a required cell or range is invalid.
- Use `try_visit` or `try_summarize` when your callback can fail. A failed
  reduction can leave partially updated summaries. Repeat the reduction
  successfully before using those summaries.
- Coincident points share a leaf, newest first. A leaf may also hold distinct
  positions after 64 subdivisions or at the floating-point precision limit.
  Inspect every index when evaluating individual points.

## Barnes–Hut example

Run the [ten-point example](examples/barnes_hut.rs) from the workspace root.

```sh
cargo run -p irox-geometry --features alloc --example barnes_hut
```

For point I the walk at θ = 0.9 visits nine cells and combines five contributions.
Setting θ to zero opens all 17 cells and evaluates the other nine points directly.
The example defines the force law and excludes self-force by always opening a
group containing the target. The quadtree itself only indexes positions and
provides the traversal and summary operations.

## Network layouts and benchmarks

The [network fixtures](src/network_fixtures.rs) generate node positions and
undirected links in arbitrary drawing units. They are synthetic layouts for
testing visualization, with no external data files or network access.
Enable `alloc` to call `irox_geometry::network_fixtures::campus()` and
`irox_geometry::network_fixtures::regional_grid()` directly. Both are also
available with `std`.

| Layout          |  Nodes |  Links | Structure                                                                                          |
|-----------------|-------:|-------:|----------------------------------------------------------------------------------------------------|
| `campus`        |  4,850 |  5,065 | Two core switches, 24 buildings with redundant uplinks, 192 access switches and 4,608 endpoints    |
| `regional_grid` | 27,873 | 28,059 | An 18 × 12 substation mesh with 864 branching feeders, 6,910 taps and 20,747 urban and rural loads |

The [layout tests](tests/quadtree_layouts.rs) check connectivity and rebuild
the tree from the default FDP spiral into each network drawing. They compare
visible node IDs at multiple zoom levels with a full scan. They also replay
1,024 [seeded point sets](tests/support/clouds.rs) covering uniform scatter,
grids, duplicates, lines, axes, extreme scales and tight clusters.

Run the layout tests and the two network benchmarks from the workspace root.

```sh
cargo test -p irox-geometry --features alloc --test quadtree_layouts
cargo bench -p irox-geometry --features std --bench quadtree -- 'campus|regional_grid'
```

Omit the filter to include the other layouts. The [Criterion benchmarks](benches/quadtree.rs)
time a fresh build, two rebuild paths, a bottom-up summary, a pruned walk for
every target at θ = 0.9, and a batch of 32 viewport queries. Point generation
and graph construction happen before timing. These measurements cover spatial
indexing and traversal only. They exclude force updates and rendering.
