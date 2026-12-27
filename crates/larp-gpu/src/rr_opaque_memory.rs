use super::*;
use crate::dlssfg::View;

const WORDS: usize = 28;
const REMEMBERED: u32 = 1;
const SHADE: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
const READS: usize = 7;
pub(super) const LIVE: [(&str, windows::core::PCSTR); 2] =
    [("rr_opaque_gather", s!("gather_opaque")), ("rr_opaque_memory", s!("steady_opaque"))];

static PASSES: OnceLock<[Result<Pass, String>; 2]> = OnceLock::new();
static MEMORY: Mutex<Option<Arc<Memory>>> = Mutex::new(None);

struct Memory {
    size: [u32; 2],
    fresh: ID3D12Resource,
    shades: [ID3D12Resource; 2],
    seen: Mutex<Option<(u64, View)>>,
}

pub struct OpaqueMemory {
    pub size: [u32; 2],
    pub grid: [u32; 2],
    /// Ray distance and exposure.
    pub reads: [usize; 2],
    /// The history the title just finished.
    pub current: usize,
}

fn switch() -> &'static AtomicBool {
    static ON: OnceLock<AtomicBool> = OnceLock::new();
    ON.get_or_init(|| AtomicBool::new(matches!(std::env::var("LARP_REFLECTION_MEMORY").as_deref(), Ok("1" | "on"))))
}

pub(super) fn wanted() -> bool {
    switch().load(Relaxed)
}

pub(super) fn want(on: bool) {
    switch().store(on, Relaxed);
}

fn pass(device: &ID3D12Device, which: usize) -> Result<Selected<'static, Pass>, &'static str> {
    if let Some(pass) = live_shaders::active().and_then(|live| live.rr(LIVE[which].0)) {
        return Ok(pass);
    }
    let passes = PASSES.get_or_init(|| {
        LIVE.map(|(_, entry)| {
            compile_live_pass(device, SOURCE, entry)
                .inspect_err(|error| tracing::warn!(%error, "reflection memory: a pass was not made"))
        })
    });
    passes[which].as_ref().map(Selected::Builtin).map_err(|_| "a pass was not made")
}

fn memory(device: &ID3D12Device, size: [u32; 2]) -> Result<Arc<Memory>, &'static str> {
    let mut held = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(memory) = held.as_ref().filter(|memory| memory.size == size) {
        return Ok(memory.clone());
    }
    let shade = || output_as(device, size, SHADE);
    let made = Memory { size, fresh: shade()?, shades: [shade()?, shade()?], seen: Mutex::new(None) };
    Ok(held.insert(Arc::new(made)).clone())
}

fn say(outcome: &Result<(), &'static str>) {
    static TOLD: std::sync::Once = std::sync::Once::new();
    static MISSED: AtomicU64 = AtomicU64::new(0);
    match outcome {
        Ok(()) => TOLD.call_once(|| tracing::info!("reflection memory: the title's reflections are settled once more")),
        Err(why) => {
            let frames = MISSED.fetch_add(1, Relaxed) + 1;
            if frames.is_power_of_two() {
                tracing::warn!(frames, why, "reflection memory: a frame kept the title's reflections");
            }
        }
    }
}

/// # Safety
/// The caller owns the title DIRECT list, has made the reads shader-readable and `current` a UAV on it.
pub(super) unsafe fn steady(command: usize, r: OpaqueMemory) -> Result<(), &'static str> {
    let outcome = unsafe { enqueue(command, r) };
    say(&outcome);
    outcome
}

unsafe fn enqueue(command: usize, r: OpaqueMemory) -> Result<(), &'static str> {
    let device = &crate::host::host().ok_or("no device")?.device;
    let rate = stride(r.size, r.grid).ok_or("unknown reflection rectangle")?;
    let camera = GEOMETRY.get().and_then(|read| unsafe { read(command) }).ok_or("no camera")?.camera;
    let view = View::of_parts(&camera, [camera.near, camera.far], camera.fov_degrees.to_radians(), true).ok_or("the camera has another shape")?;
    let ([depth, normal, stencil], _) = geometry_reads(command, r.size).ok_or("no scene surfaces")?;
    let [distance, exposure] = Surface::get_many(r.reads);
    let distance = surface(distance, r.grid, DXGI_FORMAT_R32_FLOAT, false).map_err(|_| "no ray distance")?;
    let exposure = exposure.and_then(super::exposure).ok_or("no exposure")?;
    let [current] = Surface::make_many([r.current]);
    let current = surface(current, r.size, DXGI_FORMAT_R32_UINT, true).map_err(|_| "no history")?;
    let passes = [pass(device, 0)?, pass(device, 1)?];
    let memory = memory(device, r.size)?;
    let mut leases = [(); 2].map(|()| private_heap(device, Table::Reset));
    if leases.iter().any(Result::is_err) {
        return Err("no descriptors");
    }
    let exposure_format = exposure.desc().Format;
    let reads = [depth, normal, stencil, (Some(distance), DXGI_FORMAT_R32_FLOAT), (Some(exposure), exposure_format)];
    let mut ids = [std::ptr::null(); 6];
    for (id, s) in ids.iter_mut().zip(reads.iter().filter_map(|(s, _)| s.as_ref()).chain([&current])) {
        *id = s.alias.unwrap_or(s.id) as This;
    }
    let extent = r.size.map(u64::from);
    let run = move |back| {
        crate::list::with_state(back, |list, state| {
            let mut pairs = Brackets::default();
            for (i, (surface, _)) in reads.iter().take(3).enumerate() {
                let Some(surface) = surface else { return };
                let plane = u32::from(i == 2);
                let Some(layout) = plane_layout(list, surface, plane, Some(barriers::LAYOUT_SHADER_RESOURCE)) else {
                    return;
                };
                pairs.add(surface, plane, layout);
            }
            let frame = crate::frame::current();
            let before = memory.seen.lock().unwrap_or_else(|e| e.into_inner()).replace((frame, view));
            let then = before.filter(|&(seen, _)| seen + 1 == frame).map(|(_, view)| view);
            let turn = (frame & 1) as usize;
            for lease in leases.iter_mut().filter_map(|lease| lease.as_mut().ok()) {
                let slot = lease.get();
                for (i, (surface, format)) in reads.iter().enumerate() {
                    let Some(surface) = surface else { continue };
                    surface.use_on(list, false);
                    let shape = [surface.desc().Width, u64::from(surface.desc().Height)];
                    slot.bind(device, i, Some(surface.texture()), *format, shape, u32::from(i == 2), false, Some(identity(&surface.host)));
                }
            }
            current.use_on(list, true);
            let own = [current.desc().Width, u64::from(current.desc().Height)];
            let [Ok(gather), Ok(settle)] = &mut leases else { return };
            for (slot, mine) in [(gather.get(), &memory.shades[1 - turn]), (settle.get(), &memory.fresh)] {
                slot.bind(device, 5, Some(mine), SHADE, extent, 0, false, Some(identity(&memory)));
                slot.bind(device, 6, Some(&memory.shades[1 - turn]), SHADE, extent, 0, false, Some(identity(&memory)));
                slot.bind(device, READS, Some(current.texture()), DXGI_FORMAT_R32_UINT, own, 0, true, Some(identity(&current.host)));
            }
            gather.get().bind(device, READS + 1, Some(&memory.fresh), SHADE, extent, 0, true, Some(identity(&memory)));
            settle.get().bind(device, READS + 1, Some(&memory.shades[turn]), SHADE, extent, 0, true, Some(identity(&memory)));
            let mut words = [0u32; WORDS];
            let flags = u32::from(then.is_some()) * REMEMBERED | rate << 1;
            words[..4].copy_from_slice(&[r.size[0], r.size[1], flags, depth_bias([view.near, view.far]).to_bits()]);
            words[4..].copy_from_slice(&pane_memory::reprojection(&view, then.as_ref().unwrap_or(&view)).map(f32::to_bits));
            barriers::flush(list);
            list.mark_work();
            list.foreign(|| {
                pairs.emit(list, 0);
                let written = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
                for (pass, lease, output) in
                    [(&passes[0], &*gather, &memory.fresh), (&passes[1], &*settle, &memory.shades[turn])]
                {
                    // SAFETY: a barrier with no resource waits for every UAV write before it.
                    unsafe { list.list().ResourceBarrier(std::slice::from_ref(&written)) };
                    glass::dispatch(list, pass, lease.slot.as_ref().unwrap(), &words, r.size, &[output]);
                }
                pairs.emit(list, 1);
            });
            state.after_foreign(list);
            list.hold(Box::new((leases, memory)));
        });
    };
    if unsafe { HostList::defer_foreign_pass(command as This, &ids, run) } { Ok(()) } else { Err("no open list") }
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=28,b0), DescriptorTable(SRV(t0,numDescriptors=7), UAV(u0,numDescriptors=2)), StaticSampler(s0, filter=FILTER_MIN_MAG_LINEAR_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
cbuffer Constants : register(b0) {
    uint2 size; uint flags; float depth_bias;
    float3 ray_x; float depth_scale;
    float3 ray_y; float moved_x;
    float3 ray_z; float moved_y;
    float3 back_x; float moved_z;
    float3 back_y; float unused_y;
    float3 back_z; float unused_z;
};
Texture2D<float> depth_in : register(t0);
Texture2D<float4> normal_in : register(t1);
Texture2D<uint2> stencil_in : register(t2);
Texture2D<float> ray_distance : register(t3);
Texture2D<float> exposure : register(t4);
Texture2D<float4> fresh : register(t5);
Texture2D<float4> before : register(t6);
RWTexture2D<uint> current : register(u0);
RWTexture2D<float4> written : register(u1);
SamplerState between : register(s0);

static const float LONGEST = 32.0;
static const float AFTER_CHANGE = 4.0;
static const int AROUND = 2;
static const float SKY = 65504.0;
static const float3 LUMINANCE = float3(0.2125, 0.7154, 0.0721);

float3 unpack_rgb(uint word) {
    return float3(word & 511u, (word >> 9u) & 511u, (word >> 18u) & 511u) * exp2(float(word >> 27u) - 24.0);
}

uint pack_rgb(float3 c) {
    c = min(c, 65408.0);
    float peak = max(asfloat(0x37800000u), max(c.r, max(c.g, c.b)));
    uint b = (asuint(peak) + 0x07804000u) & 0x7f800000u;
    precise float3 biased = c + asfloat(b);
    uint3 m = asuint(biased) & 511u;
    return m.x | (m.y << 9u) | (m.z << 18u) | ((b << 4u) + 0x10000000u);
}

float world_distance(int2 p) {
    return depth_scale / (depth_in[p] + depth_bias);
}

float2 seen_before(float3 ray, float far) {
    float3 image = ray * far;
    float3 seen = float3(dot(image, back_x) + moved_x, dot(image, back_y) + moved_y, dot(image, back_z) + moved_z);
    return seen.z > 1e-3 ? seen.xy / seen.z * float2(0.5, -0.5) + 0.5 : -1.0;
}

float4 remembered(float2 at) {
    if (any(at <= 0.0) || any(at >= 1.0)) return 0.0;
    float4 ages = before.GatherAlpha(between, at);
    return float4(before.SampleLevel(between, at, 0.0).rgb, min(min(ages.x, ages.y), min(ages.z, ages.w)));
}

[RootSignature(RS)]
[numthreads(8,8,1)]
void gather_opaque(uint3 id : SV_DispatchThreadID) {
    uint2 p = id.xy;
    if (any(p >= size)) return;
    uint kind = stencil_in[p].y;
    float e = exposure[uint2(0, 0)];
    bool shown = kind != 0u && (kind & 4u) == 0u && depth_in[p] > 0.0 && isfinite(e) && e > 0.0;
    float3 c = shown ? unpack_rgb(current[p]) * e : 0.0;
    written[p] = float4(c / (1.0 + dot(c, LUMINANCE)), shown ? 1.0 : 0.0);
}

float ray_length(int2 p) {
    int step = int(flags >> 1u);
    int2 q = p / step;
    int2 grid = (int2(size) + step - 1) / step;
    float sum = 0.0;
    float count = 0.0;
    [loop] for (int y = -1; y <= 1; ++y) {
        [loop] for (int x = -1; x <= 1; ++x) {
            int2 at = q + int2(x, y);
            if (any(at < 0) || any(at >= grid)) continue;
            float d = ray_distance[at];
            if (!isfinite(d) || d == 0.0) continue;
            sum += 1.0 / (d < 0.0 ? SKY : clamp(d, 0.01, SKY));
            count += 1.0;
        }
    }
    return count > 0.0 ? count / sum : 0.0;
}

[RootSignature(RS)]
[numthreads(8,8,1)]
void steady_opaque(uint3 id : SV_DispatchThreadID) {
    int2 p = int2(id.xy);
    if (any(id.xy >= size)) return;
    float4 own = fresh[p];
    if (own.a < 0.5) {
        written[p] = 0.0;
        return;
    }
    float3 shown = own.rgb;
    float age = 1.0;
    [branch] if ((flags & 1u) != 0u) {
        float4 surface = normal_in[p];
        float rough = 1.0 - surface.x;
        float2 ndc = ((float2(p) + 0.5) / float2(size) * 2.0 - 1.0) * float2(1.0, -1.0);
        float3 ray = ray_x * ndc.x + ray_y * ndc.y + ray_z;
        float wall = world_distance(p);
        float mirrored = saturate(1.25 - 2.5 * rough);
        float4 image = remembered(seen_before(ray, wall + mirrored * ray_length(p) / length(ray)));
        float4 still = remembered(seen_before(ray, wall));
        float3 least = own.rgb;
        float3 most = own.rgb;
        [loop] for (int y = -AROUND; y <= AROUND; ++y) {
            [loop] for (int x = -AROUND; x <= AROUND; ++x) {
                int2 at = clamp(p + int2(x, y), int2(0, 0), int2(size) - 1);
                float4 other = fresh[at];
                float4 facing = normal_in[at];
                if (other.a < 0.5 || abs(facing.x - surface.x) > 0.1 || distance(facing.yzw, surface.yzw) > 0.2) continue;
                least = min(least, other.rgb);
                most = max(most, other.rgb);
            }
        }
        float3 held_image = clamp(image.rgb, least, most);
        float3 held_still = clamp(still.rgb, least, most);
        float2 pulled = float2(distance(held_image, image.rgb), distance(held_still, still.rgb));
        bool by_image = image.a > 0.5 && (still.a <= 0.5 || pulled.x <= pulled.y);
        float held_age = by_image ? image.a : still.a;
        [branch] if (held_age > 0.5) {
            float3 held = by_image ? held_image : held_still;
            float changed = saturate(8.0 * (by_image ? pulled.x : pulled.y) / max(dot(held, LUMINANCE), 0.02));
            age = min(lerp(held_age, min(held_age, AFTER_CHANGE), changed) + 1.0, LONGEST);
            shown = lerp(held, own.rgb, 1.0 / age);
        }
    }
    written[p] = float4(shown, age);
    float e = exposure[uint2(0, 0)];
    current[p] = pack_rgb(shown / (e * max(1.0 - dot(shown, LUMINANCE), 1e-4)));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use super::pane_memory::tests::{SIZE, at_the_middle, half, looking};

    #[test]
    fn both_passes_compile() {
        for (_, entry) in LIVE {
            crate::host::compile(SOURCE, entry, s!("cs_5_1")).unwrap();
        }
    }

    /// The middle pixel after one frame: its shown light and its age.
    fn settled(now: impl Fn(usize, usize) -> f32, past: [f32; 2]) -> [f32; 2] {
        let float = DXGI_FORMAT_R32_FLOAT;
        let four = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let bits = |values: [f32; 4]| values.map(f32::to_bits).to_vec();
        let view = looking([10.0, 20.0, 3.0], 0.4);
        let mut words = [0u32; WORDS];
        words[..4].copy_from_slice(&[SIZE[0], SIZE[1], REMEMBERED | 1 << 1, depth_bias([view.near, view.far]).to_bits()]);
        words[4..].copy_from_slice(&pane_memory::reprojection(&view, &view).map(f32::to_bits));
        let reads: [(DXGI_FORMAT, &dyn Fn(usize, usize) -> Vec<u32>); READS] = [
            (float, &|_, _| vec![0.01f32.to_bits()]),
            (four, &|_, _| bits([0.9, 0.0, 0.0, 1.0])),
            (DXGI_FORMAT_R32G32_UINT, &|_, _| vec![0, 1]),
            (float, &|_, _| vec![7f32.to_bits()]),
            (float, &|_, _| vec![1f32.to_bits()]),
            (four, &|x, y| bits([now(x, y), now(x, y), now(x, y), 1.0])),
            (four, &|_, _| bits([past[0], past[0], past[0], past[1]])),
        ];
        let [_, kept] = at_the_middle(SOURCE, LIVE[1].1, &reads, [DXGI_FORMAT_R32_UINT, SHADE], &words);
        [half(&kept, 1), half(&kept, 3)]
    }

    fn grain(x: usize, y: usize) -> f32 {
        if (x + y) % 2 == 0 { 0.3 } else { 0.1 }
    }

    #[test]
    fn grain_weighs_less_the_longer_a_surface_was_seen_on_d3d12() {
        for age in [1.0, 3.0, 15.0] {
            let [light, now] = settled(grain, [0.2, age]);
            assert!((now - (age + 1.0)).abs() < 1e-3, "{now}");
            assert!((light - (0.2 + 0.1 / (age + 1.0))).abs() < 1e-3, "{age} {light}");
        }
    }

    #[test]
    fn the_memory_stops_growing_on_d3d12() {
        assert_eq!(settled(grain, [0.2, 32.0])[1], 32.0);
    }

    #[test]
    fn a_reflection_that_left_is_dropped_and_its_age_with_it_on_d3d12() {
        let [light, age] = settled(|_, _| 0.2, [0.8, 32.0]);
        assert!((light - 0.2).abs() < 1e-3, "{light}");
        assert_eq!(age, 5.0);
    }

    #[test]
    fn a_surface_never_seen_starts_from_what_it_shows_on_d3d12() {
        let [light, age] = settled(grain, [0.0, 0.0]);
        assert!((light - 0.3).abs() < 1e-3, "{light}");
        assert_eq!(age, 1.0);
    }
}
