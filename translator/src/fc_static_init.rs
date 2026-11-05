//! Implicit function-constant predicates. For a Metal function with function constants the compiler leaves a static initializer (`section "air.static_init"`) that computes
//! derived constants and the `@__metal_implicit_fc_pred_N` predicates (which tell whether an argument that depends on constants exists) from the `MTL_FC_INIT` globals. Once the
//! constants have literal values (`fc_air_specialize`), that initializer is straight-line code with a few branches on known values; it is evaluated here and the predicates that come
//! out are written into the initial values of their globals, which is where the reflection reads them. Anything the evaluator does not understand makes it give up and leave the
//! module as it was.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Val {
    v: u64,
    bits: u32,
    /// The value of a function constant nobody supplied (or of an expression of one): Metal treats a predicate made of undefined constants as false.
    undef: bool,
}

fn mask(bits: u32) -> u64 {
    if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 }
}

fn int_bits(ty: &str) -> Option<u32> {
    ty.strip_prefix('i')?.parse().ok()
}

fn sext(v: Val) -> i64 {
    if v.bits >= 64 { v.v as i64 } else if v.v >> (v.bits - 1) & 1 == 1 { (v.v | !mask(v.bits)) as i64 } else { v.v as i64 }
}

struct Machine {
    vals: HashMap<String, Option<Val>>,
    globals: HashMap<String, Option<Val>>,
}

impl Machine {
    /// An operand: `%name`, an integer literal, `true`, `false`; `None` when unknown.
    fn operand(&self, ty: &str, text: &str) -> Option<Val> {
        let bits = int_bits(ty)?;
        let t = text.trim();
        if let Some(name) = t.strip_prefix('%') {
            return self.vals.get(name).copied().flatten();
        }
        match t {
            "true" => Some(Val { undef: false, v: 1, bits }),
            "false" => Some(Val { undef: false, v: 0, bits }),
            "undef" | "poison" => Some(Val { undef: true, v: 0, bits }),
            _ => t.parse::<i64>().ok().map(|n| Val { undef: false, v: (n as u64) & mask(bits), bits }),
        }
    }
}

/// Evaluates the static initializer of `ll` and returns the module with the predicate globals set, or `None` when nothing could be done.
pub fn fold_implicit_predicates(ll: &str) -> Option<String> {
    let lines: Vec<&str> = ll.lines().collect();
    let start = lines.iter().position(|l| l.starts_with("define") && l.contains("air.static_init"))?;
    let end = start + lines[start..].iter().position(|l| *l == "}")?;
    let body = &lines[start + 1..end];
    // blocks: label -> index of its first instruction
    let mut insts: Vec<&str> = Vec::new();
    let mut orig: Vec<usize> = Vec::new();               // line of each instruction in `lines`
    let mut labels: HashMap<&str, usize> = HashMap::new();
    labels.insert("0", 0);
    for (bi, l) in body.iter().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with(';') {
            continue;
        }
        if !l.starts_with(' ') && t.contains(':') {
            let label = t.split(':').next().unwrap_or("");
            labels.insert(label, insts.len());
            continue;
        }
        insts.push(t);
        orig.push(start + 1 + bi);
    }
    let mut m = Machine { vals: HashMap::new(), globals: HashMap::new() };
    // initial values of the integer globals: `@name = ... global|constant iN <value>`
    for l in &lines {
        let t = l.trim_start();
        if !t.starts_with('@') {
            continue;
        }
        let Some((name, rest)) = t[1..].split_once(" = ") else { continue };
        let Some(pos) = rest.find(" global ").map(|p| (p, 8)).or_else(|| rest.find(" constant ").map(|p| (p, 10))) else { continue };
        let after = &rest[pos.0 + pos.1..];
        let mut it = after.split_whitespace();
        let (Some(ty), Some(val)) = (it.next(), it.next()) else { continue };
        let Some(bits) = int_bits(ty) else { continue };
        let val = val.trim_end_matches(',');
        let init = match val {
            "zeroinitializer" => Some(Val { undef: false, v: 0, bits }),
            "undef" | "poison" => Some(Val { undef: true, v: 0, bits }),
            "true" => Some(Val { undef: false, v: 1, bits }),
            "false" => Some(Val { undef: false, v: 0, bits }),
            _ => val.parse::<i64>().ok().map(|n| Val { undef: false, v: (n as u64) & mask(bits), bits }),
        };
        m.globals.insert(name.to_string(), init);
    }
    let debug = std::env::var_os("RN_AIR_DEBUG_FOLD").is_some();
    let mut pc = 0usize;
    let mut prev: &str = "0";
    let mut cur: &str = "0";
    let mut patches: Vec<(usize, String, u64)> = Vec::new();       // (line, type, value): stores of a known predicate
    for _ in 0..200_000 {
        let Some(inst) = insts.get(pc).copied() else { return None };
        pc += 1;
        if debug {
            eprintln!("fold {pc}: {}", &inst[..inst.len().min(150)]);
        }
        // a label starts here?
        for (l, &i) in &labels {
            if i == pc - 1 && *l != cur && prev != *l {
                // control reached a new block by falling through is impossible in LLVM (blocks end in a terminator), so labels are only entered by branches
                let _ = (l, i);
            }
        }
        let (dst, rhs) = match inst.split_once(" = ") {
            Some((d, r)) if d.starts_with('%') => (Some(&d[1..]), r),
            _ => (None, inst),
        };
        let rhs = rhs.trim_start_matches("tail ").trim_start_matches("notail ");
        let op = rhs.split_whitespace().next().unwrap_or("");
        let set = |m: &mut Machine, v: Option<Val>| {
            if debug {
                eprintln!("fold      => {:?}", v);
            }
            if let Some(d) = dst {
                m.vals.insert(d.to_string(), v);
            }
        };
        match op {
            "ret" => {
                if patches.is_empty() {
                    return None;
                }
                let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
                for (line, ty, value) in &patches {
                    // `  store i8 %279, ptr addrspace(2) @__metal_implicit_fc_pred_36, align 1` -> `  store i8 1, ptr ...`
                    let text = &out[*line];
                    if let Some(p) = text.find("store ") {
                        let after = &text[p + 6..];
                        if let Some((_, rest)) = after.split_once(',') {
                            out[*line] = format!("{}store {} {},{}", &text[..p], ty, value, rest);
                        }
                    }
                }
                let mut joined = out.join("\n");
                if ll.ends_with('\n') {
                    joined.push('\n');
                }
                return Some(joined);
            }
            "br" => {
                let toks: Vec<&str> = rhs.split_whitespace().collect();
                let target = if toks.get(1) == Some(&"label") {
                    toks.get(2)?.trim_start_matches('%')
                } else if toks.get(1) == Some(&"i1") {
                    let c = m.operand("i1", toks.get(2)?.trim_end_matches(','))?;
                    let (t, f) = (toks.get(4)?.trim_end_matches(',').trim_start_matches('%'), toks.get(6)?.trim_start_matches('%'));
                    if c.v != 0 && !c.undef { t } else { f }
                } else {
                    return None;
                };
                prev = cur;
                cur = target;
                pc = *labels.get(target)?;
            }
            "load" => {
                // load iN, ptr [addrspace(N)] @g, ...
                let after = rhs.strip_prefix("load ")?;
                let ty = after.split([',', ' ']).next()?;
                let g = after.split('@').nth(1).and_then(|s| s.split([',', ' ', ')']).next());
                let v = match (int_bits(ty), g) {
                    (Some(_), Some(g)) if !after.contains("getelementptr") => m.globals.get(g).copied().flatten(),
                    _ => None,
                };
                set(&mut m, v);
            }
            "store" => {
                let after = rhs.strip_prefix("store ")?;
                let mut toks = after.splitn(2, ',');
                let val = toks.next()?.trim();
                let ptr = toks.next().unwrap_or("");
                let ty = val.split_whitespace().next().unwrap_or("");
                if int_bits(ty).is_some() && !ptr.contains("getelementptr") {
                    if let Some(g) = ptr.split('@').nth(1).and_then(|s| s.split([',', ' ', ')']).next()) {
                        let v = m.operand(ty, val.split_whitespace().nth(1).unwrap_or(""));
                        m.globals.insert(g.to_string(), v);
                        if debug && g.starts_with("__metal_implicit_fc_pred_") {
                            eprintln!("fold: {g} = {v:?} (operand {})", val);
                        }
                        if let (Some(v), true) = (v, g.starts_with("__metal_implicit_fc_pred_")) {
                            patches.push((orig[pc - 1], ty.to_string(), if v.undef { 0 } else { v.v }));
                        }
                    }
                }
            }
            "zext" | "trunc" | "sext" => {
                // zext iA %v to iB
                let toks: Vec<&str> = rhs.split_whitespace().collect();
                let to_bits = int_bits(toks.last()?)?;
                let src = m.operand(toks.get(1)?, toks.get(2)?);
                let v = src.map(|s| match op {
                    _ if s.undef => Val { undef: true, v: 0, bits: to_bits },
                    "sext" => Val { undef: false, v: (sext(s) as u64) & mask(to_bits), bits: to_bits },
                    _ => Val { undef: false, v: s.v & mask(to_bits), bits: to_bits },
                });
                set(&mut m, v);
            }
            "icmp" => {
                let toks: Vec<&str> = rhs.split_whitespace().collect();
                let (pred, ty) = (*toks.get(1)?, *toks.get(2)?);
                let a = m.operand(ty, toks.get(3)?.trim_end_matches(','));
                let b = m.operand(ty, toks.get(4)?);
                let v = match (a, b) {
                    (Some(a), Some(b)) if a.undef || b.undef => Some(Val { undef: true, v: 0, bits: 1 }),
                    (Some(a), Some(b)) => {
                        let r = match pred {
                            "eq" => a.v == b.v,
                            "ne" => a.v != b.v,
                            "ugt" => a.v > b.v,
                            "uge" => a.v >= b.v,
                            "ult" => a.v < b.v,
                            "ule" => a.v <= b.v,
                            "sgt" => sext(a) > sext(b),
                            "sge" => sext(a) >= sext(b),
                            "slt" => sext(a) < sext(b),
                            "sle" => sext(a) <= sext(b),
                            _ => return None,
                        };
                        Some(Val { undef: false, v: r as u64, bits: 1 })
                    }
                    _ => None,
                };
                set(&mut m, v);
            }
            "select" => {
                // select i1 c, iN a, iN b
                let after = rhs.strip_prefix("select ")?;
                let parts: Vec<&str> = after.split(',').map(|s| s.trim()).collect();
                let cond = m.operand("i1", parts.first()?.strip_prefix("i1 ")?);
                let pick = |m: &Machine, p: &str| -> Option<Val> {
                    let mut w = p.split_whitespace();
                    let ty = w.next()?;
                    m.operand(ty, w.next()?)
                };
                let v = match cond {
                    Some(c) if c.undef => pick(&m, parts.get(1)?).map(|a| Val { undef: true, v: 0, bits: a.bits }),
                    Some(c) => pick(&m, if c.v != 0 { parts.get(1)? } else { parts.get(2)? }),
                    None => None,
                };
                set(&mut m, v);
            }
            "phi" => {
                // phi iN [ v, %l ], [ v, %l ]
                let after = rhs.strip_prefix("phi ")?;
                let ty = after.split_whitespace().next()?;
                let mut v = None;
                for part in after.split('[').skip(1) {
                    let part = part.split(']').next()?;
                    let (val, lbl) = part.split_once(',')?;
                    if lbl.trim().trim_start_matches('%') == prev {
                        v = m.operand(ty, val);
                        break;
                    }
                }
                set(&mut m, v);
            }
            "add" | "sub" | "mul" | "and" | "or" | "xor" | "shl" | "lshr" => {
                let toks: Vec<&str> = rhs.split_whitespace().filter(|t| !matches!(*t, "nuw" | "nsw" | "exact" | "disjoint")).collect();
                let ty = *toks.get(1)?;
                let a = m.operand(ty, toks.get(2)?.trim_end_matches(','));
                let b = m.operand(ty, toks.get(3)?);
                let v = match (a, b, int_bits(ty)) {
                    (Some(a), Some(b), Some(bits)) if a.undef || b.undef => Some(Val { undef: true, v: 0, bits }),
                    (Some(a), Some(b), Some(bits)) => {
                        let r = match op {
                            "add" => a.v.wrapping_add(b.v),
                            "sub" => a.v.wrapping_sub(b.v),
                            "mul" => a.v.wrapping_mul(b.v),
                            "and" => a.v & b.v,
                            "or" => a.v | b.v,
                            "xor" => a.v ^ b.v,
                            "shl" => a.v.checked_shl(b.v as u32).unwrap_or(0),
                            _ => a.v.checked_shr(b.v as u32).unwrap_or(0),
                        };
                        Some(Val { undef: false, v: r & mask(bits), bits })
                    }
                    _ => None,
                };
                set(&mut m, v);
            }
            "call" => {
                let v = if rhs.contains("@air.normalize_function_constant_predicate") {
                    // call i8 @...(i8 %x)
                    let arg = rhs.split_once('(').and_then(|x| x.1.split(')').next())?;
                    let mut w = arg.split_whitespace();
                    let ty = w.next()?;
                    m.operand(ty, w.next()?).map(|a| Val { undef: false, v: (!a.undef && a.v != 0) as u64, bits: int_bits(ty).unwrap_or(8) })
                } else if rhs.contains("@air.is_function_constant_defined") {
                    let g = rhs.rsplit_once('@').and_then(|x| x.1.split([')', ' ', ',']).next())?;
                    // defined when the constant has a value (a specialized one is a literal, an unsupplied one is undef)
                    Some(Val { undef: false, v: m.globals.get(g).copied().flatten().is_some_and(|x| !x.undef) as u64, bits: 1 })
                } else {
                    None
                };
                set(&mut m, v);
            }
            _ => set(&mut m, None),
        }
    }
    None
}
