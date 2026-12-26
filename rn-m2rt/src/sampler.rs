// SPDX-License-Identifier: LGPL-3.0-or-later
//! Sampler states. Their indices are of the same pool as the constexpr samplers of the pipelines.

use std::ptr::null_mut;

use metal2vulkan::metal::{CompareFunction, SamplerAddressMode, SamplerBorderColor, SamplerMinMagFilter, SamplerMipFilter, SamplerReductionMode};
use metal2vulkan_runtime as rt;

use crate::{call, give, take, Device, Index};

pub struct Sampler {
    pub(crate) state: rt::SamplerState,
    _index: Index,
}

/// MTLSamplerDescriptor's fields, its enums by value.
#[repr(C)]
pub struct Descriptor {
    min_filter: u32,
    mag_filter: u32,
    mip_filter: u32,
    s_address_mode: u32,
    t_address_mode: u32,
    r_address_mode: u32,
    border_color: u32,
    normalized_coordinates: u32,
    lod_average: u32,
    max_anisotropy: u32,
    compare_function: u32,
    reduction_mode: u32,
    lod_min_clamp: f32,
    lod_max_clamp: f32,
    lod_bias: f32,
}

impl Descriptor {
    fn to_rt(&self) -> Result<rt::SamplerDescriptor, String> {
        macro_rules! of {
            ($ty:ty, $v:expr) => {
                <$ty>::try_from($v).map_err(|e| e.to_string())?
            };
        }
        let mut s = rt::SamplerDescriptor::new();
        s.min_filter = of!(SamplerMinMagFilter, self.min_filter);
        s.mag_filter = of!(SamplerMinMagFilter, self.mag_filter);
        s.mip_filter = of!(SamplerMipFilter, self.mip_filter);
        s.s_address_mode = of!(SamplerAddressMode, self.s_address_mode);
        s.t_address_mode = of!(SamplerAddressMode, self.t_address_mode);
        s.r_address_mode = of!(SamplerAddressMode, self.r_address_mode);
        s.border_color = of!(SamplerBorderColor, self.border_color);
        s.normalized_coordinates = self.normalized_coordinates != 0;
        s.lod_average = self.lod_average != 0;
        s.max_anisotropy = self.max_anisotropy;
        s.compare_function = of!(CompareFunction, self.compare_function);
        s.reduction_mode = of!(SamplerReductionMode, self.reduction_mode);
        s.lod_min_clamp = self.lod_min_clamp;
        s.lod_max_clamp = self.lod_max_clamp;
        s.lod_bias = self.lod_bias;
        Ok(s)
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_sampler_new(d: *mut Device, descriptor: *const Descriptor) -> *mut Sampler {
    call(null_mut(), || {
        let (d, descriptor) = (&*d, (*descriptor).to_rt()?);
        let index = d.samplers.take()?;
        let state = d.device.new_sampler_state(&descriptor, index.0).map_err(|e| e.to_string())?;
        Ok(give(Sampler { state, _index: index }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_sampler_free(s: *mut Sampler) {
    take(s)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_sampler_gpu_resource_id(s: *const Sampler) -> u64 {
    (*s).state.gpu_resource_id().to_bits()
}
