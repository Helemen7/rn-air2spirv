//! Translating one entry of a bare AIR module, without a library: [`DeviceProfile::compile_entry`]
//! and the queries beside it.
//!
//! A tool that holds bitcode and an entry name (the CLI, a census or regression harness, a
//! refusal triage, a cache warmer) compiles here exactly as [`Device::compile_function`] compiles
//! a library's function: the same decode, specialization, lowering, size cap and
//! `catch_unwind`. A translation depends on the profile alone, so these are the profile's.
//!
//! [`Device::compile_function`]: crate::device::Device::compile_function

use std::collections::{BTreeMap, BTreeSet};

use crate::air::Entry;
use crate::budget::{Budget, Meter, SPIRV_WORDS};
use crate::cache::VariantKey;
use crate::device::DeviceProfile;
use crate::error::{DescriptorError, Error};
use crate::library::{CompiledFunction, DynamicLibrary, FunctionConstantValues};
use crate::pipeline::artifact::StrategyUse;
use crate::pipeline::compile::api::CompileReport;
use crate::pipeline::compile::{
    census, compile_one, guarded, lower_inputs, ordered_entry, plan_one, specialize_one,
    EntryRef, FragmentPass, InputsFrom, LinkedSource, RawIndices, Request,
    NO_PRIMITIVE_VARYINGS, NO_WIDENED_VARYINGS,
};
use crate::pipeline::descriptor::VertexDescriptor;
use crate::pipeline::layout::PipelineLayout;
use crate::pipeline::link::{link, LinkInputs};
use crate::pipeline::lower_inputs::LoweringInputs;
use crate::pipeline::relocate::relocate;
use crate::pipeline::stage_io::IoRole;
use crate::pipeline::sym::{SpecKey, Stage, VaryingKey};

/// One entry of a bare AIR module (a bitcode wrapper or a raw module), with the function constants
/// and linked functions it compiles with: what [`DeviceProfile::compile_entry`] takes where
/// [`Device::compile_function`](crate::device::Device::compile_function) takes a
/// `FunctionDescriptor`.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct EntryDescriptor<'a> {
    /// The module: a bitcode wrapper (`0x0b17c0de`) or raw bitcode.
    pub bitcode: &'a [u8],
    /// Which of the module's entries.
    pub entry: EntryRef<'a>,
    /// `MTLFunctionConstantValues`: a value for a constant the module does not declare is
    /// ignored, as Metal ignores it.
    pub constants: FunctionConstantValues,
    /// `MTLLinkedFunctions.functions`: the functions that resolve the entry's visible-function
    /// references.
    pub linked: Vec<LinkedSource<'a>>,
    /// The dynamic libraries this entry searches, in pipeline link order.
    pub dynamic_libraries: &'a [DynamicLibrary],
}

impl<'a> EntryDescriptor<'a> {
    /// Entry `entry` of `bitcode`, with no constant values and no linked functions.
    pub fn new(bitcode: &'a [u8], entry: EntryRef<'a>) -> EntryDescriptor<'a> {
        EntryDescriptor {
            bitcode,
            entry,
            constants: FunctionConstantValues::defaults(),
            linked: Vec::new(),
            dynamic_libraries: &[],
        }
    }

    /// The compile request of the entry under `inputs`. A bare module has no library to state
    /// its AIR hash, so the request hashes it here, as the compile did before.
    fn request(&self, inputs: InputsFrom<'a>) -> Request<'_> {
        Request {
            bitcode: self.bitcode,
            air_hash: crate::air::container::sha256(self.bitcode),
            entry: self.entry,
            container: None,
            consts: &self.constants,
            linked: &self.linked,
            dynamic: super::DynamicOrder {
                libraries: self.dynamic_libraries.iter().collect(),
                unloaded: self.dynamic_libraries.iter().flat_map(|library| library.library().dependencies())
                    .find(|name| !self.dynamic_libraries.iter().any(|library| library.install_name() == *name)),
            },
            inputs,
            shared: super::Shared::Nothing,
        }
    }
}

/// A function linked alone ([`DeviceProfile::link_standalone`]): what a validator, a SPIR-V
/// compiler or a disassembler reads.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandaloneModule {
    /// The relocated module: every link-assigned literal numbered as link numbers it for the
    /// function alone.
    pub words: Vec<u32>,
    /// The layout link gave the function alone.
    pub layout: PipelineLayout,
    /// The `SpecId` assigned to each specialization key the module declares.
    pub spec_ids: BTreeMap<SpecKey, u32>,
}

/// A vertex and fragment pair linked together ([`DeviceProfile::link_render_pair`]): each stage
/// keeps its own standalone descriptor layout (for stage-local descriptor sets), while both stages
/// share the exact cross-stage varying `Location` assignment and vertex attributes sit at their
/// Metal `[[attribute(n)]]` indices.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedRenderPair {
    pub vertex: StandaloneModule,
    pub fragment: StandaloneModule,
}

/// What a compile would do before emitting ([`DeviceProfile::plan_entry`]): the plan reported,
/// not handed out.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryPlan {
    /// The stage the entry compiles as.
    pub stage: Stage,
    /// Each lowering strategy the plan selected: its uses, and the words it is estimated to emit.
    pub strategies: BTreeMap<String, StrategyUse>,
    /// The size check's estimate of the module's words: a compile refuses above
    /// `budget::SPIRV_WORDS` before it emits.
    pub estimated_words: u64,
}

impl DeviceProfile {
    /// Compile entry `d` under `inputs` for this profile, and what the compile cost against
    /// `budget`, whether it compiled or not: `Device::compile_function_with_report` of a bare
    /// module's entry. The result is as cacheable, and a pipeline takes it as
    /// `StageSource::Compiled`.
    pub fn compile_entry(
        &self,
        d: &EntryDescriptor<'_>,
        inputs: &LoweringInputs,
        budget: &Budget,
    ) -> (Result<CompiledFunction, Error>, CompileReport) {
        let mut m = Meter::new(budget);
        let compiled = guarded(|| {
            compile_one(
                &d.request(InputsFrom::Given(inputs)),
                self,
                &mut m,
                SPIRV_WORDS,
            )
            .map(CompiledFunction::new)
        });
        (compiled, CompileReport::of(&m))
    }

    /// `f` linked alone and relocated: a kernel's module is its compute pipeline's; a vertex or
    /// fragment function's is a valid module with no partner stage, though no Vulkan pipeline on
    /// its own. A function compiled for another profile is
    /// `InvalidDescriptor(ForeignCompiledFunction)`.
    pub fn link_standalone(&self, f: &CompiledFunction) -> Result<StandaloneModule, Error> {
        let artifact = f.artifact();
        if artifact.profile != self.fingerprint() {
            return Err(Error::InvalidDescriptor(
                DescriptorError::ForeignCompiledFunction,
            ));
        }
        guarded(|| {
            let linked = link(&[artifact], &LinkInputs::standalone(), self)?;
            let words = relocate(artifact, &linked.table)?;
            Ok(StandaloneModule {
                words,
                layout: linked.layout,
                spec_ids: linked.table.spec,
            })
        })
    }

    /// Like [`link_standalone`](Self::link_standalone), but keeps each vertex `[[attribute(n)]]`
    /// input at SPIR-V `Location = n` (Metal attribute index) rather than renumbering attributes
    /// densely, for consumers whose fixed-function vertex descriptors map attribute index `n`
    /// directly to Vulkan location `n`.
    pub fn link_standalone_direct(&self, f: &CompiledFunction) -> Result<StandaloneModule, Error> {
        let artifact = f.artifact();
        if artifact.profile != self.fingerprint() {
            return Err(Error::InvalidDescriptor(
                DescriptorError::ForeignCompiledFunction,
            ));
        }
        guarded(|| {
            let mut linked = link(&[artifact], &LinkInputs::standalone(), self)?;
            if artifact.interface.stage == Stage::Vertex {
                for v in &artifact.interface.io.inputs {
                    if let IoRole::Attribute { index, .. } = v.role {
                        linked.table.locations.insert(v.key.clone(), (index, 0));
                    }
                }
            }
            let words = relocate(artifact, &linked.table)?;
            Ok(StandaloneModule {
                words,
                layout: linked.layout,
                spec_ids: linked.table.spec,
            })
        })
    }

    /// Link a vertex and fragment function together so their cross-stage varyings match by exact
    /// `VaryingKey` while each stage keeps its own descriptor layout and vertex `[[attribute(n)]]`
    /// inputs keep `Location = n`.
    pub fn link_render_pair(
        &self,
        vertex: &CompiledFunction,
        fragment: &CompiledFunction,
    ) -> Result<LinkedRenderPair, Error> {
        let va = vertex.artifact();
        let fa = fragment.artifact();
        if va.profile != self.fingerprint() || fa.profile != self.fingerprint() {
            return Err(Error::InvalidDescriptor(
                DescriptorError::ForeignCompiledFunction,
            ));
        }
        guarded(|| {
            let mut v_linked = link(&[va], &LinkInputs::standalone(), self)?;
            let mut f_linked = link(&[fa], &LinkInputs::standalone(), self)?;
            let mut shared_locs = crate::pipeline::link::varyings::assign(&[va, fa], self)?;
            for v in &va.interface.io.inputs {
                if let IoRole::Attribute { index, .. } = v.role {
                    shared_locs.insert(v.key.clone(), (index, 0));
                }
            }
            v_linked.table.locations = shared_locs.clone();
            f_linked.table.locations = shared_locs;
            let v_words = relocate(va, &v_linked.table)?;
            let f_words = relocate(fa, &f_linked.table)?;
            Ok(LinkedRenderPair {
                vertex: StandaloneModule {
                    words: v_words,
                    layout: v_linked.layout,
                    spec_ids: v_linked.table.spec,
                },
                fragment: StandaloneModule {
                    words: f_words,
                    layout: f_linked.layout,
                    spec_ids: f_linked.table.spec,
                },
            })
        })
    }

    /// The lowering inputs a render pipeline's vertex stage compiles vertex function `d` under
    /// with vertex descriptor `vertex`, the empty variant and Metal's default call depth: the
    /// vertex-fetch projection over the attributes the specialized entry reads, or a
    /// post-tessellation function's patch fetches. It decodes and specializes the entry, and lowers
    /// nothing.
    pub fn vertex_entry_inputs(
        &self,
        d: &EntryDescriptor<'_>,
        vertex: Option<&VertexDescriptor>,
        budget: &Budget,
    ) -> Result<LoweringInputs, Error> {
        let mut m = Meter::new(budget);
        let variant = VariantKey::new();
        guarded(|| {
            let r = d.request(InputsFrom::Vertex(
                vertex,
                &variant,
                1,
                false,
                None,
                &NO_WIDENED_VARYINGS,
            ));
            let spec = specialize_one(&r, &mut m)?.spec;
            lower_inputs(&spec, r.inputs, self, &mut m)
        })
    }

    /// The lowering inputs a render pipeline's fragment stage compiles fragment function `d`
    /// under with render pass `pass`, with no vertex stage's outputs named: the stage compiled
    /// on its own for such a pipeline, as `Device::compile_function` of a fragment function
    /// compiles it. The cross-stage sets are empty — no raw index the vertex stage writes is
    /// claimed, no varying is known written, dropped or uniform — so the inputs that depend on
    /// them stay at their conservative forms; the pipeline's own state (attachments, blending,
    /// sample count, framebuffer fetch) is `pass`'s.
    pub fn fragment_entry_inputs(
        &self,
        d: &EntryDescriptor<'_>,
        pass: &FragmentPass<'_>,
        budget: &Budget,
    ) -> Result<LoweringInputs, Error> {
        let mut m = Meter::new(budget);
        let variant = VariantKey::new();
        let uniform = BTreeSet::new();
        guarded(|| {
            let r = d.request(InputsFrom::Fragment(
                *pass,
                &variant,
                RawIndices::default(),
                &NO_PRIMITIVE_VARYINGS,
                None,
                &uniform,
            ));
            let spec = specialize_one(&r, &mut m)?.spec;
            lower_inputs(&spec, r.inputs, self, &mut m)
        })
    }

    /// The lowering inputs a fragment function `d` compiles under when paired with compiled
    /// vertex function `vertex` (and optional render pass `pass`): populates `absent_varyings`
    /// (fragment inputs not written by `vertex`), `uniform_varyings`, and `raw_indices` so
    /// [`link_render_pair`](Self::link_render_pair) always agrees across both stages.
    pub fn fragment_entry_inputs_for_vertex(
        &self,
        d: &EntryDescriptor<'_>,
        vertex: &CompiledFunction,
        pass: Option<&FragmentPass<'_>>,
        budget: &Budget,
    ) -> Result<LoweringInputs, Error> {
        let va = vertex.artifact();
        let written: BTreeSet<VaryingKey> = va
            .interface
            .io
            .outputs
            .iter()
            .filter(|o| matches!(o.role, IoRole::Varying { .. }))
            .map(|o| o.key.clone())
            .collect();
        let uniform: BTreeSet<VaryingKey> =
            va.interface.io.uniform_outputs.iter().cloned().collect();
        let writes = |role: IoRole| va.interface.io.outputs.iter().any(|o| o.role == role);
        let raw_indices = RawIndices {
            viewport: writes(IoRole::ViewportIndex),
            layer: writes(IoRole::RenderTargetArrayIndex),
            primitive_id: writes(IoRole::PrimitiveId),
        };
        if let Some(p) = pass {
            let mut m = Meter::new(budget);
            let variant = VariantKey::new();
            return guarded(|| {
                let r = d.request(InputsFrom::Fragment(
                    *p,
                    &variant,
                    raw_indices,
                    &NO_PRIMITIVE_VARYINGS,
                    Some(&written),
                    &uniform,
                ));
                let spec = specialize_one(&r, &mut m)?.spec;
                lower_inputs(&spec, r.inputs, self, &mut m)
            });
        }
        // Without a render-pass descriptor, keep every color output (no attachment culling) and
        // populate only the cross-stage inputs derived from `vertex`.
        let mut m = Meter::new(budget);
        guarded(|| {
            let mut out = LoweringInputs::new();
            let r = d.request(InputsFrom::Given(&out));
            let spec = specialize_one(&r, &mut m)?.spec;
            for p in &spec.ep.params {
                if let crate::air::abi::ParamRole::FragmentInput(v) = &p.role {
                    let vk = VaryingKey(crate::pipeline::sym::AirUserKey(v.key.0.clone()));
                    if !written.contains(&vk) {
                        out.absent_varyings.insert(vk);
                    } else if !matches!(v.interpolation, crate::air::abi::Interpolation::Flat)
                        && uniform.contains(&vk)
                    {
                        out.uniform_varyings.insert(vk);
                    }
                }
            }
            out.viewport_index_varying = raw_indices.viewport;
            out.render_target_array_index_varying = raw_indices.layer;
            out.primitive_id_varying = raw_indices.primitive_id;
            Ok(out)
        })
    }

    /// Compile fragment function `d` paired with compiled vertex function `vertex` in a single
    /// decode+specialize+lower pass (avoiding the double decode of computing inputs separately).
    pub fn compile_fragment_for_vertex(
        &self,
        d: &EntryDescriptor<'_>,
        vertex: &CompiledFunction,
        pass: Option<&FragmentPass<'_>>,
        direct_storage_buffers: bool,
        budget: &Budget,
    ) -> (Result<CompiledFunction, Error>, CompileReport) {
        let va = vertex.artifact();
        let written: BTreeSet<VaryingKey> = va
            .interface
            .io
            .outputs
            .iter()
            .filter(|o| matches!(o.role, IoRole::Varying { .. }))
            .map(|o| o.key.clone())
            .collect();
        let uniform: BTreeSet<VaryingKey> =
            va.interface.io.uniform_outputs.iter().cloned().collect();
        let writes = |role: IoRole| va.interface.io.outputs.iter().any(|o| o.role == role);
        let raw_indices = RawIndices {
            viewport: writes(IoRole::ViewportIndex),
            layer: writes(IoRole::RenderTargetArrayIndex),
            primitive_id: writes(IoRole::PrimitiveId),
        };
        let mut m = Meter::new(budget);
        let compiled = guarded(|| {
            if let Some(p) = pass {
                let variant = VariantKey::new();
                let r = d.request(InputsFrom::Fragment(
                    *p,
                    &variant,
                    raw_indices,
                    &NO_PRIMITIVE_VARYINGS,
                    Some(&written),
                    &uniform,
                ));
                let spec = specialize_one(&r, &mut m)?.spec;
                let mut inputs = lower_inputs(&spec, r.inputs, self, &mut m)?;
                inputs.direct_storage_buffers = direct_storage_buffers;
                compile_one(&d.request(InputsFrom::Given(&inputs)), self, &mut m, SPIRV_WORDS)
                    .map(CompiledFunction::new)
            } else {
                let r = d.request(InputsFrom::FragmentForVertex {
                    raw: raw_indices,
                    written: &written,
                    uniform: &uniform,
                    direct_storage_buffers,
                });
                compile_one(&r, self, &mut m, SPIRV_WORDS).map(CompiledFunction::new)
            }
        });
        (compiled, CompileReport::of(&m))
    }

    /// Everything [`DeviceProfile::compile_entry`] does before emission (decode, specialize,
    /// analyze, select), and what it cost against `budget`: its first plan, which a kernel whose
    /// emitted module passes a bound its driver compiles within replaces
    /// (`DriverWorkaround::SerializedStageWrapsLargeModules`,
    /// `DriverWorkaround::CompilerMemoryGrowsWithStageSize`).
    pub fn plan_entry(
        &self,
        d: &EntryDescriptor<'_>,
        inputs: &LoweringInputs,
        budget: &Budget,
    ) -> (Result<EntryPlan, Error>, CompileReport) {
        let mut m = Meter::new(budget);
        let planned = guarded(|| {
            let r = d.request(InputsFrom::Given(inputs));
            let widest = crate::lower::simd::WidestPin::Weighed;
            plan_one(&r, self, widest, &mut m).map(|planned| EntryPlan {
                stage: planned.plan.stage,
                strategies: census(&planned.plan).entries,
                estimated_words: planned.plan.estimate.words,
            })
        });
        (planned, CompileReport::of(&m))
    }

    /// Entry `d` as this profile's compile under `inputs` specializes it: its constants, its
    /// linked functions, and the order Apple's simdgroup lockstep gives its threadgroup
    /// accesses, made explicit for this profile. It is the compile's own entry, built by the same
    /// code, so a refusal's location (function, block, instruction) names an instruction of it.
    pub fn specialized_entry(
        &self,
        d: &EntryDescriptor<'_>,
        inputs: &LoweringInputs,
        budget: &Budget,
    ) -> Result<Entry, Error> {
        let mut m = Meter::new(budget);
        guarded(|| {
            ordered_entry(&d.request(InputsFrom::Given(inputs)), self, &mut m)
                .map(|specialized| specialized.spec)
        })
    }
}
