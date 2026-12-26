// SPDX-License-Identifier: LGPL-3.0-or-later
//! m2v_compare CONF FIXTURES OLD.dylib NEW.dylib OUT.tsv
//!
//! CONF is upstream's crates/metal2vulkan-conformance, FIXTURES upstream's validation fixtures/public/engine. Every row of
//! fixture-kernels.jsonl is run once per library, each in its own process (a bad module can end a driver). The expected bytes are
//! the `answer` sites of the recording (what Metal answered), so neither translator is its own oracle. LLVM_AS names llvm-as.
//!
//! Outcomes: PASS; WRONG (ran, other bytes); REFUSED (the translator said no); VULKAN (a Vulkan call failed); CRASH (the process
//! ended or ran over 60 s); TRANSLATES (translated, not run: the row needs textures, samplers, argument buffers, imageblocks or
//! stage input, which this tool does not set up).

use base64::Engine;
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod abi1;
mod abi2;
mod gpu;

pub struct Buf {
    pub index: u32,
    pub bytes: Vec<u8>,
    pub answer: Option<(usize, usize)>,
    pub offset: u64,
}

pub struct Row {
    pub case: String,
    pub name: String,
    pub entry: String,
    pub air: Vec<u8>,
    pub grid: [u32; 3],
    pub threads: [u32; 3],
    pub buffers: Vec<Buf>,
    pub constants: Vec<(u32, Vec<u8>)>,
    pub constant_types: Vec<u32>,
    pub tg: Vec<(u32, u32)>,
    pub gpu_blocked: Option<&'static str>,
}

const TYPES: [(&str, usize); 10] = [("u8", 1), ("i8", 1), ("u16", 2), ("i16", 2), ("f16", 2), ("u32", 4), ("i32", 4), ("f32", 4), ("u64", 8), ("i64", 8)];

fn half_bits(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32;
    let frac = x & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if frac != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    let (m, shift) = if e <= 0 { (frac | 0x80_0000, (14 - e) as u32) } else { (frac, 13) };
    if shift > 24 {
        return sign;
    }
    let mut h = m >> shift;
    let rest = m & ((1 << shift) - 1);
    let half = 1u32 << (shift - 1);
    if rest > half || (rest == half && h & 1 == 1) {
        h += 1;
    }
    sign | (if e <= 0 { h } else { ((e as u32) << 10) + h }) as u16
}

/// One item of a value list, as upstream's cases/fixture_programs.rs writes them out.
fn append(out: &mut Vec<u8>, name: &str, size: usize, item: &Value) -> Result<(), String> {
    let wrong = || format!("{item} is no {name}");
    if let Some([first, step, count]) = item.as_array().map(Vec::as_slice) {
        let count = count.as_u64().ok_or_else(wrong)?;
        if let (Some(first), Some(step)) = (first.as_i64(), step.as_i64()) {
            for at in 0..count as i64 {
                append(out, name, size, &(first + step * at).into())?;
            }
        } else {
            let (first, step) = first.as_f64().zip(step.as_f64()).ok_or_else(wrong)?;
            for at in 0..count {
                append(out, name, size, &(first + step * at as f64).into())?;
            }
        }
        return Ok(());
    }
    if let Some(again) = item.as_object() {
        let (times, of) = again.get("times").and_then(Value::as_u64).zip(again.get("of").and_then(Value::as_array)).ok_or_else(wrong)?;
        for item in (0..times).flat_map(|_| of) {
            append(out, name, size, item)?;
        }
        return Ok(());
    }
    let bits = item.as_str().and_then(|t| t.strip_prefix("0x"));
    let word = match (bits, name) {
        (Some(bits), _) => u64::from_str_radix(bits, 16).map_err(|_| wrong())?,
        (None, "f16" | "f32") => {
            let v = match item.as_str() {
                Some("nan") => f32::NAN,
                Some("inf") => f32::INFINITY,
                Some("-inf") => f32::NEG_INFINITY,
                _ => item.as_f64().ok_or_else(wrong)? as f32,
            };
            if name == "f16" { half_bits(v).into() } else { v.to_bits().into() }
        }
        _ => item.as_u64().or_else(|| item.as_i64().map(|v| v as u64)).ok_or_else(wrong)?,
    };
    out.extend(&word.to_le_bytes()[..size]);
    Ok(())
}

fn bytes_of(resource: &Value) -> Result<Vec<u8>, String> {
    if let Some(n) = resource.get("zeros").and_then(Value::as_u64) {
        return Ok(vec![0; n as usize]);
    }
    if let Some(text) = resource.get("bytes_b64").and_then(Value::as_str) {
        return base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| e.to_string());
    }
    let mut out = Vec::new();
    for (name, size) in TYPES {
        if let Some(values) = resource.get(name).and_then(Value::as_array) {
            for v in values {
                append(&mut out, name, size, v)?;
            }
        }
    }
    Ok(out)
}

fn triple(v: &Value) -> [u32; 3] {
    let mut out = [1u32; 3];
    for (to, from) in out.iter_mut().zip(v.as_array().into_iter().flatten()) {
        *to = from.as_u64().unwrap_or(1) as u32;
    }
    out
}

pub fn parse_row(line: &str, fixtures: &Path, scratch: &Path) -> Result<Row, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let fixture = text("fixture");
    // A name with a directory is relative to fixtures/public, one without to fixtures/public/engine.
    let base = if fixture.contains('/') { fixtures.parent().unwrap_or(fixtures) } else { fixtures };
    let mut source = base.join(format!("{fixture}.air.ll"));
    if !source.exists() {
        source = base.join(format!("{fixture}.ll"));
    }
    let bitcode: PathBuf = scratch.join(format!("{}.bc", fixture.replace('/', "_")));
    if !bitcode.exists() {
        let llvm_as = std::env::var("LLVM_AS").unwrap_or_else(|_| "llvm-as".into());
        let out = Command::new(llvm_as).arg(&source).arg("-o").arg(&bitcode).output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("llvm-as: {}", String::from_utf8_lossy(&out.stderr)));
        }
    }
    let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut buffers = Vec::new();
    for b in list("buffers") {
        let bytes = bytes_of(&b)?;
        let answer = b.get("answer").map(|a| match a.as_array().map(Vec::as_slice) {
            Some([at, n]) => (at.as_u64().unwrap_or(0) as usize, n.as_u64().unwrap_or(0) as usize),
            _ => (0, bytes.len()),
        });
        let offset = b["offset"].as_u64().unwrap_or(0);
        buffers.push(Buf { index: b["binding"].as_u64().ok_or("a buffer without a binding")? as u32, bytes, answer, offset });
    }
    let mut constants = Vec::new();
    let mut constant_types = Vec::new();
    for c in list("function_constants") {
        // MTLDataType of the scalar or vector the row names
        constant_types.push(TYPES.iter().find_map(|&(name, _)| {
            let n = c.get(name)?.as_array()?.len() as u32;
            let base = match name { "f32" => 3, "f16" => 16, "i32" => 29, "u32" => 33, "i16" => 37, "u16" => 41, "i8" => 45, "u8" => return Some(53), /* the rows write a bool constant as a byte */ _ => return None };
            Some(base + n.clamp(1, 4) - 1)
        }).unwrap_or(0));
        constants.push((c["index"].as_u64().ok_or("a constant without an index")? as u32, bytes_of(&c)?));
    }
    let tg = list("threadgroup_memory").iter().map(|t| (t["binding"].as_u64().unwrap_or(0) as u32, t["length"].as_u64().unwrap_or(0) as u32)).collect();
    let gpu_blocked = ["textures", "samplers", "argument_buffer_textures", "argument_buffer_buffers", "argument_buffer_samplers", "imageblock", "kernel_stage_inputs", "stage_in_region"]
        .into_iter()
        .find(|k| v.get(k).is_some());
    Ok(Row {
        case: text("case"),
        name: text("row"),
        entry: text("entry"),
        air: std::fs::read(&bitcode).map_err(|e| e.to_string())?,
        grid: triple(&v["grid"]),
        threads: triple(&v["threads"]),
        buffers,
        constants,
        constant_types,
        tg,
        gpu_blocked,
    })
}

/// The bytes Metal answered for a row: the `answer` node under the row's node of the recording.
fn expected(conf: &Path, case: &str, row: &str) -> Option<Vec<u8>> {
    let text = std::fs::read_to_string(conf.join("recordings").join(format!("{case}.json"))).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let root = &v["answers"][0]["outcomes"][0]["transcript"]["root"];
    let child = |n: &'_ Value, name: &str| n["children"].as_array().and_then(|c| c.iter().find(|x| x["name"] == name)).cloned();
    // one node per answered output, in the row's order: "answer", "answer 2", ...
    let row = child(root, row)?;
    let mut out = Vec::new();
    for node in row["children"].as_array()?.iter().filter(|n| n["name"].as_str().is_some_and(|s| s.starts_with("answer"))) {
        out.extend(base64::engine::general_purpose::STANDARD.decode(node["observed"]["value"]["bytes"].as_str()?).ok()?);
    }
    (!out.is_empty()).then_some(out)
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\t', '\r'], " ").chars().take(300).collect()
}

/// Child mode: one row, one library. Prints "OUTCOME\tdetail\ttranslate-ms".
fn run_one(which: &str, lib: &str, line: &str, conf: &Path, fixtures: &Path, scratch: &Path) -> (String, String, f64) {
    let mut row = match parse_row(line, fixtures, scratch) {
        Ok(r) => r,
        Err(e) => return ("TOOL".into(), e, 0.0),
    };
    let ran = if which == "old" { abi1::run(lib, &mut row) } else { abi2::run(lib, &mut row) };
    let ms = ran.translate.as_secs_f64() * 1e3;
    match ran.result {
        Err(gpu::Stop::Refused(e)) => ("REFUSED".into(), e, ms),
        Err(gpu::Stop::Vulkan(e)) => ("VULKAN".into(), e, ms),
        Err(gpu::Stop::NotRun(e)) => ("TRANSLATES".into(), e, ms),
        Ok(()) => {
            let mut got = Vec::new();
            for b in &row.buffers {
                if let Some((at, n)) = b.answer {
                    got.extend_from_slice(&b.bytes[at..at + n]);
                }
            }
            match expected(conf, &row.case, &row.name) {
                None => ("NOANSWER".into(), "no recorded answer".into(), ms),
                Some(want) if want == got => ("PASS".into(), String::new(), ms),
                Some(want) => {
                    let differing = want.iter().zip(&got).filter(|(a, b)| a != b).count();
                    let first = want.iter().zip(&got).position(|(a, b)| a != b);
                    ("WRONG".into(), {
                        let at = first.unwrap_or(0) / 16 * 16;
                        let line = |b: &[u8]| b[at.min(b.len())..(at + 16).min(b.len())].iter().map(|v| format!("{v:02x}")).collect::<String>();
                        format!("{differing} of {} bytes differ, first at {first:?}, lengths {}/{}, at {at} {} not {}", want.len(), got.len(), want.len(), line(&got), line(&want))
                    }, ms)
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 7 && args[1] == "--old" {
        // --old lib stage file.bc entry out.spv: one translation by the ABI 1 library, for timing
        let air = std::fs::read(&args[4]).expect("bitcode");
        match abi1::translate(&args[2], args[3].parse().expect("stage"), &air, &args[5]) {
            Ok((words, took)) => {
                std::fs::write(&args[6], words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).expect("out");
                println!("@@OK\t\t{:.1}", took.as_secs_f64() * 1e3);
            }
            Err(e) => println!("@@FAIL\t{}\t0", one_line(&e)),
        }
        return;
    }
    if args.len() == 8 && args[1] == "--one" {
        // --one which lib conf fixtures scratch line-number
        let conf = Path::new(&args[4]);
        let lines = std::fs::read_to_string(conf.join("fixture-kernels.jsonl")).expect("fixture-kernels.jsonl");
        let line = lines.lines().nth(args[7].parse().expect("line")).expect("line");
        let (outcome, detail, ms) = run_one(&args[2], &args[3], line, conf, Path::new(&args[5]), Path::new(&args[6]));
        println!("@@{outcome}\t{}\t{ms:.1}", one_line(&detail));
        return;
    }
    if args.len() != 6 {
        eprintln!("usage: m2v_compare CONF FIXTURES OLD.dylib NEW.dylib OUT.tsv");
        std::process::exit(2);
    }
    let conf = Path::new(&args[1]);
    let scratch = std::env::temp_dir().join("m2v_compare");
    std::fs::create_dir_all(&scratch).expect("scratch");
    let lines = std::fs::read_to_string(conf.join("fixture-kernels.jsonl")).expect("fixture-kernels.jsonl");
    let mut out = std::fs::File::create(&args[5]).expect("OUT");
    let me = std::env::current_exe().expect("self");
    for (n, line) in lines.lines().enumerate() {
        let v: Value = serde_json::from_str(line).expect("row");
        for (which, lib) in [("old", &args[3]), ("new", &args[4])] {
            let log = scratch.join("child.out");
            let mut child = Command::new(&me)
                .args(["--one", which, lib, &args[1], &args[2]])
                .arg(&scratch)
                .arg(n.to_string())
                .stdout(std::fs::File::create(&log).expect("log"))
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn");
            let start = Instant::now();
            let ended = loop {
                if let Some(status) = child.try_wait().expect("wait") {
                    break format!("{status}");
                }
                if start.elapsed() > Duration::from_secs(60) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break "over 60 s".into();
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let result = text.lines().rev().find_map(|l| l.strip_prefix("@@")).map(str::to_string).unwrap_or_else(|| format!("CRASH\t{ended}\t0"));
            writeln!(out, "{}\t{}\t{which}\t{result}", v["case"].as_str().unwrap_or(""), v["row"].as_str().unwrap_or("")).expect("write");
        }
    }
}
