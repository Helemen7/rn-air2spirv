use m2v_air::budget::{Budget, Meter};
use m2v_air::intrinsics::{bind, classify, Bound, DeclClass, LlvmIntrinsic};
use m2v_air::ir::{AddrSpace, ArgIdx, Const, ConstTable, Constant, Sym, Type, TypeTable, Value};

#[test]
fn legacy_alignment_and_volatile_are_distinct() {
    let m = &mut Meter::new(&Budget::default());
    let mut t = TypeTable::new();
    let ret = t.intern(Type::Void, m).unwrap();
    let dst = t.intern(Type::Ptr { space: AddrSpace::Device }, m).unwrap();
    let src = t.intern(Type::Ptr { space: AddrSpace::Constant }, m).unwrap();
    let byte = t.intern(Type::Int(8), m).unwrap();
    let len = t.intern(Type::Int(64), m).unwrap();
    let align = t.intern(Type::Int(32), m).unwrap();
    let flag = t.intern(Type::Int(1), m).unwrap();
    let mut class = |name: &[u8], params: Vec<_>| {
        let f = t
            .intern(Type::Function { ret, params: params.into(), vararg: false }, m)
            .unwrap();
        classify(name, Sym::new(0), f, &t).unwrap()
    };
    let legacy_memcpy = class(b"llvm.memcpy.p1i8.p2i8.i64", vec![dst, src, len, align, flag]);
    let modern_memcpy = class(b"llvm.memcpy.p1i8.p2i8.i64", vec![dst, src, len, flag]);
    let legacy_memmove = class(b"llvm.memmove.p1i8.p2i8.i64", vec![dst, src, len, align, flag]);
    let legacy_memset = class(b"llvm.memset.p1i8.i64", vec![dst, byte, len, align, flag]);
    assert!(matches!(legacy_memcpy, DeclClass::Llvm(LlvmIntrinsic::Memcpy { overlaps: false, .. })));
    assert!(matches!(legacy_memmove, DeclClass::Llvm(LlvmIntrinsic::Memcpy { overlaps: true, .. })));
    assert!(matches!(legacy_memset, DeclClass::Llvm(LlvmIntrinsic::Memset { .. })));
    assert_eq!(
        class(b"llvm.memcpy.p1i8.p2i8.i64", vec![dst, src, len, flag, align]),
        DeclClass::Mismatch
    );
    // Bitcode decode upgrades legacy 5-operand calls to the 4-operand form with pointer align
    // attributes; `bind` binds the upgraded 4-operand form cleanly.
    let mut c = ConstTable::new();
    let mut literal = |ty, n| Value::Const(c.intern(Constant { ty, value: Const::Int(n) }, m).unwrap());
    let no = literal(flag, 0);
    let yes = literal(flag, 1);
    let a = Value::Arg(ArgIdx::new(0));
    assert!(matches!(
        bind(legacy_memcpy, &[a, a, a, no], &c),
        Ok(Bound::Llvm(LlvmIntrinsic::Memcpy { volatile: false, .. }))
    ));
    assert!(matches!(
        bind(modern_memcpy, &[a, a, a, yes], &c),
        Ok(Bound::Llvm(LlvmIntrinsic::Memcpy { volatile: true, .. }))
    ));
    assert!(matches!(
        bind(legacy_memmove, &[a, a, a, yes], &c),
        Ok(Bound::Llvm(LlvmIntrinsic::Memcpy { overlaps: true, volatile: true, .. }))
    ));
    assert!(matches!(
        bind(legacy_memset, &[a, a, a, no], &c),
        Ok(Bound::Llvm(LlvmIntrinsic::Memset { volatile: false, .. }))
    ));
}
