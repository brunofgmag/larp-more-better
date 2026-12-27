use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Once, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use super::{INPUT_REST, M4, Pooled, View, mul, single, take_pooled};
use crate::host::{self, transition};

const SOURCE: &str = include_str!("guides.hlsl");
const PASSES: [PCSTR; 8] =
    [s!("light"), s!("find"), s!("settle"), s!("column"), s!("row"), s!("weigh"), s!("choose"), s!("main")];
const TURNS: u32 = 8;
const PAIRS: usize = 12;
const READS: u32 = 11;
const WRITES: u32 = 3;
const VIEWS: u32 = READS + WRITES;
const TILE: u32 = 8;
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
const DEPTH: DXGI_FORMAT = DXGI_FORMAT_R32_FLOAT;
const LIGHT: DXGI_FORMAT = DXGI_FORMAT_R16_FLOAT;
const TILES: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

#[repr(C)]
struct Constants {
    clip_to_near: [[f32; 4]; 4],
    near_to_before: [[f32; 4]; 4],
    part: [f32; 4],
    size: [u32; 2],
    to_pixels: [f32; 2],
    inverted: u32,
    remembered: u32,
}

const WORDS: u32 = (size_of::<Constants>() / 4) as u32;

type Target<'a> = Option<(&'a ID3D12Resource, DXGI_FORMAT)>;

fn wanted() -> bool {
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| !std::env::var("LARP_FG_GUIDES").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

fn depth_view(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => Some(DXGI_FORMAT_R32_FLOAT),
        DXGI_FORMAT_R32G8X24_TYPELESS => Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM => Some(DXGI_FORMAT_R16_UNORM),
        _ => None,
    }
}

fn vectors_view(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => Some(DXGI_FORMAT_R16G16_FLOAT),
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => Some(DXGI_FORMAT_R32G32_FLOAT),
        _ => None,
    }
}

fn clip_to_near(view: &View) -> M4 {
    let mut turned = view.to_world;
    turned[3] = [0.0, 0.0, 0.0, 1.0];
    mul(&view.from_clip, &turned)
}

fn near_to_clip_of(view: &View, other: &View) -> M4 {
    let mut here = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    here[3] = view.to_world[3];
    mul(&mul(&here, &other.from_world), &other.to_clip)
}

#[derive(Clone, Copy)]
pub(crate) struct Picture<'a> {
    texture: &'a ID3D12Resource,
    rest: D3D12_RESOURCE_STATES,
    part: [f32; 4],
}

impl<'a> Picture<'a> {
    pub(crate) fn whole(texture: &'a ID3D12Resource, rest: D3D12_RESOURCE_STATES) -> Self {
        Self { texture, rest, part: WHOLE }
    }

    pub(crate) fn within(
        texture: &'a ID3D12Resource,
        rest: D3D12_RESOURCE_STATES,
        area: crate::slfg::abi::Extent,
        size: [u32; 2],
    ) -> Self {
        let [width, height] = size.map(|n| n.max(1) as f32);
        let part =
            [area.left as f32 / width, area.top as f32 / height, area.width as f32 / width, area.height as f32 / height];
        Self { texture, rest, part }
    }
}

pub(crate) struct Frame<'a> {
    pub(crate) depth: &'a ID3D12Resource,
    pub(crate) vectors: &'a ID3D12Resource,
    pub(crate) size: [u32; 2],
    pub(crate) vectors_size: [u32; 2],
    pub(crate) to_pixels: [f32; 2],
    pub(crate) inverted: bool,
    pub(crate) picture: Option<Picture<'a>>,
    pub(crate) view: &'a View,
    pub(crate) before: Option<&'a View>,
}

struct Programs {
    root: ID3D12RootSignature,
    passes: [ID3D12PipelineState; PASSES.len()],
}

impl Programs {
    fn new(device: &ID3D12Device) -> Result<Self, String> {
        let root = root_signature(device).map_err(|e| format!("root signature: {e}"))?;
        let mut passes = Vec::with_capacity(PASSES.len());
        for entry in PASSES {
            let code = host::compile(SOURCE, entry, s!("cs_5_1")).map_err(|e| format!("shader: {e}"))?;
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: ManuallyDrop::new(Some(root.clone())),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            let pipeline = unsafe { device.CreateComputePipelineState(&desc) };
            drop(ManuallyDrop::into_inner(desc.pRootSignature));
            passes.push(pipeline.map_err(|e| format!("pipeline: {e}"))?);
        }
        let passes = passes.try_into().map_err(|_| "pipelines".to_owned())?;
        Ok(Self { root, passes })
    }
}

struct Pair {
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
}

struct Kept {
    light: [ID3D12Resource; 2],
    found: ID3D12Resource,
    movers: ID3D12Resource,
    in_column: ID3D12Resource,
    nearest_mover: ID3D12Resource,
    evidence: ID3D12Resource,
    carried: ID3D12Resource,
    heap: ID3D12DescriptorHeap,
    programs: Arc<Programs>,
}

#[derive(Clone)]
pub(crate) struct Prepared {
    pair: Arc<Pair>,
    _kept: Arc<Kept>,
}

impl Prepared {
    pub(crate) fn depth(&self) -> &ID3D12Resource {
        &self.pair.depth
    }

    pub(crate) fn vectors(&self) -> &ID3D12Resource {
        &self.pair.vectors
    }

    pub(crate) fn formats(&self) -> [i32; 2] {
        [DEPTH.0, unsafe { self.pair.vectors.GetDesc() }.Format.0]
    }
}

struct Guides {
    kept: Arc<Kept>,
    pairs: VecDeque<Arc<Pair>>,
    size: [u32; 2],
    views: [DXGI_FORMAT; 2],
    turn: u32,
    lit: usize,
    remembers: bool,
}

impl Guides {
    fn new(device: &ID3D12Device, size: [u32; 2], formats: [DXGI_FORMAT; 2], programs: Option<Arc<Programs>>) -> Result<Self, String> {
        let views = [
            depth_view(formats[0]).ok_or_else(|| format!("depth format {}", formats[0].0))?,
            vectors_view(formats[1]).ok_or_else(|| format!("motion vector format {}", formats[1].0))?,
        ];
        let programs = match programs {
            Some(programs) => programs,
            None => Arc::new(Programs::new(device)?),
        };
        let heap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: TURNS * VIEWS * PASSES.len() as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .map_err(|e| format!("descriptor heap: {e}"))?;
        let tiles = size.map(|n| n.div_ceil(TILE));
        let made = |size, format| plane(device, size, format);
        let kept = Kept {
            light: [made(size, LIGHT)?, made(size, LIGHT)?],
            found: made(tiles, TILES)?,
            movers: made(tiles, TILES)?,
            in_column: made(tiles, TILES)?,
            nearest_mover: made(tiles, TILES)?,
            evidence: made(size, LIGHT)?,
            carried: made(size, LIGHT)?,
            heap,
            programs,
        };
        Ok(Self { kept: Arc::new(kept), pairs: VecDeque::new(), size, views, turn: 0, lit: 0, remembers: false })
    }

    fn free_pair(&mut self, device: &ID3D12Device) -> Result<Arc<Pair>, String> {
        match take_pooled(&mut self.pairs, PAIRS, |_| true) {
            Pooled::Reused(pair) => Ok(pair),
            Pooled::Full => Err(format!("all {PAIRS} prepared pairs are still in flight")),
            Pooled::Room => {
                let pair = Arc::new(Pair {
                    depth: plane(device, self.size, DEPTH)?,
                    vectors: plane(device, self.size, self.views[1])?,
                });
                self.pairs.push_back(pair.clone());
                Ok(pair)
            }
        }
    }

    fn constants(&self, frame: &Frame<'_>, remembered: bool) -> Constants {
        Constants {
            clip_to_near: single(&clip_to_near(frame.view)),
            near_to_before: single(&near_to_clip_of(frame.view, frame.before.unwrap_or(frame.view))),
            part: frame.picture.map_or(WHOLE, |picture| picture.part),
            size: self.size,
            to_pixels: frame.to_pixels,
            inverted: u32::from(frame.inverted),
            remembered: u32::from(remembered),
        }
    }

    fn record(&mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, into: &Pair, frame: &Frame<'_>) -> bool {
        let pictured = frame.picture.is_some();
        let remembered = pictured && self.remembers && frame.before.is_some();
        let constants = self.constants(frame, remembered);
        let kept = &*self.kept;
        let now = 1 - self.lit;
        self.turn = (self.turn + 1) % TURNS;
        let tiles = self.size.map(|n| n.div_ceil(TILE));
        let few = tiles.map(|n| n.div_ceil(TILE));
        let one = |target, format| -> [Target<'_>; 3] { [Some((target, format)), None, None] };
        let four = |target| -> [Target<'_>; 3] { [None, None, Some((target, TILES))] };
        let steps = [
            (pictured, one(&kept.light[now], LIGHT), tiles),
            (remembered, four(&kept.found), tiles),
            (remembered, four(&kept.movers), few),
            (remembered, four(&kept.in_column), few),
            (remembered, four(&kept.nearest_mover), few),
            (remembered, one(&kept.evidence, LIGHT), tiles),
            (remembered, one(&kept.carried, LIGHT), tiles),
            (true, [Some((&into.depth, DEPTH)), Some((&into.vectors, self.views[1])), None], tiles),
        ];
        let picture = frame.picture.map(|picture| {
            let format = unsafe { picture.texture.GetDesc() }.Format;
            (picture.texture, DXGI_FORMAT(crate::slfg::normalize_color_format(format.0) as i32))
        });
        let reads: [Target<'_>; READS as usize] = [
            Some((frame.depth, self.views[0])),
            Some((frame.vectors, self.views[1])),
            picture,
            Some((&kept.light[now], LIGHT)),
            Some((&kept.light[self.lit], LIGHT)),
            Some((&kept.found, TILES)),
            Some((&kept.movers, TILES)),
            Some((&kept.in_column, TILES)),
            Some((&kept.nearest_mover, TILES)),
            Some((&kept.evidence, LIGHT)),
            Some((&kept.carried, LIGHT)),
        ];
        let lent = frame.picture.filter(|picture| picture.rest != INPUT_REST);
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        unsafe {
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let cpu = kept.heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let gpu = kept.heap.GetGPUDescriptorHandleForHeapStart().ptr;
            list.SetDescriptorHeaps(&[Some(kept.heap.clone())]);
            list.SetComputeRootSignature(&kept.programs.root);
            list.SetComputeRoot32BitConstants(0, WORDS, (&raw const constants).cast(), 0);
            if let Some(picture) = lent {
                list.ResourceBarrier(&[transition(picture.texture, picture.rest, INPUT_REST)]);
            }
            for (pass, (runs, writes, groups)) in steps.iter().enumerate() {
                if !runs {
                    continue;
                }
                let first = (self.turn * PASSES.len() as u32 + pass as u32) * VIEWS;
                let slot = |n: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (first as usize + n) * step as usize };
                for (n, read) in reads.iter().enumerate() {
                    let read = read.filter(|(source, _)| !writes.iter().flatten().any(|(target, _)| target == source));
                    let format = read.map_or(LIGHT, |(_, format)| format);
                    device.CreateShaderResourceView(read.map(|(source, _)| source), Some(&read_view(format)), slot(n));
                }
                for (n, write) in writes.iter().enumerate() {
                    let format = write.map_or([LIGHT, DXGI_FORMAT_R16G16_FLOAT, TILES][n], |(_, format)| format);
                    let view = write_view(format);
                    device.CreateUnorderedAccessView(write.map(|(target, _)| target), None, Some(&view), slot(READS as usize + n));
                }
                let turned = |from, to| writes.iter().flatten().map(|(target, _)| transition(target, from, to)).collect::<Vec<_>>();
                list.ResourceBarrier(&turned(INPUT_REST, uav));
                list.SetPipelineState(&kept.programs.passes[pass]);
                list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu + u64::from(first * step) });
                list.Dispatch(groups[0], groups[1], 1);
                list.ResourceBarrier(&turned(uav, INPUT_REST));
            }
            if let Some(picture) = lent {
                list.ResourceBarrier(&[transition(picture.texture, INPUT_REST, picture.rest)]);
            }
        }
        self.remembers = pictured;
        if pictured {
            self.lit = now;
        }
        remembered
    }
}

pub(crate) struct Slot {
    guides: Option<Guides>,
    refused: Option<([u32; 2], [DXGI_FORMAT; 2])>,
}

impl Slot {
    pub(crate) const EMPTY: Slot = Slot { guides: None, refused: None };

    pub(crate) fn prepare(&mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, frame: &Frame<'_>) -> Option<Prepared> {
        if !wanted() || frame.vectors_size != frame.size {
            return None;
        }
        let formats = [frame.depth, frame.vectors].map(|texture| unsafe { texture.GetDesc() }.Format);
        let guides = self.ready(device, frame.size, formats)?;
        let pair = match guides.free_pair(device) {
            Ok(pair) => pair,
            Err(why) => {
                guides.remembers = false;
                say_title_inputs(&why);
                return None;
            }
        };
        let shadows = guides.record(device, list, &pair, frame);
        say_running(frame.size, shadows);
        Some(Prepared { pair, _kept: guides.kept.clone() })
    }

    fn ready(&mut self, device: &ID3D12Device, size: [u32; 2], formats: [DXGI_FORMAT; 2]) -> Option<&mut Guides> {
        if self.refused == Some((size, formats)) {
            return None;
        }
        let fits = |g: &Guides| g.size == size && [depth_view(formats[0]), vectors_view(formats[1])] == g.views.map(Some);
        if !self.guides.as_ref().is_some_and(fits) {
            let programs = self.guides.take().map(|old| old.kept.programs.clone());
            match Guides::new(device, size, formats, programs) {
                Ok(made) => self.guides = Some(made),
                Err(why) => {
                    say_title_inputs(&why);
                    self.refused = Some((size, formats));
                }
            }
        }
        self.guides.as_mut()
    }
}

fn say_title_inputs(why: &str) {
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        tracing::warn!(why, "DLSS frame generation: depth and motion vectors given as the title made them (said once)");
    });
}

fn say_running([width, height]: [u32; 2], shadows: bool) {
    static PREPARED: Once = Once::new();
    static SHADOWS: Once = Once::new();
    PREPARED.call_once(|| {
        tracing::info!(width, height, "DLSS frame generation: depth and motion vectors prepared for the generator");
    });
    if shadows {
        SHADOWS.call_once(|| {
            tracing::info!(width, height, "DLSS frame generation: shadows given the motion of what casts them");
        });
    }
}

fn plane(device: &ID3D12Device, [width, height]: [u32; 2], format: DXGI_FORMAT) -> Result<ID3D12Resource, String> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, INPUT_REST, None, &mut made) }
        .map_err(|e| format!("texture {width}x{height} format {}: {e}", format.0))?;
    let made = made.ok_or("missing texture")?;
    crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, &made);
    crate::residency::set_resource(device, &made, crate::residency::Priority::Critical);
    Ok(made)
}

fn read_view(format: DXGI_FORMAT) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
    }
}

fn write_view(format: DXGI_FORMAT) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
    }
}

fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: at,
    };
    let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, READS, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, WRITES, READS)];
    let table = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let params = [host::root_param_constants(0, WORDS), table];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: f32::MAX,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    unsafe {
        let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes)
    }
}

#[cfg(test)]
mod tests;
