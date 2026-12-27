//! Synthetic LLVM v1 bitcode. No SDK, game data, GPU, or private fixture tools required.
use m2v_air::bitcode::{decode_module, DecodeOptions, ModuleTables};
use m2v_air::budget::{Budget, Meter};
use m2v_air::error::{BitcodeError, Error, InputErrorKind};
use m2v_air::ir::{Md, MdId};

// Unabbreviated records, 3-bit block codes. Types: i32, metadata, void; constant 0: i32 7.
// METADATA: STRING_OLD "air.x", OLD_NODE [1,0, 0,0, 2,0, 1,2], STRING_OLD "",
// NAME "test", NAMED_NODE [1]. A second METADATA block holds only KIND [7, "range"].
// The node references string 0, an inline constant, null, and forward string 2.
const MODULE: [u32; 29] = [
    0xdec04342, 0x00000c21, 0x0000001a, 0x1120820b, 0x00000003, 0x00000003,
    0x4761820b, 0x80830600, 0x00000009, 0x00001859, 0x00000002, 0x4460020b,
    0x000000e0, 0x00001879, 0x00000008, 0x48708a0b, 0x03707907, 0x0482187c,
    0x40080000, 0x46002c20, 0x0e50f410, 0x530f40f3, 0x00000082, 0x00001879,
    0x00000003, 0x1e438c33, 0xce1dc1c2, 0x00001ca1, 0x00000000,
];

fn decode(words: &[u32]) -> Result<ModuleTables, Error> {
    let bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut meter = Meter::new(&Budget::default());
    decode_module(&bytes, DecodeOptions::default(), &mut meter)
}

#[test]
fn legacy_strings_and_typed_nodes_keep_their_ids_across_kind_blocks() {
    let tables = decode(&MODULE).unwrap();
    let p = &tables.parts;
    let id = MdId::new;
    assert_eq!(p.metadata.len(), 4);
    for (index, text) in [(0, &b"air.x"[..]), (2, &b""[..])] {
        let Some(Md::String(s)) = p.metadata.get(id(index)) else { panic!("missing string {index}") };
        assert_eq!(p.symbols.get(*s), Some(text));
    }
    let Some(Md::Node { distinct: false, ops }) = p.metadata.get(id(1)) else { panic!("missing node") };
    assert_eq!(ops.as_ref(), &[Some(id(0)), Some(id(3)), None, Some(id(2))]);
    assert_eq!(p.metadata.get(id(3)), Some(&Md::Value(tables.values[0].id)));
    assert_eq!(p.named_md.len(), 1);
    assert_eq!(p.symbols.get(p.named_md[0].name), Some(&b"test"[..]));
    assert_eq!(p.named_md[0].ops.as_ref(), &[id(1)]);
    assert_eq!(tables.md_kinds.range, Some(7));
}

#[test]
fn legacy_forward_reference_cannot_name_a_synthetic_constant_slot() {
    let mut words = MODULE;
    // The last OLD_NODE operand is a VBR6 at bit 612. Change metadata id 2 to 3.
    // Only ids 0..=2 exist on the wire; the constant gets arena slot 3 after validation.
    words[612 / 32] |= 1 << (612 % 32);
    assert!(matches!(decode(&words), Err(Error::InvalidInput(e))
        if e.kind == InputErrorKind::Bitcode(BitcodeError::BadMetadata)));
}
