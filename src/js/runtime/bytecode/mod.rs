pub mod cache;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod code_cache;
pub mod constant_table;
mod constant_table_builder;
pub mod exception_handlers;
pub mod function;
pub mod generator;
pub mod graphviz;
pub mod instruction;
mod instruction_traits;
pub mod jit;
pub mod lazy;
mod operand;
pub mod p1;
mod register_allocator;
pub mod source_map;
pub mod stack_frame;
pub mod vm;
mod width;
mod writer;

pub use operand::Register;
pub use width::ExtraWide;
