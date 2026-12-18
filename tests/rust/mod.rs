mod embed;
mod parser;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod jit;
