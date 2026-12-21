# graph

An adjacency-list `Graph<Node, EdgeData>` for directed or undirected
graphs. Nodes and edges have stable insertion indexes and own their
payloads. Traversals use insertion order. Nonfinite edge weights are
rejected at insertion.

- Breadth- and depth-first traversal.
- Binary-heap Dijkstra and A*, with improved nodes reopened for admissible
  but inconsistent estimates. A* requires an admissible, finite,
  nonnegative estimate that is zero at the destination.
- Bellman-Ford for negative weights; a reachable negative cycle is an error.
- Kahn topological order (cyclic component members on error) and iterative
  Kosaraju strongly connected components.
- Kruskal minimum spanning forest, including disconnected inputs, with
  union by size and path compression.

Dijkstra and A* refuse graphs with negative edges. If a checked path weight
overflows binary64, the operation returns an error rather than a silently
unreachable vertex. Kruskal returns selected edge IDs without summing
their weights. Directedness is set on construction; undirected edges are
stored only once.

```carrot
use graph.Graph
fn main(): Result<()> {
    let mut routes = Graph<String, ()>.new()
    let a = routes.add_node("A".to_string())
    let b = routes.add_node("B".to_string())
    let _ = routes.add_edge(a, b, 3.0, ())?
    let path = routes.dijkstra(a)?.path_to(b)
    assert(path.is_some())
    Result.Ok(())
}
```

Verification: `carrot test packages/graph` checks small graphs, cycle
reporting, source-relative negative cycles, checked overflow, and seeded
Dijkstra/Bellman-Ford comparisons on both nonnegative graphs and signed
graphs with provably nonnegative cycles.
