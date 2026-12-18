mod embed;
mod parser;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod jit;
