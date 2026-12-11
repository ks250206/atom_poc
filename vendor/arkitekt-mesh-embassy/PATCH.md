# Local changes

The sources come from the crates.io release `arkitekt-mesh-embassy` 0.15.1, upstream commit `3b5288b8ac4a596b92b7a9e85e0ad8d3383c0e05`. The MIT license is in `LICENSE`.

`src/tcp.rs` adds `Mesh::accept` using the mesh core's existing TCP listener. This lets the firmware serve the measurement endpoint directly on its tailnet addresses.

`src/lib.rs` deduplicates join wakers when the executor polls the same task repeatedly before it receives its first network map.
