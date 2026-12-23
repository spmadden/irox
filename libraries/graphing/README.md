IROX-GRAPHING
===========

*Graphs (Nodes/Edges) Algorithms, and Graph Drawing*

### Network rendering examples

Run either example from the workspace root. Release builds omit the widget's
debug outlines and are useful for comparing frame times.

```sh
cargo run --release -p irox-graphing --features egui --example campus
cargo run --release -p irox-graphing --features egui --example regional_grid
```

| Example | Nodes | Undirected links | Layout |
| --- | ---: | ---: | --- |
| [campus](examples/campus.rs) | 4,850 | 5,065 | Two core switches, redundant distribution and access links, 24 buildings |
| [regional_grid](examples/regional_grid.rs) | 27,873 | 28,059 | A substation mesh with urban and rural feeders and individual loads |

Both use the same generators as the `irox-geometry` quadtree tests. The
standard `FDPSimulationWidget` processes every node and edge on each frame,
including those outside the viewport. Physics stays paused at the generated
positions to isolate rendering costs. Continuous rendering and frame statistics
start enabled and can be toggled under **Settings**.

Drag to pan, scroll to zoom, and click **Fit** to return to the full layout.
Search by ID or role, such as `core switch` or `urban substation`, then click
**Next** to center a match. All IDs are drawn initially and overlap in dense
regions. **Spacing** changes how far apart nodes sit relative to their labels
and symbols. Try 16x on campus or 128x on the grid, then use **Next** to
inspect a node. Select 1x to restore the original coordinates. **Node IDs**
toggles labels without changing the number of nodes or links.

### No-STD support:

* Description

### Features:

* None

### Modules:

| Module | `[no_std]`? |  |
|--------|-------------|--| 

[no_std]: https://img.shields.io/badge/no__std-yes-green

[std]: https://img.shields.io/badge/feature-std-lightgrey
