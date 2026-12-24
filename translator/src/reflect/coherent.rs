use crate::fxhash::{HashMap, HashSet};
use crate::spirv_module::{Instruction, Module, Operand};
use spirv::{Decoration, MemorySemantics, Op, StorageClass, Word};

/// Metal makes device memory written by one thread of a threadgroup visible to the others after
/// `threadgroup_barrier(mem_flags::mem_device)`. In SPIR-V's GLSL450 memory model a barrier's UniformMemory
/// semantics only order accesses to Coherent memory: without the decoration RADV kept the loads in the
/// per-CU L0 cache, and waves of the same workgroup on the other CU of the WGP read stale data (ggml's
/// argsort_large swaps pairs in a storage buffer between barriers; every sort longer than one workgroup's
/// shared-memory sort came out wrong, 2026-12-08). Writable storage buffers of a module with such a barrier
/// are Coherent, as Metal's device memory is at threadgroup scope.
pub(crate) fn decorate_coherent_for_device_barriers(module: &mut Module) {
    let constants = module
        .types_global_values
        .iter()
        .filter(|instruction| instruction.class.opcode == Op::Constant)
        .filter_map(|instruction| match (instruction.result_id, instruction.operands.first()) {
            (Some(id), Some(Operand::LiteralBit32(value))) => Some((id, *value)),
            _ => None,
        })
        .collect::<HashMap<Word, u32>>();
    let semantics_id = |instruction: &Instruction| -> Option<Word> {
        let index = match instruction.class.opcode {
            Op::ControlBarrier => 2,
            Op::MemoryBarrier => 1,
            _ => return None,
        };
        match instruction.operands.get(index)? {
            Operand::IdMemorySemantics(id) | Operand::IdRef(id) => Some(*id),
            _ => None,
        }
    };
    let device_barrier = module
        .functions
        .iter()
        .flat_map(|function| function.blocks.iter())
        .flat_map(|block| block.instructions.iter())
        .filter_map(semantics_id)
        .filter_map(|id| constants.get(&id))
        .any(|bits| MemorySemantics::from_bits_truncate(*bits).contains(MemorySemantics::UNIFORM_MEMORY));
    if !device_barrier {
        return;
    }

    let decorated = |decoration: Decoration| {
        module
            .annotations
            .iter()
            .filter(|instruction| instruction.class.opcode == Op::Decorate)
            .filter(|instruction| instruction.operands.get(1) == Some(&Operand::Decoration(decoration)))
            .filter_map(|instruction| match instruction.operands.first() {
                Some(Operand::IdRef(id)) => Some(*id),
                _ => None,
            })
            .collect::<HashSet<Word>>()
    };
    let unwritten = decorated(Decoration::NonWritable);
    let coherent = decorated(Decoration::Coherent);
    let targets = module
        .types_global_values
        .iter()
        .filter(|instruction| instruction.class.opcode == Op::Variable)
        .filter(|instruction| {
            matches!(
                instruction.operands.first(),
                Some(Operand::StorageClass(StorageClass::StorageBuffer))
            )
        })
        .filter_map(|instruction| instruction.result_id)
        .filter(|id| !unwritten.contains(id) && !coherent.contains(id))
        .collect::<Vec<_>>();
    for id in targets {
        module.annotations.push(Instruction::new(
            Op::Decorate,
            None,
            None,
            vec![Operand::IdRef(id), Operand::Decoration(Decoration::Coherent)],
        ));
    }
}
