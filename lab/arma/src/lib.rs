//! Arm A: session lifetime (`Ptr<'a, T>`), the hybrid: immortal thread arenas as `Cx<'static>`, branded regions.
pub mod kernels;
pub mod mem;
pub mod slice;
pub mod probes;
