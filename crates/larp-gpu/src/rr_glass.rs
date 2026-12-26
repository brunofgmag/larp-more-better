use super::*;

pub(crate) const PREPASS: &str = "d2b169b82f67ec5b";
pub(crate) const SURFACE: (usize, u64) = (0, 936);
const LAYER_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R32G32_UINT;
const GLASS: usize = 0;

static SURFACES: Mutex<Option<(usize, u64)>> = Mutex::new(None);
static KEPT: Mutex<Option<Arc<Kept>>> = Mutex::new(None);
static PASSES: OnceLock<[Result<Pass, String>; 2]> = OnceLock::new();

struct Kept {
    size: [u32; 2],
    layer: ID3D12Resource,
    hit: ID3D12Resource,
    frame: AtomicU64,
}

pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_RR_GLASS_GUIDES").ok().as_deref().is_none_or(|value| {
            !matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        })
    })
}

pub(crate) fn note_surface(id: usize) {
    *SURFACES.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, crate::frame::current()));
}

pub(super) fn prewarm(device: &ID3D12Device) {
    PASSES.get_or_init(|| {
        [(KEEP, s!("keep_glass")), (GUIDES, s!("glass_guides"))].map(|(source, entry)| {
            compile_live_pass(device, &format!("{SHARED}{source}"), entry)
                .inspect_err(|error| tracing::warn!(%error, "RR glass guides: a pass was not made"))
        })
    });
}

fn pass(device: &ID3D12Device, which: usize) -> Result<&'static Pass, &'static str> {
    prewarm(device);
    PASSES.get().and_then(|passes| passes[which].as_ref().ok()).ok_or("a pass was not made")
}

fn kept(device: &ID3D12Device, size: [u32; 2]) -> Result<Arc<Kept>, &'static str> {
    let mut held = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(kept) = held.as_ref().filter(|kept| kept.size == size) {
        return Ok(kept.clone());
    }
    let made = Arc::new(Kept {
        size,
        layer: output_as(device, size, LAYER_FORMAT)?,
        hit: output_as(device, size, DXGI_FORMAT_R32_FLOAT)?,
        frame: AtomicU64::new(0),
    });
    *held = Some(made.clone());
    Ok(made)
}

fn say(step: &'static str, outcome: Result<(), &'static str>) {
    static TOLD: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    static MISSED: AtomicU64 = AtomicU64::new(0);
    match outcome {
        Ok(()) => {
            if !TOLD[usize::from(step == "described")].swap(true, Relaxed) {
                tracing::info!(step, "RR glass guides: the glass is told to Ray Reconstruction as its own surface");
            }
        }
        Err(why) => {
            let frames = MISSED.fetch_add(1, Relaxed) + 1;
            if frames.is_power_of_two() {
                tracing::warn!(step, frames, why, "RR glass guides: a frame of glass was told as what lies behind it");
            }
        }
    }
}

fn dispatch(list: &HostList, pass: &Pass, slot: &PrivateHeap, words: &[u32], size: [u32; 2], outputs: &[&ID3D12Resource]) {
    list.keep(&pass.root);
    list.keep(&pass.pso);
    let cmd = list.list();
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let change = |from, to| outputs.iter().map(|output| crate::host::transition(output, from, to)).collect::<Vec<_>>();
    // SAFETY: the held lease owns the descriptors and our outputs, which rest in READ between passes.
    unsafe {
        cmd.ResourceBarrier(&change(READ, uav));
        cmd.SetDescriptorHeaps(&[Some(slot.heap.clone())]);
        cmd.SetComputeRootSignature(&pass.root);
        cmd.SetPipelineState(&pass.pso);
        cmd.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        cmd.SetComputeRootDescriptorTable(1, slot.gpu);
        cmd.Dispatch(size[0].div_ceil(GROUP), size[1].div_ceil(GROUP), 1);
        cmd.ResourceBarrier(&change(uav, READ));
    }
}

pub(super) fn keep(list: &HostList, device: &ID3D12Device, pane: Option<usize>, size: [u32; 2], distance: &Surface, owners: &Surface) {
    if pane == Some(GLASS) && wanted() {
        say("kept", keep_surface(list, device, size, distance, owners));
    }
}

fn keep_surface(list: &HostList, device: &ID3D12Device, size: [u32; 2], distance: &Surface, owners: &Surface) -> Result<(), &'static str> {
    let noted = SURFACES.lock().unwrap_or_else(|e| e.into_inner()).take();
    let (id, _) = noted
        .filter(|&(_, frame)| frame == crate::frame::current())
        .ok_or("the glass's surface was not seen this frame")?;
    let [Some(layer)] = Surface::get_many([id]) else { return Err("the glass's surface is gone") };
    if !matches!(layer.desc().Format, DXGI_FORMAT_R32G32_UINT | DXGI_FORMAT_R32G32_TYPELESS) || !layer.usable(size, false) {
        return Err("the glass's surface has another shape");
    }
    let layout = plane_layout(list, &layer, 0, Some(barriers::LAYOUT_SHADER_RESOURCE)).ok_or("the glass's surface cannot be read here")?;
    let pass = pass(device, 0)?;
    let kept = kept(device, size)?;
    let mut lease = private_heap(device, Table::Reset).map_err(|_| "no descriptors")?;
    let extent = size.map(u64::from);
    let wide = |s: &Surface| [s.desc().Width, u64::from(s.desc().Height)];
    let slot = lease.get();
    slot.bind(device, 0, Some(layer.texture()), LAYER_FORMAT, wide(&layer), 0, false, Some(identity(&layer.host)));
    slot.bind(device, 1, Some(distance.texture()), DXGI_FORMAT_R32_FLOAT, wide(distance), 0, false, Some(identity(&distance.host)));
    slot.bind(device, 2, Some(owners.texture()), DXGI_FORMAT_R32_UINT, wide(owners), 0, false, Some(identity(&owners.host)));
    slot.bind(device, 3, Some(&kept.layer), LAYER_FORMAT, extent, 0, true, Some(identity(&kept)));
    slot.bind(device, 4, Some(&kept.hit), DXGI_FORMAT_R32_FLOAT, extent, 0, true, Some(identity(&kept)));
    let mut pairs = Brackets::default();
    pairs.add(&layer, 0, layout);
    layer.use_on(list, false);
    barriers::flush(list);
    list.mark_work();
    list.foreign(|| {
        pairs.emit(list, 0);
        dispatch(list, pass, lease.slot.as_ref().unwrap(), &size, size, &[&kept.layer, &kept.hit]);
        pairs.emit(list, 1);
    });
    kept.frame.store(crate::frame::current(), Relaxed);
    list.hold(Box::new((lease, kept)));
    Ok(())
}

pub(super) fn describe(list: &HostList, size: [u32; 2], depth: &Surface, inverted: bool, camera: &[[[f32; 4]; 4]; 2], outputs: &Arc<Outputs>) {
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let fresh = kept.filter(|kept| kept.size == size && kept.frame.load(Relaxed) == crate::frame::current());
    if let Some(kept) = fresh.filter(|_| inverted && wanted()) {
        say("described", describe_surface(list, size, depth, camera, outputs, &kept));
    }
}

fn describe_surface(
    list: &HostList,
    size: [u32; 2],
    depth: &Surface,
    camera: &[[[f32; 4]; 4]; 2],
    outputs: &Arc<Outputs>,
    kept: &Arc<Kept>,
) -> Result<(), &'static str> {
    let device = &crate::host::host().ok_or("no device")?.device;
    let plane = depth_view_format(depth.desc().Format).ok_or("the depth has another format")?;
    let pass = pass(device, 1)?;
    let mut lease = private_heap(device, Table::Reset).map_err(|_| "no descriptors")?;
    let extent = size.map(u64::from);
    let half4 = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let slot = lease.get();
    slot.bind(device, 0, Some(&kept.layer), LAYER_FORMAT, extent, 0, false, Some(identity(kept)));
    slot.bind(device, 1, Some(depth.texture()), plane, [depth.desc().Width, u64::from(depth.desc().Height)], 0, false, Some(identity(&depth.host)));
    slot.bind(device, 2, Some(&kept.hit), DXGI_FORMAT_R32_FLOAT, extent, 0, false, Some(identity(kept)));
    let written = [
        (&outputs.specular, half4),
        (&outputs.normal_roughness, half4),
        (&outputs.hit_distance, DXGI_FORMAT_R16_FLOAT),
        (&outputs.albedo, half4),
    ];
    for (i, (output, format)) in written.iter().enumerate() {
        slot.bind(device, 3 + i, Some(*output), *format, extent, 0, true, Some(identity(outputs)));
    }
    let mut words = [0u32; 16];
    words[..2].copy_from_slice(&size);
    words[4..].copy_from_slice(&camera_constants(camera));
    dispatch(list, pass, lease.slot.as_ref().unwrap(), &words, size, &written.map(|(output, _)| output));
    list.hold(Box::new((lease, kept.clone(), outputs.clone())));
    Ok(())
}

const SHARED: &str = r#"
bool glass_surface(uint2 word) {
    return (word.x & 0xffffffu) != 0u && asfloat(word.y) > 0.0;
}
"#;

const KEEP: &str = r#"
#define RS "RootConstants(num32BitConstants=2,b0), DescriptorTable(SRV(t0,numDescriptors=3), UAV(u0,numDescriptors=2))"
cbuffer Dimensions : register(b0) { uint2 size; };
Texture2D<uint2> layer_in : register(t0);
Texture2D<float> distance_in : register(t1);
Texture2D<uint> owners : register(t2);
RWTexture2D<uint2> layer_out : register(u0);
RWTexture2D<float> hit_out : register(u1);

[RootSignature(RS)]
[numthreads(8,8,1)]
void keep_glass(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    uint word = owners[id.xy];
    float distance = distance_in[id.xy];
    bool traced = word != 0xffffffffu && (word & 0xa0000000u) == 0x80000000u && isfinite(distance);
    layer_out[id.xy] = layer_in[id.xy];
    hit_out[id.xy] = traced ? distance : 0.0;
}
"#;

const GUIDES: &str = r#"
#define RS "RootConstants(num32BitConstants=16,b0), DescriptorTable(SRV(t0,numDescriptors=3), UAV(u0,numDescriptors=4))"
cbuffer Constants : register(b0) {
    uint2 size; uint2 unused;
    float3 right; float projection_x;
    float3 up; float projection_y;
    float3 forward; float unused_too;
};
Texture2D<uint2> layer_in : register(t0);
Texture2D<float> depth_in : register(t1);
Texture2D<float> pane_hit : register(t2);
RWTexture2D<float4> specular_out : register(u0);
RWTexture2D<float4> normals_out : register(u1);
RWTexture2D<float> hit_out : register(u2);
RWTexture2D<float4> albedo_out : register(u3);

float3 env_brdf(float3 f0, float alpha, float ndotv) {
    ndotv = abs(ndotv);
    float4 x = float4(1.0, ndotv, ndotv * ndotv, ndotv * ndotv * ndotv);
    float4 y = float4(1.0, alpha, alpha * alpha, alpha * alpha * alpha);
    float2x2 m1 = float2x2(0.99044, -1.28514, 1.29678, -0.755907);
    float3x3 m2 = float3x3(1.0, 2.92338, 59.4188, 20.3225, -27.0302, 222.592, 121.563, 626.13, 316.627);
    float2x2 m3 = float2x2(0.0365463, 3.32707, 9.0632, -9.04756);
    float3x3 m4 = float3x3(1.0, 3.59685, -1.36772, 9.04401, -16.3174, 9.22949, 5.56589, 19.7886, -20.2123);
    float bias = dot(mul(m1, x.xy), y.xy) * rcp(dot(mul(m2, x.xyw), y.xyw));
    float scale = dot(mul(m3, x.xy), y.xy) * rcp(dot(mul(m4, x.xzw), y.xyw));
    bias *= saturate(f0.g * 50.0);
    return mad(f0, max(0.0, scale), max(0.0, bias));
}

float3 unpack_normal(uint word) {
    float2 enc = float2(word & 0xfffu, (word >> 12u) & 0xfffu) / 2047.5 - 1.0;
    float3 n = float3(enc, 1.0 - abs(enc.x) - abs(enc.y));
    float fold = saturate(-n.z);
    n.x -= n.x >= 0.0 ? fold : -fold;
    n.y -= n.y >= 0.0 ? fold : -fold;
    return normalize(n);
}

static const int2 NEIGHBOURS[24] = {
    int2(-1, 0), int2(1, 0), int2(0, -1), int2(0, 1),
    int2(-1, -1), int2(1, -1), int2(-1, 1), int2(1, 1),
    int2(-2, 0), int2(2, 0), int2(0, -2), int2(0, 2),
    int2(-2, -1), int2(-2, 1), int2(2, -1), int2(2, 1),
    int2(-1, -2), int2(1, -2), int2(-1, 2), int2(1, 2),
    int2(-2, -2), int2(2, -2), int2(-2, 2), int2(2, 2)
};

[RootSignature(RS)]
[numthreads(8,8,1)]
void glass_guides(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    uint2 layer = layer_in[id.xy];
    if (!glass_surface(layer) || asfloat(layer.y) < depth_in[id.xy] * 0.999) return;
    float3 n = unpack_normal(layer.x);
    float roughness = float((layer.x >> 24u) & 31u) / 31.0;
    float2 ndc = (float2(id.xy) + 0.5) / float2(size) * float2(2.0, -2.0) + float2(-1.0, 1.0);
    float3 ray = normalize(ndc.x / projection_x * right + ndc.y / projection_y * up + forward);
    float ndotv = saturate(dot(n, -ray));
    float distance = pane_hit[id.xy];
    [branch] if (distance == 0.0) {
        float best = 16.0;
        [loop] for (uint i = 0u; i < 24u; ++i) {
            if (i == 8u && distance != 0.0) break;
            int2 at = int2(id.xy) + NEIGHBOURS[i];
            if (any(at < 0) || any(at >= int2(size))) continue;
            float tap = pane_hit[at];
            uint2 other = layer_in[at];
            if (tap == 0.0 || !glass_surface(other)) continue;
            float gap = dot(float2(NEIGHBOURS[i]), float2(NEIGHBOURS[i]));
            if (gap < best && dot(n, unpack_normal(other.x)) > 0.95) {
                distance = tap;
                best = gap;
            }
        }
    }
    float3 specular = env_brdf(0.04, roughness * roughness, ndotv);
    specular_out[id.xy] = float4(specular, 1.0);
    normals_out[id.xy] = float4(n, roughness);
    hit_out[id.xy] = distance < 0.0 ? 65504.0 : min(distance, 65504.0);
    float fresnel = saturate(max(specular.r, max(specular.g, specular.b)));
    float kept = saturate(1.0 - saturate(fresnel * 2.5 + 0.35 * (1.0 - roughness)));
    float4 albedo = albedo_out[id.xy];
    albedo_out[id.xy] = float4(albedo.rgb * kept, albedo.a);
}
"#;
