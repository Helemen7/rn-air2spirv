//! Argument offsets come from the translator's public ABI for both descriptor and AIR layouts.
use super::*;
use metal2vulkan::bind::{
    ArgumentBufferLayout as Layout, ArgumentDescriptor, ArgumentMember, ArgumentType as Kind,
};
use std::ptr::null_mut;

#[repr(C)]
pub struct Arg {
    ty: u32,
    index: u32,
    count: u32,
    alignment: u32,
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_desc(args: *const Arg, n: usize) -> *mut Layout {
    if args.is_null() || n == 0 || n > isize::MAX as usize / std::mem::size_of::<Arg>() {
        return null_mut();
    }
    let mut desc = Vec::new();
    for a in std::slice::from_raw_parts(args, n) {
        let Ok(ty) = DataType::try_from(a.ty) else {
            return null_mut();
        };
        let mut d = ArgumentDescriptor::new(ty, a.index);
        d.array_length = a.count;
        d.constant_block_alignment = a.alignment;
        desc.push(d);
    }
    Layout::from_descriptors(&desc).map_or(null_mut(), |v| Box::into_raw(Box::new(v)))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_function(f: *const Function, i: u64) -> *mut Layout {
    let result = (|| {
        let f = f.as_ref()?.linked().ok()?;
        f.function
            .argument_buffer_layout(
                i.try_into().ok()?,
                &f.constants,
                &metal2vulkan::Budget::standard(),
            )
            .ok()
    })();
    result.map_or(null_mut(), |v| Box::into_raw(Box::new(v)))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_length(l: *const Layout) -> u64 {
    l.as_ref().map_or(0, |v| v.encoded_length)
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_alignment(l: *const Layout) -> u64 {
    l.as_ref().map_or(0, |v| v.alignment)
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_free(l: *mut Layout) {
    if !l.is_null() {
        drop(Box::from_raw(l))
    }
}

fn place(l: &Layout, i: u64) -> Option<(&ArgumentMember, u64)> {
    // Metal resolves overlapping IDs to the last descriptor.
    for m in l.members.iter().rev() {
        let Some(rel) = i.checked_sub(u64::from(m.id)) else {
            continue;
        };
        let span = u64::from(m.ids_per_element.max(1));
        let element = rel.checked_div(span)?;
        if element >= u64::from(m.count) {
            continue;
        }
        let offset = m.offset.checked_add(m.stride.checked_mul(element)?)?;
        if m.ty == Kind::Struct {
            let Some((field, delta)) = place(m.layout.as_deref()?, rel % span) else {
                continue;
            };
            return Some((field, offset.checked_add(delta)?));
        }
        return Some((m, offset));
    }
    None
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_child(l: *const Layout, i: u64) -> *mut Layout {
    let Some((m, _)) = l.as_ref().and_then(|l| place(l, i)) else {
        return null_mut();
    };
    if m.ty != Kind::Buffer {
        return null_mut();
    }
    m.layout
        .as_deref()
        .map_or(null_mut(), |l| Box::into_raw(Box::new(l.clone())))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_layout_offset(l: *const Layout, i: u64, kind: u32) -> u64 {
    let Some(l) = l.as_ref() else { return u64::MAX };
    let Some((m, off)) = place(l, i) else {
        return u64::MAX;
    };
    let ty = match m.ty {
        Kind::Constant => 0,
        Kind::Buffer => 1,
        Kind::Texture => 2,
        Kind::Sampler => 3,
        Kind::IndirectCommandBuffer => 4,
        Kind::VisibleFunctionTable => 5,
        _ => return u64::MAX,
    };
    if ty != kind
        || (ty != 0 && m.size != 8)
        || off
            .checked_add(m.size)
            .is_none_or(|end| end > l.encoded_length)
    {
        return u64::MAX;
    }
    off
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn later_argument_overrides_an_array_element() {
        let args = [
            Arg {
                ty: DataType::Texture as u32,
                index: 3,
                count: 2,
                alignment: 0,
            },
            Arg {
                ty: DataType::Pointer as u32,
                index: 4,
                count: 1,
                alignment: 0,
            },
        ];
        unsafe {
            let layout = rn_m2v_layout_desc(args.as_ptr(), args.len());
            assert_eq!(rn_m2v_layout_offset(layout, 3, 2), 0);
            assert_eq!(rn_m2v_layout_offset(layout, 4, 1), 16);
            assert_eq!(rn_m2v_layout_offset(layout, 4, 2), u64::MAX);
            rn_m2v_layout_free(layout);
        }
    }
    #[test]
    fn sparse_ids_type_checks_and_array_stride() {
        let args = [
            Arg {
                ty: DataType::UInt as u32,
                index: 2,
                count: 1,
                alignment: 0,
            },
            Arg {
                ty: DataType::Texture as u32,
                index: 6,
                count: 2,
                alignment: 0,
            },
        ];
        unsafe {
            let layout = rn_m2v_layout_desc(args.as_ptr(), args.len());
            assert!(!layout.is_null());
            assert_eq!(rn_m2v_layout_length(layout), 24);
            for (idx, ty, off) in [
                (2, 0, 0),
                (6, 2, 8),
                (7, 2, 16),
                (5, 2, u64::MAX),
                (6, 0, u64::MAX),
                (8, 2, u64::MAX),
                (u64::MAX, 2, u64::MAX),
            ] {
                assert_eq!(rn_m2v_layout_offset(layout, idx, ty), off);
            }
            rn_m2v_layout_free(layout);
        }
    }
}
