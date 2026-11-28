use m2v_air::budget::{Budget, Meter};
use m2v_air::error::IntrinsicError;
use m2v_air::intrinsics::{bind, classify, Bound, DeclClass, LlvmIntrinsic};
use m2v_air::ir::{AddrSpace, ArgIdx, Const, ConstTable, Constant, Sym, Type, TypeTable, Value};

#[test]
fn legacy_alignment_and_volatile_are_distinct() {
    let m = &mut Meter::new(&Budget::default());
    let mut t = TypeTable::new();
    let ret = t.intern(Type::Void, m).unwrap();
    let dst = t.intern(Type::Ptr { space: AddrSpace::Device }, m).unwrap();
    let src = t.intern(Type::Ptr { space: AddrSpace::Constant }, m).unwrap();
    let len = t.intern(Type::Int(64), m).unwrap();
    let align = t.intern(Type::Int(32), m).unwrap();
    let flag = t.intern(Type::Int(1), m).unwrap();
    let mut class = |params: Vec<_>| {
        let f = t
            .intern(Type::Function { ret, params: params.into(), vararg: false }, m)
            .unwrap();
        classify(b"llvm.memcpy.p1i8.p2i8.i64", Sym::new(0), f, &t).unwrap()
    };
    let legacy = class(vec![dst, src, len, align, flag]);
    let modern = class(vec![dst, src, len, flag]);
    assert_eq!(class(vec![dst, src, len, flag, align]), DeclClass::Mismatch);
    let mut c = ConstTable::new();
    let mut literal = |ty, n| Value::Const(c.intern(Constant { ty, value: Const::Int(n) }, m).unwrap());
    let four = literal(align, 4);
    let zero = literal(align, 0);
    let three = literal(align, 3);
    let no = literal(flag, 0);
    let yes = literal(flag, 1);
    let a = Value::Arg(ArgIdx::new(0));
    for (alignment, v, want_n, want_v) in [(four, no, 4, false), (zero, yes, 0, true)] {
        assert!(matches!(
            bind(legacy, &[a, a, a, alignment, v], &c),
            Ok(Bound::Llvm(LlvmIntrinsic::Memcpy { legacy_align: Some(n), volatile, .. }))
                if n == want_n && volatile == want_v
        ));
    }
    assert_eq!(bind(legacy, &[a, a, a, three, no], &c), Err(IntrinsicError::InvalidAlignment));
    assert_eq!(bind(legacy, &[a, a, a, a, no], &c), Err(IntrinsicError::ImmediateNotConstant));
    assert!(matches!(
        bind(modern, &[a, a, a, yes], &c),
        Ok(Bound::Llvm(LlvmIntrinsic::Memcpy { legacy_align: None, volatile: true, .. }))
    ));
}
