//! The cost trace: which operations the generated code of a program has, and to
//! which place in the source each of them belongs. Only tests use it.

pub mod llvm;
pub mod model;
pub mod runtime;
pub mod trace;
