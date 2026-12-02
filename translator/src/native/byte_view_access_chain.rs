//! A byte read through a local 32-bit word aggregate.
//!
//! Metal code keeps scratch memory in a `union` and reads it back as bytes, e.g. an ASTC decoder holding its
//! 16-byte block as `union { uint4 }` and walking `block[15 - i]`. LLVM sees `getelementptr [16 x i8]` with a
//! dynamic index over a pointer to `{ <4 x i32> }`. The emitter turns that into
//!
//! ```text
//! %chain = OpInBoundsAccessChain %ptr_u8 %local %dynamic     ; %local points to { vec4<u32> }
//! ```
//!
//! which is wrong twice: the index of a struct must be a constant, and no pointer to a byte inside a word
//! exists in Logical SPIR-V. The byte has to be taken from the word it lives in, at the chain's USES:
//!
//! ```text
//! %lane  = OpShiftRightLogical %u32 %index %c2
//! %ptr   = OpAccessChain %ptr_u32 %local %c0 %lane
//! %word  = OpLoad %u32 %ptr
//! %shift = OpShiftLeftLogical %u32 (OpBitwiseAnd %u32 %index %c3) %c3
//! %byte  = OpUConvert %u8 (OpBitwiseAnd %u32 (OpShiftRightLogical %u32 %word %shift) %cFF)
//! ```
//!
//! Deliberately narrow, as the other chain repairs here are:
//! - the base points to a struct with ONE member, a vector or array of 32-bit integers, in Function or
//!   Private memory, and the chain has exactly one index, which is not a constant;
//! - the result points to an 8-bit unsigned integer and every use of the chain is a plain load.
//!   A store would be a read-modify-write of a word and is left to the validator's refusal.
//!
//! Byte order: byte `k` is bits `8 * (k % 4)` of word `k / 4`, the little-endian layout of the Metal type.

use super::*;

fn type_def(defs: &HashMap<Word, Instruction>, id: Word) -> Option<&Instruction> {
    defs.get(&id)
}

fn pointer_parts(defs: &HashMap<Word, Instruction>, pointer_ty: Word) -> Option<(StorageClass, Word)> {
    let def = type_def(defs, pointer_ty)?;
    if def.class.opcode != Op::TypePointer {
        return None;
    }
    match (def.operands.first(), def.operands.get(1)) {
        (Some(Operand::StorageClass(storage)), Some(Operand::IdRef(pointee))) => {
            Some((*storage, *pointee))
        }
        _ => None,
    }
}

/// `(width, signed)` of an integer type.
fn int_type(defs: &HashMap<Word, Instruction>, ty: Word) -> Option<(u32, bool)> {
    let def = type_def(defs, ty)?;
    if def.class.opcode != Op::TypeInt {
        return None;
    }
    match (def.operands.first(), def.operands.get(1)) {
        (Some(Operand::LiteralBit32(width)), Some(Operand::LiteralBit32(sign))) => {
            Some((*width, *sign != 0))
        }
        _ => None,
    }
}

/// The 32-bit integer element of a one-member struct holding a vector or array of them.
fn single_word_member(defs: &HashMap<Word, Instruction>, struct_ty: Word) -> Option<Word> {
    let def = type_def(defs, struct_ty)?;
    if def.class.opcode != Op::TypeStruct || def.operands.len() != 1 {
        return None;
    }
    let Some(Operand::IdRef(member)) = def.operands.first() else {
        return None;
    };
    let member_def = type_def(defs, *member)?;
    if !matches!(member_def.class.opcode, Op::TypeVector | Op::TypeArray) {
        return None;
    }
    let Some(Operand::IdRef(element)) = member_def.operands.first() else {
        return None;
    };
    (int_type(defs, *element)?.0 == 32).then_some(*element)
}

fn is_constant(defs: &HashMap<Word, Instruction>, id: Word) -> bool {
    matches!(
        type_def(defs, id).map(|def| def.class.opcode),
        Some(Op::Constant | Op::ConstantNull | Op::ConstantComposite | Op::SpecConstant)
    )
}

struct Plan {
    base: Word,
    index: Word,
    index_ty: Word,
    word_ty: Word,
    word_ptr_ty: Word,
    byte_ty: Word,
}

const IDS_PER_LOAD: Word = 8;

/// Rewrites every dynamic byte read through a word aggregate; returns how many chains it replaced.
pub(super) fn lower_byte_views_of_word_aggregates(module: &mut Module) -> usize {
    let mut defs: HashMap<Word, Instruction> = module
        .types_global_values
        .iter()
        .filter_map(|i| i.result_id.map(|id| (id, i.clone())))
        .collect();
    let mut value_types: HashMap<Word, Word> = HashMap::default();
    for instruction in module.all_inst_iter() {
        if let (Some(id), Some(ty)) = (instruction.result_id, instruction.result_type) {
            value_types.insert(id, ty);
        }
    }

    let mut plans: HashMap<Word, (Word, Word, Word, Word, Word, StorageClass)> = HashMap::default();
    for function in &module.functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                if !matches!(
                    instruction.class.opcode,
                    Op::AccessChain | Op::InBoundsAccessChain
                ) {
                    continue;
                }
                let (Some(result), Some(result_ty)) = (instruction.result_id, instruction.result_type)
                else {
                    continue;
                };
                let [Operand::IdRef(base), Operand::IdRef(index)] = instruction.operands.as_slice()
                else {
                    continue;
                };
                if is_constant(&defs, *index) {
                    continue;
                }
                let (Some(&base_ty), Some(&index_ty)) = (value_types.get(base), value_types.get(index))
                else {
                    continue;
                };
                let (Some((storage, struct_ty)), Some((result_storage, byte_ty))) =
                    (pointer_parts(&defs, base_ty), pointer_parts(&defs, result_ty))
                else {
                    continue;
                };
                if storage != result_storage
                    || !matches!(storage, StorageClass::Function | StorageClass::Private)
                    || int_type(&defs, byte_ty) != Some((8, false))
                    || int_type(&defs, index_ty).is_none()
                {
                    continue;
                }
                let Some(word_ty) = single_word_member(&defs, struct_ty) else {
                    continue;
                };
                plans.insert(result, (*base, *index, index_ty, word_ty, byte_ty, storage));
            }
        }
    }
    if plans.is_empty() {
        return 0;
    }

    // Every use of a chain must be a plain load of the byte type.
    let mut usable: std::collections::HashSet<Word> = plans.keys().copied().collect();
    for function in &module.functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                let is_load = instruction.class.opcode == Op::Load;
                for (position, operand) in instruction.operands.iter().enumerate() {
                    let Operand::IdRef(id) = operand else { continue };
                    let Some(plan) = plans.get(id) else { continue };
                    let plain_byte_load =
                        is_load && position == 0 && instruction.result_type == Some(plan.4);
                    if !plain_byte_load {
                        usable.remove(id);
                    }
                }
            }
        }
    }
    plans.retain(|id, _| usable.contains(id));
    if plans.is_empty() {
        return 0;
    }

    // Constants and pointer types, created once, in a fixed order so the output bytes are reproducible.
    let mut sorted: Vec<Word> = plans.keys().copied().collect();
    sorted.sort_unstable();
    let mut constants: HashMap<(Word, u32), Word> = HashMap::default();
    let mut pointers: HashMap<(StorageClass, Word), Word> = HashMap::default();
    for instruction in &module.types_global_values {
        match instruction.class.opcode {
            Op::Constant => {
                if let (Some(ty), Some(id), Some(Operand::LiteralBit32(value))) = (
                    instruction.result_type,
                    instruction.result_id,
                    instruction.operands.first(),
                ) {
                    constants.entry((ty, *value)).or_insert(id);
                }
            }
            Op::TypePointer => {
                if let (Some(id), [Operand::StorageClass(storage), Operand::IdRef(pointee)]) =
                    (instruction.result_id, instruction.operands.as_slice())
                {
                    pointers.entry((*storage, *pointee)).or_insert(id);
                }
            }
            _ => {}
        }
    }

    let mut final_plans: HashMap<Word, Plan> = HashMap::default();
    let mut additions: Vec<Instruction> = Vec::new();
    let mut need_constant = |module: &mut Module, additions: &mut Vec<Instruction>, ty: Word, value: u32| -> Word {
        *constants.entry((ty, value)).or_insert_with(|| {
            let id = module.fresh_id();
            additions.push(Instruction::new(
                Op::Constant,
                Some(ty),
                Some(id),
                vec![Operand::LiteralBit32(value)],
            ));
            id
        })
    };
    for chain in &sorted {
        let (base, index, index_ty, word_ty, byte_ty, storage) = plans[chain];
        let word_ptr_ty = *pointers.entry((storage, word_ty)).or_insert_with(|| {
            let id = module.fresh_id();
            additions.push(Instruction::new(
                Op::TypePointer,
                None,
                Some(id),
                vec![Operand::StorageClass(storage), Operand::IdRef(word_ty)],
            ));
            id
        });
        for value in [0, 2, 3, 0xff] {
            need_constant(module, &mut additions, word_ty, value);
        }
        final_plans.insert(
            *chain,
            Plan {
                base,
                index,
                index_ty,
                word_ty,
                word_ptr_ty,
                byte_ty,
            },
        );
    }
    // The member constant of the chain is a 32-bit unsigned index, whatever the word type's sign.
    let u32_ty = defs
        .values()
        .find_map(|d| (int_type(&defs, d.result_id?) == Some((32, false))).then_some(d.result_id?));
    let Some(u32_ty) = u32_ty else {
        return 0;
    };
    let zero_member = need_constant(module, &mut additions, u32_ty, 0);
    for instruction in &additions {
        if let Some(id) = instruction.result_id {
            defs.insert(id, instruction.clone());
        }
    }
    module.types_global_values.extend(additions);

    let load_count = module
        .all_inst_iter()
        .filter(|i| {
            i.class.opcode == Op::Load
                && matches!(i.operands.first(), Some(Operand::IdRef(p)) if final_plans.contains_key(p))
        })
        .count() as Word;
    let mut fresh = module.reserve_ids(load_count * IDS_PER_LOAD);
    let mut replaced = 0;
    for function in &mut module.functions {
        for block in &mut function.blocks {
            let original = std::mem::take(&mut block.instructions);
            let mut rewritten: Vec<Instruction> = Vec::with_capacity(original.len());
            for instruction in original {
                if instruction
                    .result_id
                    .is_some_and(|id| final_plans.contains_key(&id))
                {
                    replaced += 1;
                    continue;
                }
                let plan = match (instruction.class.opcode, instruction.operands.first()) {
                    (Op::Load, Some(Operand::IdRef(pointer))) => final_plans.get(pointer),
                    _ => None,
                };
                let (Some(plan), Some(load_id)) = (plan, instruction.result_id) else {
                    rewritten.push(instruction);
                    continue;
                };
                let konst = |value: u32| constants[&(plan.word_ty, value)];
                let mut emit = |op: Op, ty: Word, operands: Vec<Operand>, rewritten: &mut Vec<Instruction>| -> Word {
                    let id = fresh.next().expect("ids reserved per load");
                    rewritten.push(Instruction::new(op, Some(ty), Some(id), operands));
                    id
                };
                let index32 = if int_type(&defs, plan.index_ty) == Some((32, false))
                    || int_type(&defs, plan.index_ty) == Some((32, true))
                {
                    plan.index
                } else {
                    emit(
                        Op::UConvert,
                        plan.word_ty,
                        vec![Operand::IdRef(plan.index)],
                        &mut rewritten,
                    )
                };
                let lane = emit(
                    Op::ShiftRightLogical,
                    plan.word_ty,
                    vec![Operand::IdRef(index32), Operand::IdRef(konst(2))],
                    &mut rewritten,
                );
                let pointer = emit(
                    Op::AccessChain,
                    plan.word_ptr_ty,
                    vec![
                        Operand::IdRef(plan.base),
                        Operand::IdRef(zero_member),
                        Operand::IdRef(lane),
                    ],
                    &mut rewritten,
                );
                let word = emit(
                    Op::Load,
                    plan.word_ty,
                    vec![Operand::IdRef(pointer)],
                    &mut rewritten,
                );
                let low = emit(
                    Op::BitwiseAnd,
                    plan.word_ty,
                    vec![Operand::IdRef(index32), Operand::IdRef(konst(3))],
                    &mut rewritten,
                );
                let shift = emit(
                    Op::ShiftLeftLogical,
                    plan.word_ty,
                    vec![Operand::IdRef(low), Operand::IdRef(konst(3))],
                    &mut rewritten,
                );
                let moved = emit(
                    Op::ShiftRightLogical,
                    plan.word_ty,
                    vec![Operand::IdRef(word), Operand::IdRef(shift)],
                    &mut rewritten,
                );
                let masked = emit(
                    Op::BitwiseAnd,
                    plan.word_ty,
                    vec![Operand::IdRef(moved), Operand::IdRef(konst(0xff))],
                    &mut rewritten,
                );
                rewritten.push(Instruction::new(
                    Op::UConvert,
                    Some(plan.byte_ty),
                    Some(load_id),
                    vec![Operand::IdRef(masked)],
                ));
            }
            block.instructions = rewritten;
        }
    }
    replaced
}
