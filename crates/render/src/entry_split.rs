//! Shader modules cut down to one pipeline's entry points, for Qualcomm's Adreno driver.
//!
//! The Adreno driver (0676.53 on an Adreno 740, December 2023) fails every graphics pipeline
//! made from a SPIR-V module with more than one fragment entry point, with
//! `VK_ERROR_UNKNOWN`: the other entries' input and output variables trip it, though they are
//! not in the pipeline's interface. On such a driver each pipeline gets a module of its own
//! with only its entry points, the functions they call and the variables they use.

use ash::vk;
use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::Mutex;

/// PCI vendor id of Qualcomm, as the driver reports it.
pub(crate) const QUALCOMM: u32 = 0x5143;

const OP_NAME: u32 = 5;
const OP_MEMBER_NAME: u32 = 6;
const OP_ENTRY_POINT: u32 = 15;
const OP_EXECUTION_MODE: u32 = 16;
const OP_FUNCTION: u32 = 54;
const OP_FUNCTION_END: u32 = 56;
const OP_FUNCTION_CALL: u32 = 57;
const OP_VARIABLE: u32 = 59;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const OP_EXECUTION_MODE_ID: u32 = 331;
const OP_DECORATE_ID: u32 = 332;
const OP_DECORATE_STRING: u32 = 5632;
const OP_MEMBER_DECORATE_STRING: u32 = 5633;
const STORAGE_INPUT: u32 = 1;
const STORAGE_OUTPUT: u32 = 3;
const HEADER_WORDS: usize = 5;

/// The instructions after the header, as (opcode, words with the first).
fn instructions(words: &[u32]) -> impl Iterator<Item = (u32, &[u32])> {
    let mut at = HEADER_WORDS.min(words.len());
    std::iter::from_fn(move || {
        let first = *words.get(at)?;
        let count = ((first >> 16) as usize).max(1);
        let inst = words.get(at..at + count)?;
        at += count;
        Some((first & 0xFFFF, inst))
    })
}

/// Instructions that name or decorate an id (their first operand) rather than define one.
fn annotates(op: u32) -> bool {
    matches!(op, OP_NAME | OP_MEMBER_NAME | OP_DECORATE | OP_MEMBER_DECORATE | OP_DECORATE_ID | OP_DECORATE_STRING | OP_MEMBER_DECORATE_STRING)
}

/// The id an instruction defines, if it defines one: the first operand of those with no result
/// type (types, labels, strings, imports), the second of those with one, none for the rest
/// (the module's header instructions, annotations, stores, branches, merges, ...). Literals are
/// never taken for ids (a type's width, a merge's control).
fn result_id(op: u32, inst: &[u32]) -> Option<u32> {
    let result_only = matches!(op,
        7 | 11 | 73 | 248 // OpString, OpExtInstImport, OpDecorationGroup, OpLabel
        | 19..=38 // OpTypeVoid to OpTypePipe
        | 322 | 327 | 4456 | 4472 | 5341 | 5358 // further types
    );
    let no_result = matches!(op,
        0 | 2..=6 | 8 | 10 | 14..=17 | 39 | 56 | 62..=64 | 71 | 72 | 74 | 75 | 99
        | 218..=221 | 224 | 225 | 228 | 246 | 247 | 249..=257 | 317 | 330..=332
        | 4416 | 4445 | 4446 | 4448 | 4449 | 4473..=4476 | 5294 | 5295 | 5364 | 5365 | 5380
        | OP_DECORATE_STRING | OP_MEMBER_DECORATE_STRING
    );
    match () {
        _ if result_only => inst.get(1).copied(),
        _ if no_result => None,
        _ => inst.get(2).copied(),
    }
}

/// An `OpEntryPoint`'s name and where its interface ids start.
fn entry_name(inst: &[u32]) -> (&[u8], usize) {
    let bytes: &[u8] = bytemuck::cast_slice(&inst[3..]);
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    (&bytes[..len], 3 + len / 4 + 1)
}

/// `words` with only the entry points named in `keep`, the functions they reach, and of the
/// input and output variables only those their interfaces list.
pub(crate) fn trim(words: &[u32], keep: &[&CStr]) -> Vec<u32> {
    let mut entries = Vec::new();
    let mut dropped = Vec::new();
    let mut interface = std::collections::HashSet::new();
    for (op, inst) in instructions(words) {
        if op == OP_ENTRY_POINT && inst.len() > 3 {
            let (name, ids) = entry_name(inst);
            if keep.iter().any(|k| k.to_bytes() == name) {
                entries.push(inst[2]);
                interface.extend(inst.get(ids..).unwrap_or_default().iter().copied());
            } else {
                dropped.push(inst[2]);
            }
        }
    }
    let mut calls: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut current = None;
    for (op, inst) in instructions(words) {
        match op {
            OP_FUNCTION => {
                current = Some(inst[2]);
                calls.entry(inst[2]).or_default();
            }
            OP_FUNCTION_CALL => {
                if let Some(f) = current {
                    calls.entry(f).or_default().push(inst[3]);
                }
            }
            OP_FUNCTION_END => current = None,
            _ => {}
        }
    }
    let mut live: std::collections::HashSet<u32> = entries.iter().copied().collect();
    let mut todo = entries;
    while let Some(f) = todo.pop() {
        for &callee in calls.get(&f).into_iter().flatten() {
            if live.insert(callee) {
                todo.push(callee);
            }
        }
    }
    let unused_io: std::collections::HashSet<u32> = instructions(words)
        .filter(|&(op, inst)| op == OP_VARIABLE && matches!(inst[3], STORAGE_INPUT | STORAGE_OUTPUT) && !interface.contains(&inst[2]))
        .map(|(_, inst)| inst[2])
        .collect();
    // Ids a dropped function defines (the function itself among them), which decorations
    // (`NoContraction` on its arithmetic) and names point at: those go with it, unless what is
    // kept defines them too. (Neither an entry point's execution modes nor a literal defines
    // one: see `result_id`.)
    let mut in_dropped = std::collections::HashSet::new();
    let mut defined_elsewhere = std::collections::HashSet::new();
    let mut inside_dropped = false;
    for (op, inst) in instructions(words) {
        if op == OP_FUNCTION {
            inside_dropped = !live.contains(&inst[2]);
        }
        if let Some(id) = result_id(op, inst) {
            if inside_dropped {
                in_dropped.insert(id);
            } else {
                defined_elsewhere.insert(id);
            }
        }
        if op == OP_FUNCTION_END {
            inside_dropped = false;
        }
    }
    let gone = |id: u32| unused_io.contains(&id) || (in_dropped.contains(&id) && !defined_elsewhere.contains(&id));

    let mut out = words[..HEADER_WORDS.min(words.len())].to_vec();
    let mut skipping = false;
    for (op, inst) in instructions(words) {
        if op == OP_FUNCTION {
            skipping = !live.contains(&inst[2]);
        }
        if skipping {
            skipping = op != OP_FUNCTION_END;
            continue;
        }
        let drop = match op {
            OP_ENTRY_POINT => dropped.contains(&inst[2]),
            OP_EXECUTION_MODE | OP_EXECUTION_MODE_ID => dropped.contains(&inst[1]),
            OP_VARIABLE => unused_io.contains(&inst[2]),
            _ if annotates(op) => gone(inst[1]),
            _ => false,
        };
        if !drop {
            out.extend_from_slice(inst);
        }
    }
    out
}

/// One shader's code and the modules made from it, one per set of entry points asked for.
pub(crate) struct PerEntry {
    code: Vec<u32>,
    made: Mutex<HashMap<Vec<u8>, vk::ShaderModule>>,
}

impl PerEntry {
    pub(crate) fn new(code: Vec<u32>) -> PerEntry {
        PerEntry { code, made: Mutex::new(HashMap::new()) }
    }

    /// The module with only `entries`, made the first time it is asked for.
    pub(crate) fn module(&self, d: &ash::Device, entries: &[&CStr]) -> Result<vk::ShaderModule, vk::Result> {
        let key: Vec<u8> = entries.iter().flat_map(|e| e.to_bytes_with_nul().iter().copied()).collect();
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&module) = made.get(&key) {
            return Ok(module);
        }
        let code = trim(&self.code, entries);
        let module = unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) }?;
        made.insert(key, module);
        Ok(module)
    }

    pub(crate) fn destroy(&self, d: &ash::Device) {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        for (_, module) in made.drain() {
            unsafe { d.destroy_shader_module(module, None) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static COPY: &[u8] = include_bytes!("../shaders/copy.spv");

    fn words(bytes: &[u8]) -> Vec<u32> {
        ash::util::read_spv(&mut std::io::Cursor::new(bytes)).expect("SPIR-V")
    }

    fn entry_names(words: &[u32]) -> Vec<String> {
        instructions(words)
            .filter(|&(op, _)| op == OP_ENTRY_POINT)
            .map(|(_, inst)| String::from_utf8_lossy(entry_name(inst).0).into_owned())
            .collect()
    }

    #[test]
    fn keeps_only_the_entries_asked_for() {
        let all = words(COPY);
        let trimmed = trim(&all, &[c"vs_copy", c"fs_show"]);
        assert_eq!(entry_names(&trimmed), ["vs_copy", "fs_show"]);
        assert!(trimmed.len() < all.len());
    }

    #[test]
    fn drops_the_other_entries_outputs() {
        let all = words(COPY);
        let outputs = |w: &[u32]| instructions(w).filter(|&(op, inst)| op == OP_VARIABLE && inst[3] == STORAGE_OUTPUT).count();
        let trimmed = trim(&all, &[c"vs_copy", c"fs_read"]);
        // The vertex shader's position, point size and uv, and the one fragment output.
        assert_eq!(outputs(&trimmed), 4);
        assert!(outputs(&all) > outputs(&trimmed));
    }

    /// Every id an annotation names is defined in the module (what `spirv-val` calls a forward
    /// reference never defined), for the uber shader's pairs of entry points: none is left on a
    /// dropped entry point's function, and every one on an id the kept code uses stays.
    #[test]
    fn uber_pairs_leave_no_dangling_ids() {
        static UBER: &[u8] = include_bytes!("../shaders/uber_generic.spv");
        let all = words(UBER);
        let entries: Vec<(Vec<u8>, u32)> = instructions(&all).filter(|&(op, _)| op == OP_ENTRY_POINT).map(|(_, i)| (entry_name(i).0.to_vec(), i[2])).collect();
        let annotations = |w: &[u32]| -> Vec<Vec<u32>> { instructions(w).filter(|&(op, _)| annotates(op)).map(|(_, i)| i.to_vec()).collect() };
        let before = annotations(&all);
        for vertex in [c"vs_main", c"vs_line", c"vs_point"] {
            for fragment in [c"fs_main", c"fs_cutout", c"fs_ztex", c"fs_cover", c"fs_motion_pass"] {
                let trimmed = trim(&all, &[vertex, fragment]);
                let defined: std::collections::HashSet<u32> = instructions(&trimmed).filter_map(|(op, i)| result_id(op, i)).collect();
                let after = annotations(&trimmed);
                for inst in &after {
                    assert!(defined.contains(&inst[1]), "{vertex:?} + {fragment:?}: op {} on %{} that is not defined", inst[0] & 0xFFFF, inst[1]);
                }
                // (Read without `result_id`: the ids of the entry points dropped.)
                for (name, id) in entries.iter().filter(|(name, _)| name.as_slice() != vertex.to_bytes() && name.as_slice() != fragment.to_bytes()) {
                    assert!(after.iter().all(|inst| inst[1] != *id), "{vertex:?} + {fragment:?}: {} named or decorated though dropped", String::from_utf8_lossy(name));
                }
                // An id the kept code uses anywhere keeps all of its annotations.
                let used: std::collections::HashSet<u32> = instructions(&trimmed)
                    .filter(|&(op, _)| !annotates(op) && !matches!(op, OP_ENTRY_POINT | OP_EXECUTION_MODE | OP_EXECUTION_MODE_ID))
                    .flat_map(|(_, i)| i[1..].iter().copied())
                    .collect();
                for inst in before.iter().filter(|inst| used.contains(&inst[1]) && defined.contains(&inst[1])) {
                    assert!(after.contains(inst), "{vertex:?} + {fragment:?}: an annotation of %{} was lost", inst[1]);
                }
            }
        }
    }

    /// Which operand an instruction defines, by the SPIR-V grammar's classes.
    #[test]
    fn result_ids_are_read_by_the_grammar() {
        let at = |op: u32, operands: &[u32]| result_id(op, &[&[((operands.len() as u32 + 1) << 16) | op][..], operands].concat());
        // A result and no type: OpString, OpExtInstImport, OpLabel, OpTypeInt (whose width is
        // a literal), OpTypePointer.
        assert_eq!(at(7, &[9, 0]), Some(9));
        assert_eq!(at(11, &[9, 0]), Some(9));
        assert_eq!(at(248, &[9]), Some(9));
        assert_eq!(at(21, &[9, 32, 1]), Some(9));
        assert_eq!(at(32, &[9, 7, 2]), Some(9));
        // A type and a result: OpUndef, OpConstant, OpFunction, OpVariable, OpLoad, OpExtInst.
        for op in [1, 43, 54, 59, 61, 12] {
            assert_eq!(at(op, &[2, 9, 0, 0]), Some(9), "op {op}");
        }
        // None: OpExecutionMode, OpEntryPoint, OpName, OpDecorate, OpStore, OpSelectionMerge,
        // OpLoopMerge, OpBranch, OpReturn, OpTypeForwardPointer, OpMemoryModel.
        for op in [16, 15, 5, 71, 62, 247, 246, 249, 253, 39, 14] {
            assert_eq!(at(op, &[3, 9, 0]), None, "op {op}");
        }
    }

    /// A dropped entry point's name goes with its function, though its execution mode named it
    /// (no definition: the review of PR 62 found the names kept on a module made by hand).
    #[test]
    fn a_dropped_entry_points_name_goes_with_it() {
        let op = |code: u32, operands: &[u32]| -> Vec<u32> { [&[((operands.len() as u32 + 1) << 16) | code][..], operands].concat() };
        let mut module = vec![0x0723_0203, 0x0001_0000, 0, 7, 0];
        for inst in [
            op(17, &[1]),                 // OpCapability Shader
            op(14, &[0, 1]),              // OpMemoryModel Logical GLSL450
            op(15, &[4, 3, u32::from(b'a')]), // OpEntryPoint Fragment %3 "a"
            op(15, &[4, 4, u32::from(b'b')]), // OpEntryPoint Fragment %4 "b"
            op(16, &[3, 7]),              // OpExecutionMode %3 OriginUpperLeft
            op(16, &[4, 7]),              // OpExecutionMode %4 OriginUpperLeft
            op(5, &[3, u32::from(b'a')]), // OpName %3 "a"
            op(5, &[4, u32::from(b'b')]), // OpName %4 "b"
            op(19, &[1]),                 // %1 = OpTypeVoid
            op(33, &[2, 1]),              // %2 = OpTypeFunction %1
            op(54, &[1, 3, 0, 2]),        // %3 = OpFunction
            op(248, &[5]),                // %5 = OpLabel
            op(253, &[]),                 // OpReturn
            op(56, &[]),                  // OpFunctionEnd
            op(54, &[1, 4, 0, 2]),        // %4 = OpFunction
            op(248, &[6]),                // %6 = OpLabel
            op(253, &[]),                 // OpReturn
            op(56, &[]),                  // OpFunctionEnd
        ] {
            module.extend(inst);
        }
        let trimmed = trim(&module, &[c"a"]);
        assert_eq!(entry_names(&trimmed), ["a"]);
        let named: Vec<u32> = instructions(&trimmed).filter(|&(op, _)| op == OP_NAME).map(|(_, i)| i[1]).collect();
        assert_eq!(named, [3], "the dropped function's name went with it");
        assert!(instructions(&trimmed).all(|(op, i)| op != OP_FUNCTION || i[2] == 3));
    }

    #[test]
    fn keeping_everything_changes_nothing() {
        let all = words(COPY);
        let trimmed = trim(&all, &[c"vs_copy", c"fs_copy_color", c"fs_copy_depth", c"fs_show", c"fs_read"]);
        assert_eq!(trimmed, all);
    }
}

