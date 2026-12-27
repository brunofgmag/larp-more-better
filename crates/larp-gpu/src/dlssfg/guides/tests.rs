use std::ffi::{CStr, c_char, c_void};
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

use super::super::{
    Camera, CameraSource, CameraUses, FgCameraMode, ForStreamline, InputCopies, Inputs, guide_evaluation, name_scene,
    streamline_frame,
};
use super::*;
use crate::dlss::{Map, Params};
use crate::slfg::abi;
use crate::upscaler::ngx::LAYOUTS;

const SIZE: [u32; 2] = [640, 360];
const WINDOW: [u32; 2] = [1280, 720];
const BARRED: [u32; 2] = [2560, 1440];
const BARS: [u32; 2] = [1280, 720];
const PLANES: [f32; 2] = [0.1, 1000.0];
const STEP: f64 = 1.0;
const CAR: f64 = 14.0;
const BEFORE: ([f64; 3], f64) = ([0.0, 0.0, 6.0], 0.35);
const NOW: ([f64; 3], f64) = ([0.05, 0.2, 6.0], 0.352);
const FOLLOWING: ([f64; 3], f64) = ([0.05, 0.98, 6.0], 0.35);
const RAIN: f64 = 9.0;
const FALL: f64 = 0.3;

#[derive(Clone, Copy, PartialEq)]
enum Vectors {
    Halves,
    Negated,
    Normalized,
}

impl Vectors {
    fn format(self) -> DXGI_FORMAT {
        if self == Self::Halves { DXGI_FORMAT_R16G16_FLOAT } else { DXGI_FORMAT_R32G32_FLOAT }
    }

    fn scale(self) -> [f32; 2] {
        match self {
            Self::Halves => [1.0, 1.0],
            Self::Negated => [-1.0, -1.0],
            Self::Normalized => [0.0, 0.0],
        }
    }

    fn pixels_per_unit(self) -> [f64; 2] {
        match self {
            Self::Halves => [1.0, 1.0],
            Self::Negated => [-1.0, -1.0],
            Self::Normalized => SIZE.map(f64::from),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Shows {
    Nothing,
    Window,
    Bars,
    Kept,
}

#[derive(Clone, Copy)]
struct Scene {
    before: ([f64; 3], f64),
    now: ([f64; 3], f64),
    shows: Shows,
    rains: bool,
    inverted: bool,
    vectors: Vectors,
    depth: DXGI_FORMAT,
    reset_history: bool,
}

const PASSING: Scene = Scene {
    before: BEFORE,
    now: NOW,
    shows: Shows::Window,
    rains: false,
    inverted: true,
    vectors: Vectors::Halves,
    depth: DXGI_FORMAT_R32_TYPELESS,
    reset_history: false,
};

fn camera((eye, down): ([f64; 3], f64)) -> Camera {
    let (sin, cos) = down.sin_cos();
    let [sin, cos] = [sin as f32, cos as f32];
    let [x, y, z] = eye.map(|n| n as f32);
    Camera {
        matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, sin, cos, 0.0], [0.0, -cos, sin, 0.0], [x, y, z, 1.0]],
        near: PLANES[0],
        far: PLANES[1],
        fov_degrees: (2.0 * (9.0_f32 / 16.0).atan()).to_degrees(),
        aspect: 16.0 / 9.0,
    }
}

fn seen_from(at: ([f64; 3], f64), inverted: bool) -> View {
    let camera = camera(at);
    View::of_parts(&camera, PLANES, camera.fov_degrees.to_radians(), inverted).expect("a view")
}

fn project(view: &View, point: [f64; 3]) -> [f64; 2] {
    let from = [0, 1, 2].map(|i| point[i] - view.to_world[3][i]);
    let along = |axis: usize| (0..3).map(|i| from[i] * view.to_world[axis][i]).sum::<f64>();
    let distance = along(2);
    [0.5 + 0.5 * along(0) * view.to_clip[0][0] / distance, 0.5 - 0.5 * along(1) * view.to_clip[1][1] / distance]
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Sky,
    Road,
    Car,
}

fn ray_through(view: &View, [u, v]: [f64; 2]) -> [f64; 3] {
    let x = (u * 2.0 - 1.0) / view.to_clip[0][0];
    let y = (1.0 - v * 2.0) / view.to_clip[1][1];
    [0, 1, 2].map(|i| x * view.to_world[0][i] + y * view.to_world[1][i] + view.to_world[2][i])
}

fn hit(view: &View, uv: [f64; 2], car: f64) -> (Hit, [f64; 3], f64) {
    let ray = ray_through(view, uv);
    let eye = view.to_world[3];
    let at = |distance: f64| [0, 1, 2].map(|i| eye[i] + ray[i] * distance);
    let back = (car - eye[1]) / ray[1];
    let point = at(back);
    if back > 0.0 && point[0].abs() <= 1.0 && (0.2..=1.6).contains(&point[2]) {
        return (Hit::Car, point, back);
    }
    let ground = -eye[2] / ray[2];
    if ray[2] < 0.0 && ground < 200.0 { (Hit::Road, at(ground), ground) } else { (Hit::Sky, at(900.0), 900.0) }
}

fn drop_of_rain(view: &View, uv: [f64; 2], above: f64) -> Option<([f64; 3], f64)> {
    let ray = ray_through(view, uv);
    let eye = view.to_world[3];
    let distance = (RAIN - eye[1]) / ray[1];
    let point = [0, 1, 2].map(|i| eye[i] + ray[i] * distance);
    let aside = (point[0] / 0.25 - (point[0] / 0.25).round()) * 0.25;
    (aside.abs() < 0.03 && (1.6 + above..2.1 + above).contains(&point[2])).then_some((point, distance))
}

fn colour(view: &View, uv: [f64; 2], car: f64) -> u8 {
    let (what, [x, y, _], _) = hit(view, uv, car);
    match what {
        Hit::Sky => 90,
        Hit::Car => 200,
        Hit::Road if x.abs() <= 1.2 && (car - 1.6..=car).contains(&y) => 40,
        Hit::Road if (x - 1.9).abs() < 0.15 && y.rem_euclid(3.0) < 1.5 => 240,
        Hit::Road => 140,
    }
}

fn uv(at: [u32; 2], size: [u32; 2]) -> [f64; 2] {
    [0, 1].map(|i| (f64::from(at[i]) + 0.5) / f64::from(size[i]))
}

fn cells(size: [u32; 2]) -> impl Iterator<Item = [u32; 2]> {
    (0..size[1]).flat_map(move |y| (0..size[0]).map(move |x| [x, y]))
}

fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let magnitude = bits & 0x7fff_ffff;
    if magnitude < 0x3880_0000 {
        return sign;
    }
    sign | (((magnitude + 0x1000) >> 13) - (112 << 10)) as u16
}

fn from_half(bits: u16) -> f64 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f64::from(bits & 0x3ff) / 1024.0;
    if exponent == 0 { sign * fraction * 2.0_f64.powi(-14) } else { sign * (1.0 + fraction) * 2.0_f64.powi(exponent - 15) }
}

static SOFTWARE_CARD: Mutex<()> = Mutex::new(());

struct Bench {
    device: ID3D12Device,
    list: ID3D12GraphicsCommandList,
    queue: ID3D12CommandQueue,
    kept: Vec<ID3D12Resource>,
    _allocator: ID3D12CommandAllocator,
    _turn: MutexGuard<'static, ()>,
}

impl Bench {
    fn new() -> Self {
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let turn = SOFTWARE_CARD.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe {
            let adapter: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let device = device.unwrap();
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            let list = device.CreateCommandList(0, kind, &allocator, None).unwrap();
            Self { device, list, queue, kept: Vec::new(), _allocator: allocator, _turn: turn }
        }
    }

    fn texture(&mut self, size: [u32; 2], format: DXGI_FORMAT, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap() };
        let made = made.unwrap();
        self.kept.push(made.clone());
        made
    }

    fn buffer(&mut self, bytes: u64, heap: D3D12_HEAP_TYPE) -> ID3D12Resource {
        let state = if heap == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COPY_DEST };
        let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(bytes) };
        let mut made: Option<ID3D12Resource> = None;
        unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap() };
        let made = made.unwrap();
        self.kept.push(made.clone());
        made
    }

    fn footprint(&self, texture: &ID3D12Resource) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u64) {
        let (mut footprint, mut bytes) = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), 0);
        unsafe { self.device.GetCopyableFootprints(&texture.GetDesc(), 0, 1, 0, Some(&mut footprint), None, None, Some(&mut bytes)) };
        (footprint, bytes)
    }

    fn copy(&self, texture: &ID3D12Resource, buffer: &ID3D12Resource, footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT, upload: bool) {
        let mut ends = [
            D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(texture.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            },
            D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(buffer.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            },
        ];
        if !upload {
            ends.swap(0, 1);
        }
        unsafe { self.list.CopyTextureRegion(&ends[0], 0, 0, 0, &ends[1], None) };
        for end in ends {
            drop(ManuallyDrop::into_inner(end.pResource));
        }
    }

    fn filled<const N: usize>(
        &mut self,
        size: [u32; 2],
        format: DXGI_FORMAT,
        rest: D3D12_RESOURCE_STATES,
        texel: impl Fn([u32; 2]) -> [u8; N],
    ) -> ID3D12Resource {
        let texture = self.texture(size, format, D3D12_RESOURCE_STATE_COPY_DEST);
        let (footprint, bytes) = self.footprint(&texture);
        let buffer = self.buffer(bytes, D3D12_HEAP_TYPE_UPLOAD);
        let mut data = std::ptr::null_mut();
        unsafe {
            buffer.Map(0, None, Some(&mut data)).unwrap();
            for [x, y] in cells(size) {
                let at = y as usize * footprint.Footprint.RowPitch as usize + x as usize * N;
                data.cast::<u8>().add(at).cast::<[u8; N]>().write_unaligned(texel([x, y]));
            }
            buffer.Unmap(0, None);
        }
        self.copy(&texture, &buffer, footprint, true);
        unsafe { self.list.ResourceBarrier(&[transition(&texture, D3D12_RESOURCE_STATE_COPY_DEST, rest)]) };
        texture
    }

    fn read(&mut self, texture: &ID3D12Resource) -> (ID3D12Resource, usize) {
        let (footprint, bytes) = self.footprint(texture);
        let buffer = self.buffer(bytes, D3D12_HEAP_TYPE_READBACK);
        let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        unsafe { self.list.ResourceBarrier(&[transition(texture, INPUT_REST, source)]) };
        self.copy(texture, &buffer, footprint, false);
        (buffer, footprint.Footprint.RowPitch as usize)
    }

    fn run(&self) {
        unsafe {
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            self.queue.Signal(&fence, 1).unwrap();
            fence.SetEventOnCompletion(1, Default::default()).unwrap();
            assert_eq!(fence.GetCompletedValue(), 1, "device removed");
        }
    }

    fn inputs(&mut self, scene: Scene, view: &View, earlier: Option<&View>, car: f64, above: f64) -> Inputs {
        let previous = earlier.unwrap_or(view);
        let rain = |at: [f64; 2]| if scene.rains { drop_of_rain(view, at, above) } else { None };
        let (a, b) = (view.to_clip[2][2], view.to_clip[3][2]);
        let depth = self.filled(SIZE, scene.depth, INPUT_REST, |at| {
            let here = uv(at, SIZE);
            let distance = rain(here).map_or_else(|| hit(view, here, car).2, |(_, distance)| distance);
            ((a + b / distance) as f32).to_le_bytes()
        });
        let format = scene.vectors.format();
        let told = |at: [u32; 2]| {
            let here = uv(at, SIZE);
            let moved = match (rain(here), hit(view, here, car)) {
                (Some((point, _)), _) => motion(previous, here, point, 0.0, FALL),
                (None, (Hit::Car, point, _)) => motion(previous, here, point, STEP, 0.0),
                (None, (_, point, _)) => motion(previous, here, point, 0.0, 0.0),
            };
            [0, 1].map(|i| (moved[i] * f64::from(SIZE[i]) / scene.vectors.pixels_per_unit()[i]) as f32)
        };
        let vectors = if format == DXGI_FORMAT_R16G16_FLOAT {
            self.filled(SIZE, format, INPUT_REST, |at| {
                let [x, y] = told(at).map(|n| u32::from(half(n)));
                (x | y << 16).to_le_bytes()
            })
        } else {
            self.filled(SIZE, format, INPUT_REST, |at| {
                let [x, y] = told(at).map(|n| u64::from(n.to_bits()));
                (x | y << 32).to_le_bytes()
            })
        };
        let made_for = [(u64::from(SIZE[0]), SIZE[1], 0); 2];
        Inputs {
            copies: Arc::new(InputCopies { depth, vectors, made_for }),
            render: SIZE,
            vectors_size: SIZE,
            vectors_scale: scene.vectors.scale(),
            jitter: [0.0, 0.0],
            reset: false,
            planes: PLANES,
            fov: camera(BEFORE).fov_degrees.to_radians(),
            depth_inverted: scene.inverted,
            vectors_jittered: false,
            vectors_at_output: false,
            synced_view: None,
            camera: None,
            late_input: None,
        }
    }

    fn picture(&mut self, shows: Shows, view: &View, car: f64) -> Option<(ID3D12Resource, D3D12_RESOURCE_STATES, abi::Extent, [u32; 2])> {
        let (size, [left, top], rest) = match shows {
            Shows::Nothing => return None,
            Shows::Window => (WINDOW, [0, 0], crate::hudless::COPY_REST),
            Shows::Bars => (BARRED, BARS, crate::hudless::COPY_REST),
            Shows::Kept => (WINDOW, [0, 0], INPUT_REST),
        };
        let area = abi::Extent { top, left, width: WINDOW[0], height: WINDOW[1] };
        let texture = self.filled(size, DXGI_FORMAT_R8G8B8A8_UNORM, rest, |[x, y]| {
            let inside = (left..left + WINDOW[0]).contains(&x) && (top..top + WINDOW[1]).contains(&y);
            let c = if inside { colour(view, uv([x - left, y - top], WINDOW), car) } else { 0 };
            [c, c, c, 255]
        });
        Some((texture, rest, area, size))
    }
}

fn texels<const N: usize>((buffer, pitch): &(ID3D12Resource, usize)) -> Vec<[u8; N]> {
    let mut data = std::ptr::null_mut();
    unsafe {
        buffer.Map(0, None, Some(&mut data)).unwrap();
        let at = |[x, y]: [u32; 2]| data.cast::<u8>().add(y as usize * pitch + x as usize * N).cast::<[u8; N]>().read_unaligned();
        let read = cells(SIZE).map(at).collect();
        buffer.Unmap(0, Some(&D3D12_RANGE::default()));
        read
    }
}

fn told_vectors(format: DXGI_FORMAT, read: &(ID3D12Resource, usize)) -> Vec<[f64; 2]> {
    if format == DXGI_FORMAT_R16G16_FLOAT {
        return texels::<4>(read).into_iter().map(|[a, b, c, d]| [[a, b], [c, d]].map(|h| from_half(u16::from_le_bytes(h)))).collect();
    }
    let both = |[a, b, c, d, e, f, g, h]: [u8; 8]| {
        [f32::from_le_bytes([a, b, c, d]), f32::from_le_bytes([e, f, g, h])].map(f64::from)
    };
    texels::<8>(read).into_iter().map(both).collect()
}

struct Seen {
    at: [u32; 2],
    what: Hit,
    wet: bool,
    point: [f64; 3],
    distance: f64,
    motion: [f64; 2],
    with_the_road: [f64; 2],
    with_the_car: [f64; 2],
}

fn motion(before: &View, here: [f64; 2], point: [f64; 3], back: f64, above: f64) -> [f64; 2] {
    let was = project(before, [point[0], point[1] - back, point[2] + above]);
    [0, 1].map(|i| was[i] - here[i])
}

fn frame_of(
    bench: &mut Bench,
    slot: &mut Slot,
    scene: Scene,
    view: ([f64; 3], f64),
    earlier: Option<([f64; 3], f64)>,
    car: f64,
    above: f64,
) -> ForStreamline {
    let device = bench.device.clone();
    let [now, before] = [view, earlier.unwrap_or(view)].map(|at| seen_from(at, scene.inverted));
    let mut inputs = bench.inputs(scene, &now, earlier.map(|_| &before), car, above);
    inputs.camera = Some(camera(view));
    let previous = earlier.map(|_| (before, CameraSource::Real, None));
    let mut frame = streamline_frame(inputs, previous, false, 0, FgCameraMode::Real, &CameraUses::new()).expect("a frame");
    let shown = bench.picture(scene.shows, &now, car);
    let picture = shown.as_ref().map(|(texture, rest, area, size)| Picture::within(texture, *rest, *area, *size));
    let prepared = frame.guide(slot, &device, &bench.list, picture, scene.reset_history);
    assert!(prepared.is_some());
    frame
}

fn guided(scene: Scene) -> Vec<Seen> {
    let mut bench = Bench::new();
    let mut slot = Slot::EMPTY;
    frame_of(&mut bench, &mut slot, Scene { reset_history: false, ..scene }, scene.before, None, CAR - STEP, FALL);
    let mut frame = frame_of(&mut bench, &mut slot, scene, scene.now, Some(scene.before), CAR, 0.0);
    assert_eq!(frame.constants(false).motion_vectors_dilated, abi::TRUE);
    let [before, now] = [scene.before, scene.now].map(|at| seen_from(at, scene.inverted));
    let format = DXGI_FORMAT(frame.vectors_format);
    assert_eq!([DXGI_FORMAT(frame.depth_format), format], [DXGI_FORMAT_R32_FLOAT, scene.vectors.format()]);
    let (depths, vectors) = (bench.read(&frame.depth), bench.read(&frame.vectors));
    bench.run();
    let told = texels::<4>(&depths).into_iter().zip(told_vectors(format, &vectors));
    let pixels = |uv: [f64; 2]| [0, 1].map(|i| uv[i] * f64::from(SIZE[i]));
    let (a, b) = (now.to_clip[2][2], now.to_clip[3][2]);
    cells(SIZE)
        .zip(told)
        .map(|(at, (depth, vector))| {
            let here = uv(at, SIZE);
            let (what, point, _) = hit(&now, here, CAR);
            Seen {
                at,
                what,
                wet: scene.rains && drop_of_rain(&now, here, 0.0).is_some(),
                point,
                distance: b / (f64::from(f32::from_le_bytes(depth)) - a),
                motion: [0, 1].map(|i| vector[i] * scene.vectors.pixels_per_unit()[i]),
                with_the_road: pixels(motion(&before, here, point, 0.0, 0.0)),
                with_the_car: pixels(motion(&before, here, point, STEP, 0.0)),
            }
        })
        .collect()
}

fn share(seen: &[Seen], which: impl Fn(&Seen) -> bool, expected: impl Fn(&Seen) -> [f64; 2]) -> f64 {
    let picked: Vec<_> = seen.iter().filter(|s| which(s)).collect();
    assert!(picked.len() > 60, "{} pixels", picked.len());
    let near = |s: &&&Seen| (s.motion[0] - expected(s)[0]).hypot(s.motion[1] - expected(s)[1]) < 1.0;
    picked.iter().filter(near).count() as f64 / picked.len() as f64
}

fn in_shadow(seen: &Seen) -> bool {
    let [x, y, _] = seen.point;
    seen.what == Hit::Road && x.abs() < 1.0 && (CAR - 1.4..CAR - 0.2).contains(&y)
}

fn far_road(seen: &Seen) -> bool {
    let [x, y, _] = seen.point;
    seen.what == Hit::Road && (x.abs() > 3.0 || y < CAR - 5.0)
}

fn assert_the_shadow_follows_the_car(scene: Scene) {
    let seen = guided(scene);
    let shadow = share(&seen, in_shadow, |s| s.with_the_car);
    assert!(shadow > 0.95, "{shadow} of the shadow");
    let road = share(&seen, far_road, |s| s.with_the_road);
    assert!(road > 0.99, "{road} of the road");
}

fn assert_the_shadow_stays_with_the_road(scene: Scene, least: f64) {
    let shadow = share(&guided(scene), in_shadow, |s| s.with_the_road);
    assert!(shadow > least, "{shadow} of the shadow");
}

fn assert_a_contour_takes_the_nearer_surface(scene: Scene) {
    let seen = guided(scene);
    let car = |x: u32, y: u32| seen[(y * SIZE[0] + x) as usize].what == Hit::Car;
    let mut contour = 0;
    for s in seen.iter().filter(|s| s.what == Hit::Road && s.at[0] > 0 && s.at[1] > 0 && s.at[0] + 1 < SIZE[0] && s.at[1] + 1 < SIZE[1]) {
        let [x, y] = s.at;
        if (y - 1..=y + 1).any(|y| (x - 1..=x + 1).any(|x| car(x, y))) {
            contour += 1;
            assert!(s.distance < CAR + 1.0, "{:?} is told {} m", s.at, s.distance);
        }
    }
    assert!(contour > 40, "{contour} pixels");
}

#[test]
fn a_shadow_moves_with_what_casts_it() {
    assert_the_shadow_follows_the_car(PASSING);
}

#[test]
fn vectors_scaled_the_other_way_round_keep_their_sense() {
    assert_the_shadow_follows_the_car(Scene { vectors: Vectors::Negated, ..PASSING });
}

#[test]
fn vectors_without_a_scale_are_read_as_parts_of_the_picture() {
    assert_the_shadow_follows_the_car(Scene { vectors: Vectors::Normalized, ..PASSING });
}

#[test]
fn a_depth_that_grows_with_distance_is_read_the_same_way() {
    let growing = Scene { inverted: false, ..PASSING };
    assert_the_shadow_follows_the_car(growing);
    assert_a_contour_takes_the_nearer_surface(growing);
}

#[test]
fn a_picture_with_bars_around_it_is_read_inside_them() {
    assert_the_shadow_follows_the_car(Scene { shows: Shows::Bars, ..PASSING });
}

#[test]
fn the_kept_picture_and_a_depth_with_stencil_are_read_too() {
    assert_the_shadow_follows_the_car(Scene { shows: Shows::Kept, depth: DXGI_FORMAT_R32G8X24_TYPELESS, ..PASSING });
}

#[test]
fn without_a_picture_the_shadow_stays_with_the_road() {
    assert_the_shadow_stays_with_the_road(Scene { shows: Shows::Nothing, ..PASSING }, 0.95);
}

#[test]
fn after_a_cut_the_shadow_stays_with_the_road() {
    assert_the_shadow_stays_with_the_road(Scene { reset_history: true, ..PASSING }, 0.95);
}

#[test]
fn a_shadow_that_stays_on_the_screen_keeps_the_motion_of_the_road() {
    assert_the_shadow_stays_with_the_road(Scene { now: FOLLOWING, ..PASSING }, 0.99);
}

#[test]
fn a_drop_of_rain_takes_the_motion_of_what_is_behind_it() {
    let seen = guided(Scene { rains: true, ..PASSING });
    let shadow = share(&seen, |s| s.wet && in_shadow(s), |s| s.with_the_car);
    assert!(shadow > 0.95, "{shadow} of the shadow");
    let road = share(&seen, |s| s.wet && far_road(s), |s| s.with_the_road);
    assert!(road > 0.99, "{road} of the road");
}

#[test]
fn a_contour_takes_the_nearer_surface() {
    assert_a_contour_takes_the_nearer_surface(Scene { shows: Shows::Nothing, ..PASSING });
}

#[test]
fn vectors_at_another_size_are_given_as_they_are() {
    let mut bench = Bench::new();
    let view = seen_from(NOW, true);
    let mut inputs = bench.inputs(PASSING, &view, None, CAR, 0.0);
    inputs.camera = Some(camera(NOW));
    inputs.vectors_size = [SIZE[0] / 2, SIZE[1] / 2];
    let copies = inputs.copies.clone();
    let mut frame = streamline_frame(inputs, None, false, 0, FgCameraMode::Real, &CameraUses::new()).expect("a frame");
    let mut slot = Slot::EMPTY;
    assert!(frame.guide(&mut slot, &bench.device, &bench.list, None, false).is_none());
    assert!(frame.depth == copies.depth && frame.vectors == copies.vectors);
    assert_eq!(frame.constants(false).motion_vectors_dilated, abi::FALSE);
}

fn pictureless<'a>(depth: &'a ID3D12Resource, vectors: &'a ID3D12Resource, view: &'a View) -> Frame<'a> {
    let (size, to_pixels) = (SIZE, [1.0, 1.0]);
    Frame { depth, vectors, size, vectors_size: size, to_pixels, inverted: true, picture: None, view, before: None }
}

#[test]
fn a_pair_still_held_is_not_written_again() {
    let mut bench = Bench::new();
    let view = seen_from(NOW, true);
    let inputs = bench.inputs(PASSING, &view, None, CAR, 0.0);
    let device = bench.device.clone();
    let mut slot = Slot::EMPTY;
    let frame = pictureless(&inputs.copies.depth, &inputs.copies.vectors, &view);
    let mut prepare = || slot.prepare(&device, &bench.list, &frame);
    let held: Vec<_> = (0..PAIRS).map(|_| prepare().expect("a free pair")).collect();
    for (n, one) in held.iter().enumerate() {
        assert!(held.iter().skip(n + 1).all(|other| other.depth() != one.depth() && other.vectors() != one.vectors()));
    }
    assert!(prepare().is_none());
    let first = held[0].depth().clone();
    drop(held);
    assert!(prepare().expect("a freed pair").depth() == &first);
}

#[test]
fn unreadable_formats_are_refused() {
    let mut bench = Bench::new();
    let view = seen_from(NOW, true);
    let odd = bench.texture(SIZE, DXGI_FORMAT_R8G8B8A8_UNORM, INPUT_REST);
    let vectors = bench.texture(SIZE, DXGI_FORMAT_R16G16_FLOAT, INPUT_REST);
    let depth = bench.texture(SIZE, DXGI_FORMAT_R32_TYPELESS, INPUT_REST);
    let mut slot = Slot::EMPTY;
    let mut prepare = |depth: &ID3D12Resource| slot.prepare(&bench.device, &bench.list, &pictureless(depth, &vectors, &view));
    assert!(prepare(&odd).is_none());
    assert!(prepare(&depth).is_some());
    assert_eq!(slot.refused, Some((SIZE, [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16_FLOAT])));
}

#[repr(C)]
struct Recorded {
    params: Params,
    said: Mutex<Vec<(String, usize)>>,
}

unsafe fn note(params: *mut Params, name: *const c_char, value: usize) {
    let recorded = unsafe { &*params.cast::<Recorded>() };
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    recorded.said.lock().unwrap().push((name, value));
}

unsafe extern "C" fn note_resource(params: *mut Params, name: *const c_char, value: *mut c_void) {
    unsafe { note(params, name, value as usize) };
}

unsafe extern "C" fn note_word(params: *mut Params, name: *const c_char, value: u32) {
    unsafe { note(params, name, value as usize) };
}

fn named_to_ngx(copies: &InputCopies, prepared: Option<&Prepared>) -> Vec<(String, usize)> {
    let layout = LAYOUTS[0];
    let mut table = [0_usize; 17];
    table[layout.set_d3d12] = note_resource as unsafe extern "C" fn(*mut Params, *const c_char, *mut c_void) as usize;
    table[layout.set_u32] = note_word as unsafe extern "C" fn(*mut Params, *const c_char, u32) as usize;
    let mut recorded = Recorded { params: Params { vtable: table.as_ptr() }, said: Mutex::default() };
    let params = (&raw mut recorded).cast::<Params>();
    name_scene(&Map { params, layout }, copies, prepared);
    recorded.said.into_inner().unwrap()
}

#[test]
fn ngx_is_named_the_prepared_depth_and_motion() {
    let mut bench = Bench::new();
    let view = seen_from(NOW, true);
    let inputs = bench.inputs(PASSING, &view, None, CAR, 0.0);
    let device = bench.device.clone();
    let mut slot = Slot::EMPTY;
    let prepared = guide_evaluation(&mut slot, &device, &bench.list, &inputs, &view, None, None).expect("prepared");
    bench.run();
    let said = |name: &str, resource: &ID3D12Resource| (name.to_owned(), resource.as_raw() as usize);
    assert_eq!(named_to_ngx(&inputs.copies, Some(&prepared)), [
        said("DLSSG.MVecs", prepared.vectors()),
        said("DLSSG.Depth", prepared.depth()),
        ("DLSSG.MvecDilated".to_owned(), 1),
    ]);
    assert_eq!(named_to_ngx(&inputs.copies, None), [
        said("DLSSG.MVecs", &inputs.copies.vectors),
        said("DLSSG.Depth", &inputs.copies.depth),
        ("DLSSG.MvecDilated".to_owned(), 0),
    ]);
}

#[test]
fn a_streamline_frame_on_the_host_device_is_given_the_prepared_inputs() {
    let Some(host) = crate::host::host() else { return };
    let texture = |format| {
        let flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        crate::test_images::texture(format, [128, 72], flags, INPUT_REST)
    };
    let copies = Arc::new(InputCopies {
        depth: texture(DXGI_FORMAT_R32_TYPELESS),
        vectors: texture(DXGI_FORMAT_R16G16_FLOAT),
        made_for: [(128, 72, 0); 2],
    });
    let inputs = Inputs {
        copies: copies.clone(),
        render: [128, 72],
        vectors_size: [128, 72],
        vectors_scale: [1.0, 1.0],
        jitter: [0.0, 0.0],
        reset: false,
        planes: PLANES,
        fov: camera(NOW).fov_degrees.to_radians(),
        depth_inverted: true,
        vectors_jittered: false,
        vectors_at_output: false,
        synced_view: None,
        camera: Some(camera(NOW)),
        late_input: None,
    };
    let mut frame = streamline_frame(inputs, None, false, 0, FgCameraMode::Real, &CameraUses::new()).expect("a frame");
    let list = host.new_list().expect("a list");
    list.mark_work();
    let prepared = frame.prepare_guides(list.list(), None, false).expect("prepared");
    list.hold(Box::new(prepared.clone()));
    list.close();
    host.execute(&[&list]);
    unsafe {
        let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        host.with_queue(crate::queues::GRAPHICS, |queue| queue.Signal(&fence, 1)).unwrap();
        fence.SetEventOnCompletion(1, Default::default()).unwrap();
        host.device.GetDeviceRemovedReason().expect("the device");
    }
    assert!(frame.depth == *prepared.depth() && frame.vectors == *prepared.vectors());
    assert!(frame.depth != copies.depth && frame.vectors != copies.vectors);
    assert_eq!(frame.constants(false).motion_vectors_dilated, abi::TRUE);
}
