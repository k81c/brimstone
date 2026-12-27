// Experimental, deliberately small stencil generator. B is an x64 byte
// template; C lowers a restricted operation description to the same ABI.
use std::{env, fs, path::PathBuf};

#[derive(Default)]
struct Emitter {
    bytes: Vec<u8>,
    holes: Vec<(&'static str, usize, usize)>,
    branches: Vec<(&'static str, usize)>,
}
impl Emitter {
    fn bytes(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
    fn hole(&mut self, name: &'static str, width: usize) {
        self.holes.push((name, self.bytes.len(), width));
        self.bytes.resize(self.bytes.len() + width, 0);
    }
    fn i32(&mut self, name: &'static str) {
        self.hole(name, 4);
    }
    fn i64(&mut self, name: &'static str) {
        self.hole(name, 8);
    }
    fn branch(&mut self, condition: &str, label: &'static str) {
        self.bytes(&[
            0x0f,
            match condition {
                "jne" => 0x85,
                "je" => 0x84,
                "jo" => 0x80,
                "jnz" => 0x85,
                "js" => 0x88,
                "jz" => 0x84,
                _ => unreachable!(),
            },
        ]);
        self.branches.push((label, self.bytes.len()));
        self.bytes.extend([0; 4]);
    }
    fn local_branch(&mut self, condition: &str) -> usize {
        self.branch(condition, "local");
        self.branches.pop().unwrap().1
    }
    fn bind_here(&mut self, field: usize) {
        let displacement = i32::try_from(self.bytes.len() - (field + 4)).unwrap();
        self.bytes[field..field + 4].copy_from_slice(&displacement.to_le_bytes());
    }
    fn finish(&self) -> String {
        let mut out = format!("let mut bytes = {:?};\n", self.bytes);
        for &(name, offset, width) in &self.holes {
            if width == 1 {
                out.push_str(&format!("bytes[{offset}] = {name} as u8;\n"));
            } else {
                out.push_str(&format!(
                    "let patch: [u8; {width}] = {name}.to_le_bytes();\nbytes[{offset}..{}].copy_from_slice(&patch);\n",
                    offset + width
                ));
            }
        }
        out.push_str("ops.extend(bytes);\n");
        for &(label, field) in &self.branches {
            let offset = u8::try_from(self.bytes.len() - field).unwrap();
            let reference = offset - 4;
            out.push_str(&format!("ops.dynamic_relocation({label}, 0, {offset}, {reference}, <dynasmrt::x64::X64Relocation as dynasmrt::relocations::Relocation>::from_size(dynasmrt::relocations::RelocationKind::Relative, dynasmrt::relocations::RelocationSize::DWord));\n"));
        }
        out
    }
    // Load a SMI payload into r9d (left) or r10d (right), branching to
    // fallback for non-SMI. RAX is the tag-check scratch.
    fn load(&mut self, offset: &'static str, right: bool) {
        // mov r9/r10, [rcx+offset]
        self.bytes(if right {
            &[0x4c, 0x8b, 0x91]
        } else {
            &[0x4c, 0x8b, 0x89]
        });
        self.i32(offset);
        // mov rax, r9/r10 ; shr rax, 48 ; cmp eax, smi_tag
        self.bytes(if right {
            &[0x4c, 0x89, 0xd0]
        } else {
            &[0x4c, 0x89, 0xc8]
        });
        self.bytes(&[0x48, 0xc1, 0xe8, 48, 0x3d]);
        self.i32("smi_tag");
        self.branch("jne", "fallback");
    }
    fn store(&mut self) {
        // movabs rax, tag ; or rax, r9 ; mov [rcx+dest], rax
        // (A 32-bit mov into EAX would zero the tag bits, so the tag must
        // be materialized; there is no cheaper correct sequence.)
        self.bytes(&[0x48, 0xb8]);
        self.i64("tag");
        self.bytes(&[0x4c, 0x09, 0xc8, 0x48, 0x89, 0x81]);
        self.i32("dest");
    }
}
fn typed_emitters() -> String {
    let mut out = String::new();
    let args = "ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>";
    let label = "dynasmrt::DynamicLabel";
    for (name, opcode, imm_modrm, immediate, overflow) in [
        ("add_reg", 0x01, 0xc1, false, true),
        ("sub_reg", 0x29, 0xe9, false, true),
        ("add_imm", 0x01, 0xc1, true, true),
        ("sub_imm", 0x29, 0xe9, true, true),
        ("and_reg", 0x21, 0xe1, false, false),
        ("and_imm", 0x21, 0xe1, true, false),
        ("or_reg", 0x09, 0xc9, false, false),
        ("or_imm", 0x09, 0xc9, true, false),
        ("xor_reg", 0x31, 0xf1, false, false),
        ("xor_imm", 0x31, 0xf1, true, false),
    ] {
        let mut e = Emitter::default();
        e.load("left", false);
        if immediate {
            // op r9d, imm32
            e.bytes(&[0x41, 0x81, imm_modrm]);
            e.i32("right");
        } else {
            e.load("right", true);
            e.bytes(&[0x45, opcode, 0xd1]);
        }
        if overflow {
            e.branch("jo", "fallback");
        }
        e.store();
        out.push_str(&format!("fn c_{name}({args}, dest: i32, left: i32, right: i32, smi_tag: i32, tag: i64, fallback: {label}, _shr_slow: {label}) {{ {} }}\n", e.finish()));
    }
    for (name, operation, immediate, logical) in [
        ("shl_reg", 0xe1, false, false),
        ("shl_imm", 0xe1, true, false),
        ("sar_reg", 0xf9, false, false),
        ("sar_imm", 0xf9, true, false),
        ("shr_reg", 0xe9, false, true),
        ("shr_imm", 0xe9, true, true),
    ] {
        let mut e = Emitter::default();
        e.load("left", false);
        if immediate {
            // shift r9d, imm8 (the count is masked to 5 bits by hardware,
            // matching JS shift semantics); RCX is never touched.
            e.bytes(&[0x41, 0xc1, operation]);
            e.hole("right", 1);
        } else {
            e.load("right", true);
            // Save the frame before using CL; restore it before any exit or store.
            e.bytes(&[
                0x49, 0x89, 0xcb, 0x44, 0x89, 0xd1, 0x41, 0xd3, operation, 0x4c, 0x89, 0xd9,
            ]);
        }
        if logical {
            e.bytes(&[0x45, 0x85, 0xc9]);
            e.branch("js", "shr_slow");
        }
        e.store();
        let shr_slow = if logical { "shr_slow" } else { "_shr_slow" };
        out.push_str(&format!("fn c_{name}({args}, dest: i32, left: i32, right: i32, smi_tag: i32, tag: i64, fallback: {label}, {shr_slow}: {label}) {{ {} }}\n", e.finish()));
    }
    for (name, immediate) in [("mul_reg", false), ("mul_imm", true)] {
        let mut e = Emitter::default();
        e.load("left", false);
        if immediate {
            e.bytes(&[0x41, 0xba]);
            e.i32("right");
        } else {
            e.load("right", true);
        }
        e.bytes(&[0x45, 0x89, 0xcb, 0x45, 0x31, 0xd3, 0x45, 0x0f, 0xaf, 0xca]);
        e.branch("jo", "fallback");
        e.bytes(&[0x45, 0x85, 0xc9]);
        let nonzero = e.local_branch("jnz");
        e.bytes(&[0x45, 0x85, 0xdb]);
        e.branch("js", "fallback");
        e.bind_here(nonzero);
        e.store();
        out.push_str(&format!("fn c_{name}({args}, dest: i32, left: i32, right: i32, smi_tag: i32, tag: i64, fallback: {label}) {{ {} }}\n", e.finish()));
    }
    let mut e = Emitter::default();
    e.load("left", false);
    e.load("right", true);
    out.push_str(&format!("fn c_compare_load({args}, left: i32, right: i32, smi_tag: i32, fallback: {label}) {{ {} }}\n", e.finish()));
    // Pinned-register helper call: budget to R14D, VM from R12, three u32
    // operands, call, frame from RBX and budget from R14D restored.
    let mut e = Emitter::default();
    e.bytes(&[0x41, 0x89, 0xd6, 0x4c, 0x89, 0xe1, 0xba]);
    e.i32("dest");
    e.bytes(&[0x41, 0xb8]);
    e.i32("object");
    e.bytes(&[0x41, 0xb9]);
    e.i32("key");
    e.bytes(&[0x48, 0xb8]);
    e.i64("helper");
    e.bytes(&[0xff, 0xd0, 0x48, 0x89, 0xd9, 0x44, 0x89, 0xf2, 0x85, 0xc0]);
    e.branch("jz", "read_miss");
    out.push_str(&format!("fn c_read({args}, dest: i32, object: i32, key: i32, helper: i64, read_miss: {label}) {{ {} }}\n", e.finish()));
    // Branch condition checks by tag: bool tag is 0x8003, undefined
    // 0x8006, and nullish tags mask to 0x8004 (see Value encoding).
    // Payload is validated for bool so non-canonical payloads still
    // take the fallback, matching the old exact-bits compares.
    let mut e = Emitter::default();
    e.bytes(&[0x48, 0x8b, 0x81]);
    e.i32("condition");
    e.bytes(&[0x49, 0x89, 0xc0, 0x49, 0xc1, 0xe8, 48, 0x41, 0x81, 0xf8]);
    e.i32("bool_tag");
    e.branch("jne", "fallback");
    e.bytes(&[0x85, 0xc0]);
    e.branch("je", "false_value");
    e.bytes(&[0x83, 0xf8, 0x01]);
    e.branch("jne", "fallback");
    out.push_str(&format!("fn c_branch({args}, condition: i32, bool_tag: i32, false_value: {label}, fallback: {label}) {{ {} }}\n", e.finish()));
    for name in ["not_undefined", "nullish", "not_nullish"] {
        let mut e = Emitter::default();
        e.bytes(&[0x48, 0x8b, 0x81]);
        e.i32("condition");
        e.bytes(&[0x49, 0x89, 0xc0, 0x49, 0xc1, 0xe8, 48]);
        if name == "not_undefined" {
            e.bytes(&[0x41, 0x81, 0xf8]);
            e.i32("undefined_tag");
            e.branch("je", "false_value");
            out.push_str(&format!("fn c_not_undefined({args}, condition: i32, undefined_tag: i32, false_value: {label}) {{ {} }}\n", e.finish()));
        } else {
            // and r8d, 0xfffd ; cmp r8d, null_tag
            e.bytes(&[0x41, 0x81, 0xe0, 0xfd, 0xff, 0x00, 0x00, 0x41, 0x81, 0xf8]);
            e.i32("null_tag");
            e.branch(if name == "nullish" { "jne" } else { "je" }, "false_value");
            out.push_str(&format!("fn c_{name}({args}, condition: i32, null_tag: i32, false_value: {label}) {{ {} }}\n", e.finish()));
        }
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let b: &[(&str, &[u8])] = &[
        (
            "LOAD",
            &[
                0x48, 0x8b, 0x81, 0, 0, 0, 0, 0x49, 0x89, 0xc0, 0x49, 0xc1, 0xe8, 48, 0x41, 0x81,
                0xf8, 0, 0, 0, 0,
            ],
        ),
        ("LEFT", &[0x41, 0x89, 0xc1]),
        ("RIGHT", &[0x41, 0x89, 0xc2]),
        ("IMM", &[0x41, 0xba, 0, 0, 0, 0]),
        ("ADD", &[0x45, 0x01, 0xd1]),
        ("SUB", &[0x45, 0x29, 0xd1]),
        (
            "STORE",
            &[
                0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0x4c, 0x09, 0xc8, 0x48, 0x89, 0x81, 0, 0, 0, 0,
            ],
        ),
    ];
    let mut generated = String::new();
    for (name, bytes) in b {
        if matches!(*name, "LOAD" | "LEFT" | "RIGHT") {
            generated.push_str(&format!("const B_{name}: &[u8] = &{bytes:?};\n"));
        }
    }
    // Win64 helper call with pinned registers: budget to R14D, VM from
    // R12, three u32 operands, call the read helper, frame from RBX and
    // budget from R14D restored, test its result. Patch offsets in the
    // emitter are dest 7, object 13, key 19, helper 25.
    let read: &[u8] = &[
        0x41, 0x89, 0xd6, 0x4c, 0x89, 0xe1, 0xba, 0, 0, 0, 0, 0x41, 0xb8, 0, 0, 0, 0, 0x41, 0xb9,
        0, 0, 0, 0, 0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xd0, 0x48, 0x89, 0xd9, 0x44, 0x89,
        0xf2, 0x85, 0xc0,
    ];
    generated.push_str(&format!("const B_READ_CALL: &[u8] = &{read:?};\n"));
    let branch: &[u8] = &[
        0x48, 0x8b, 0x81, 0, 0, 0, 0, 0x49, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0x4c, 0x39, 0xc0, 0x0f,
        0x84, 0, 0, 0, 0, 0x49, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0x4c, 0x39, 0xc0, 0x0f, 0x85, 0, 0,
        0, 0,
    ];
    generated.push_str(&format!("const B_BRANCH: &[u8] = &{branch:?};\n"));
    for (name, subtract, immediate_rhs) in [
        ("ADD_REG", false, false),
        ("SUB_REG", true, false),
        ("ADD_IMM", false, true),
        ("SUB_IMM", true, true),
    ] {
        let get = |key| b.iter().find(|(name, _)| *name == key).unwrap().1;
        let mut handwritten = get("LOAD").to_vec();
        handwritten.extend([0x0f, 0x85, 0, 0, 0, 0]);
        handwritten.extend(get("LEFT"));
        if immediate_rhs {
            handwritten.extend(get("IMM"));
        } else {
            handwritten.extend(get("LOAD"));
            handwritten.extend([0x0f, 0x85, 0, 0, 0, 0]);
            handwritten.extend(get("RIGHT"));
        }
        handwritten.extend(get(if subtract { "SUB" } else { "ADD" }));
        handwritten.extend([0x0f, 0x80, 0, 0, 0, 0]);
        handwritten.extend(get("STORE"));
        generated.push_str(&format!("const B_BINARY_{name}: &[u8] = &{handwritten:?};\n"));
    }
    generated.push_str(&typed_emitters());
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("jit_stencils.rs"),
        generated,
    )
    .unwrap();
}
