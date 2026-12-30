//! The part of dynasm-rs's `VecAssembler` that this JIT uses, for less compile
//! time: buffers are kept for the next function, references to labels that are
//! already defined are resolved at once, and local labels need no hashing.

use std::{cell::RefCell, marker::PhantomData};

use dynasmrt::{
    AssemblyOffset, DynamicLabel, DynasmApi, DynasmLabelApi, components::LabelRegistry,
    relocations::Relocation,
};

const UNDEFINED: u32 = u32::MAX;
/// Not defined yet, but something refers to it.
const WANTED: u32 = u32::MAX - 1;
const NONE: u32 = u32::MAX;
/// Size of the table that finds names by their address.
const NAME_SLOTS: usize = 64;
/// Buffers that grew beyond this many labels or references are not kept.
const MAX_KEPT: usize = 1 << 16;
/// Not kept if larger than this.
#[cfg(not(target_os = "windows"))]
const MAX_KEPT_CODE: usize = 1 << 20;

#[derive(Debug)]
pub enum AssemblyError {
    /// A label was used but not defined, or defined twice.
    Label,
    /// The distance to a label does not fit.
    Distance,
}

/// A field that holds the distance to a label.
#[derive(Clone, Copy)]
struct Reference {
    /// Index of the label. For a local label, the next reference that waits for the
    /// same definition, or `NONE`.
    label: u32,
    at: u32,
    /// Added to the offset of the label.
    addend: i32,
    size: u8,
}

struct Local {
    name: &'static str,
    /// Offset of the last definition.
    offset: u32,
    /// The last reference to the next definition, an index of `forward`.
    waiting: u32,
}

/// What is kept for the next function.
struct Buffers {
    /// All labels handed out so far, from this registry. Every function starts
    /// again with the first.
    issued: Vec<DynamicLabel>,
    registry: LabelRegistry,
    /// Offsets of the labels in use.
    labels: Vec<u32>,
    references: Vec<Reference>,
    locals: Vec<Local>,
    /// Indices of `locals` by the address of the name, to be checked.
    names: [u8; NAME_SLOTS],
    /// Global labels are dynamic labels with a name.
    globals: Vec<(&'static str, DynamicLabel)>,
    /// References to local labels that were not defined at the time.
    forward: Vec<Reference>,
}

impl Default for Buffers {
    fn default() -> Self {
        Self {
            issued: vec![],
            registry: LabelRegistry::new(),
            labels: vec![],
            references: vec![],
            locals: vec![],
            names: [0; NAME_SLOTS],
            globals: vec![],
            forward: vec![],
        }
    }
}

thread_local! {
    static KEPT: RefCell<Option<Box<Buffers>>> = const { RefCell::new(None) };
    static KEPT_CODE: RefCell<Vec<u8>> = const { RefCell::new(vec![]) };
}

/// Use the memory of finished code, once that is copied, for the next function. Fresh
/// memory costs page faults.
#[cfg(not(target_os = "windows"))]
pub fn keep_code_buffer(mut code: Vec<u8>) {
    if code.capacity() <= MAX_KEPT_CODE {
        code.clear();
        let _ = KEPT_CODE.try_with(|kept| {
            let mut kept = kept.borrow_mut();
            if kept.capacity() < code.capacity() {
                *kept = code;
            }
        });
    }
}

pub struct VecAssembler<R> {
    ops: Vec<u8>,
    /// None only while dropped.
    buffers: Option<Box<Buffers>>,
    error: Option<AssemblyError>,
    relocation: PhantomData<R>,
}

impl<R> VecAssembler<R> {
    pub fn with_capacity(bytes: usize) -> Self {
        let buffers = KEPT.with(|kept| kept.borrow_mut().take());
        let mut ops = KEPT_CODE.with(|kept| std::mem::take(&mut *kept.borrow_mut()));
        ops.reserve(bytes);
        Self {
            ops,
            buffers: Some(buffers.unwrap_or_default()),
            error: None,
            relocation: PhantomData,
        }
    }

    #[inline(always)]
    fn buffers(&mut self) -> &mut Buffers {
        // Only `drop` takes them.
        unsafe { self.buffers.as_deref_mut().unwrap_unchecked() }
    }

    #[inline]
    pub fn new_dynamic_label(&mut self) -> DynamicLabel {
        let buffers = self.buffers();
        let index = buffers.labels.len();
        buffers.labels.push(UNDEFINED);
        match buffers.issued.get(index) {
            Some(&label) => label,
            None => buffers.issue(),
        }
    }

    /// Whether the code so far refers to a label that is still to be defined.
    #[inline]
    pub fn is_wanted(&mut self, label: DynamicLabel) -> bool {
        self.buffers().labels[label.get_id()] == WANTED
    }

    fn global(&mut self, name: &'static str) -> DynamicLabel {
        let known = &self.buffers().globals;
        if let Some((_, label)) = known.iter().find(|(known, _)| *known == name) {
            return *label;
        }
        let label = self.new_dynamic_label();
        self.buffers().globals.push((name, label));
        label
    }

    pub fn finalize(mut self) -> Result<Vec<u8>, AssemblyError> {
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        let mut ops = std::mem::take(&mut self.ops);
        let buffers = self.buffers();
        if buffers.locals.iter().any(|local| local.waiting != NONE) {
            return Err(AssemblyError::Label);
        }
        for reference in &buffers.references {
            let target = buffers.labels[reference.label as usize];
            if target >= WANTED {
                return Err(AssemblyError::Label);
            }
            patch(&mut ops, *reference, target)?;
        }
        Ok(ops)
    }

    fn reference(
        &self,
        label: u32,
        target_offset: isize,
        field_offset: u8,
        ref_offset: u8,
        size: u8,
    ) -> Reference {
        let end = self.ops.len();
        Reference {
            label,
            at: (end - field_offset as usize) as u32,
            addend: (target_offset - (end - ref_offset as usize) as isize) as i32,
            size,
        }
    }

    #[inline]
    fn resolve(&mut self, reference: Reference, target: u32) {
        if let Err(error) = patch(&mut self.ops, reference, target) {
            self.error = Some(error);
        }
    }

    #[inline]
    fn dynamic(&mut self, id: DynamicLabel, target: isize, field: u8, base: u8, size: u8) {
        let reference = self.reference(id.get_id() as u32, target, field, base, size);
        let buffers = self.buffers();
        match buffers.labels[id.get_id()] {
            UNDEFINED | WANTED => {
                buffers.labels[id.get_id()] = WANTED;
                buffers.references.push(reference);
            }
            offset => self.resolve(reference, offset),
        }
    }

    fn forward(&mut self, name: &'static str, target: isize, field: u8, base: u8, size: u8) {
        let local = self.buffers().local(name);
        let next = self.buffers().locals[local].waiting;
        let reference = self.reference(next, target, field, base, size);
        let buffers = self.buffers();
        buffers.locals[local].waiting = buffers.forward.len() as u32;
        buffers.forward.push(reference);
    }

    fn backward(&mut self, name: &'static str, target: isize, field: u8, base: u8, size: u8) {
        let local = self.buffers().local(name);
        let reference = self.reference(NONE, target, field, base, size);
        match self.buffers().locals[local].offset {
            UNDEFINED => self.error = Some(AssemblyError::Label),
            offset => self.resolve(reference, offset),
        }
    }
}

impl Buffers {
    #[cold]
    fn issue(&mut self) -> DynamicLabel {
        let label = self.registry.new_dynamic_label();
        debug_assert_eq!(label.get_id(), self.issued.len());
        self.issued.push(label);
        label
    }

    /// Index of a local label.
    #[inline]
    fn local(&mut self, name: &'static str) -> usize {
        // The same name mostly comes from the same place.
        let slot = (name.as_ptr().addr() ^ (name.as_ptr().addr() >> 6)) % NAME_SLOTS;
        let index = usize::from(self.names[slot]);
        if let Some(local) = self.locals.get(index)
            && std::ptr::eq(local.name, name)
        {
            return index;
        }
        self.find_local(name, slot)
    }

    fn find_local(&mut self, name: &'static str, slot: usize) -> usize {
        let index = match self.locals.iter().position(|local| local.name == name) {
            Some(index) => index,
            None => {
                self.locals
                    .push(Local { name, offset: UNDEFINED, waiting: NONE });
                self.locals.len() - 1
            }
        };
        self.names[slot] = index as u8;
        index
    }
}

impl<R> Drop for VecAssembler<R> {
    fn drop(&mut self) {
        let Some(mut buffers) = self.buffers.take() else {
            return;
        };
        if buffers.issued.len() > MAX_KEPT || buffers.references.capacity() > MAX_KEPT {
            return;
        }
        buffers.labels.clear();
        buffers.references.clear();
        buffers.locals.clear();
        buffers.globals.clear();
        buffers.forward.clear();
        // The thread may be ending.
        let _ = KEPT.try_with(|kept| *kept.borrow_mut() = Some(buffers));
    }
}

#[inline]
fn patch(ops: &mut [u8], reference: Reference, target: u32) -> Result<(), AssemblyError> {
    let value = target as i32 + reference.addend;
    let at = reference.at as usize;
    match reference.size {
        4 => ops[at..at + 4].copy_from_slice(&value.to_le_bytes()),
        1 => ops[at] = i8::try_from(value).map_err(|_| AssemblyError::Distance)? as u8,
        _ => return Err(AssemblyError::Distance),
    }
    Ok(())
}

/// Size of a relative relocation, as encoded by the macro. Others are not used,
/// since code is assembled before its address is known.
#[inline]
fn encoded_size(kind: u8) -> u8 {
    debug_assert!(kind < 4, "only relative references are supported");
    1 << kind
}

impl<R> Extend<u8> for VecAssembler<R> {
    #[inline]
    fn extend<T: IntoIterator<Item = u8>>(&mut self, iter: T) {
        self.ops.extend(iter)
    }
}

impl<'a, R> Extend<&'a u8> for VecAssembler<R> {
    #[inline]
    fn extend<T: IntoIterator<Item = &'a u8>>(&mut self, iter: T) {
        self.ops.extend(iter)
    }
}

impl<R> DynasmApi for VecAssembler<R> {
    #[inline]
    fn offset(&self) -> AssemblyOffset {
        AssemblyOffset(self.ops.len())
    }

    #[inline]
    fn push(&mut self, byte: u8) {
        self.ops.push(byte);
    }

    fn align(&mut self, alignment: usize, with: u8) {
        self.ops
            .resize(self.ops.len().next_multiple_of(alignment), with);
    }

    #[inline]
    fn push_i32(&mut self, value: i32) {
        self.ops.extend_from_slice(&value.to_le_bytes());
    }

    #[inline]
    fn push_i64(&mut self, value: i64) {
        self.ops.extend_from_slice(&value.to_le_bytes());
    }
}

impl<R: Relocation> DynasmLabelApi for VecAssembler<R> {
    type Relocation = R;

    fn local_label(&mut self, name: &'static str) {
        let offset = self.ops.len() as u32;
        let local = self.buffers().local(name);
        let entry = &mut self.buffers().locals[local];
        entry.offset = offset;
        let mut waiting = std::mem::replace(&mut entry.waiting, NONE);
        while waiting != NONE {
            let reference = self.buffers().forward[waiting as usize];
            self.resolve(reference, offset);
            waiting = reference.label;
        }
    }

    fn global_label(&mut self, name: &'static str) {
        let label = self.global(name);
        self.dynamic_label(label);
    }

    #[inline]
    fn dynamic_label(&mut self, id: DynamicLabel) {
        let offset = self.ops.len() as u32;
        let label = &mut self.buffers().labels[id.get_id()];
        if *label >= WANTED {
            *label = offset;
        } else {
            self.error = Some(AssemblyError::Label);
        }
    }

    fn forward_reloc(&mut self, name: &'static str, target: isize, field: u8, base: u8, kind: u8) {
        self.forward(name, target, field, base, encoded_size(kind));
    }

    fn backward_reloc(&mut self, name: &'static str, target: isize, field: u8, base: u8, kind: u8) {
        self.backward(name, target, field, base, encoded_size(kind));
    }

    #[inline]
    fn dynamic_reloc(&mut self, id: DynamicLabel, target: isize, field: u8, base: u8, kind: u8) {
        self.dynamic(id, target, field, base, encoded_size(kind));
    }

    fn forward_relocation(
        &mut self,
        name: &'static str,
        target: isize,
        field: u8,
        base: u8,
        kind: R,
    ) {
        self.forward(name, target, field, base, kind.size() as u8);
    }

    fn backward_relocation(
        &mut self,
        name: &'static str,
        target: isize,
        field: u8,
        base: u8,
        kind: R,
    ) {
        self.backward(name, target, field, base, kind.size() as u8);
    }

    fn global_relocation(
        &mut self,
        name: &'static str,
        target: isize,
        field: u8,
        base: u8,
        kind: R,
    ) {
        let label = self.global(name);
        self.dynamic(label, target, field, base, kind.size() as u8);
    }

    fn dynamic_relocation(
        &mut self,
        id: DynamicLabel,
        target: isize,
        field: u8,
        base: u8,
        kind: R,
    ) {
        self.dynamic(id, target, field, base, kind.size() as u8);
    }

    fn value_relocation(&mut self, _: usize, _: u8, _: u8, _: R) {
        unimplemented!("absolute targets are not used");
    }
}

#[cfg(test)]
mod tests {
    use dynasmrt::{dynasm, x64::X64Relocation};

    use super::*;

    /// The same instructions in both assemblers.
    macro_rules! emit {
        ($ops:expr) => {{
            let ops = $ops;
            let (head, exit) = (ops.new_dynamic_label(), ops.new_dynamic_label());
            let table = ops.new_dynamic_label();
            dynasm!(ops ; .arch x64
                ; test eax, eax ; jz >skip ; jz >other ; lea rdx, [=>table]
                ; =>head ; dec eax ; jz =>exit
                ; skip: ; add ecx, 7 ; jmp >skip ; jmp <skip ; other:
                ; mov rax, QWORD 0x1234_5678_9abc ; skip: ; jnz =>head ; jmp <other ; jmp ->last
                ; cmp BYTE [=>table], 3 ; mov DWORD [=>table], 1
                ; =>exit ; ret ; ->last: ; jz ->last ; .align 16 ; =>table ; .bytes [1u8, 2, 3]);
            dynasm!(ops ; jmp BYTE =>table ; jmp BYTE >near ; nop ; near: ; ret);
            // References to two labels that wait at the same time, in both orders.
            dynasm!(ops ; jz >one ; jz >two ; jnz >one ; one: ; jz >one ; jnz >two ; two: ; jz <one ; one: ; ret);
        }};
    }

    #[test]
    fn assembles_the_same_code_as_dynasm() {
        let mut expected = dynasmrt::VecAssembler::<X64Relocation>::new(0);
        emit!(&mut expected);
        let expected = expected.finalize().unwrap();
        // The second time with the buffers of the first.
        for _ in 0..2 {
            let mut ops = VecAssembler::<X64Relocation>::with_capacity(0);
            emit!(&mut ops);
            assert_eq!(ops.finalize().unwrap(), expected);
        }
    }

    #[test]
    fn reports_missing_and_duplicate_labels_and_far_targets() {
        type Ops = VecAssembler<X64Relocation>;
        let fails = |emit: &dyn Fn(&mut Ops)| {
            let mut ops = Ops::with_capacity(16);
            emit(&mut ops);
            ops.finalize().is_err()
        };
        assert!(fails(&|ops| {
            let label = ops.new_dynamic_label();
            dynasm!(ops ; .arch x64 ; jmp =>label);
        }));
        assert!(fails(&|ops| dynasm!(ops ; .arch x64 ; jmp >missing)));
        assert!(fails(&|ops| dynasm!(ops ; .arch x64 ; jmp <missing)));
        assert!(fails(&|ops| {
            let label = ops.new_dynamic_label();
            dynasm!(ops ; .arch x64 ; =>label ; nop ; =>label);
        }));
        assert!(fails(&|ops| dynasm!(ops ; .arch x64 ; jmp ->missing)));
        assert!(fails(&|ops| dynasm!(ops ; .arch x64 ; ->twice: ; nop ; ->twice:)));
        assert!(fails(&|ops| {
            dynasm!(ops ; .arch x64 ; jmp BYTE >far);
            ops.extend([0x90; 200]);
            dynasm!(ops ; .arch x64 ; far: ; ret);
        }));
        let mut ops = Ops::with_capacity(16);
        let label = ops.new_dynamic_label();
        assert!(!ops.is_wanted(label));
        dynasm!(ops ; .arch x64 ; jmp =>label);
        assert!(ops.is_wanted(label));
        dynasm!(ops ; .arch x64 ; =>label ; jmp =>label);
        assert!(!ops.is_wanted(label));
        // A failure leaves nothing behind for the next function.
        assert!(!fails(&|ops| dynasm!(ops ; .arch x64 ; far: ; jmp <far)));
    }
}
